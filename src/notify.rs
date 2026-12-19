use std::io;

pub(crate) fn terminal(message: &str) -> Result<(), String> {
    write(&format!("\x07Autopilot · {message}\n"))
}

// If stderr itself is unavailable a receipt failure is still visible as
// unknown. Reporting that failure must never make another blocking write.
pub(crate) fn diagnostic(message: &str) {
    let _ = write(&format!("{message}\n"));
}

fn write(signal: &str) -> Result<(), String> {
    use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};

    // Readiness can mean only one free byte. Make one nonblocking write
    // and restore the shared descriptor flags even on a short write.
    let output = io::stderr().lock();
    let flags = fcntl_getfl(&output).map_err(|e| e.to_string())?;
    fcntl_setfl(&output, flags | OFlags::NONBLOCK).map_err(|e| e.to_string())?;
    let written = rustix::io::write(&output, signal.as_bytes());
    fcntl_setfl(&output, flags).map_err(|e| e.to_string())?;
    match written {
        Ok(n) if n == signal.len() => Ok(()),
        Ok(_) => Err("incomplete terminal notification".into()),
        Err(e) => Err(e.to_string()),
    }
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
                diagnostic(&format!("osascript: kill: {e}"));
            }
            if let Err(e) = self.0.wait() {
                diagnostic(&format!("osascript: wait: {e}"));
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
