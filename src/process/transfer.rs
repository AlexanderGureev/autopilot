// exec keeps the terminal, process group, streams, signals and environment.
// argv[0] is private to the two CLIs. It carries no executable path.
use std::fs::File;
use std::io::{self, Error};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

use crate::app::runs::Destination;

const PREFIX: &str = "autopilot:storage5:";

pub(crate) fn send(path: &Path, target: Destination, lease: &File) -> io::Error {
    let data = match serde_json::to_string(&(target, lease.as_raw_fd())) {
        Ok(data) => data,
        Err(e) => return e.into(),
    };

    if let Err(e) = rustix::io::fcntl_setfd(lease, rustix::io::FdFlags::empty()) {
        return e.into();
    }

    Command::new(path)
        .arg0(format!("{PREFIX}{data}/autopilot"))
        .args(std::env::args_os().skip(1))
        .exec()
}

pub(crate) fn receive() -> io::Result<Option<(Destination, i32)>> {
    let name = std::env::args_os().next().unwrap();
    let Some(text) = name.to_str().and_then(|s| s.strip_prefix(PREFIX)) else {
        return Ok(None);
    };

    let data = text
        .strip_suffix("/autopilot")
        .ok_or_else(|| Error::other("invalid destination"))?;
    Ok(Some(serde_json::from_str(data)?))
}

// A fresh shared lease is already held. Verify the inherited descriptor
// against it before closing, so an arbitrary argv[0] cannot close other I/O.
pub(crate) fn accept(fd: i32, lease: &File) -> io::Result<()> {
    if fd < 3 || fd == lease.as_raw_fd() {
        return Err(Error::other("invalid inherited lease"));
    }
    let original = File::open(format!("/dev/fd/{fd}"))?.metadata()?;
    let current = lease.metadata()?;
    if original.dev() != current.dev() || original.ino() != current.ino() {
        return Err(Error::other("wrong inherited lease"));
    }
    nix::unistd::close(fd)?;
    Ok(())
}
