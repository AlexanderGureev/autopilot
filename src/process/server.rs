// The launcher and its guardian use a private one-shot Unix socket to start a
// server only after registration and capability checks. The driver's stdin pipe
// is independent of this exchange, including a blocked first line or a hung export.
use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::signal::{Signal, killpg};
use nix::unistd::{Pid, getpgrp};

use super::provider::{Invocation, Server};

pub(crate) const GUARD: &str = "internal-guard";
const READY_LIMIT: u64 = 4096;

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
    let ready = if first.ends_with(b"\n") {
        socket.write_all(&first)
    } else {
        Ok(())
    };
    let closed = socket.shutdown(std::net::Shutdown::Write);
    // Even a cancelled launcher must not break the server's output pipe.
    io::copy(&mut output, &mut io::sink())?;
    ready?;
    closed
}

fn serve(
    listener: UnixListener,
    socket_path: &Path,
    cancel: io::PipeReader,
    input: io::PipeReader,
    stdout: io::PipeReader,
    output: io::PipeWriter,
    server: Vec<OsString>,
) -> (io::Result<()>, Option<thread::JoinHandle<io::Result<()>>>) {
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

    let relay = match thread::Builder::new().spawn(move || forward(socket, stdout)) {
        Ok(handle) => handle,
        Err(e) => return (Err(e), None),
    };

    let mut args = server.into_iter();
    let Some(program) = args.next() else {
        drop(output);
        return (Err(io::Error::other("missing program")), Some(relay));
    };
    let result = Command::new(program)
        .args(args)
        .stdin(input)
        .stdout(output)
        .stderr(Stdio::null())
        .spawn()
        .and_then(|mut child| child.wait())
        .and_then(|status| {
            if status.success() {
                Ok(())
            } else {
                Err(io::Error::other("server exited unsuccessfully"))
            }
        });
    (result, Some(relay))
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
        let notice = io::stderr().write_all(b"!");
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
            relay
                .join()
                .map_err(|_| io::Error::other("server relay panicked"))??;
        }
        notice?;
        result
    };
    if run().is_ok() {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}
