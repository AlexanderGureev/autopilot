//! One process group, its pipes and their release. An attempt of an executor
//! and a reading of a source start, limit and stop their programs only here.
use std::io::{self, PipeReader, PipeWriter, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread::{self, JoinHandle};

use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;

use super::command::isolate;
use super::server::{self, GUARD};
use crate::app::protocol::RESPONSE;

#[derive(Clone, Copy)]
pub(super) enum Limit {
    None,
    Response,
    // A provider sends one event per line, each within the same bound.
    Line,
}

pub(super) struct Group {
    pub leader: Child,
    pub program: Option<Child>,
    // A guardian in a group of its own. Without one the leader is the guardian.
    pub guard: Option<Child>,
    pub errors: Vec<io::Error>,
    to_kill: Option<Pid>,
    pipes: Vec<JoinHandle<io::Result<()>>>,
    // Every reader of a pipe holds the other end. Closing it ends them all.
    seal: Option<PipeWriter>,
    sealed: PipeReader,
}

// A process that has left the group can hold a pipe for as long as it likes.
// Once the group is sealed, only what is in the pipe already gets read.
struct Tap<P> {
    pipe: P,
    sealed: PipeReader,
    left: Option<u64>,
}

impl<P: Read + AsFd> Read for Tap<P> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if self.left.is_none() {
            let mut fds = [
                PollFd::new(self.pipe.as_fd(), PollFlags::POLLIN),
                PollFd::new(self.sealed.as_fd(), PollFlags::POLLIN),
            ];
            poll(&mut fds, PollTimeout::NONE)?;
            if fds[1].any() == Some(true) {
                self.left = Some(rustix::io::ioctl_fionread(&self.pipe)?);
            }
        }
        let Some(left) = &mut self.left else {
            return self.pipe.read(bytes);
        };
        let n = self.pipe.by_ref().take(*left).read(bytes)?;
        *left -= n as u64;
        Ok(n)
    }
}

// A pipe owned only by this process closes even on SIGKILL. The guardian can
// then stop the group without trusting a saved PID.
pub(super) fn guardian(executable: &Path) -> Command {
    let mut command = Command::new(executable);
    isolate(&mut command);
    command.arg(GUARD).process_group(0).stdin(Stdio::piped());
    command
}

pub(super) fn alive(group: i32) -> io::Result<bool> {
    match killpg(Pid::from_raw(group), None) {
        Ok(()) => Ok(true),
        Err(Errno::ESRCH) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

impl Group {
    // The leader stays until the end and keeps the ID of the group taken.
    pub fn new(mut command: Command) -> io::Result<Self> {
        let (sealed, seal) = io::pipe()?;
        let leader = command.spawn()?;
        Ok(Self {
            to_kill: Some(Pid::from_raw(leader.id() as i32)),
            leader,
            program: None,
            guard: None,
            errors: Vec::new(),
            pipes: Vec::new(),
            seal: Some(seal),
            sealed,
        })
    }

    pub fn id(&self) -> i32 {
        self.leader.id() as i32
    }

    pub fn open(&self) -> bool {
        self.to_kill.is_some()
    }

    pub fn start(&mut self, mut command: Command) -> io::Result<()> {
        let child = command.process_group(self.id()).spawn()?;
        self.program = Some(child);
        Ok(())
    }

    pub fn status(&mut self) -> io::Result<Option<ExitStatus>> {
        self.program
            .as_mut()
            .map_or(Ok(None), |program| program.try_wait())
    }

    pub fn work(
        &mut self,
        pipe: impl FnOnce() -> io::Result<()> + Send + 'static,
    ) -> io::Result<()> {
        self.pipes.push(thread::Builder::new().spawn(pipe)?);
        Ok(())
    }

    // The pipe is always read to the end, so a talkative program never blocks.
    pub fn drain(
        &mut self,
        pipe: impl Read + AsFd + Send + 'static,
        limit: Limit,
        password: Option<String>,
        mut sink: impl FnMut(&[u8]) -> io::Result<()> + Send + 'static,
    ) -> io::Result<()> {
        let mut pipe = Tap {
            pipe,
            sealed: self.sealed.try_clone()?,
            left: None,
        };
        self.work(move || {
            let mut bytes = [0; 16384];
            let mut length = 0;
            let mut pending = 0;
            loop {
                let read = match pipe.read(&mut bytes[pending..]) {
                    Ok(0) if pending == 0 => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    result => result?,
                };
                let end = pending + read;
                pending = 0;
                if let Some(password) = &password {
                    if bytes[..end]
                        .windows(password.len())
                        .any(|w| w == password.as_bytes())
                    {
                        return Err(io::Error::other("server password in provider output"));
                    }
                    if read != 0 {
                        // A literal password can straddle two reads. Keep just
                        // the possible prefix until the next chunk or EOF.
                        pending = bytes[..end]
                            .iter()
                            .rev()
                            .take(password.len() - 1)
                            .take_while(|byte| byte.is_ascii_hexdigit())
                            .count();
                    }
                }
                let n = end - pending;
                if n == 0 {
                    continue;
                }
                sink(&bytes[..n])?;
                if !matches!(limit, Limit::None) {
                    for &byte in &bytes[..n] {
                        length += 1;
                        if length > RESPONSE {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                format!("response exceeds {RESPONSE} bytes"),
                            ));
                        }
                        if matches!(limit, Limit::Line) && byte == b'\n' {
                            length = 0;
                        }
                    }
                }
                if pending != 0 {
                    bytes.copy_within(n..end, 0);
                }
            }
            Ok(())
        })
    }

    // Do not wait for a blocked writer after its consumer has failed.
    // True once every pipe has ended.
    pub fn collect(&mut self) -> io::Result<bool> {
        while let Some(i) = self.pipes.iter().position(JoinHandle::is_finished) {
            if let Err(e) = join(self.pipes.swap_remove(i)) {
                self.errors.push(e);
                self.kill()?;
            }
        }
        Ok(self.pipes.is_empty())
    }

    pub fn kill(&mut self) -> io::Result<()> {
        // Stop, finish and drop share one cleanup obligation.
        let Some(group) = self.to_kill else {
            return Ok(());
        };

        match killpg(group, Signal::SIGKILL) {
            Ok(()) | Err(Errno::ESRCH) => {
                self.to_kill = None;
                Ok(())
            }
            // macOS says so when nobody is left to take a signal, as after a
            // "kill 0". The leader is our own child and a live one would take
            // it, so it is on its way out even if wait cannot see it yet.
            Err(Errno::EPERM) if cfg!(target_os = "macos") => {
                self.leader.wait()?;
                self.to_kill = None;
                Ok(())
            }
            Err(e) => Err(e.into()),
        }
    }

    // The program has exited, so its output is complete. True once it is read.
    pub fn drained(&mut self) -> io::Result<bool> {
        self.kill()?;
        self.seal = None;
        self.collect()
    }

    fn dismiss(&mut self) -> io::Result<()> {
        if let Some(mut guard) = self.guard.take() {
            let result = guard
                .stdin
                .take()
                .map_or(Ok(()), |mut input| input.write_all(b"done\n"));
            let status = guard.wait()?;
            result?;
            if !status.success() && server::report(&mut guard)? != server::STOPPED {
                return Err(io::Error::other(format!("guardian {status}")));
            }
        }
        Ok(())
    }

    // A helper retaining a pipe after its parent exits must not stall join.
    pub fn close(&mut self) -> io::Result<Vec<io::Error>> {
        self.kill()?;
        self.leader.wait()?;
        self.dismiss()?;
        self.seal = None;
        let mut errors = std::mem::take(&mut self.errors);
        for pipe in self.pipes.drain(..) {
            if let Err(e) = join(pipe) {
                errors.push(e);
            }
        }
        Ok(errors)
    }
}

fn join(pipe: JoinHandle<io::Result<()>>) -> io::Result<()> {
    pipe.join()
        .map_err(|_| io::Error::other("pipe worker panicked"))?
}

impl Drop for Group {
    fn drop(&mut self) {
        if let Err(e) = self.kill() {
            crate::app::diagnostic(format_args!("stop process group: {e}"));
        }
        if let Some(program) = &mut self.program
            && let Err(e) = program.wait()
        {
            crate::app::diagnostic(format_args!("wait for program: {e}"));
        }
        if let Err(e) = self.leader.wait() {
            crate::app::diagnostic(format_args!("wait for group leader: {e}"));
        }
        if let Err(e) = self.dismiss() {
            crate::app::diagnostic(format_args!("process guardian: {e}"));
        }
        self.seal = None;
        for pipe in self.pipes.drain(..) {
            if let Err(e) = join(pipe) {
                crate::app::diagnostic(format_args!("pipe worker: {e}"));
            }
        }
    }
}
