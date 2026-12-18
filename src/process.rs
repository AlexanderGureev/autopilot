mod activity;
mod command;
pub(crate) mod output;
pub(crate) mod transfer;
use command::isolate;
mod files;
mod marks;
mod provider;
pub(crate) use provider::Provider;

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use nix::errno::Errno;
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use signal_hook::{
    consts::{SIGCHLD, SIGHUP, SIGINT, SIGTERM},
    iterator::Signals,
};

use crate::app::{
    Action, Diagnostics, Event, Intent, Map, Operation, Outcome, Plan, Poll, Runtime, protocol,
    receipt,
};

const PREVIEW: usize = 32 * 1024;
const RESPONSE: usize = 8 * 1024 * 1024;

type Pipe = JoinHandle<io::Result<()>>;

struct Running {
    child: Child,
    group_to_kill: Option<Pid>,
    guard: Option<Child>,
    started: Instant,
    directory: PathBuf,
    pipes: Vec<Pipe>,
    stdout: File,
    stderr: File,
    external: bool,
    stopping: bool,
    provider: Option<Provider>,
    expected: Option<String>,
    workspace: PathBuf,
    store: PathBuf,
    artifacts: Vec<String>,
    _copies: files::Copies,
}

fn drain(
    mut pipe: impl Read + Send + 'static,
    mut file: File,
    marks: marks::Shared,
    stream: usize,
) -> io::Result<Pipe> {
    thread::Builder::new().spawn(move || {
        let mut bytes = [0; 16384];
        loop {
            let n = match pipe.read(&mut bytes) {
                Ok(0) => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            file.write_all(&bytes[..n])?;
            marks::received(&marks, stream, n);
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
        plan: &Plan,
        action: &Action,
        runtime: &Processes,
        directory: PathBuf,
    ) -> io::Result<Self> {
        let started = Instant::now();
        let store = runtime.root.join("artifacts");

        let workspace = PathBuf::from(&plan.workspace);
        let mut copies = files::Copies::default();
        let mut prepared = action.clone();
        copies.prepare(&workspace, &store, &runtime.run_id, &mut prepared)?;
        let mut request = protocol::request(plan, &runtime.run_id, &prepared);

        let def = &plan.definitions[&plan.nodes[&action.node_id].uses];
        let artifacts = def
            .contract
            .outputs
            .iter()
            .filter(|(_, s)| s["format"] == "artifact")
            .map(|(k, _)| k.clone())
            .collect();

        // Keep both original files through completion, even if the program
        // moves or replaces a name in AUTOPILOT_OUTPUT_DIR.
        let stdout = File::create_new(directory.join("stdout"))?;
        let stderr = File::create_new(directory.join("stderr"))?;
        let out = stdout.try_clone()?;
        let err = stderr.try_clone()?;

        let mut provider = None;
        let command = if let Operation::Agent { executor, .. } = &def.operation {
            let selected = *runtime
                .providers
                .get(executor)
                .ok_or_else(|| io::Error::other(format!("unsupported executor {executor}")))?;
            provider = Some(selected);
            selected.command(plan, action, &directory, request.as_mut().unwrap())?
        } else {
            let argv = def.operation.argv().unwrap();
            let mut cmd = Command::new(&argv[0]);
            cmd.args(&argv[1..]);
            cmd
        };

        // Register the process group before allowing either probes or exec.
        let mut gate = Command::new((runtime.executable)()?);
        gate.arg0(LAUNCHER)
            .arg(if provider.is_some() { "agent" } else { "argv" })
            .arg(command.get_program())
            .args(command.get_args());
        match provider {
            Some(provider) => provider.isolate(&mut gate),
            None => isolate(&mut gate),
        }

        gate.current_dir(&plan.workspace)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("AUTOPILOT_OUTPUT_DIR", &directory);

        let child = gate.spawn()?;
        let group = Pid::from_raw(child.id() as i32);
        let mut running = Self {
            child,
            group_to_kill: Some(group),
            guard: None,
            started,
            directory,
            provider,
            workspace,
            store,
            artifacts,
            expected: action.session.clone(),
            _copies: copies,
            pipes: Vec::new(),
            stdout,
            stderr,
            external: request.is_some(),
            stopping: false,
        };

        let marks = marks::create(&running.directory);
        running.pipes.push(drain(
            running.child.stdout.take().unwrap(),
            out,
            marks.clone(),
            0,
        )?);
        running
            .pipes
            .push(drain(running.child.stderr.take().unwrap(), err, marks, 1)?);

        // A pipe owned only by this driver closes even on SIGKILL. The
        // guardian can then stop its own attempt without trusting a saved PID.
        let mut guard = Command::new("/bin/sh");
        isolate(&mut guard);
        running.guard = Some(
            guard
                .args([
                    "-c",
                    r#"IFS= read -r done || kill -KILL -"$1""#,
                    "autopilot-guard",
                ])
                .arg(group.to_string())
                .process_group(0)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?,
        );

        let mut stdin = running.child.stdin.take().unwrap();
        let mut pid = File::create_new(running.directory.join("pid"))?;
        writeln!(pid, "{group}")?;
        pid.sync_all()?;
        File::open(&running.directory)?.sync_all()?;

        running.pipes.push(thread::Builder::new().spawn(move || {
            stdin.write_all(b"\n")?;
            if let Some(bytes) = request {
                stdin.write_all(&bytes)?;
            }
            Ok(())
        })?);

        Ok(running)
    }

    fn finish_guard(&mut self) -> io::Result<()> {
        if let Some(mut guard) = self.guard.take() {
            let result = guard.stdin.take().unwrap().write_all(b"done\n");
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
        self.finish_guard()?;
        let mut errors = Vec::new();

        for pipe in self.pipes.drain(..) {
            match pipe.join() {
                Ok(Ok(())) => {}
                Ok(Err(e)) => errors.push(e.to_string()),
                Err(_) => errors.push("pipe worker panicked".into()),
            }
        }

        self.stdout.rewind()?;
        self.stderr.rewind()?;

        let mut diagnostics = Diagnostics {
            duration_ms: self.started.elapsed().as_millis() as u64,
            exit_code: status.code(),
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

        if let Some(outcome) = launch_failure(&self.directory)? {
            return Ok(Event::Finished {
                attempt_id: attempt,
                outcome,
                diagnostics,
            });
        }

        let Some(exit_code) = status.code().filter(|_| !self.stopping) else {
            return Ok(Event::Finished {
                attempt_id: attempt,
                outcome: Outcome::Unknown {
                    message: "process stopped, effects unknown".into(),
                },
                diagnostics,
            });
        };

        if let Some(provider) = self.provider {
            match provider.parse(&self.stdout, RESPONSE, self.expected.as_deref(), exit_code) {
                Ok(provider::Reply::Lost) => {
                    return Ok(Event::Finished {
                        attempt_id: attempt,
                        outcome: Outcome::Lost {
                            message: "session lost, restoring in a fresh session".into(),
                        },
                        diagnostics,
                    });
                }
                Ok(provider::Reply::Response { session, payload }) => {
                    diagnostics.session = Some(session);
                    diagnostics.stdout = payload;
                }
                Err(e) => errors.push(e),
            }
        } else {
            let limit = if self.external { RESPONSE } else { PREVIEW };
            match read(&self.stdout, limit, self.external) {
                Ok(text) => diagnostics.stdout = text,
                Err(e) => errors.push(e.to_string()),
            }
        }

        let error = (!errors.is_empty()).then(|| errors.join(", "));
        let mut event = protocol::finished(attempt, self.external, diagnostics, error);

        if let Event::Finished {
            outcome,
            diagnostics,
            ..
        } = &mut event
            && let Outcome::Completed { outputs, .. } = outcome
        {
            for port in &self.artifacts {
                if let Some(path) = outputs.get(port).and_then(|v| v.as_str()) {
                    match files::save(&self.workspace, &self.store, path) {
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

        Ok(event)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Err(e) = self.finish_guard() {
            eprintln!("process guardian: {e}");
        }
        if !self.pipes.is_empty() || !matches!(self.child.try_wait(), Ok(Some(_))) {
            if let Err(e) = self.kill_group() {
                eprintln!("stop process group: {e}");
            }
            if let Err(e) = self.child.wait() {
                eprintln!("wait for process: {e}");
            }

            for worker in self.pipes.drain(..) {
                if let Err(e) = worker.join() {
                    eprintln!("pipe worker panicked: {e:?}");
                }
            }
        }
    }
}

pub(crate) struct Processes<'a> {
    executable: Box<dyn Fn() -> io::Result<&'a Path> + 'a>,
    run_id: String,
    root: PathBuf,
    providers: Map<Provider>,
    signals: Signals,
    running: Map<Running>,
    ready: VecDeque<Event>,
    cancelling: bool,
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
            signals: Signals::new([SIGINT, SIGTERM, SIGHUP, SIGCHLD])?,
            running: Map::new(),
            ready: VecDeque::new(),
            cancelling: false,
        })
    }

    fn receive(&mut self) -> io::Result<Option<Event>> {
        'receive: loop {
            // A queued cancellation takes priority over a completion that could
            // authorize more work. After draining SIGCHLD, scan every child.
            if !self.cancelling
                && self
                    .signals
                    .pending()
                    .any(|s| matches!(s, SIGINT | SIGTERM | SIGHUP))
            {
                self.cancelling = true;
                return Ok(Some(Event::Cancel));
            }

            if let Some(event) = self.ready.pop_front() {
                return Ok(Some(event));
            }

            for (id, process) in &mut self.running {
                if let Some(status) = process.child.try_wait()? {
                    let id = id.clone();
                    let result = self
                        .running
                        .remove(&id)
                        .unwrap()
                        .finish(id.clone(), status)
                        .map_err(|e| io::Error::other(format!("finish {id}: {e}")))?;
                    self.ready.push_back(result);
                    continue 'receive;
                }
            }

            return Ok(None);
        }
    }
}

impl Runtime for Processes<'_> {
    fn now(&self) -> Result<u64, String> {
        crate::app::now()
    }

    fn submit(&mut self, plan: &Plan, intent: &Intent) -> Result<(), String> {
        match intent {
            Intent::Start(action) => {
                if self.root.join("artifacts").is_symlink() {
                    return Err("unsafe process storage".into());
                }

                let directory = files::new_attempt(&self.root, &self.run_id, &action.attempt_id)
                    .map_err(|e| e.to_string())?;
                match Running::spawn(plan, action, self, directory) {
                    Ok(running) => {
                        self.running.insert(action.attempt_id.clone(), running);
                    }
                    Err(e) => self.ready.push_back(Event::Finished {
                        attempt_id: action.attempt_id.clone(),
                        outcome: Outcome::Unstarted {
                            message: format!("start {}: {e}", action.node_id),
                            temporary: matches!(
                                e.kind(),
                                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                            ),
                        },
                        diagnostics: Diagnostics::default(),
                    }),
                }
            }
            Intent::Stop { attempt_id } => {
                if let Some(process) = self.running.get_mut(attempt_id) {
                    process.stopping = true;
                    if process
                        .child
                        .try_wait()
                        .map_err(|e| e.to_string())?
                        .is_none()
                    {
                        process
                            .kill_group()
                            .map_err(|e| format!("stop {attempt_id}: {e}"))?;
                    }
                }
            }
        }

        Ok(())
    }

    fn next(&mut self) -> Result<Poll, String> {
        let Some(event) = self.receive().map_err(|e| e.to_string())? else {
            return Ok(Poll::Pending);
        };
        if let Event::Finished { attempt_id, .. } = &event {
            let directory = self.root.join("attempts").join(files::key(attempt_id));
            if self.root.join("attempts").is_symlink() || directory.is_symlink() {
                return Err("unsafe attempt directory".into());
            }
            receipt::publish(&directory.join("result"), &(&self.run_id, &event))
                .map_err(|e| e.to_string())?;
        }

        Ok(Poll::Ready(Box::new(event)))
    }
}

impl crate::app::Recovery for Processes<'_> {
    fn reconcile(&self, plan: &Plan, action: &Action) -> Result<Option<Event>, String> {
        let workspace = &plan.workspace;
        let attempt = action.attempt_id.as_str();
        let directory = self.root.join("attempts").join(files::key(attempt));
        let error = |e: io::Error| format!("reconcile {attempt}: {e}");
        if directory.is_symlink()
            || ["pid", "result", "copies", "unstarted"]
                .iter()
                .any(|name| directory.join(name).is_symlink())
        {
            return Err("unsafe process materials".into());
        }
        let pid = directory.join("pid");

        if pid.try_exists().map_err(error)? {
            let group: i32 = fs::read_to_string(pid)
                .map_err(error)?
                .trim()
                .parse()
                .map_err(|_| "invalid saved pid")?;
            if group <= 1 {
                return Err("invalid process group".into());
            }

            match killpg(Pid::from_raw(group), None) {
                Ok(()) => return Ok(None),
                Err(Errno::ESRCH) => {}
                Err(e) => return Err(error(e.into())),
            }
        }

        files::recover_copies(&directory, Path::new(workspace)).map_err(error)?;
        if let Some(outcome) = launch_failure(&directory).map_err(error)? {
            return Ok(Some(Event::Reconciled {
                attempt_id: attempt.into(),
                outcome,
                diagnostics: Diagnostics::default(),
            }));
        }
        if let Some((run, result)) =
            receipt::read::<(String, Event)>(&directory.join("result")).map_err(error)?
        {
            if run != self.run_id {
                return Err("wrong run in process receipt".into());
            }
            if let Event::Finished {
                attempt_id,
                outcome,
                diagnostics,
            } = result
                && attempt_id == attempt
            {
                return Ok(Some(Event::Reconciled {
                    attempt_id,
                    outcome,
                    diagnostics,
                }));
            }
            return Err("wrong result receipt".into());
        }

        Ok(Some(Event::Reconciled {
            attempt_id: attempt.into(),
            outcome: Outcome::Unknown {
                message: format!(
                    "{attempt}: no confirmed result after interruption, effects unknown"
                ),
            },
            diagnostics: Diagnostics {
                directory: Some(directory.display().to_string()),
                ..Default::default()
            },
        }))
    }
}

pub(crate) const LAUNCHER: &str = "autopilot:exec";

fn launch_failure(directory: &Path) -> io::Result<Option<Outcome>> {
    let path = directory.join("unstarted");
    if !path.try_exists()? {
        return Ok(None);
    }
    let file = files::regular(&files::attempt(directory)?, "unstarted")?.0;
    let (message, temporary): (String, bool) = serde_json::from_reader(file)?;
    Ok(Some(Outcome::Unstarted { message, temporary }))
}

// A private child entry point. exec preserves the registered PID, process
// group and channels. Only a failed exec returns to write a launch failure.
pub(crate) fn launch(providers: &Map<Provider>) -> std::process::ExitCode {
    let start = || -> io::Result<()> {
        let mut go = [0];
        if nix::unistd::read(io::stdin(), &mut go)? != 1 || go != *b"\n" {
            return Err(io::Error::other("launch not released"));
        }

        let mut args = std::env::args().skip(1);
        let kind = args
            .next()
            .ok_or_else(|| io::Error::other("missing operation"))?;
        let program = args
            .next()
            .ok_or_else(|| io::Error::other("missing program"))?;
        let mut args: Vec<_> = args.collect();
        if kind == "agent" {
            providers
                .get(&program)
                .ok_or_else(|| io::Error::other("unknown executor"))?
                .probe(&program, &mut args)?;
        }
        Err(Command::new(&program).args(args).exec())
    };

    if let Err(e) = start() {
        let message = format!("start: {e}");
        let temporary = matches!(
            e.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
        );
        eprintln!("{message}");

        if let Some(dir) = std::env::var_os("AUTOPILOT_OUTPUT_DIR") {
            let path = PathBuf::from(dir).join("unstarted");
            let result = File::create_new(path).and_then(|file| {
                serde_json::to_writer(&file, &(message, temporary))?;
                file.sync_all()
            });
            if let Err(e) = result {
                eprintln!("launch evidence: {e}")
            }
        }
    }
    std::process::ExitCode::FAILURE
}
