use std::io::{self, Write};
use std::os::fd::AsFd;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use nix::sys::select::{FdSet, select};
use nix::sys::time::TimeVal;

pub(crate) fn terminal(message: &str) -> Result<(), String> {
    // One short write, below PIPE_BUF. A stalled consumer cannot be made
    // responsible for the progress of the driver.
    let mut output = io::stderr().lock();
    let mut set = FdSet::new();
    set.insert(output.as_fd());
    let ready =
        select(None, None, &mut set, None, &mut TimeVal::new(0, 0)).map_err(|e| e.to_string())?;
    if ready == 0 {
        return Err("terminal not writable".into());
    }
    let signal = format!("\x07Autopilot · {message}\n");
    output
        .write_all(signal.as_bytes())
        .map_err(|e| e.to_string())
}

pub(crate) fn desktop(message: &str) -> Result<(), String> {
    let mut child = Command::new("/usr/bin/osascript")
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

    let start = Instant::now();
    loop {
        let problem = match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("osascript: {status}")),
            Ok(None) if start.elapsed() < Duration::from_secs(2) => {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            Ok(None) => "timeout".to_string(),
            Err(e) => e.to_string(),
        };
        let killed = child.kill();
        let waited = child.wait();
        return Err(format!(
            "osascript: {problem}, kill {killed:?}, wait {waited:?}"
        ));
    }
}
