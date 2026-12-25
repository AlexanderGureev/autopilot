pub(crate) mod capture;
mod command;
pub(crate) mod demo;
pub(crate) mod foreground;
mod group;
pub(crate) mod output;
pub(crate) mod server;
mod signals;
mod socket;
pub(crate) mod transfer;
use command::isolate;
use group::{Group, Limit, alive};
mod files;
mod marks;
pub(crate) mod provider;
pub(crate) use provider::Provider;

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};

use nix::poll::{PollFd, PollFlags, poll};
use std::os::fd::AsFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use nix::errno::Errno;

use crate::app::{
    Action, Diagnostics, Event, Launch, Map, Operation, Outcome, Poll, ProgramStart, Site,
    protocol, receipt, runs::PreparedTools, work::Programs,
};

const PREVIEW: usize = 32 * 1024;
use protocol::RESPONSE;

enum Stage {
    Opening,
    Probing,
    Ready(Vec<String>),
    Running,
    Refused(Outcome),
}

struct Running {
    group: Group,
    stage: Stage,
    program: String,
    identity: String,
    request: Option<Vec<u8>>,
    revoked: bool,
    _server_socket: Option<tempfile::TempDir>,
    server_token: Option<(&'static str, String)>,
    // Variables the project passes on by name.
    environment: Vec<(OsString, OsString)>,
    // The guardian reports its server once, on the exit of the server.
    report: Option<String>,
    admitted: Instant,
    timeout_ms: Option<u64>,
    directory: PathBuf,
    stdout: File,
    stderr: File,
    external: bool,
    provider: Option<Provider>,
    expected: Option<String>,
    workspace: PathBuf,
    conflict: Option<(Vec<String>, Result<String, String>)>,
    store: PathBuf,
    artifacts: Vec<String>,
    artifact_dir: Option<String>,
    _copies: files::Copies,
    tools: Option<PreparedTools>,
}

struct Setup {
    directory: PathBuf,
    environment: Vec<(OsString, OsString)>,
    tools: Option<PreparedTools>,
    admitted: Instant,
}

fn read(file: &File, limit: usize, strict: bool) -> io::Result<String> {
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;

    // The pipe of a response has been limited already.
    if strict {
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
        action: &Action,
        setup: Setup,
        runtime: &Processes,
        previous: impl FnOnce() -> Option<crate::app::protocol::TurnAddress>,
    ) -> io::Result<Self> {
        let Setup {
            directory,
            environment,
            tools,
            admitted,
        } = setup;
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
        let artifacts = action.artifact_ports().cloned().collect();
        let artifact_dir = request.as_ref().and_then(|r| r.artifact_dir.clone());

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

        if let Some(name) = &artifact_dir {
            files::prepare_artifacts(&directory, &workspace, identity, name).map_err(|e| {
                io::Error::other(format!(
                    "{}: prepare artifact directory {name}: {e}",
                    action.attempt_id
                ))
            })?;
        }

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
        isolate(&mut gate);
        gate.envs(environment.iter().map(|(k, v)| (k, v)))
            .current_dir(&site.workspace)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env("AUTOPILOT_OUTPUT_DIR", &directory);

        let mut guard = group::guardian(executable);
        let server_token = if let Some(spec) = &server {
            let mut random = [0; 32];
            File::open("/dev/urandom")?.read_exact(&mut random)?;
            let token = receipt::hex(&random);
            gate.env(spec.password_env, &token);
            guard
                .arg("--server-socket")
                .arg(socket_path.as_ref().unwrap())
                .current_dir(&workspace)
                .envs(environment.iter().map(|(k, v)| (k, v)))
                .env(spec.password_env, &token)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            Some((spec.password_env, token))
        } else {
            guard.stdout(Stdio::null()).stderr(Stdio::null());
            None
        };

        let group = Group::new(gate)?;
        let id = group.id();
        let mut running = Self {
            group,
            stage: Stage::Opening,
            program: program.clone(),
            identity: identity.clone(),
            external: request.is_some(),
            request,
            revoked: false,
            _server_socket: socket_dir,
            server_token,
            environment,
            report: None,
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
            artifact_dir,
            expected: action.session.clone(),
            _copies: copies,
            tools,
            stdout,
            stderr,
        };

        guard.arg(id.to_string());
        if let Some(spec) = &server {
            guard.arg("--").arg(program).args(spec.args);
        }
        let mut guard_child = guard.spawn()?;
        let ready_pipe = guard_child.stdout.take();
        running.group.guard = Some(guard_child);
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
            let guardian = running.group.guard.as_ref().unwrap().id();
            receipt::publish(&path, &(&runtime.run_id, &action.attempt_id, id, guardian))?;
        } else {
            receipt::publish_file(&path, |file| writeln!(file, "{id}"))?;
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
            self.server_token.is_some() && !self.revoked && matches!(self.stage, Stage::Running);
        match self.timeout_ms {
            Some(limit) if self.group.open() || draining => {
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
            let leader = &mut self.group.leader;
            leader.stdin.as_mut().unwrap().write_all(b"\n")?;
            self.stage = Stage::Probing;
            return Ok(());
        }
        let Stage::Ready(args) = &self.stage else {
            return Err(io::Error::other("program not ready"));
        };
        let mut cmd = Command::new(&self.program);
        isolate(&mut cmd);
        cmd.args(args)
            .envs(self.environment.iter().map(|(k, v)| (k, v)))
            .current_dir(&self.workspace)
            .env("AUTOPILOT_OUTPUT_DIR", &self.directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if let Some((name, token)) = &self.server_token {
            cmd.env(name, token).stderr(Stdio::null());
        }

        if receipt::identity(&self.workspace)? != self.identity {
            return Err(io::Error::other("workspace identity changed"));
        }

        if let Some(PreparedTools::Pinned(pin)) = &self.tools
            && let Err(message) = pin.verify()
        {
            self.stage = Stage::Refused(Outcome::Unstarted {
                message,
                temporary: false,
            });
            return Ok(());
        }

        self.mark("pending", "released")?;
        if self.expired() || self.server_lost()? {
            self.mark("released", "pending")?;
            return Ok(());
        }
        if let Err(e) = self.group.start(cmd) {
            self.mark("released", "pending")?;
            self.stage = Stage::Refused(unstarted(io::Error::new(
                e.kind(),
                format!("{}: {e}", self.program),
            )));
            return Ok(());
        }
        self.stage = Stage::Running;
        self.mark("released", "started")?;

        let marks = marks::create(&self.directory);
        let copy = |file: &File, stream| -> io::Result<_> {
            let mut file = file.try_clone()?;
            let marks = marks.clone();
            Ok(move |bytes: &[u8]| {
                marks::received(&marks, stream, bytes.len());
                file.write_all(bytes)
            })
        };
        let program = self.group.program.as_mut().unwrap();
        let mut stdin = program.stdin.take().unwrap();
        let stdout = program.stdout.take().unwrap();
        let stderr = program.stderr.take();
        let limit = match (self.external, self.provider) {
            (false, _) => Limit::None,
            (true, None) => Limit::Response,
            (true, Some(_)) => Limit::Line,
        };
        self.group.drain(stdout, limit, copy(&self.stdout, 0)?)?;
        if let Some(stderr) = stderr {
            self.group
                .drain(stderr, Limit::None, copy(&self.stderr, 1)?)?;
        }
        if let Some(bytes) = self.request.take() {
            self.group.work(move || stdin.write_all(&bytes))?;
        }

        Ok(())
    }

    fn server_lost(&self) -> io::Result<bool> {
        let guard = self.group.guard.as_ref();
        let Some(pipe) = guard.and_then(|guard| guard.stderr.as_ref()) else {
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

    fn server_report(&mut self) -> io::Result<String> {
        if self.report.is_none()
            && let Some(guard) = &mut self.group.guard
        {
            self.report = Some(server::report(guard)?);
        }
        let report = self.report.clone().unwrap_or_default();
        Ok(if report.is_empty() {
            "server guardian failed".into()
        } else {
            report
        })
    }

    fn poll(&mut self) -> io::Result<Option<ExitStatus>> {
        if self.server_token.is_some() && self.group.open() && self.server_lost()? {
            let report = self.server_report()?;
            if matches!(self.stage, Stage::Running) {
                self.error("server exited during run");
            } else {
                self.stage = Stage::Refused(unstarted(io::Error::other(format!(
                    "{}: server unavailable, {report}",
                    self.program
                ))));
            }
            self.group.kill()?;
        }

        let Some(status) = self.poll_client()? else {
            return Ok(None);
        };
        if self.server_token.is_some() {
            self.group.kill()?;
            let guard = self.group.guard.as_mut().unwrap();
            if let Some(mut input) = guard.stdin.take()
                && let Err(e) = input.write_all(b"done\n")
            {
                self.group
                    .errors
                    .push(io::Error::other(format!("server guardian: {e}")));
            }
            // Reap the client leader independently of a draining server.
            let leader = self.group.leader.try_wait()?;
            if guard.try_wait()?.is_none() {
                return Ok(None);
            }
            let guardian = guard.id() as i32;
            if leader.is_none() || alive(self.group.id())? || alive(guardian)? {
                return Ok(None);
            }
            let report = self.server_report()?;
            if report != server::STOPPED && matches!(self.stage, Stage::Running) {
                self.error(&report);
            }
            self.group.guard.take();
        }
        Ok(Some(status))
    }

    fn poll_client(&mut self) -> io::Result<Option<ExitStatus>> {
        self.group.collect()?;
        if matches!(self.stage, Stage::Running) {
            return self.group.status();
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
            self.group.kill()?;
        }
        self.group.leader.try_wait()
    }

    fn error(&mut self, message: &str) {
        self.group.errors.push(io::Error::other(message));
    }

    fn finish(&mut self, attempt: String, status: ExitStatus) -> io::Result<Event> {
        let mut errors: Vec<_> = self
            .group
            .close()?
            .iter()
            .map(ToString::to_string)
            .collect();

        let started = matches!(self.stage, Stage::Running);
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
                    diagnostics.session = session;
                    diagnostics.agent_fact = fact;
                    outcome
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

        protocol::capture(&mut event, self.artifacts.iter(), |_, path| {
            let base = if let Some(name) = &self.artifact_dir {
                let dir = self.workspace.join(name);
                if receipt::identity(&self.workspace)? != self.identity
                    || !dir.symlink_metadata()?.is_dir()
                {
                    return Err(io::Error::other("artifact directory changed"));
                }
                dir
            } else {
                self.workspace.clone()
            };
            crate::app::materials::save(&base, &self.store, path)
        });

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

fn unstarted(e: io::Error) -> Outcome {
    Outcome::Unstarted {
        message: format!("start: {e}"),
        temporary: matches!(
            e.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
        ),
    }
}

pub(crate) struct Processes<'a> {
    executable: Box<dyn Fn() -> io::Result<&'a Path> + 'a>,
    run_id: String,
    root: PathBuf,
    providers: Map<Provider>,
    signals: signals::Signals,
    running: Map<Running>,
    ready: VecDeque<(Event, Option<String>)>,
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

    fn finished(&self, event: Event, artifact_dir: Option<&str>) -> Result<Poll, String> {
        let Event::Finished {
            attempt_id,
            diagnostics,
            ..
        } = &event
        else {
            unreachable!()
        };
        let directory = receipt::attempt_dir(&self.root, attempt_id);
        if self.root.join("attempts").is_symlink() || directory.is_symlink() {
            return Err("unexpected symlink in attempt directory".into());
        }
        receipt::publish_result(&directory, &self.run_id, &event)?;
        if let Some(name) = artifact_dir {
            let workspace = diagnostics
                .workspace
                .as_deref()
                .ok_or("missing workspace")?;
            files::cleanup_artifacts(&directory, Path::new(workspace), name)
                .map_err(|e| format!("{attempt_id}: clean up artifact directory: {e}"))?;
        }
        Ok(Poll::Ready(Box::new(event)))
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
        env: &[String],
        tools: Option<PreparedTools>,
        admitted: Instant,
        previous: impl FnOnce() -> Option<crate::app::protocol::TurnAddress>,
    ) -> Result<(), String> {
        if self.root.join("artifacts").is_symlink() {
            return Err("unexpected symlink in process storage".into());
        }

        let directory =
            files::new_attempt(&self.root, &action.attempt_id).map_err(|e| e.to_string())?;
        let setup = Setup {
            directory,
            environment: crate::app::environment::selected(env),
            tools,
            admitted,
        };
        match Running::spawn(site, action, setup, self, previous) {
            Ok(running) => {
                self.running.insert(action.attempt_id.clone(), running);
            }
            Err(e) => self.ready.push_back((
                Event::Finished {
                    attempt_id: action.attempt_id.clone(),
                    outcome: unstarted(e),
                    diagnostics: Diagnostics {
                        program_start: Some(ProgramStart::NotStarted),
                        group_stopped: Some(true),
                        workspace: Some(site.workspace.clone()),
                        ..Default::default()
                    },
                },
                protocol::artifact_dir(&self.run_id, action),
            )),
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
                .group
                .kill()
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
        if self.interrupted() {
            return Ok(Poll::Ready(Box::new(Event::Stop)));
        }
        if let Some((event, name)) = self.ready.pop_front() {
            return self.finished(event, name.as_deref());
        }

        let mut gate = None;
        for (id, process) in &mut self.running {
            if let Some(status) = process.poll().map_err(|e| e.to_string())? {
                let id = id.clone();
                let mut running = self.running.remove(&id).unwrap();
                let result = running
                    .finish(id.clone(), status)
                    .map_err(|e| format!("finish {id}: {e}"))?;
                return self.finished(result, running.artifact_dir.as_deref());
            }
            if process.expired() && !matches!(process.stage, Stage::Refused(_)) {
                return Ok(Poll::Ready(Box::new(Event::AttemptTimeout {
                    attempt_id: id.clone(),
                    elapsed_ms: process.elapsed_ms(),
                })));
            }
            if matches!(process.stage, Stage::Opening | Stage::Ready(_)) && process.group.open() {
                gate.get_or_insert_with(|| id.clone());
            }
        }
        Ok(gate.map_or(Poll::Pending, Poll::Gate))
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
            return Err("unexpected symlink in process materials".into());
        }
        let pid = directory.join("pid");

        if action
            .assignment
            .provider()
            .and_then(|key| self.providers.get(key))
            .and_then(|p| p.server())
            .is_some()
        {
            // The groups are recorded before the launcher may probe the program
            // or start the server. Without the record nothing has been started,
            // and the marks below tell the same as for any other executor.
            if let Some((run, id, client, server)) =
                receipt::read::<(String, String, i32, i32)>(&pid).map_err(error)?
            {
                if run != self.run_id
                    || id != attempt
                    || client <= 1
                    || server <= 1
                    || client == server
                {
                    return Err("invalid saved process groups".into());
                }
                if alive(client).map_err(error)? || alive(server).map_err(error)? {
                    return Ok(None);
                }
            }
        } else if pid.try_exists().map_err(error)? {
            let mut contents = String::new();
            receipt::regular(&pid)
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
        let result = receipt::process_result(&directory, &self.run_id, attempt)?;
        if let Some(name) = protocol::artifact_dir(&self.run_id, action) {
            files::cleanup_artifacts(&directory, Path::new(workspace), &name)
                .map_err(|e| format!("{attempt}: clean up artifact directory: {e}"))?;
        }
        if let Some(result) = result {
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
        #[cfg(feature = "pinned-fixture")]
        {
            let trace = PathBuf::from(std::env::var_os("HOME").unwrap()).join("launcher");
            writeln!(
                File::options().append(true).create(true).open(trace)?,
                "{}",
                env!("CARGO_PKG_VERSION")
            )?;
        }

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
