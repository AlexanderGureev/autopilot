// The launcher and its guardian use a private socket to start a server only
// after registration and capability checks. The driver's pipe is independent
// of this exchange, including a blocked first line or a hung export.
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::thread;

use nix::errno::Errno;
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;

use super::provider::{Invocation, Server};

pub(crate) const GUARD: &str = "autopilot:guard";
const READY_LIMIT: u64 = 4096;

fn channel() -> io::Result<UnixStream> {
    Ok(UnixStream::from(io::stdout().as_fd().try_clone_to_owned()?))
}

pub(super) fn connect(
    server: Server,
    program: &str,
    call: &Invocation,
    args: &mut Vec<String>,
) -> io::Result<()> {
    let mut socket = channel()?;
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

fn watch(group: Pid, stdin: io::PipeWriter) -> io::Result<()> {
    let mut done = [0];
    let signal = io::stdin().read(&mut done);
    if !matches!(signal, Ok(1)) || done != *b"d" {
        match killpg(group, Signal::SIGKILL) {
            Ok(()) | Err(Errno::ESRCH) => {}
            Err(error) => return Err(error.into()),
        }
    }
    drop(stdin);
    signal.map(|_| ())
}

fn serve(mut socket: UnixStream, input: io::PipeReader, output: io::PipeWriter) -> io::Result<()> {
    let mut permit = [0];
    if socket.read(&mut permit)? == 0 {
        return Ok(()); // Cancelled, or a probe failed.
    }
    if permit != *b"\n" {
        return Err(io::Error::other("invalid server permit"));
    }
    let mut args = std::env::args_os().skip(2);
    let mut child = Command::new(
        args.next()
            .ok_or_else(|| io::Error::other("missing program"))?,
    )
    .args(args)
    .stdin(input)
    .stdout(output)
    .stderr(Stdio::null())
    .spawn()?;
    if !child.wait()?.success() {
        return Err(io::Error::other("server exited unsuccessfully"));
    }
    Ok(())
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

pub(crate) fn guard() -> std::process::ExitCode {
    let run = || -> io::Result<()> {
        let group = std::env::args()
            .nth(1)
            .and_then(|s| s.parse::<i32>().ok())
            .filter(|n| *n > 1)
            .ok_or_else(|| io::Error::other("missing group"))?;
        let (input, stdin) = io::pipe()?;
        let (stdout, output) = io::pipe()?;
        let watch = thread::Builder::new().spawn(move || watch(Pid::from_raw(group), stdin))?;
        let relay = thread::Builder::new().spawn(move || forward(channel()?, stdout))?;
        let result = serve(channel()?, input, output);
        // A descendant can retain stdout after the server has exited.
        // Notify the driver immediately, then finish draining the group.
        let notice = io::stderr().write_all(b"!");
        watch
            .join()
            .map_err(|_| io::Error::other("guardian panicked"))??;
        relay
            .join()
            .map_err(|_| io::Error::other("server relay panicked"))??;
        notice?;
        result
    };
    if run().is_ok() {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}
