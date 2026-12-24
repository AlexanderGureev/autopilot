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

#[cfg(target_os = "macos")]
pub(crate) fn desktop(
    message: &str,
) -> Result<impl FnMut() -> Result<bool, String> + use<>, String> {
    use std::process::{Child, Command, Stdio};

    struct Receiver(Child);

    impl Drop for Receiver {
        fn drop(&mut self) {
            if let Err(e) = self.0.kill() {
                crate::app::diagnostic(format_args!("osascript: kill: {e}"));
            }
            if let Err(e) = self.0.wait() {
                crate::app::diagnostic(format_args!("osascript: wait: {e}"));
            }
        }
    }

    let child = Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "on run argv",
            "-e",
            "display notification (item 1 of argv) with title \"Autopilot\"",
            "-e",
            "end run",
        ])
        .arg(message)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("osascript: {e}"))?;

    let mut receiver = Receiver(child);
    Ok(move || match receiver.0.try_wait() {
        Ok(Some(status)) if status.success() => Ok(true),
        Ok(Some(status)) => Err(format!("osascript: {status}")),
        Ok(None) => Ok(false),
        Err(e) => Err(format!("osascript: {e}")),
    })
}
