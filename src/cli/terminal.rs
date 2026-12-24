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
        .custom_flags(nix::libc::O_NONBLOCK | nix::libc::O_NOCTTY | nix::libc::O_NOFOLLOW)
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
