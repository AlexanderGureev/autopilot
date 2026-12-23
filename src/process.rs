mod command;
pub(crate) mod foreground;
pub(crate) mod output;
pub(crate) mod server;
mod signals;
mod socket;
pub(crate) mod transfer;
use command::isolate;
mod files;
mod marks;
pub(crate) mod provider;
pub(crate) use provider::Provider;

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};

use nix::poll::{PollFd, PollFlags, poll};
use std::os::fd::AsFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;

use crate::app::{
    Action, Diagnostics, Event, Launch, Map, Operation, Outcome, Poll, ProgramStart, Site,
    protocol, receipt, runs::PreparedTools, work::Programs,
};

const PREVIEW: usize = 32 * 1024;
use protocol::RESPONSE;

type Pipe = JoinHandle<io::Result<()>>;

enum Stage {
    Opening,
    Probing,
    Ready(Vec<String>),
    Running(Child),
    Refused(Outcome),
}

struct Running {
    anchor: Child,
    stage: Stage,
    program: String,
    identity: String,
    request: Option<Vec<u8>>,
    errors: Vec<String>,
    revoked: bool,
    group_to_kill: Option<Pid>,
    guard: Option<Child>,
    _server_socket: Option<tempfile::TempDir>,
    password: Option<(&'static str, String)>,
    admitted: Instant,
    timeout_ms: Option<u64>,
    directory: PathBuf,
    pipes: Vec<Pipe>,
    stdout: File,
    stderr: File,
    external: bool,
    provider: Option<Provider>,
    expected: Option<String>,
    workspace: PathBuf,
    conflict: Option<(Vec<String>, Result<String, String>)>,
    store: PathBuf,
    artifacts: Vec<String>,
    _copies: files::Copies,
    tools: Option<PreparedTools>,
}

fn drain(
    mut pipe: impl Read + Send + 'static,
    mut file: File,
    marks: marks::Shared,
    stream: usize,
    protocol: bool,
    lines: bool,
    password: Option<String>,
) -> io::Result<Pipe> {
    thread::Builder::new().spawn(move || {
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
            file.write_all(&bytes[..n])?;
            marks::received(&marks, stream, n);
            if protocol {
                for &byte in &bytes[..n] {
                    length += 1;
                    if length > RESPONSE {
                        return Err(io::Error::other(format!(
                            "response exceeds {RESPONSE} bytes"
                        )));
                    }
                    if lines && byte == b'\n' {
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

fn read(file: &File, limit: usize, strict: bool) -> io::Result<String> {
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;

    if strict {
        if bytes.len() > limit {
            return Err(io::Error::other(format!(
                "external response exceeds {limit} bytes"
            )));
        }

        return String::from_utf8(bytes).map_err(io::Error::other);
    }

    if bytes.len() > limit {
        bytes.truncate(limit);
        bytes.extend_from_slice(b"\n[truncated]");
    }

    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn tail(file: &File) -> io::Result<Option<String>> {
    use std::os::unix::fs::FileExt;
    let size = file.metadata()?.len();
    if size <= PREVIEW as u64 {
        return Ok(None);
    }

    let mut bytes = vec![0; PREVIEW];
    file.read_exact_at(&mut bytes, size - PREVIEW as u64)?;
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

impl Running {
    fn spawn(
        site: &Site,
        tools: Option<PreparedTools>,
        action: &Action,
        runtime: &Processes,
        directory: PathBuf,
        admitted: Instant,
        previous: impl FnOnce() -> Option<crate::app::protocol::TurnAddress>,
    ) -> io::Result<Self> {
        let store = runtime.root.join("artifacts");

        let workspace = PathBuf::from(&site.workspace);
        let Launch::Program { program, identity } = &site.launch else {
            return Err(io::Error::other("expected program"));
        };
        if receipt::identity(&workspace)? != *identity {
            return Err(io::Error::other("workspace identity changed"));
        }
        let mut copies = files::Copies::default();
        let mut prepared = action.clone();
        copies.prepare(&workspace, &store, &runtime.run_id, &mut prepared)?;
        let request = protocol::request(&site.workspace, &runtime.run_id, &prepared);

        let def = &action.assignment;
        let artifacts = def
            .outputs
            .iter()
            .filter(|(_, s)| s["format"] == "artifact")
            .map(|(k, _)| k.clone())
            .collect();

        // Keep both original files through completion, even if the program
        // moves or replaces a name in AUTOPILOT_OUTPUT_DIR.
        let stdout = File::create_new(directory.join("stdout"))?;
        let stderr = File::create_new(directory.join("stderr"))?;
        // This positive marker is removed durably *before* spawn. A missing
        // marker alone cannot prove that a program did or did not start.
        receipt::publish(
            &directory.join("pending"),
            &(&runtime.run_id, &action.attempt_id),
        )?;

        let (command, request, provider, call) =
            if let Operation::Agent { executor, .. } = &def.operation {
                let selected = *runtime
                    .providers
                    .get(executor)
                    .ok_or_else(|| io::Error::other(format!("unsupported executor {executor}")))?;
                let (cmd, bytes, call) =
                    selected.command(program, action, &directory, request.unwrap(), previous)?;
                (cmd, Some(bytes), Some(selected), Some(call))
            } else {
                let argv = def.operation.argv().unwrap();
                let mut cmd = Command::new(program);
                cmd.args(&argv[1..]);
                (
                    cmd,
                    request.as_ref().map(serde_json::to_vec).transpose()?,
                    None,
                    None,
                )
            };

        let server = provider.and_then(|p| p.server());
        let socket_dir = if server.is_some() {
            Some(socket::tempdir()?)
        } else {
            None
        };
        let socket_path = socket_dir.as_ref().map(|dir| dir.path().join("s"));

        // Register the process group before allowing either probes or exec.
        let executable = (runtime.executable)()?;
        let mut gate = Command::new(executable);
        gate.arg(LAUNCHER);
        if let Some(path) = &socket_path {
            gate.arg("--server-socket").arg(path);
        }
        gate.arg(serde_json::to_string(&call)?)
            .arg("--")
            .arg(command.get_program())
            .args(command.get_args());
        match provider {
            Some(provider) => provider.isolate(&mut gate),
            None => isolate(&mut gate),
        }

        gate.current_dir(&site.workspace)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env("AUTOPILOT_OUTPUT_DIR", &directory);

        let mut guard = Command::new(executable);
        isolate(&mut guard);
        guard
            .arg(server::GUARD)
            .process_group(0)
            .stdin(Stdio::piped());
        let password = if let Some(spec) = &server {
            let mut random = [0; 32];
            File::open("/dev/urandom")?.read_exact(&mut random)?;
            let password = receipt::hex(&random);
            gate.env(spec.password_env, &password);
            guard
                .arg("--server-socket")
                .arg(socket_path.as_ref().unwrap())
                .current_dir(&workspace)
                .env(spec.password_env, &password)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            Some((spec.password_env, password))
        } else {
            guard.stdout(Stdio::null()).stderr(Stdio::null());
            None
        };

        let child = gate.spawn()?;
        drop(gate);
        let group = Pid::from_raw(child.id() as i32);
        let mut running = Self {
            anchor: child,
            stage: Stage::Opening,
            program: program.clone(),
            identity: identity.clone(),
            external: request.is_some(),
            request,
            errors: Vec::new(),
            revoked: false,
            group_to_kill: Some(group),
            guard: None,
            _server_socket: socket_dir,
            password,
            admitted,
            timeout_ms: action.timeout_ms,
            directory,
            provider,
            conflict: action
                .work
                .as_ref()
                .filter(|w| w.resolving() && !w.conflicts.is_empty())
                .map(|w| {
                    (
                        w.conflicts.clone(),
                        crate::app::materials::conflict_version(&workspace, &w.conflicts),
                    )
                }),
            workspace,
            store,
            artifacts,
            expected: action.session.clone(),
            _copies: copies,
            tools,
            pipes: Vec::new(),
            stdout,
            stderr,
        };

        // A pipe owned only by this driver closes even on SIGKILL. The
        // guardian can then stop its own attempt without trusting a saved PID.
        guard.arg(group.to_string());
        if let Some(spec) = &server {
            guard.arg("--").arg(program).args(spec.args);
        }
        let mut guard_child = guard.spawn()?;
        let ready_pipe = guard_child.stdout.take();
        running.guard = Some(guard_child);
        drop(guard);
        if let Some(mut pipe) = ready_pipe {
            let mut ready = [0u8; 1];
            match pipe.read_exact(&mut ready) {
                Ok(()) if ready == *b"r" => {}
                Ok(()) => return Err(io::Error::other("server guardian failed to start")),
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                    return Err(io::Error::other("server guardian failed to start"));
                }
                Err(e) => return Err(e),
            }
        }

        let path = running.directory.join("pid");
        if server.is_some() {
            let guardian = running.guard.as_ref().unwrap().id();
            receipt::publish(
                &path,
                &(
                    &runtime.run_id,
                    &action.attempt_id,
                    group.as_raw(),
                    guardian,
                ),
            )?;
        } else {
            receipt::publish_file(&path, |file| writeln!(file, "{group}"))?;
        }

        Ok(running)
    }

    fn mark(&self, old: &str, new: &str) -> io::Result<()> {
        fs::rename(self.directory.join(old), self.directory.join(new))?;
        File::open(&self.directory)?.sync_all()
    }

    fn elapsed_ms(&self) -> u64 {
        self.admitted.elapsed().as_millis() as u64
    }

    fn remaining(&self) -> Duration {
        let draining =
            self.password.is_some() && !self.revoked && matches!(self.stage, Stage::Running(_));
        match self.timeout_ms {
            Some(limit) if self.group_to_kill.is_some() || draining => {
                Duration::from_millis(limit).saturating_sub(self.admitted.elapsed())
            }
            _ => Duration::MAX,
        }
    }

    fn expired(&self) -> bool {
        self.remaining().is_zero()
    }

    fn release(&mut self) -> io::Result<()> {
        if self.expired() {
            return Ok(());
        }
        if matches!(self.stage, Stage::Opening) {
            self.anchor.stdin.as_mut().unwrap().write_all(b"\n")?;
            self.stage = Stage::Probing;
            return Ok(());
        }
        let Stage::Ready(args) = &self.stage else {
            return Err(io::Error::other("program not ready"));
        };
        let mut cmd = Command::new(&self.program);
        match self.provider {
            Some(p) => p.isolate(&mut cmd),
            None => isolate(&mut cmd),
        }
        cmd.args(args)
            .current_dir(&self.workspace)
            .process_group(self.anchor.id() as i32)
            .env("AUTOPILOT_OUTPUT_DIR", &self.directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if let Some((name, password)) = &self.password {
            cmd.env(name, password).stderr(Stdio::null());
        }

        if receipt::identity(&self.workspace)? != self.identity {
            return Err(io::Error::other("workspace identity changed"));
        }

        self.mark("pending", "released")?;
        if self.expired() || self.server_lost()? {
            self.mark("released", "pending")?;
            return Ok(());
        }
        let child = match cmd.spawn() {
            Ok(child) => child,
            Err(e) => {
                self.mark("released", "pending")?;
                self.stage = Stage::Refused(unstarted(io::Error::new(
                    e.kind(),
                    format!("{}: {e}", self.program),
                )));
                return Ok(());
            }
        };
        self.stage = Stage::Running(child);
        self.mark("released", "started")?;

        let Stage::Running(child) = &mut self.stage else {
            unreachable!()
        };
        let marks = marks::create(&self.directory);
        self.pipes.push(drain(
            child.stdout.take().unwrap(),
            self.stdout.try_clone()?,
            marks.clone(),
            0,
            self.external,
            self.provider.is_some(),
            self.password.as_ref().map(|(_, secret)| secret.clone()),
        )?);
        if let Some(stderr) = child.stderr.take() {
            self.pipes.push(drain(
                stderr,
                self.stderr.try_clone()?,
                marks,
                1,
                false,
                false,
                None,
            )?);
        }

        let mut stdin = child.stdin.take().unwrap();
        if let Some(bytes) = self.request.take() {
            self.pipes
                .push(thread::Builder::new().spawn(move || stdin.write_all(&bytes))?);
        }

        Ok(())
    }

    fn server_lost(&self) -> io::Result<bool> {
        let Some(pipe) = self.guard.as_ref().and_then(|guard| guard.stderr.as_ref()) else {
            return Ok(false);
        };
        let mut fd = [PollFd::new(pipe.as_fd(), PollFlags::POLLIN)];
        loop {
            match poll(&mut fd, 0u8) {
                Err(Errno::EINTR) => continue,
                result => return Ok(result? != 0),
            }
        }
    }

    fn poll(&mut self) -> io::Result<Option<ExitStatus>> {
        if self.password.is_some() && self.group_to_kill.is_some() && self.server_lost()? {
            if matches!(self.stage, Stage::Running(_)) {
                self.errors.push("server exited during run".into());
            } else {
                self.stage = Stage::Refused(unstarted(io::Error::other(format!(
                    "{}: server unavailable",
                    self.program
                ))));
            }
            self.kill_group()?;
        }

        let Some(status) = self.poll_client()? else {
            return Ok(None);
        };
        if self.password.is_some() {
            self.kill_group()?;
            let guard = self.guard.as_mut().unwrap();
            if let Some(mut input) = guard.stdin.take()
                && let Err(e) = input.write_all(b"done\n")
            {
                self.errors.push(format!("server guardian: {e}"));
            }
            // Reap the client leader independently of a draining server.
            let leader = self.anchor.try_wait()?;
            let Some(exit) = guard.try_wait()? else {
                return Ok(None);
            };
            if leader.is_none() || alive(self.anchor.id() as i32)? || alive(guard.id() as i32)? {
                return Ok(None);
            }
            if !exit.success() && matches!(self.stage, Stage::Running(_)) {
                self.errors.push("server failed".into());
            }
            self.guard.take();
        }
        Ok(Some(status))
    }

    fn poll_client(&mut self) -> io::Result<Option<ExitStatus>> {
        // Do not wait for a blocked writer after its consumer has failed.
        while let Some(i) = self.pipes.iter().position(JoinHandle::is_finished) {
            if let Err(e) = join(self.pipes.swap_remove(i)) {
                self.errors.push(e);
                self.kill_group()?;
            }
        }

        if let Stage::Running(child) = &mut self.stage {
            return child.try_wait();
        }
        if matches!(self.stage, Stage::Probing)
            && let Some(result) =
                receipt::read::<Result<Vec<String>, String>>(&self.directory.join("ready"))?
        {
            self.stage = match result {
                Ok(args) => Stage::Ready(args),
                Err(message) => Stage::Refused(unstarted(io::Error::other(message))),
            };
        }
        if matches!(self.stage, Stage::Refused(_)) {
            self.kill_group()?;
        }
        self.anchor.try_wait()
    }

    fn finish_guard(&mut self) -> io::Result<()> {
        if let Some(mut guard) = self.guard.take() {
            let result = guard
                .stdin
                .take()
                .map_or(Ok(()), |mut input| input.write_all(b"done\n"));
            let status = guard.wait()?;
            result?;
            if !status.success() {
                return Err(io::Error::other(format!("guardian {status}")));
            }
        }
        Ok(())
    }

    fn kill_group(&mut self) -> io::Result<()> {
        // Stop, finish and drop share one cleanup obligation. On macOS a
        // second SIGKILL can fail with EPERM when only zombies remain.
        let Some(group) = self.group_to_kill else {
            return Ok(());
        };

        match killpg(group, Signal::SIGKILL) {
            Ok(()) | Err(Errno::ESRCH) => {
                self.group_to_kill = None;
                Ok(())
            }
            Err(e) => Err(e.into()),
        }
    }

    fn finish(mut self, attempt: String, status: ExitStatus) -> io::Result<Event> {
        // A helper retaining a pipe after its parent exits must not stall join.
        self.kill_group()?;
        self.anchor.wait()?;
        self.finish_guard()?;
        let mut errors = std::mem::take(&mut self.errors);
        for pipe in self.pipes.drain(..) {
            if let Err(e) = join(pipe) {
                errors.push(e);
            }
        }

        let started = matches!(self.stage, Stage::Running(_));
        self.stdout.rewind()?;
        self.stderr.rewind()?;

        let mut diagnostics = Diagnostics {
            conflict_versions: self.conflict.take().map(|(paths, before)| {
                before.and_then(|b| {
                    Ok([
                        b,
                        crate::app::materials::conflict_version(&self.workspace, &paths)?,
                    ])
                })
            }),
            duration_ms: self.elapsed_ms(),
            exit_code: if started { status.code() } else { None },
            program_start: Some(if started {
                ProgramStart::Confirmed
            } else {
                ProgramStart::NotStarted
            }),
            group_stopped: Some(true),
            workspace: Some(self.workspace.display().to_string()),
            directory: Some(self.directory.display().to_string()),
            stderr_tail: tail(&self.stderr)?,
            stdout_tail: if self.external {
                None
            } else {
                tail(&self.stdout)?
            },
            ..Default::default()
        };

        match read(&self.stderr, PREVIEW, false) {
            Ok(text) => diagnostics.stderr = text,
            Err(e) => errors.push(e.to_string()),
        }

        if !started {
            let outcome = match &self.stage {
                Stage::Refused(failure) => failure.clone(),
                _ => Outcome::Unstarted {
                    message: "stopped before program start".into(),
                    temporary: false,
                },
            };
            return Ok(Event::Finished {
                attempt_id: attempt,
                outcome,
                diagnostics,
            });
        }
        if !errors.is_empty() && (!self.revoked || status.code().is_some()) {
            let mut message = errors.join(", ");
            if let Some(provider) = self.provider {
                message = format!("{}: {message}", provider.program());
            }
            let outcome = Outcome::Failed { message };
            return Ok(Event::Finished {
                attempt_id: attempt,
                outcome,
                diagnostics,
            });
        }

        let Some(exit_code) = status.code() else {
            // Killing a reader may break a pending write to stdin. Keep
            // that diagnostic separate from the unknown external effect.
            diagnostics.pipe_errors = errors;
            return Ok(Event::Finished {
                attempt_id: attempt,
                outcome: Outcome::Unknown {
                    message: "process stopped, effects unknown".into(),
                },
                diagnostics,
            });
        };

        let mut event = if let Some(provider) = self.provider {
            let outcome = match provider.parse(&self.stdout, self.expected.as_deref(), exit_code) {
                Ok(provider::Reply::Lost) => Outcome::Lost {
                    message: "session lost, restoring in a fresh session".into(),
                },
                Ok(provider::Reply::Response {
                    session,
                    outcome,
                    fact,
                }) => {
                    // Decoding escapes or joining events may reconstruct a
                    // password that never appeared in one piece on the wire.
                    if let Some((_, secret)) = &self.password
                        && (session.as_ref().is_some_and(|s| s.contains(secret))
                            || serde_json::to_string(&outcome)?.contains(secret))
                    {
                        Outcome::Failed {
                            message: format!("{}: server password in response", provider.program()),
                        }
                    } else {
                        diagnostics.session = session;
                        diagnostics.agent_fact = fact;
                        outcome
                    }
                }
                Err(message) => Outcome::Failed { message },
            };
            Event::Finished {
                attempt_id: attempt,
                outcome,
                diagnostics,
            }
        } else {
            let limit = if self.external { RESPONSE } else { PREVIEW };
            let error = read(&self.stdout, limit, self.external)
                .map(|text| diagnostics.stdout = text)
                .err()
                .map(|e| e.to_string());
            protocol::finished(attempt, self.external, diagnostics, error)
        };

        if let Event::Finished {
            outcome,
            diagnostics,
            ..
        } = &mut event
            && let Outcome::Completed { outputs, .. } = outcome
        {
            for port in &self.artifacts {
                if let Some(path) = outputs.get(port).and_then(|v| v.as_str()) {
                    match crate::app::materials::save(&self.workspace, &self.store, path) {
                        Ok(hash) => {
                            diagnostics.artifacts.insert(port.clone(), hash);
                        }
                        Err(e) => {
                            *outcome = Outcome::Failed {
                                message: format!("artifact {port}: {e}"),
                            };
                            break;
                        }
                    }
                }
            }
        }

        if let Some(tools) = self.tools.take()
            && let Event::Finished {
                outcome,
                diagnostics,
                ..
            } = &mut event
        {
            tools.check(outcome, diagnostics);
        }

        Ok(event)
    }
}

fn alive(group: i32) -> io::Result<bool> {
    match killpg(Pid::from_raw(group), None) {
        Ok(()) => Ok(true),
        Err(Errno::ESRCH) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn unstarted(e: io::Error) -> Outcome {
    Outcome::Unstarted {
        message: format!("start: {e}"),
        temporary: matches!(
            e.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
        ),
    }
}

fn join(pipe: Pipe) -> Result<(), String> {
    pipe.join()
        .map_err(|_| "pipe worker panicked")?
        .map_err(|e| e.to_string())
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Err(e) = self.kill_group() {
            crate::app::diagnostic(format_args!("stop process group: {e}"));
        }
        if let Stage::Running(child) = &mut self.stage
            && let Err(e) = child.wait()
        {
            crate::app::diagnostic(format_args!("wait for program: {e}"));
        }
        if let Err(e) = self.anchor.wait() {
            crate::app::diagnostic(format_args!("wait for group leader: {e}"));
        }
        if let Err(e) = self.finish_guard() {
            crate::app::diagnostic(format_args!("process guardian: {e}"));
        }
        for worker in self.pipes.drain(..) {
            if let Err(e) = join(worker) {
                crate::app::diagnostic(format_args!("pipe worker: {e}"));
            }
        }
    }
}

pub(crate) struct Processes<'a> {
    executable: Box<dyn Fn() -> io::Result<&'a Path> + 'a>,
    run_id: String,
    root: PathBuf,
    providers: Map<Provider>,
    signals: signals::Signals,
    running: Map<Running>,
    ready: VecDeque<Event>,
}

impl<'a> Processes<'a> {
    pub fn new(
        run_id: String,
        root: PathBuf,
        executable: impl Fn() -> io::Result<&'a Path> + 'a,
        providers: Map<Provider>,
    ) -> io::Result<Self> {
        Ok(Self {
            run_id,
            root,
            executable: Box::new(executable),
            providers,
            signals: signals::Signals::new()?,
            running: Map::new(),
            ready: VecDeque::new(),
        })
    }

    fn receive(&mut self) -> io::Result<Poll> {
        if self.interrupted() {
            return Ok(Poll::Ready(Box::new(Event::Stop)));
        }
        if let Some(event) = self.ready.pop_front() {
            return Ok(Poll::Ready(Box::new(event)));
        }

        let mut gate = None;
        for (id, process) in &mut self.running {
            if let Some(status) = process.poll()? {
                let id = id.clone();
                let result = self
                    .running
                    .remove(&id)
                    .unwrap()
                    .finish(id.clone(), status)
                    .map_err(|e| io::Error::other(format!("finish {id}: {e}")))?;
                return Ok(Poll::Ready(Box::new(result)));
            }
            if process.expired() && !matches!(process.stage, Stage::Refused(_)) {
                return Ok(Poll::Ready(Box::new(Event::AttemptTimeout {
                    attempt_id: id.clone(),
                    elapsed_ms: process.elapsed_ms(),
                })));
            }
            if matches!(process.stage, Stage::Opening | Stage::Ready(_))
                && process.group_to_kill.is_some()
            {
                gate.get_or_insert_with(|| id.clone());
            }
        }
        Ok(gate.map_or(Poll::Pending, Poll::Gate))
    }
}

impl Programs for Processes<'_> {
    fn interrupted(&mut self) -> bool {
        self.signals.take().into_iter().flatten().next().is_some()
    }

    fn program(&self, key: &str) -> Option<&'static str> {
        Some(self.providers.get(key)?.program())
    }

    fn start(
        &mut self,
        action: &Action,
        site: &Site,
        tools: Option<PreparedTools>,
        admitted: Instant,
        previous: impl FnOnce() -> Option<crate::app::protocol::TurnAddress>,
    ) -> Result<(), String> {
        if self.root.join("artifacts").is_symlink() {
            return Err("unsafe process storage".into());
        }

        let directory = files::new_attempt(&self.root, &self.run_id, &action.attempt_id)
            .map_err(|e| e.to_string())?;
        match Running::spawn(site, tools, action, self, directory, admitted, previous) {
            Ok(running) => {
                self.running.insert(action.attempt_id.clone(), running);
            }
            Err(e) => self.ready.push_back(Event::Finished {
                attempt_id: action.attempt_id.clone(),
                outcome: unstarted(e),
                diagnostics: Diagnostics {
                    program_start: Some(ProgramStart::NotStarted),
                    group_stopped: Some(true),
                    workspace: Some(site.workspace.clone()),
                    ..Default::default()
                },
            }),
        }
        Ok(())
    }

    fn release(&mut self, attempt_id: &str) -> Result<(), String> {
        self.running
            .get_mut(attempt_id)
            .ok_or("missing program")?
            .release()
            .map_err(|e| e.to_string())
    }

    fn stop(&mut self, attempt_id: &str) -> Result<(), String> {
        if let Some(process) = self.running.get_mut(attempt_id) {
            process.revoked = true;
            process
                .kill_group()
                .map_err(|e| format!("stop {attempt_id}: {e}"))?;
        }
        Ok(())
    }

    fn wait(&self, limit: Duration, monitor: crate::app::Monitor) -> Result<(), String> {
        // SQLite commits and the launcher's ready file have no signal.
        let mut delay = limit.min(Duration::from_millis(100));
        for process in self.running.values() {
            delay = delay.min(process.remaining());
            if matches!(process.stage, Stage::Probing) {
                delay = delay.min(Duration::from_millis(20));
            }
        }

        // Partial frames and newly typed keys need the terminal as soon
        // as it is writable. An idle or detached driver must not spin.
        let stdin = io::stdin();
        let stdout = io::stdout();
        let mut fds = [
            PollFd::new(self.signals.fd(), PollFlags::POLLIN),
            PollFd::new(stdin.as_fd(), PollFlags::POLLIN),
            PollFd::new(stdout.as_fd(), PollFlags::POLLOUT),
        ];
        let count = match monitor {
            crate::app::Monitor::Terminal { output } => 2 + usize::from(output),
            _ => 1,
        };
        let millis = delay.as_nanos().div_ceil(1_000_000) as u16;
        match poll(&mut fds[..count], millis) {
            Ok(_) | Err(Errno::EINTR) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    fn next(&mut self) -> Result<Poll, String> {
        let poll = self.receive().map_err(|e| e.to_string())?;
        if let Poll::Ready(event) = &poll
            && let Event::Finished { attempt_id, .. } = event.as_ref()
        {
            let directory = receipt::attempt_dir(&self.root, attempt_id);
            if self.root.join("attempts").is_symlink() || directory.is_symlink() {
                return Err("unsafe attempt directory".into());
            }
            receipt::publish_result(&directory, &self.run_id, event)?;
        }

        Ok(poll)
    }

    fn reconcile(&self, action: &Action, site: &Site) -> Result<Option<Event>, String> {
        let workspace = &site.workspace;
        let attempt = action.attempt_id.as_str();
        let directory = receipt::attempt_dir(&self.root, attempt);
        let error = |e: io::Error| format!("reconcile {attempt}: {e}");
        if self.root.join("attempts").is_symlink()
            || directory.is_symlink()
            || ["pid", "result", "copies", "pending", "started", "released"]
                .iter()
                .any(|name| directory.join(name).is_symlink())
        {
            return Err("unsafe process materials".into());
        }
        let pid = directory.join("pid");

        if action
            .assignment
            .provider()
            .and_then(|key| self.providers.get(key))
            .and_then(|p| p.server())
            .is_some()
        {
            let Some((run, id, client, server)) =
                receipt::read::<(String, String, i32, i32)>(&pid).map_err(error)?
            else {
                return Ok(None);
            };
            if run != self.run_id || id != attempt || client <= 1 || server <= 1 || client == server
            {
                return Err("invalid saved process groups".into());
            }
            if alive(client).map_err(error)? || alive(server).map_err(error)? {
                return Ok(None);
            }
        } else if pid.try_exists().map_err(error)? {
            let dir = files::attempt(&directory).map_err(error)?;
            let mut contents = String::new();
            receipt::regular(&dir, "pid")
                .map_err(error)?
                .0
                .read_to_string(&mut contents)
                .map_err(error)?;
            let group: i32 = contents.trim().parse().map_err(|_| "invalid saved pid")?;
            if group <= 1 {
                return Err("invalid process group".into());
            }

            if alive(group).map_err(error)? {
                return Ok(None);
            }
        }

        if directory.join("copies").try_exists().map_err(error)? {
            let Launch::Program { identity, .. } = &site.launch else {
                return Err("missing workspace identity".into());
            };
            if receipt::identity(Path::new(workspace)).map_err(error)? != *identity {
                return Err("workspace changed during recovery".into());
            }
            files::recover_copies(&directory, Path::new(workspace)).map_err(error)?;
        }
        if let Some(result) = receipt::process_result(&directory, &self.run_id, attempt)? {
            return Ok(Some(result));
        }

        let evidence = |name: &str| -> Result<bool, String> {
            let marker = receipt::read::<(String, String)>(&directory.join(name)).map_err(error)?;
            match marker {
                Some((run, id)) if run == self.run_id && id == attempt => Ok(true),
                Some(_) => Err("wrong execution marker".into()),
                None => Ok(false),
            }
        };
        let start = match (
            evidence("started")?,
            evidence("pending")?,
            evidence("released")?,
        ) {
            (true, false, false) => ProgramStart::Confirmed,
            (false, true, false) => ProgramStart::NotStarted,
            _ => ProgramStart::Unknown,
        };
        let outcome = if start == ProgramStart::NotStarted {
            Outcome::Unstarted {
                message: "interrupted before program start".into(),
                temporary: false,
            }
        } else {
            Outcome::Unknown {
                message: format!(
                    "{attempt}: no confirmed result after interruption, effects unknown"
                ),
            }
        };

        Ok(Some(Event::Reconciled {
            attempt_id: attempt.into(),
            outcome,
            diagnostics: Diagnostics {
                program_start: Some(start),
                group_stopped: Some(true),
                workspace: Some(workspace.clone()),
                directory: Some(directory.display().to_string()),
                ..Default::default()
            },
        }))
    }
}

pub(crate) const LAUNCHER: &str = "internal-exec";

// The private child leads the group and probes its provider. Only the
// driver can start the main program, which joins this already guarded group.
pub(crate) fn launch(
    providers: &Map<Provider>,
    server_socket: Option<PathBuf>,
    call: &str,
    argv: Vec<String>,
) -> std::process::ExitCode {
    let start = || -> io::Result<()> {
        let mut go = [0];
        if nix::unistd::read(io::stdin(), &mut go)? != 1 || go != *b"\n" {
            return Err(io::Error::other("launch not released"));
        }

        let call: Option<provider::Invocation> = serde_json::from_str(call)?;
        let mut args = argv.into_iter();
        let program = args
            .next()
            .ok_or_else(|| io::Error::other("missing program"))?;
        let mut args: Vec<_> = args.collect();
        let dir = PathBuf::from(
            std::env::var_os("AUTOPILOT_OUTPUT_DIR")
                .ok_or_else(|| io::Error::other("missing directory"))?,
        );
        let result = if let Some(call) = call {
            let provider = providers
                .get(&call.executor)
                .ok_or_else(|| io::Error::other("unknown executor"))?;
            provider
                .probe(&program, &call, &mut args)
                .and_then(|()| {
                    if let Some(spec) = provider.server() {
                        let socket = server_socket
                            .as_deref()
                            .ok_or_else(|| io::Error::other("missing server socket"))?;
                        server::connect(socket, spec, &program, &call, &mut args)
                            .map_err(|e| io::Error::other(format!("{program}: {e}")))?;
                    }
                    Ok(args)
                })
                .map_err(|e| e.to_string())
        } else {
            Ok(args)
        };
        receipt::publish(&dir.join("ready"), &result)?;
        nix::unistd::read(io::stdin(), &mut go)?;
        Ok(())
    };

    if let Err(e) = start() {
        crate::app::diagnostic(format_args!("launch: {e}"));
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
