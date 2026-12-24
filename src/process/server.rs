// The launcher and its guardian use a private one-shot Unix socket to start a
// server only after registration and capability checks. The driver's stdin pipe
// is independent of this exchange, including a blocked first line or a hung export.
use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::signal::{Signal, kill, killpg};
use nix::unistd::{Pid, getpgrp};

use super::provider::{Invocation, Server};
use super::signals::Signals;

pub(crate) const GUARD: &str = "internal-guard";
const READY_LIMIT: u64 = 4096;

// The guardian ends its own group last, so its exit status says nothing.
// It reports the server through the pipe instead.
pub(super) const STOPPED: &str = "stopped";

// A server flushes its session after its stdin closes. One that ignores this
// must not hold the attempt, its resources and the driver forever.
const DRAIN: Duration = Duration::from_secs(10);
const TERMINATE: Duration = Duration::from_secs(5);

pub(super) fn connect(
    socket_path: &Path,
    server: Server,
    program: &str,
    call: &Invocation,
    args: &mut Vec<String>,
) -> io::Result<()> {
    let mut socket = UnixStream::connect(socket_path)?;
    socket.write_all(b"\n")?;
    let mut line = String::new();
    let mut input = BufReader::new(socket).take(READY_LIMIT);
    input
        .read_line(&mut line)
        .map_err(|_| io::Error::other("invalid server greeting"))?;
    if !line.ends_with('\n') {
        return Err(io::Error::other("server did not announce its address"));
    }
    (server.connect)(program, call, &line, args)
}

fn watch(
    group: Pid,
    stdin: Option<io::PipeWriter>,
    cancel: Option<io::PipeWriter>,
) -> io::Result<bool> {
    let mut buf = [0u8; 8];
    let mut len = 0;
    let signal = loop {
        match io::stdin().read(&mut buf[len..]) {
            Ok(0) => break Ok(()),
            Ok(n) => {
                len += n;
                if buf[..len].starts_with(b"done\n") || len == buf.len() {
                    break Ok(());
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => break Err(e),
        }
    };
    let clean = signal.is_ok() && &buf[..len] == b"done\n";
    if !clean {
        match killpg(group, Signal::SIGKILL) {
            Ok(()) | Err(Errno::ESRCH) => {}
            Err(error) => return Err(error.into()),
        }
    }
    drop(stdin);
    drop(cancel);
    signal.map(|()| clean)
}

fn accept_once(listener: &UnixListener, cancel: &io::PipeReader) -> io::Result<Option<UnixStream>> {
    loop {
        let mut fds = [
            PollFd::new(listener.as_fd(), PollFlags::POLLIN),
            PollFd::new(cancel.as_fd(), PollFlags::POLLIN),
        ];
        match poll(&mut fds, PollTimeout::NONE) {
            Ok(_) => {}
            Err(Errno::EINTR) => continue,
            Err(e) => return Err(e.into()),
        }
        if fds[1].any() == Some(true) {
            return Ok(None);
        }
        if fds[0].any() == Some(true) {
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(true)?;
                    return Ok(Some(stream));
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
        }
    }
}

fn read_permit(socket: &mut UnixStream, cancel: &io::PipeReader) -> io::Result<bool> {
    let mut permit = [0];
    loop {
        match socket.read(&mut permit) {
            Ok(0) => return Ok(false), // Cancelled, or a probe failed.
            Ok(_) if permit == *b"\n" => return Ok(true),
            Ok(_) => return Err(io::Error::other("invalid server permit")),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e),
        }

        let mut fds = [
            PollFd::new(socket.as_fd(), PollFlags::POLLIN),
            PollFd::new(cancel.as_fd(), PollFlags::POLLIN),
        ];
        match poll(&mut fds, PollTimeout::NONE) {
            Ok(_) => {}
            Err(Errno::EINTR) => continue,
            Err(e) => return Err(e.into()),
        }
        if fds[1].any() == Some(true) {
            return Ok(false);
        }
    }
}

fn forward(mut socket: UnixStream, pipe: io::PipeReader) -> io::Result<()> {
    let mut output = BufReader::new(pipe);
    let mut first = Vec::new();
    output
        .by_ref()
        .take(READY_LIMIT)
        .read_until(b'\n', &mut first)?;
    // A cancelled launcher no longer reads its greeting. Its loss must not
    // break the server's output pipe.
    if first.ends_with(b"\n") {
        let _ = socket.write_all(&first);
    }
    let _ = socket.shutdown(std::net::Shutdown::Write);
    io::copy(&mut output, &mut io::sink())?;
    Ok(())
}

// Closing the pipe of the driver closes the server's stdin first. Only a
// server that outlives this and SIGTERM is killed.
fn supervise(child: &mut Child, closing: &io::PipeReader) -> io::Result<(ExitStatus, bool)> {
    let mut signals = Signals::new()?;
    let pid = Pid::from_raw(child.id() as i32);
    let mut limit: Option<(Instant, Signal)> = None;
    let mut forced = false;
    loop {
        // The server is not reaped yet, so its ID cannot belong to another.
        if let Some(status) = child.try_wait()? {
            return Ok((status, forced));
        }
        if signals.take().into_iter().flatten().next().is_some() && !forced {
            limit = Some((Instant::now(), Signal::SIGTERM));
        }
        if let Some((at, signal)) = limit
            && at <= Instant::now()
        {
            match kill(pid, signal) {
                // It has just exited by itself. The next look reaps it.
                Ok(()) | Err(Errno::ESRCH | Errno::EPERM) => {}
                Err(e) => return Err(e.into()),
            }
            forced = true;
            if signal == Signal::SIGKILL {
                return Ok((child.wait()?, forced));
            }
            limit = Some((Instant::now() + TERMINATE, Signal::SIGKILL));
        }

        let timeout = limit.map_or(PollTimeout::NONE, |(at, _)| {
            let left = at.saturating_duration_since(Instant::now());
            PollTimeout::try_from(left.as_millis() + 1).unwrap_or(PollTimeout::MAX)
        });
        let mut fds = [
            PollFd::new(signals.fd(), PollFlags::POLLIN),
            PollFd::new(closing.as_fd(), PollFlags::POLLIN),
        ];
        // The closed end stays readable. It has to start the clock only once.
        let watched = if limit.is_some() { 1 } else { 2 };
        match poll(&mut fds[..watched], timeout) {
            Ok(_) | Err(Errno::EINTR) => {}
            Err(e) => return Err(e.into()),
        }
        if limit.is_none() && fds[1].any() == Some(true) {
            limit = Some((Instant::now() + DRAIN, Signal::SIGTERM));
        }
    }
}

type Relay = mpsc::Receiver<io::Result<()>>;

fn serve(
    listener: UnixListener,
    socket_path: &Path,
    cancel: io::PipeReader,
    input: io::PipeReader,
    stdout: io::PipeReader,
    output: io::PipeWriter,
    server: Vec<OsString>,
) -> (io::Result<()>, Option<Relay>) {
    let accepted = match accept_once(&listener, &cancel) {
        Ok(accepted) => accepted,
        Err(e) => {
            let _ = fs::remove_file(socket_path);
            return (Err(e), None);
        }
    };
    drop(listener);
    let _ = fs::remove_file(socket_path);
    let Some(mut socket) = accepted else {
        return (Ok(()), None);
    };
    match read_permit(&mut socket, &cancel) {
        Ok(true) => {}
        Ok(false) => return (Ok(()), None),
        Err(e) => return (Err(e), None),
    }
    if let Err(e) = socket.set_nonblocking(false) {
        return (Err(e), None);
    }

    let (done, relay) = mpsc::channel();
    let forwarding = thread::Builder::new().spawn(move || {
        let _ = done.send(forward(socket, stdout));
    });
    if let Err(e) = forwarding {
        return (Err(e), None);
    }

    let mut args = server.into_iter();
    let Some(program) = args.next() else {
        drop(output);
        return (Err(io::Error::other("missing program")), Some(relay));
    };
    let result = Command::new(program)
        .args(args)
        .stdin(input)
        .stdout(output)
        // It may name the password of the attempt. Only the status is reported.
        .stderr(Stdio::null())
        .spawn()
        .and_then(|mut child| supervise(&mut child, &cancel))
        .and_then(|(status, forced)| {
            if forced {
                Err(io::Error::other("server did not stop and was terminated"))
            } else if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(format!("server failed, {status}")))
            }
        });
    (result, Some(relay))
}

// The last report of a guardian whose pipe is readable or already closed.
pub(super) fn report(guard: &mut Child) -> io::Result<String> {
    let mut text = [0; 256];
    let size = match &mut guard.stderr {
        Some(pipe) => pipe.read(&mut text)?,
        None => 0,
    };
    Ok(String::from_utf8_lossy(&text[..size]).into_owned())
}

// Without a group the guardian leads the one it watches and ends with it.
pub(crate) fn guard(
    group: Option<i32>,
    server_socket: Option<PathBuf>,
    server: Vec<OsString>,
) -> std::process::ExitCode {
    let run = || -> io::Result<()> {
        let group = match group {
            Some(id) if id > 1 => Pid::from_raw(id),
            None if getpgrp() == Pid::this() => Pid::this(),
            _ => return Err(io::Error::other("missing group")),
        };

        let Some(socket_path) = server_socket else {
            if !server.is_empty() {
                return Err(io::Error::other("unexpected server arguments"));
            }
            watch(group, None, None)?;
            return Ok(());
        };
        if server.is_empty() {
            return Err(io::Error::other("missing program"));
        }
        if getpgrp() != Pid::this() {
            return Err(io::Error::other("server guardian needs its own group"));
        }

        let listener = UnixListener::bind(&socket_path)?;
        listener.set_nonblocking(true)?;
        {
            let mut ready = io::stdout().lock();
            ready.write_all(b"r")?;
            ready.flush()?;
        }

        let (input, stdin) = io::pipe()?;
        let (stdout, output) = io::pipe()?;
        let (cancel_r, cancel_w) = io::pipe()?;
        let watch =
            thread::Builder::new().spawn(move || watch(group, Some(stdin), Some(cancel_w)))?;

        let (result, relay) = serve(
            listener,
            &socket_path,
            cancel_r,
            input,
            stdout,
            output,
            server,
        );
        // A descendant can retain stdout after the server has exited.
        // Notify the driver immediately, then finish draining the group.
        let report = match &result {
            Ok(()) => STOPPED.to_owned(),
            Err(e) => e.to_string(),
        };
        let notice = io::stderr().write_all(report.as_bytes());
        let clean = watch
            .join()
            .map_err(|_| io::Error::other("guardian panicked"))??;
        if !clean {
            let _ = fs::remove_file(&socket_path);
            if let Some(dir) = socket_path.parent() {
                let _ = fs::remove_dir(dir);
            }
        }
        if let Some(relay) = relay {
            let _ = relay.recv_timeout(DRAIN);
        }
        notice?;
        // Helpers of the server share this group. The guardian is its leader,
        // so the ID is ours and everyone left goes together with it.
        killpg(getpgrp(), Signal::SIGKILL)?;
        result
    };
    if run().is_ok() {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}
