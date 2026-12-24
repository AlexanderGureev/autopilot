//! The demo is two ordinary commands in a new project. The owner can repeat
//! them by hand and go on with the same files.
use std::io;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Output};

fn command(project: &Path, name: &str) -> io::Result<Command> {
    let mut command = Command::new(std::env::current_exe()?.canonicalize()?);
    command.current_dir(project).arg(name);
    Ok(command)
}

pub(crate) fn add(project: &Path, key: &str) -> io::Result<Output> {
    command(project, "add")?.arg(key).output()
}

pub(crate) fn run(project: &Path, machine: bool) -> io::Error {
    match command(project, "run") {
        Ok(mut command) => command.args(machine.then_some("--json")).exec(),
        Err(e) => e,
    }
}
