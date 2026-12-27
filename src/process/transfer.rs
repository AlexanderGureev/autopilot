// exec keeps the terminal, process group, streams, signals and environment.
use std::io;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

use crate::app::runs::{Destination, Entry};
use crate::message::{Message, msg};

const COMMAND: &str = "internal-transfer";

fn selected(path: &Path, target: Destination, handoff: Option<&str>) -> io::Result<Command> {
    let data = serde_json::to_string(&target)?;
    let mut command = Command::new(path);
    command.arg(COMMAND);
    if let Some(token) = handoff {
        command.arg("--handoff").arg(token);
    }
    command.arg(data);
    Ok(command)
}

pub(crate) fn client(
    path: &Path,
    root: &Path,
    args: &[&str],
    transfer: Option<&Entry>,
    extra_env: &[(&str, &str)],
) -> io::Result<Command> {
    let mut cmd = if let Some(entry) = transfer {
        let mut cmd = selected(path, Destination::Saved(entry.clone()), None)?;
        cmd.arg("--");
        cmd
    } else {
        Command::new(path)
    };
    cmd.current_dir(root)
        .args(args)
        .env_clear()
        .envs(crate::app::environment::inherited());
    for name in ["TERM", "NO_COLOR", "AUTOPILOT_LANG"] {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    cmd.envs(extra_env.iter().copied());
    Ok(cmd)
}

pub(crate) fn send(path: &Path, target: Destination, handoff: Option<&str>) -> io::Error {
    match selected(path, target, handoff) {
        Ok(mut command) => command.arg("--").args(std::env::args_os().skip(1)).exec(),
        Err(e) => e,
    }
}

// The writer starts one bounded job for the answer, with no terminal or
// pipes inherited by the worker. Its only input is a pinned run and cursor.
pub(crate) fn notify(path: &Path, entry: Entry, slots: usize) -> io::Result<std::process::Child> {
    use std::process::Stdio;

    // It is this very build, so it also needs the language and the session of
    // the desktop from the client.
    selected(path, Destination::Notify { entry, slots }, None)?
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
}

pub(crate) fn decode(data: &str) -> io::Result<Destination> {
    serde_json::from_str(data).map_err(Into::into)
}

// Older owners expose only status. Never forward their private payload or
// stderr (both can contain values from the plan or captured command output).
pub(crate) fn status(path: &Path, entry: &Entry) -> Result<crate::app::history::Facts, Message> {
    let id = entry.address.id.as_str();
    let output = selected(path, Destination::Saved(entry.clone()), None)
        .map_err(|e| e.to_string())?
        .args(["--", "status", "--run", id, "--json"])
        .env_clear()
        .envs(crate::app::environment::inherited())
        .output()
        .map_err(|e| e.to_string())?;

    if !output.status.success() {
        return Err(msg!(
            "The owner could not restore the history (status --run {id}, {status})",
            id,
            status = output.status
        ));
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields, rename_all = "camelCase")]
    struct Reply {
        version: u8,
        command: String,
        run_id: String,
        data: crate::app::history::Facts,
    }
    let reply: Reply = serde_json::from_slice(&output.stdout)
        .map_err(|_| msg!("The pinned build sent a summary of an unknown form"))?;
    if reply.version != crate::app::JSON_VERSION || reply.command != "status" || reply.run_id != id
    {
        return Err(msg!("The owner sent an invalid reply"));
    }
    Ok(reply.data)
}
