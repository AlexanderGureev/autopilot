//! One reply of a trusted program that only reads. It has no attempt, no
//! directory of results and no marks. The guardian leads its group, so the
//! group ends together with this process.
use std::io::{self, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, poll};

use super::command::isolate;
use super::group::{Group, Limit, guardian};
use super::signals::Signals;
use crate::app::{
    Error,
    packages::{CaptureOutput, CommandError},
    sources::Program,
};
use crate::message::msg;

pub(crate) struct Capture {
    group: Group,
    status: Option<ExitStatus>,
    output: Arc<Mutex<Vec<u8>>>,
    signals: Option<Signals>,
}

impl Capture {
    pub fn start(executable: &Path, program: &str, args: &[String]) -> io::Result<Self> {
        let mut guard = guardian(executable);
        guard.stdout(Stdio::null()).stderr(Stdio::null());
        let mut group = Group::new(guard)?;

        let mut command = Command::new(program);
        isolate(&mut command);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        group.start(command)?;

        let child = group.program.as_mut().unwrap();
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let output = Arc::<Mutex<Vec<u8>>>::default();
        let reply = output.clone();
        group.drain(stdout, Limit::Response, move |bytes| {
            reply.lock().unwrap().extend_from_slice(bytes);
            Ok(())
        })?;
        // Its words may hold secrets of the service. They are read and dropped.
        group.drain(stderr, Limit::None, |_| Ok(()))?;

        Ok(Self {
            group,
            status: None,
            output,
            signals: None,
        })
    }

    fn finished(&mut self) -> io::Result<Option<ExitStatus>> {
        self.group.collect()?;
        if self.status.is_none() {
            self.status = self.group.status()?;
        }
        // A helper left behind can neither add to the reply nor hold it.
        if self.status.is_some() && !self.group.drained()? {
            return Ok(None);
        }
        Ok(self.status)
    }
}

impl Program for Capture {
    fn poll(&mut self) -> Result<Option<Vec<u8>>, Error> {
        let Some(status) = self.finished().map_err(Error::io)? else {
            return Ok(None);
        };
        let errors = self.group.close().map_err(Error::io)?;
        if let Some(e) = errors.into_iter().next() {
            // Only an oversized reply is the fault of the program.
            return Err(if e.kind() == io::ErrorKind::InvalidData {
                Error::Runtime(e.into())
            } else {
                Error::io(e)
            });
        }
        if status.success() {
            return Ok(Some(std::mem::take(&mut self.output.lock().unwrap())));
        }
        Err(Error::Runtime(match (status.code(), status.signal()) {
            (Some(code), _) => msg!(
                "The program exited with code {code}. Run it from the project root to see its messages",
                code
            ),
            (None, signal) => msg!(
                "The program was stopped by signal {signal}",
                signal = signal.unwrap_or_default()
            ),
        }))
    }

    fn wait(&mut self) -> Result<(), Error> {
        // The first exit can precede the handlers. Look again before sleeping.
        let Some(signals) = &mut self.signals else {
            self.signals = Some(Signals::new().map_err(Error::io)?);
            return Ok(());
        };
        // The end of a pipe sends no signal.
        let limit: u16 = if self.status.is_some() { 5 } else { 100 };
        let mut fds = [PollFd::new(signals.fd(), PollFlags::POLLIN)];
        match poll(&mut fds, limit) {
            Ok(_) | Err(Errno::EINTR) => {}
            Err(e) => return Err(Error::io(e.into())),
        }
        if signals.take().into_iter().flatten().next().is_some() {
            return Err(Error::Runtime(msg!(
                "The reading was interrupted, nothing was written"
            )));
        }
        Ok(())
    }
}

pub(crate) fn run_guarded(
    executable: &Path,
    mut command: Command,
    output: CaptureOutput,
    deadline: Instant,
) -> Result<Vec<u8>, CommandError> {
    if Instant::now() >= deadline {
        return Err(CommandError::TimedOut);
    }

    let mut signals = Signals::new().map_err(CommandError::Io)?;
    let mut guard = guardian(executable);
    guard.stdout(Stdio::null()).stderr(Stdio::null());
    let mut group = Group::new(guard).map_err(CommandError::Io)?;

    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Err(e) = group.start(command) {
        let _ = group.close();
        return Err(match e.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied => CommandError::MissingTool,
            _ => CommandError::Io(e),
        });
    }

    let child = group.program.as_mut().unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let captured = Arc::<Mutex<Vec<u8>>>::default();

    let drain_result = match output {
        CaptureOutput::Discard => group.drain(stdout, Limit::None, |_| Ok(())),
        CaptureOutput::Bounded(limit) => {
            let buffer = captured.clone();
            group.drain(stdout, Limit::None, move |bytes| {
                let mut data = buffer.lock().unwrap();
                if data.len().saturating_add(bytes.len()) > limit {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "output exceeds limit",
                    ));
                }
                data.extend_from_slice(bytes);
                Ok(())
            })
        }
        CaptureOutput::File(mut file) => {
            group.drain(stdout, Limit::None, move |bytes| file.write_all(bytes))
        }
    };
    if let Err(e) = drain_result {
        let _ = group.close();
        return Err(CommandError::Io(e));
    }
    // Discard stderr without buffering so transport messages or secrets never accumulate or leak.
    if let Err(e) = group.drain(stderr, Limit::None, |_| Ok(())) {
        let _ = group.close();
        return Err(CommandError::Io(e));
    }

    let mut status = None;
    loop {
        if signals.take().into_iter().flatten().next().is_some() {
            let _ = group.close();
            return Err(CommandError::Interrupted);
        }
        group.collect().map_err(CommandError::Io)?;
        if status.is_none() {
            status = group.status().map_err(CommandError::Io)?;
        }
        if status.is_some() && group.drained().map_err(CommandError::Io)? {
            break;
        }
        let now = Instant::now();
        if now >= deadline {
            let _ = group.close();
            return Err(CommandError::TimedOut);
        }
        let remaining = deadline.saturating_duration_since(now);
        let slice = if status.is_some() {
            Duration::from_millis(5)
        } else {
            Duration::from_millis(50)
        };
        let wait_ms = remaining.min(slice).as_millis().clamp(1, u16::MAX as u128) as u16;
        let mut fds = [PollFd::new(signals.fd(), PollFlags::POLLIN)];
        match poll(&mut fds, wait_ms) {
            Ok(_) | Err(Errno::EINTR) => {}
            Err(e) => {
                let _ = group.close();
                return Err(CommandError::Io(e.into()));
            }
        }
    }

    let errors = group.close().map_err(CommandError::Io)?;
    if let Some(e) = errors.into_iter().next() {
        return Err(CommandError::Io(e));
    }
    let status = status.unwrap();
    if status.success() {
        Ok(std::mem::take(&mut captured.lock().unwrap()))
    } else {
        Err(CommandError::Failed)
    }
}
