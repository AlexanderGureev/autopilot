//! The shell waits for the foreground process. Its child is the only
//! driver for the lifetime of the run, including after the UI detaches.
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Child, Command};

use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::signal::{Signal, kill};
use nix::unistd::{self, Pid};

use super::signals::Signals;

const LINK: &str = "AUTOPILOT_FOREGROUND";
const AFTER: &str = "AUTOPILOT_RESUME_AFTER";
const MAX_PEERS: usize = 8;

pub(crate) struct Detach(PathBuf);

pub(crate) enum Launch {
    Driver(Detach),
    Exited(u8),
    Detached(String),
}

enum ReadState {
    Pending,
    Closed,
    Detached(String),
}

fn read_detach(stream: &mut UnixStream, buf: &mut Vec<u8>) -> ReadState {
    let mut chunk = [0u8; 128];
    loop {
        let remaining = 128 - buf.len();
        if remaining == 0 {
            return ReadState::Detached(String::from_utf8_lossy(buf).into_owned());
        }
        match stream.read(&mut chunk[..remaining]) {
            Ok(0) => {
                return if buf.is_empty() {
                    ReadState::Closed
                } else {
                    ReadState::Detached(String::from_utf8_lossy(buf).into_owned())
                };
            }
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return ReadState::Pending,
            Err(_) => return ReadState::Closed,
        }
    }
}

pub(crate) fn launch() -> io::Result<Launch> {
    if let Some(value) = std::env::var_os(LINK) {
        let prefix = format!("{}:", unistd::getppid());
        let path = value
            .as_bytes()
            .strip_prefix(prefix.as_bytes())
            .filter(|bytes| !bytes.is_empty())
            .map(|bytes| PathBuf::from(OsStr::from_bytes(bytes)))
            .ok_or_else(|| io::Error::other("invalid foreground connection"))?;
        if !fs::symlink_metadata(&path)?.file_type().is_socket() {
            return Err(io::Error::other("expected foreground socket"));
        }
        return Ok(Launch::Driver(Detach(path)));
    }

    start(std::env::args_os().skip(1), None)
}

// A watch handoff stays on the pinned executable. The cursor is private to
// this launch, never a flag on the user's standalone resume command.
pub(crate) fn resume_after() -> io::Result<Option<usize>> {
    if std::env::var_os(LINK).is_none() {
        return Ok(None);
    }
    std::env::var_os(AFTER)
        .map(|s| {
            s.to_str()
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| io::Error::other("invalid foreground cursor"))
        })
        .transpose()
}

pub(crate) fn start(
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    after: Option<usize>,
) -> io::Result<Launch> {
    let dir = super::socket::tempdir()?;
    let path = dir.path().join("s");
    let listener = UnixListener::bind(&path)?;
    listener.set_nonblocking(true)?;

    let mut cmd = Command::new(std::env::current_exe()?.canonicalize()?);
    cmd.args(args);
    let mut link = OsString::from(format!("{}:", unistd::getpid()));
    link.push(&path);
    cmd.env(LINK, link);
    if let Some(cursor) = after {
        cmd.env(AFTER, cursor.to_string());
    } else {
        cmd.env_remove(AFTER);
    }
    launch_client(cmd, Some(&listener), None)
}

// The parent has handed over the terminal. The child can be an observer
// or the regular foreground launcher with its own detachable driver.
pub(crate) fn attached(
    command: Command,
    until_ready: Option<&mut dyn FnMut() -> bool>,
) -> io::Result<u8> {
    match launch_client(command, None, until_ready)? {
        Launch::Exited(code) => Ok(code),
        _ => unreachable!("no detach socket"),
    }
}

fn launch_client(
    mut cmd: Command,
    listener: Option<&UnixListener>,
    until_ready: Option<&mut dyn FnMut() -> bool>,
) -> io::Result<Launch> {
    let mut signals = Signals::new()?;
    let mut child = cmd.spawn()?;
    let result = wait(&mut child, listener, &mut signals, until_ready);
    if result.is_err() {
        let _ = kill(Pid::from_raw(child.id() as i32), Signal::SIGTERM);
        child.wait()?;
    }
    result
}

fn wait(
    child: &mut Child,
    listener: Option<&UnixListener>,
    signals: &mut Signals,
    mut until_ready: Option<&mut dyn FnMut() -> bool>,
) -> io::Result<Launch> {
    let mut peers: Vec<(UnixStream, Vec<u8>)> = Vec::new();
    loop {
        let listen = listener.filter(|_| peers.len() < MAX_PEERS);
        let ready = {
            let mut fds = Vec::with_capacity(2 + peers.len());
            fds.push(PollFd::new(signals.fd(), PollFlags::POLLIN));
            if let Some(listener) = listen {
                fds.push(PollFd::new(listener.as_fd(), PollFlags::POLLIN));
            }
            for (stream, _) in &peers {
                fds.push(PollFd::new(stream.as_fd(), PollFlags::POLLIN));
            }
            // Observe publication only during startup. After that, wait
            // just for signals and the foreground connection as usual.
            let timeout = if until_ready.is_some() {
                PollTimeout::from(25u16)
            } else {
                PollTimeout::NONE
            };
            match poll(&mut fds, timeout) {
                Ok(_) => fds
                    .iter()
                    .map(|fd| fd.any() == Some(true))
                    .collect::<Vec<_>>(),
                Err(Errno::EINTR) => continue,
                Err(e) => return Err(e.into()),
            }
        };

        if let Some(check) = &mut until_ready
            && check()
        {
            until_ready = None;
        }
        let offset = 1 + usize::from(listen.is_some());
        for i in (0..peers.len()).rev() {
            if ready[offset + i] {
                let (stream, buf) = &mut peers[i];
                match read_detach(stream, buf) {
                    ReadState::Detached(id) => return Ok(Launch::Detached(id)),
                    ReadState::Closed => {
                        peers.swap_remove(i);
                    }
                    ReadState::Pending => {}
                }
            }
        }

        if let Some(listener) = listen
            && ready[1]
        {
            // The driver sends its short generated ID only after restoring
            // the terminal and redirecting stdio to /dev/null.
            while peers.len() < MAX_PEERS {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        if stream.set_nonblocking(true).is_err() {
                            continue;
                        }
                        let mut buf = Vec::new();
                        match read_detach(&mut stream, &mut buf) {
                            ReadState::Detached(id) => return Ok(Launch::Detached(id)),
                            ReadState::Closed => {}
                            ReadState::Pending => peers.push((stream, buf)),
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                }
            }
        }

        // Drain before try_wait: an exit between the two must either be
        // observed by try_wait or leave SIGCHLD readable for the next poll.
        for sig in signals.take().into_iter().flatten() {
            match kill(Pid::from_raw(child.id() as i32), sig) {
                Ok(()) | Err(Errno::ESRCH) => {}
                Err(e) => return Err(e.into()),
            }
        }
        if let Some(status) = child.try_wait()? {
            if let Some(check) = until_ready {
                check();
            }
            return Ok(Launch::Exited(
                status
                    .code()
                    .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)) as u8,
            ));
        }
    }
}

pub(crate) fn detach(socket: Detach, id: &str) -> io::Result<()> {
    let null = File::options().read(true).write(true).open("/dev/null")?;
    let mut stream = UnixStream::connect(&socket.0)?;
    rustix::stdio::dup2_stdin(&null)?;
    rustix::stdio::dup2_stdout(&null)?;
    rustix::stdio::dup2_stderr(&null)?;
    stream.write_all(id.as_bytes())
}
