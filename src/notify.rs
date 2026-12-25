use crate::app::write_stderr as write;

pub(crate) fn terminal(message: &str) -> Result<(), String> {
    // Writing to the background driver's sink cannot deliver a notification.
    let output = rustix::fs::fstat(std::io::stderr()).map_err(|e| e.to_string())?;
    let null = rustix::fs::stat("/dev/null").map_err(|e| e.to_string())?;
    if (output.st_dev, output.st_ino) == (null.st_dev, null.st_ino) {
        return Err("the terminal is disconnected".into());
    }
    write(&format!("\x07Autopilot · {message}\n"))
}

pub(crate) fn desktop(
    message: &str,
) -> Result<impl FnMut() -> Result<bool, String> + use<>, String> {
    use std::process::{Child, Command, Stdio};

    const PROGRAM: &str = if cfg!(target_os = "macos") {
        "osascript"
    } else {
        "notify-send"
    };

    struct Receiver(Child);

    impl Drop for Receiver {
        fn drop(&mut self) {
            if let Err(e) = self.0.kill() {
                crate::app::diagnostic(format_args!("{PROGRAM}: kill: {e}"));
            }
            if let Err(e) = self.0.wait() {
                crate::app::diagnostic(format_args!("{PROGRAM}: wait: {e}"));
            }
        }
    }

    let mut command;
    #[cfg(feature = "pinned-fixture")]
    {
        command = Command::new(
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join("receiver"),
        );
        if cfg!(target_os = "macos") {
            command.env_clear();
        }
    }
    #[cfg(not(feature = "pinned-fixture"))]
    if cfg!(target_os = "macos") {
        command = Command::new("/usr/bin/osascript");
        command.env_clear().args([
            "-e",
            "on run argv",
            "-e",
            "display notification (item 1 of argv) with title \"Autopilot\"",
            "-e",
            "end run",
        ]);
    } else {
        // It finds the desktop through the session of the user. A machine
        // without one gets a failed receipt, and the graph goes on.
        command = Command::new(PROGRAM);
        command.args(["--app-name=Autopilot", "--", "Autopilot"]);
    }
    let child = command
        .arg(message)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{PROGRAM}: {e}"))?;

    let mut receiver = Receiver(child);
    Ok(move || match receiver.0.try_wait() {
        Ok(Some(status)) if status.success() => Ok(true),
        Ok(Some(status)) => Err(format!("{PROGRAM}: {status}")),
        Ok(None) => Ok(false),
        Err(e) => Err(format!("{PROGRAM}: {e}")),
    })
}
