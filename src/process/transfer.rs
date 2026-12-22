// exec keeps the terminal, process group, streams, signals and environment.
// argv[0] is private to the two CLIs. It carries no executable path.
use std::fs::File;
use std::io::{self, Error};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

use crate::app::runs::{Destination, Entry};

const PREFIX: &str = "autopilot:storage5:";

fn selected(path: &Path, target: Destination, lease: &File) -> io::Result<Command> {
    let data = serde_json::to_string(&(target, lease.as_raw_fd()))?;
    rustix::io::fcntl_setfd(lease, rustix::io::FdFlags::empty())?;

    let mut command = Command::new(path);
    command.arg0(format!("{PREFIX}{data}/autopilot"));
    Ok(command)
}

pub(crate) fn send(
    path: &Path,
    target: Destination,
    lease: &File,
    foreground: Option<&File>,
) -> io::Error {
    match selected(path, target, lease).and_then(|mut cmd| {
        if let Some(pipe) = foreground {
            super::foreground::inherit(&mut cmd, pipe, nix::unistd::getppid())?;
        }
        Ok(cmd)
    }) {
        Ok(mut command) => command.args(std::env::args_os().skip(1)).exec(),
        Err(e) => e,
    }
}

// The writer starts one bounded job for the answer, with no terminal or
// pipes inherited by the worker. Its only input is a pinned run and cursor.
pub(crate) fn notify(
    path: &Path,
    entry: Entry,
    access: &File,
    slots: usize,
) -> io::Result<std::process::Child> {
    use std::process::Stdio;

    let lease = access.try_clone()?;
    selected(path, Destination::Notify { entry, slots }, &lease)?
        .env_clear()
        .env(
            "HOME",
            std::env::var_os("HOME").ok_or_else(|| Error::other("HOME required"))?,
        )
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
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

// Older owners expose only status. Never forward their private payload or
// stderr (both can contain values from the plan or captured command output).
pub(crate) fn status(
    path: &Path,
    entry: &Entry,
    lease: &File,
) -> Result<crate::app::view::Summary, String> {
    let id = entry.address.id.as_str();
    // Only the child needs an inheritable descriptor. Pass the already
    // selected entry so it need not interpret gaps left by later cleanup.
    let inherited = lease.try_clone().map_err(|e| e.to_string())?;
    let output = selected(path, Destination::Saved(entry.clone()), &inherited)
        .map_err(|e| e.to_string())?
        .args(["status", "--run", id, "--json"])
        .env_clear()
        .env("HOME", std::env::var_os("HOME").ok_or("HOME required")?)
        .output()
        .map_err(|e| e.to_string())?;

    if !output.status.success() {
        return Err(format!(
            "Владелец не смог восстановить историю (status --run {id}, {})",
            output.status
        ));
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields, rename_all = "camelCase")]
    struct Reply {
        version: u8,
        command: String,
        run_id: String,
        data: crate::app::view::Summary,
    }
    let reply: Reply = serde_json::from_slice(&output.stdout)
        .map_err(|_| "Неизвестная форма сводки от закреплённой сборки")?;
    if reply.version != crate::app::JSON_VERSION || reply.command != "status" || reply.run_id != id
    {
        return Err("Некорректный ответ владельца".into());
    }
    Ok(reply.data)
}
