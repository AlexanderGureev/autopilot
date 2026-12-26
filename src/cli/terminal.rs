use std::fs::File;
use std::io::{self, IsTerminal, Write};
use std::os::unix::{ffi::OsStrExt, fs::OpenOptionsExt};

use rustix::termios;

pub(super) fn interactive(machine: bool) -> bool {
    !machine
        && io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && std::env::var_os("TERM").is_none_or(|t| t != "dumb")
}

// A separate open file description keeps O_NONBLOCK local to this
// display. The shell and any other clients retain their descriptor flags.
pub(super) fn terminal() -> io::Result<File> {
    let name = termios::ttyname(io::stdout(), Vec::new())?;
    File::options()
        .write(true)
        .custom_flags(nix::libc::O_NONBLOCK | nix::libc::O_NOCTTY)
        .open(std::ffi::OsStr::from_bytes(name.as_bytes()))
}

// After detaching, even a final summary must not wait for a full TTY.
pub(super) fn report(text: &str) {
    let written = terminal().and_then(|mut tty| tty.write_all(text.as_bytes()));
    // The name of the terminal can belong to another user, e.g. after su. The
    // inherited stream still works, and that write does not wait either.
    if written.is_err() {
        let _ = crate::app::write_stderr(text);
    }
}

// A screen owns its terminal until the last input has been handled.
// A slow reader may accept just part of an escape sequence.
pub(super) struct Display {
    terminal: File,
    pending: Vec<u8>,
    written: usize,
    saved: termios::Termios,
}

impl Display {
    pub(super) fn new(terminal: File, saved: termios::Termios) -> Self {
        Self {
            terminal,
            saved,
            pending: b"\x1b[?1049h\x1b[?25l".to_vec(),
            written: 0,
        }
    }

    pub(super) fn ready(&self) -> bool {
        self.pending.is_empty()
    }

    pub(super) fn send(&mut self, frame: Vec<u8>) -> io::Result<()> {
        debug_assert!(self.ready());
        self.pending = frame;
        self.flush()
    }

    // True leaves the caller to read input or process the timeout. When
    // only output was ready we made progress on the pending frame.
    pub(super) fn wait(&mut self, timeout: u16) -> io::Result<bool> {
        use nix::poll::{PollFd, PollFlags, poll};
        use std::os::fd::AsFd;
        let stdin = io::stdin();
        let mut fds = [
            PollFd::new(stdin.as_fd(), PollFlags::POLLIN),
            PollFd::new(self.terminal.as_fd(), PollFlags::POLLOUT),
        ];
        let count = if self.ready() { 1 } else { 2 };
        match poll(&mut fds[..count], timeout) {
            Ok(0) | Err(nix::errno::Errno::EINTR) => Ok(true),
            Err(e) => Err(e.into()),
            Ok(_) if fds[0].any() == Some(true) => Ok(true),
            Ok(_) => {
                self.flush()?;
                Ok(false)
            }
        }
    }

    pub(super) fn flush(&mut self) -> io::Result<()> {
        while self.written < self.pending.len() {
            match self.terminal.write(&self.pending[self.written..]) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => self.written += n,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) =>
                {
                    return Ok(());
                }
                Err(e) => return Err(e),
            }
        }
        self.pending.clear();
        self.written = 0;
        Ok(())
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        let restored = termios::tcsetattr(io::stdin(), termios::OptionalActions::Now, &self.saved);
        let leave = b"\x1b[0m\x1b[?25h\x1b[?1049l";
        if let Err(e) = self.terminal.write_all(leave)
            && e.kind() == io::ErrorKind::WouldBlock
        {
            // The terminal cannot display the last frame. Discard the
            // pending screen bytes to leave room for cursor restoration.
            if termios::tcflush(&self.terminal, termios::QueueSelector::OFlush).is_ok() {
                let _ = self.terminal.write_all(leave);
            }
        }
        if let Err(e) = restored {
            let _ = writeln!(self.terminal, "Autopilot · {e}");
        }
    }
}
