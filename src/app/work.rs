use super::{
    Action, Diagnostics, Event, Launch, Outcome, Plan, Poll, Recovery, Runtime, Site, Work, runs,
};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub(crate) trait Workspace: Clone + Send + 'static {
    fn source_head(&self, root: &str, branch: &str) -> Result<String, String>;
    fn documents(
        &self,
        root: &str,
        rev: &str,
        dirs: &[&str],
    ) -> Result<super::sources::Documents, String>;
    fn changes(
        &self,
        root: &str,
        before: &str,
        after: &str,
        folders: &super::Names,
    ) -> Result<super::Names, String>;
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
    fn wait(&self, limit: Duration, interactive: bool) -> Result<(), String>;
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

impl super::Session {
    pub(super) fn previous_workspace(&self, action: &Action) -> Option<&str> {
        let queue = self.plan.queue.as_ref()?;
        let local = action.work.is_none();
        if !local
            && (!queue.editions.contains_key(&action.job_id)
                || action.work.as_ref()?.phase != super::Phase::Author)
        {
            return None;
        }
        // A prior prepare is never proof that the assigned path was handed
        // to the author. A reservation lost before launch isn't proof either.
        self.current_attempts().find_map(|a| {
            if a.action.job_id != action.job_id {
                return None;
            }
            let Launch::Program { identity, .. } = &a.site?.launch else {
                return None;
            };
            if local {
                return Some(identity.as_str());
            }
            if a.action.work.as_ref()?.phase != super::Phase::Author
                || a.result?.diagnostics.program_start == Some(super::ProgramStart::NotStarted)
            {
                return None;
            }
            let job = queue.jobs.iter().find(|j| j.job_id == action.job_id)?;
            let received = job.source.as_ref()?.fields.iter().any(|(port, key)| {
                key == "path"
                    && a.action
                        .inputs
                        .values()
                        .any(|m| m.source == format!("input.{}/{port}", job.job_id))
            });
            received.then_some(identity.as_str())
        })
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
            if let Some(q) = &plan.queue
                && let Some(work) = &action.work
                && matches!(
                    work.phase,
                    super::Phase::PrepareBase | super::Phase::Author | super::Phase::Execute
                )
                && (work.phase != super::Phase::Execute || !q.chains.contains_key(&action.job_id))
                && let Some(spec) = q.editions.get(&action.job_id)
                && let Err(why) = super::specs::working_copy(
                    spec,
                    &workspace,
                    previous.is_some() && work.phase == super::Phase::Author,
                )
            {
                return Ok(Site {
                    workspace,
                    launch: Launch::Unavailable {
                        message: format!(
                            "{why}. Восстановите оригинал в дереве задания. Для изменения постановки нужна новая очередь от новой базы."
                        ),
                    },
                });
            }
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

    fn wait(&mut self, limit: Duration, interactive: bool) -> Result<(), String> {
        // A Git worker can finish after its last child has exited.
        let limit = if self.worker.working.is_some() {
            limit.min(Duration::from_millis(20))
        } else {
            limit
        };
        self.processes.wait(limit, interactive)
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
            source_head: (!queue.chains.is_empty()
                && matches!(
                    action.work.as_ref().unwrap().phase,
                    super::Phase::CheckTarget | super::Phase::Cleanup
                ))
            .then(|| git.source_head(root, &queue.git().branch)),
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
    fn inspect(
        &self,
        git: &impl Workspace,
        root: &str,
        outcome: Outcome,
    ) -> Result<Outcome, String> {
        use super::{Fact, Map, Names, Phase, specs};
        let Outcome::Completed { outputs, .. } = &outcome else {
            return Ok(outcome);
        };
        let spec = self.queue.editions.get(self.job);
        let delivery = self
            .queue
            .chains
            .get(self.job)
            .is_some_and(|c| c.check_documents);
        let w = self.work;
        let (rev, prior) = match w.phase {
            Phase::Checkout if spec.is_some() => (w.base.as_str(), None),
            Phase::Capture if delivery => (outputs["tree"].as_str().unwrap(), Some(&w.base)),
            Phase::InspectCandidate | Phase::CheckCriteria | Phase::CheckTarget if delivery => {
                (w.candidate.as_str(), Some(&w.target))
            }
            _ => return Ok(outcome),
        };
        let problem = |why: String| Outcome::Fact {
            fact: match w.phase {
                Phase::Capture => Fact::Defect(format!("Доработайте в дереве задания. {why}")),
                Phase::InspectCandidate => {
                    Fact::Conflict(format!("Исправьте в дереве интеграции. {why}"))
                }
                _ => Fact::Changed(why),
            },
        };
        if let Some(before) = prior {
            let changed = git.changes(root, before, rev, &self.queue.protected)?;
            if let Err(why) = specs::changes(spec, &changed) {
                return Ok(problem(why));
            }
        }
        let Some(spec) = spec else { return Ok(outcome) };
        let dir = spec.path.rsplit_once('/').unwrap().0;
        let [_, archive, _] = specs::folders(dir);
        let read = |sha: &str| git.documents(root, sha, &[dir, &archive]);
        let mut required = Map::new();
        if delivery {
            let origin = self
                .queue
                .jobs
                .iter()
                .find(|j| j.job_id == self.job)
                .unwrap()
                .source
                .as_ref()
                .unwrap();
            required.clone_from(&origin.proofs);
            for id in origin.requires.keys() {
                let commit = w
                    .dependencies
                    .get(id)
                    .ok_or_else(|| format!("missing accepted commit for {id}"))?;
                let mut inventory = specs::read(dir, &read(commit)?, &Names::new(), None);
                let proof = inventory
                    .accepted
                    .remove(id)
                    .ok_or_else(|| format!("missing accepted pair {id} at {commit}"))?;
                required.insert(id.clone(), proof);
            }
        }
        if let Some(base) = prior {
            specs::validate(spec, &read(base)?, false, &required)?;
        }
        Ok(
            match specs::validate(spec, &read(rev)?, prior.is_some(), &required) {
                Ok(()) if w.phase == Phase::CheckCriteria => Outcome::Completed {
                    message: spec.review(&w.candidate),
                    outputs: Map::new(),
                },
                Ok(()) => outcome,
                Err(why) => problem(why),
            },
        )
    }
}
