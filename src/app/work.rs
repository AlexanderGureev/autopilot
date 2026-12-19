use super::{
    Action, Diagnostics, Event, Launch, Outcome, Plan, Poll, Recovery, Runtime, Site, Work, runs,
};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Instant;

pub(crate) enum DocumentError {
    Invalid(String),
    Read(String),
}
impl From<String> for DocumentError {
    fn from(s: String) -> Self {
        Self::Read(s)
    }
}
impl From<DocumentError> for String {
    fn from(err: DocumentError) -> Self {
        match err {
            DocumentError::Read(s) | DocumentError::Invalid(s) => s,
        }
    }
}

pub(crate) trait Workspace: Clone + Send + 'static {
    fn documents(
        &self,
        root: &str,
        rev: &str,
        dirs: &[&str],
    ) -> Result<(super::Map<String>, super::Names), DocumentError>;
    fn path(&self, plan: &Plan, action: &Action) -> Result<(String, Option<String>), String>;
    fn perform(&self, root: &str, queue: &super::Queue, action: &Action)
    -> Result<Outcome, String>;
    fn recover(
        &self,
        root: &str,
        queue: &super::Queue,
        action: &Action,
    ) -> Result<Option<Outcome>, String>;
}

pub(crate) trait Programs {
    fn program(&self, executor: &str) -> Option<&'static str>;
    fn interrupted(&mut self) -> bool;
    fn start(
        &mut self,
        action: &Action,
        site: &Site,
        tools: Option<runs::PreparedTools>,
        admitted: Instant,
    ) -> Result<(), String>;
    fn release(&mut self, attempt: &str) -> Result<(), String>;
    fn stop(&mut self, attempt: &str) -> Result<(), String>;
    fn next(&mut self) -> Result<Poll, String>;
    fn reconcile(&self, action: &Action, site: &Site) -> Result<Option<Event>, String>;
}

pub(crate) struct Environment<R, G> {
    processes: R,
    root: std::path::PathBuf,
    git: G,
    queue: Option<Arc<super::Queue>>,
    worker: GitWorker,
}

// Resources in Environment drop in declaration order. A failing driver must
// tear down its program groups before waiting for protected Git to finish.
struct GitWorker {
    working: Option<JoinHandle<Result<Event, String>>>,
}

impl<R, G> Environment<R, G> {
    pub fn new(processes: R, root: std::path::PathBuf, git: G) -> Self {
        Self {
            processes,
            root,
            git,
            queue: None,
            worker: GitWorker { working: None },
        }
    }
}

impl<R: Programs, G: Workspace> Runtime for Environment<R, G> {
    fn interrupted(&mut self) -> bool {
        self.processes.interrupted()
    }

    fn now(&self) -> Result<u64, String> {
        super::now()
    }

    fn site(&self, plan: &Plan, action: &Action, previous: Option<&str>) -> Result<Site, String> {
        let (workspace, identity) = if action.work.is_some() {
            self.git.path(plan, action)?
        } else if plan.queue.is_some() {
            let generation =
                super::steps::generation(plan, &action.node_id).ok_or("missing job")?;
            let (path, identity) =
                super::materials::local(&self.root, &action.job_id, generation, previous)
                    .map_err(|e| e.to_string())?;
            (path, Some(identity))
        } else {
            let identity = super::receipt::identity(std::path::Path::new(&plan.workspace))
                .map_err(|e| e.to_string())?;
            (plan.workspace.clone(), Some(identity))
        };
        let launch = if action.assignment.git() {
            Launch::Git { identity }
        } else {
            runs::launch(
                if action.work.is_some() {
                    &workspace
                } else {
                    &plan.workspace
                },
                identity.ok_or("workspace identity required")?,
                action,
                |key| self.processes.program(key),
            )
            .unwrap_or_else(|message| Launch::Unavailable { message })
        };

        Ok(Site { workspace, launch })
    }

    fn available(&self, action: &Action) -> bool {
        !action.assignment.git() || self.worker.working.is_none()
    }

    fn start(
        &mut self,
        plan: &Plan,
        action: &Action,
        site: &Site,
        admitted: Instant,
    ) -> Result<(), String> {
        if !action.assignment.git() {
            let tools = runs::PreparedTools::for_action(plan, action, site.workspace.clone());
            return self.processes.start(action, site, tools, admitted);
        }

        self.submit_git(plan, action, site, GitTask::Perform)
    }

    fn release(&mut self, attempt: &str) -> Result<(), String> {
        self.processes.release(attempt)
    }

    fn stop(&mut self, attempt: &str) -> Result<(), String> {
        self.processes.stop(attempt)
    }

    fn next(&mut self, _can_wait: bool) -> Result<Poll, String> {
        let process = self.processes.next()?;
        if matches!(process, Poll::Pending)
            && self
                .worker
                .working
                .as_ref()
                .is_some_and(JoinHandle::is_finished)
        {
            let event = self
                .worker
                .working
                .take()
                .unwrap()
                .join()
                .map_err(|_| "Git worker panicked")??;
            return Ok(Poll::Ready(Box::new(event)));
        }
        Ok(process)
    }
}

impl Drop for GitWorker {
    fn drop(&mut self) {
        if let Some(worker) = self.working.take()
            && worker.join().is_err()
        {
            eprintln!("Git worker panicked");
        }
    }
}

enum GitTask {
    Perform,
    Verify,
}

impl GitTask {
    fn run(
        self,
        git: &impl Workspace,
        root: &str,
        queue: &super::Queue,
        action: &Action,
        site: &Site,
    ) -> Result<Event, String> {
        let Launch::Git { identity } = &site.launch else {
            return Err("expected Git admission".into());
        };
        if let Some(owner) = identity
            && super::receipt::identity(std::path::Path::new(&site.workspace))
                .map_err(|e| e.to_string())?
                != *owner
        {
            return Err(format!("worktree changed: {}", site.workspace));
        }

        let diagnostics = Diagnostics {
            workspace: Some(site.workspace.clone()),
            ..Default::default()
        };
        let attempt_id = action.attempt_id.clone();
        let scope = Inspection {
            queue,
            job: &action.job_id,
            work: action.work.as_ref().unwrap(),
        };
        let inspect = |outcome| {
            scope
                .inspect(git, root, outcome)
                .unwrap_or_else(|message| Outcome::Failed { message })
        };
        match self {
            Self::Perform => Ok(Event::Finished {
                attempt_id,
                outcome: inspect(git.perform(root, queue, action)?),
                diagnostics,
            }),
            Self::Verify => {
                let outcome =
                    git.recover(root, queue, action)?
                        .unwrap_or_else(|| Outcome::Unknown {
                            message: format!(
                                "unconfirmed {:?} in {}",
                                action.work.as_ref().unwrap().phase,
                                site.workspace
                            ),
                        });
                Ok(Event::Reconciled {
                    attempt_id,
                    outcome: inspect(outcome),
                    diagnostics,
                })
            }
        }
    }
}

impl<R, G: Workspace> Environment<R, G> {
    fn submit_git(
        &mut self,
        plan: &Plan,
        action: &Action,
        site: &Site,
        task: GitTask,
    ) -> Result<(), String> {
        // Share one immutable queue across phases of the same revision.
        let queue = plan.queue.as_ref().unwrap();
        if self
            .queue
            .as_ref()
            .is_none_or(|q| q.revision != queue.revision)
        {
            self.queue = Some(Arc::new(queue.clone()));
        }

        let queue = self.queue.as_ref().unwrap().clone();
        let git = self.git.clone();
        let root = plan.workspace.clone();
        let site = site.clone();
        let action = action.clone();
        self.worker.working = Some(
            std::thread::Builder::new()
                .spawn(move || task.run(&git, &root, &queue, &action, &site))
                .map_err(|e| e.to_string())?,
        );
        Ok(())
    }
}

impl<R: Programs, G: Workspace> Recovery for Environment<R, G> {
    fn working(&self) -> bool {
        self.worker.working.is_some()
    }

    fn reconcile(
        &mut self,
        plan: &Plan,
        action: &Action,
        site: &Site,
        retry: bool,
    ) -> Result<Option<Event>, String> {
        if !action.assignment.git() {
            return self.processes.reconcile(action, site);
        }

        let (workspace, identity) = self.git.path(plan, action)?;
        if workspace != site.workspace || site.launch != (Launch::Git { identity }) {
            return Err("Git workspace changed".into());
        }

        // At takeover there are no live programs owned by this driver.
        // Later verifications compete for the same worker as normal Git.
        if !retry {
            return GitTask::Verify
                .run(
                    &self.git,
                    &plan.workspace,
                    plan.queue.as_ref().unwrap(),
                    action,
                    site,
                )
                .map(Some);
        }
        if !self.working() {
            self.submit_git(plan, action, site, GitTask::Verify)?;
        }
        Ok(None)
    }
}

pub(crate) struct Inspection<'a> {
    pub queue: &'a super::Queue,
    pub job: &'a str,
    pub work: &'a Work,
}

impl Inspection<'_> {
    fn spec(&self) -> Option<&super::Edition> {
        self.queue.editions.get(self.job)
    }

    fn inspect(
        &self,
        git: &impl Workspace,
        root: &str,
        outcome: Outcome,
    ) -> Result<Outcome, String> {
        use super::{Fact, Map, Names, Phase};
        let Some(folders) = self.folders() else {
            return Ok(outcome);
        };
        let Outcome::Completed { outputs, .. } = &outcome else {
            return Ok(outcome);
        };
        let w = self.work;
        let (rev, prior) = match w.phase {
            Phase::Checkout => (w.base.as_str(), None),
            Phase::Capture => (outputs["tree"].as_str().unwrap(), Some(&w.base)),
            Phase::InspectCandidate => (w.candidate.as_str(), Some(&w.target)),
            _ => return Ok(outcome),
        };
        let read = |sha: &str| git.documents(root, sha, &[&folders[0], &folders[1]]);
        let problem = |message| Outcome::Fact {
            fact: match w.phase {
                Phase::Checkout => Fact::Changed(message),
                Phase::InspectCandidate => Fact::Conflict(message),
                _ => Fact::Defect(message),
            },
        };
        let (files, modes) = match read(rev) {
            Ok(pair) => pair,
            Err(DocumentError::Invalid(message)) => return Ok(problem(message)),
            Err(DocumentError::Read(message)) => return Ok(Outcome::Failed { message }),
        };
        let mut dependencies = Map::new();
        for (dep, commit) in &w.dependencies {
            dependencies.insert(dep.clone(), read(commit)?.0);
        }
        // Failures reading previously accepted versions are technical
        // failures. Only defects of the submitted bytes go back for repair.
        let previous = prior.map(|base| read(base)).transpose()?;
        let incoming = if w.phase == Phase::InspectCandidate {
            Some(read(&w.source)?.0)
        } else {
            None
        };
        let validation = (|| {
            if let Some((previous, old_modes)) = previous {
                for path in modes.symmetric_difference(&old_modes) {
                    if previous.contains_key(path) && files.contains_key(path) {
                        return Err(format!("preserve file mode of {path}"));
                    }
                }
                self.validate_changes(&previous, &files)?;
                if let Some(incoming) = incoming {
                    let archive = format!("{}/", folders[1]);
                    for (path, value) in incoming {
                        if path.starts_with(&archive) && files.get(&path) != Some(&value) {
                            return Err(format!("preserve {path} from {}", w.source));
                        }
                    }
                }
            }
            self.validate(&files, &Names::new(), prior.is_some(), &dependencies)
        })();
        Ok(match validation {
            Ok(()) => outcome,
            Err(message) => problem(message),
        })
    }

    fn validate_changes(
        &self,
        before: &super::Map<String>,
        after: &super::Map<String>,
    ) -> Result<(), String> {
        let spec = self.spec().ok_or("expected assigned spec")?;
        super::specs::validate_changes(spec, before, after)
    }

    fn folders(&self) -> Option<[String; 2]> {
        let spec = self.spec()?;
        let dir = spec.path.rsplit_once('/').unwrap().0;
        Some([dir.into(), super::specs::archive(dir)])
    }

    fn validate(
        &self,
        files: &super::Map<String>,
        dirty: &super::Names,
        submitted: bool,
        deliveries: &super::Map<super::Map<String>>,
    ) -> Result<(), String> {
        super::specs::validate(
            self.queue,
            self.job,
            files,
            dirty,
            submitted,
            &self.work.answers,
            deliveries,
        )
    }
}
