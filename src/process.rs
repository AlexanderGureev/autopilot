use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use nix::errno::Errno;
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use signal_hook::{
    consts::{SIGCHLD, SIGINT, SIGTERM},
    iterator::Signals,
};

use crate::app::{Action, Diagnostics, Event, Intent, Map, Outcome, Plan, Runtime, protocol};

const PREVIEW: usize = 32 * 1024;
const RESPONSE: usize = 8 * 1024 * 1024;

type Pipe = JoinHandle<io::Result<()>>;

struct Running {
    child: Child,
    started: Instant,
    directory: PathBuf,
    pipes: Vec<Pipe>,
    external: bool,
    stopping: bool,
}

fn drain(mut pipe: impl Read + Send + 'static, mut file: File) -> io::Result<Pipe> {
    thread::Builder::new().spawn(move || {
        io::copy(&mut pipe, &mut file)?;
        Ok(())
    })
}

fn read(path: &Path, limit: usize, strict: bool) -> io::Result<String> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;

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

impl Running {
    fn spawn(plan: &Plan, action: &Action, run_id: &str) -> io::Result<Self> {
        let started = Instant::now();
        let request = protocol::request(plan, run_id, action);
        let argv = plan.definitions[&plan.nodes[&action.node_id].uses]
            .operation
            .argv()
            .unwrap();
        let dir = tempfile::Builder::new()
            .prefix("autopilot-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()?;
        let stdout = File::create(dir.path().join("stdout"))?;
        let stderr = File::create(dir.path().join("stderr"))?;

        let mut command = Command::new(&argv[0]);
        command
            .args(&argv[1..])
            .current_dir(&plan.workspace)
            .process_group(0)
            .stdin(if request.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env_clear()
            .env("AUTOPILOT_OUTPUT_DIR", dir.path());

        for name in ["PATH", "HOME"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }

        let child = command.spawn()?;
        let mut running = Self {
            child,
            started,
            directory: dir.keep(),
            pipes: Vec::new(),
            external: request.is_some(),
            stopping: false,
        };

        running
            .pipes
            .push(drain(running.child.stdout.take().unwrap(), stdout)?);
        running
            .pipes
            .push(drain(running.child.stderr.take().unwrap(), stderr)?);

        if let Some(bytes) = request {
            let mut stdin = running.child.stdin.take().unwrap();
            running
                .pipes
                .push(thread::Builder::new().spawn(move || stdin.write_all(&bytes))?);
        }

        Ok(running)
    }

    fn kill_group(&self) -> io::Result<()> {
        let group = Pid::from_raw(self.child.id() as i32);

        match killpg(group, Signal::SIGKILL) {
            Ok(()) | Err(Errno::ESRCH) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    fn finish(mut self, attempt: String, status: ExitStatus) -> io::Result<Event> {
        // A helper retaining a pipe after its parent exits must not stall join.
        self.kill_group()?;
        let mut errors = Vec::new();

        for pipe in self.pipes.drain(..) {
            match pipe.join() {
                Ok(Ok(())) => {}
                Ok(Err(e)) => errors.push(e.to_string()),
                Err(_) => errors.push("pipe worker panicked".into()),
            }
        }

        let mut diagnostics = Diagnostics {
            duration_ms: self.started.elapsed().as_millis() as u64,
            exit_code: status.code(),
            directory: Some(self.directory.display().to_string()),
            ..Default::default()
        };

        match read(&self.directory.join("stderr"), PREVIEW, false) {
            Ok(text) => diagnostics.stderr = text,
            Err(e) => errors.push(e.to_string()),
        }

        if self.stopping {
            return Ok(Event::Finished {
                attempt_id: attempt,
                outcome: Outcome::Cancelled,
                diagnostics,
            });
        }

        let limit = if self.external { RESPONSE } else { PREVIEW };

        match read(&self.directory.join("stdout"), limit, self.external) {
            Ok(text) => diagnostics.stdout = text,
            Err(e) => errors.push(e.to_string()),
        }

        let error = (!errors.is_empty()).then(|| errors.join(", "));
        Ok(protocol::finished(
            attempt,
            self.external,
            diagnostics,
            error,
        ))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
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

pub(crate) struct Processes {
    run_id: String,
    signals: Signals,
    started: Instant,
    running: Map<Running>,
    ready: VecDeque<Event>,
    cancelling: bool,
}

impl Processes {
    pub fn new(run_id: String) -> io::Result<Self> {
        Ok(Self {
            run_id,
            signals: Signals::new([SIGINT, SIGTERM, SIGCHLD])?,
            started: Instant::now(),
            running: Map::new(),
            ready: VecDeque::new(),
            cancelling: false,
        })
    }

    fn receive(&mut self) -> io::Result<Event> {
        'receive: loop {
            // A queued cancellation takes priority over a completion that could
            // authorize more work. After draining SIGCHLD, scan every child.
            if !self.cancelling
                && self
                    .signals
                    .pending()
                    .any(|s| matches!(s, SIGINT | SIGTERM))
            {
                self.cancelling = true;
                return Ok(Event::Cancel);
            }

            if let Some(event) = self.ready.pop_front() {
                return Ok(event);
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

            if self.running.is_empty() {
                return Err(io::Error::other("no running attempt"));
            }

            if self.signals.wait().any(|s| matches!(s, SIGINT | SIGTERM)) && !self.cancelling {
                self.cancelling = true;
                return Ok(Event::Cancel);
            }
        }
    }
}

impl Runtime for Processes {
    fn submit(&mut self, plan: &Plan, intent: &Intent) -> Result<(), String> {
        match intent {
            Intent::Start(action) => match Running::spawn(plan, action, &self.run_id) {
                Ok(running) => {
                    self.running.insert(action.attempt_id.clone(), running);
                }
                Err(e) => self.ready.push_back(protocol::finished(
                    action.attempt_id.clone(),
                    false,
                    Diagnostics::default(),
                    Some(format!("start {}: {e}", action.node_id)),
                )),
            },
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

    fn next(&mut self) -> Result<Option<(u64, Event)>, String> {
        let event = self.receive().map_err(|e| e.to_string())?;

        Ok(Some((self.started.elapsed().as_millis() as u64, event)))
    }
}
