//! The shell waits for the foreground process. Its child is the only
//! driver for the lifetime of the run, including after the UI detaches.
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command};

use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::signal::{Signal, kill};
use nix::unistd::{self, Pid};
use signal_hook::consts::{SIGCHLD, SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::{backend::SignalDelivery, exfiltrator::SignalOnly};

const LINK: &str = "AUTOPILOT_FOREGROUND";

pub(crate) enum Launch {
    Driver(File),
    Exited(u8),
    Detached(String),
}

// Only the interactive launcher and a transfer to the pinned build
// inherit this pipe. Git, providers and notification workers must not.
pub(super) fn inherit(cmd: &mut Command, pipe: &impl AsFd, parent: Pid) -> io::Result<()> {
    rustix::io::fcntl_setfd(pipe, rustix::io::FdFlags::empty())?;
    cmd.env(LINK, format!("{}:{}", parent, pipe.as_fd().as_raw_fd()));
    Ok(())
}

pub(crate) fn launch() -> io::Result<Launch> {
    if let Ok(value) = std::env::var(LINK) {
        let fd = value
            .strip_prefix(&format!("{}:", unistd::getppid()))
            .and_then(|n| n.parse::<i32>().ok())
            .filter(|&n| n >= 3)
            .ok_or_else(|| io::Error::other("invalid foreground connection"))?;
        let pipe = File::options()
            .write(true)
            .custom_flags(nix::libc::O_NONBLOCK | nix::libc::O_NOCTTY)
            .open(format!("/dev/fd/{fd}"))?;
        if !pipe.metadata()?.file_type().is_fifo() {
            return Err(io::Error::other("expected foreground pipe"));
        }
        unistd::close(fd)?;
        return Ok(Launch::Driver(pipe));
    }

    let (read, write) = UnixStream::pair()?;
    let mut signals =
        SignalDelivery::with_pipe(read, write, SignalOnly, [SIGINT, SIGTERM, SIGHUP, SIGCHLD])?;
    let (mut reader, writer) = io::pipe()?;
    let mut cmd = Command::new(std::env::current_exe()?.canonicalize()?);
    let mut args = std::env::args_os();
    cmd.arg0(args.next().unwrap()).args(args);
    inherit(&mut cmd, &writer, unistd::getpid())?;
    let mut child = cmd.spawn()?;
    drop(writer);

    let result = wait(&mut child, &mut reader, &mut signals);
    if result.is_err() {
        let _ = kill(Pid::from_raw(child.id() as i32), Signal::SIGTERM);
        child.wait()?;
    }
    result
}

fn wait(
    child: &mut Child,
    reader: &mut io::PipeReader,
    signals: &mut SignalDelivery<UnixStream, SignalOnly>,
) -> io::Result<Launch> {
    let mut connected = true;
    loop {
        let mut fds = [
            PollFd::new(signals.get_read().as_fd(), PollFlags::POLLIN),
            PollFd::new(reader.as_fd(), PollFlags::POLLIN),
        ];
        match poll(&mut fds[..1 + usize::from(connected)], PollTimeout::NONE) {
            Ok(_) => {}
            Err(Errno::EINTR) => continue,
            Err(e) => return Err(e.into()),
        }
        if connected && fds[1].any() == Some(true) {
            // The driver sends its short generated ID in one atomic write
            // only after restoring the terminal and redirecting stdio.
            let mut bytes = [0; 128];
            let n = reader.read(&mut bytes)?;
            if n != 0 {
                return Ok(Launch::Detached(
                    String::from_utf8_lossy(&bytes[..n]).into_owned(),
                ));
            }
            connected = false;
        }
        // Drain before try_wait: an exit between the two must either be
        // observed by try_wait or leave SIGCHLD readable for the next poll.
        for sig in signals.pending().filter(|&s| s != SIGCHLD) {
            match kill(Pid::from_raw(child.id() as i32), Signal::try_from(sig)?) {
                Ok(()) | Err(Errno::ESRCH) => {}
                Err(e) => return Err(e.into()),
            }
        }
        if let Some(status) = child.try_wait()? {
            return Ok(Launch::Exited(
                status
                    .code()
                    .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)) as u8,
            ));
        }
    }
}

pub(crate) fn detach(mut pipe: File, id: &str) -> io::Result<()> {
    let null = File::options().read(true).write(true).open("/dev/null")?;
    rustix::stdio::dup2_stdin(&null)?;
    rustix::stdio::dup2_stdout(&null)?;
    rustix::stdio::dup2_stderr(&null)?;
    pipe.write_all(id.as_bytes())
}
