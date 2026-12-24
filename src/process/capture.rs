//! One reply of a trusted program that only reads. It has no attempt, no
//! directory of results and no marks. The guardian leads its group, so the
//! group ends together with this process.
use std::io;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};

use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, poll};

use super::command::isolate;
use super::group::{Group, Limit, guardian};
use super::signals::Signals;
use crate::app::{Error, sources::Program};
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
        group.drain(stdout, Limit::Response, None, move |bytes| {
            reply.lock().unwrap().extend_from_slice(bytes);
            Ok(())
        })?;
        // Its words may hold secrets of the service. They are read and dropped.
        group.drain(stderr, Limit::None, None, |_| Ok(()))?;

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
