use super::{
    Action, Diagnostics, Event, Launch, Outcome, Plan, Poll, Preparation, Recovery, Runtime, Site,
    Work, runs,
};
use crate::message::Message;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub(crate) trait Workspace: Clone + Send + 'static {
    fn source_head(&self, root: &str, branch: &str) -> Result<String, Message>;
    fn documents(
        &self,
        root: &str,
        rev: &str,
        dirs: &[&str],
    ) -> Result<super::sources::Documents, Message>;
    fn changes(
        &self,
        root: &str,
        before: &str,
        after: &str,
        folders: &super::Names,
    ) -> Result<super::Names, Message>;
    fn path(
        &self,
        root: &str,
        queue: &super::Queue,
        action: &Action,
    ) -> Result<(String, Option<String>), Message>;
    fn check_program(
        &self,
        root: &str,
        queue: &super::Queue,
        action: &Action,
    ) -> Result<(), Message>;
    fn perform(
        &self,
        root: &str,
        queue: &super::Queue,
        action: &Action,
    ) -> Result<Outcome, Message>;
    fn recover(
        &self,
        root: &str,
        queue: &super::Queue,
        action: &Action,
    ) -> Result<Option<Outcome>, Message>;
}

pub(crate) trait Programs {
    fn program(&self, executor: &str) -> Option<&'static str>;
    fn interrupted(&mut self) -> bool;
    fn start(
        &mut self,
        action: &Action,
        site: &Site,
        env: &[String],
        tools: Option<runs::PreparedTools>,
        admitted: Instant,
        previous: impl FnOnce() -> Option<crate::app::protocol::TurnAddress>,
    ) -> Result<(), String>;
    fn release(&mut self, attempt: &str) -> Result<(), String>;
    fn stop(&mut self, attempt: &str) -> Result<(), String>;
    fn next(&mut self) -> Result<Poll, String>;
    fn wait(&self, limit: Duration, monitor: super::Monitor) -> Result<(), String>;
    fn reconcile(&self, action: &Action, site: &Site) -> Result<Option<Event>, String>;
}

// Resources in Environment drop in declaration order. A failing driver must
// tear down its program groups before waiting for protected Git to finish.
pub(crate) struct Environment<R, G> {
    processes: R,
    run_id: String,
    root: std::path::PathBuf,
    git: G,
    queue: Option<Arc<super::Queue>>,
    worker: Workers,
}

type JobHandle = JoinHandle<Result<Poll, Message>>;

#[derive(Default)]
struct Workers {
    // A blocked checkout must not prevent starting a program in another
    // worktree. Share the preparation slot with local material transfers.
    locating: Option<JobHandle>,
    working: Option<JobHandle>,
}

impl<R, G> Environment<R, G> {
    pub fn new(processes: R, run_id: String, root: std::path::PathBuf, git: G) -> Self {
        Self {
            processes,
            run_id,
            root,
            git,
            queue: None,
            worker: Workers::default(),
        }
    }
}

impl super::Session {
    pub(super) fn previous_turn(
        &self,
        run: &str,
        action: &Action,
    ) -> Option<super::protocol::TurnAddress> {
        let session = action.session.as_deref()?;
        let provider = action.assignment.provider()?;
        self.current_attempts()
            .filter_map(|attempt| {
                let previous = attempt.action;
                let result = attempt.result?;
                (previous.job_id == action.job_id
                    && previous.node_id == action.node_id
                    && previous.assignment.provider() == Some(provider)
                    && !result.withdrawn
                    && matches!(
                        result.outcome,
                        Outcome::Blocked { .. }
                            | Outcome::Completed { .. }
                            | Outcome::Failed { .. }
                    )
                    && result.diagnostics.program_start == Some(super::ProgramStart::Confirmed)
                    && result.diagnostics.session.as_deref() == Some(session))
                .then_some(previous)
            })
            .last()
            .map(|previous| super::protocol::TurnAddress {
                run_id: run.into(),
                job_id: previous.job_id.clone(),
                node_id: previous.node_id.clone(),
                attempt_id: previous.attempt_id.clone(),
            })
    }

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

    fn now(&self) -> Result<u64, Message> {
        super::now()
    }

    fn site(
        &mut self,
        plan: &Plan,
        action: &Action,
        previous: Option<&str>,
        lookup: Option<super::Lookup>,
    ) -> Result<Option<Site>, Message> {
        if action.work.is_some() {
            let program = action
                .assignment
                .provider()
                .and_then(|key| self.processes.program(key));
            let handed = previous.is_some();
            let run_id = self.run_id.clone();
            let packages_root = self.root.join("packages");
            let lookup = self.spawn_git(plan, action, move |git, root, queue, action| {
                Ok(Poll::Prepared {
                    attempt_id: action.attempt_id.clone(),
                    result: git_site(
                        git,
                        root,
                        &run_id,
                        &packages_root,
                        queue,
                        action,
                        handed,
                        program,
                    )
                    .map(Preparation::Launch)
                    .map_err(super::Error::Runtime),
                })
            })?;
            self.worker.locating = Some(lookup);
            return Ok(None);
        }

        let (workspace, identity) = if plan.queue.is_some() {
            let generation =
                super::steps::generation(plan, &action.node_id).ok_or("missing job")?;
            super::materials::local(&self.root, &action.job_id, generation, previous)
                .map_err(|e| e.to_string())?
        } else {
            let identity = super::receipt::identity(std::path::Path::new(&plan.workspace))
                .map_err(|e| e.to_string())?;
            (plan.workspace.clone(), identity)
        };
        let packages_root = self.root.join("packages");
        let launch = runs::launch(
            &plan.workspace,
            &self.run_id,
            &packages_root,
            identity,
            action,
            |key| self.processes.program(key),
        )
        .unwrap_or_else(|message| Launch::Unavailable { message });
        let mut site = Site { workspace, launch };
        if let Some(lookup) = lookup
            && matches!(site.launch, Launch::Program { .. })
        {
            // Keep polling already admitted programs, including their timeouts,
            // while the lookup holds shared access to another run.
            let action = action.clone();
            let root = plan.workspace.clone();
            let run_id = self.run_id.clone();
            self.worker.locating = Some(std::thread::Builder::new().spawn(move || {
                let result = lookup(&action)
                    .map(|event| {
                        if let Some(event) = event {
                            match action
                                .assignment
                                .verify_program(&root, &run_id, &packages_root)
                            {
                                Ok(()) => return Preparation::Copied(Box::new(event)),
                                Err(message) => site.launch = Launch::Unavailable { message },
                            }
                        }
                        Preparation::Launch(site)
                    })
                    .map_err(super::Error::Storage);
                Ok(Poll::Prepared {
                    attempt_id: action.attempt_id,
                    result,
                })
            })?);
            return Ok(None);
        }
        Ok(Some(site))
    }

    fn available(&self, action: &Action) -> bool {
        action.work.is_none() && !action.can_reuse()
            || self.worker.locating.is_none()
                && (!action.assignment.git() || self.worker.working.is_none())
    }

    fn start(
        &mut self,
        plan: &Plan,
        action: &Action,
        site: &Site,
        admitted: Instant,
        previous: impl FnOnce() -> Option<crate::app::protocol::TurnAddress>,
    ) -> Result<(), Message> {
        if !action.assignment.git() {
            let packages_root = self.root.join("packages");
            let tools = runs::PreparedTools::for_action(
                plan,
                &self.run_id,
                &packages_root,
                action,
                site.workspace.clone(),
            );
            let env = &plan.execution.env;
            self.processes
                .start(action, site, env, tools, admitted, previous)?;
            return Ok(());
        }

        self.submit_git(plan, action, site, GitTask::Perform)
    }

    fn release(&mut self, attempt: &str) -> Result<(), Message> {
        Ok(self.processes.release(attempt)?)
    }

    fn stop(&mut self, attempt: &str) -> Result<(), Message> {
        Ok(self.processes.stop(attempt)?)
    }

    fn wait(&mut self, limit: Duration, monitor: super::Monitor) -> Result<(), Message> {
        // A worker can finish after its last child has exited.
        let limit = if self.working() {
            limit.min(Duration::from_millis(20))
        } else {
            limit
        };
        Ok(self.processes.wait(limit, monitor)?)
    }

    fn next(&mut self, _can_wait: bool) -> Result<Poll, Message> {
        let process = self.processes.next()?;
        if matches!(process, Poll::Pending) {
            for slot in [&mut self.worker.locating, &mut self.worker.working] {
                if slot.as_ref().is_some_and(JoinHandle::is_finished) {
                    return slot
                        .take()
                        .unwrap()
                        .join()
                        .map_err(|_| "background worker panicked")?;
                }
            }
        }
        Ok(process)
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        for worker in [self.locating.take(), self.working.take()]
            .into_iter()
            .flatten()
        {
            if worker.join().is_err() {
                super::diagnostic(format_args!("background worker panicked"));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn git_site(
    git: &impl Workspace,
    root: &str,
    run_id: &str,
    packages_root: &std::path::Path,
    queue: &super::Queue,
    action: &Action,
    handed: bool,
    program: Option<&'static str>,
) -> Result<Site, Message> {
    let (workspace, identity) = git.path(root, queue, action)?;
    let launch = if action.assignment.git() {
        Launch::Git { identity }
    } else {
        let identity = identity.ok_or("workspace identity required")?;
        let phase = action.work.as_ref().unwrap().phase;
        let prepare = || {
            git.check_program(root, queue, action)?;
            if matches!(
                phase,
                super::Phase::PrepareBase | super::Phase::Author | super::Phase::Execute
            ) && (phase != super::Phase::Execute || !queue.chains.contains_key(&action.job_id))
                && let Some(spec) = queue.editions.get(&action.job_id)
            {
                super::specs::working_copy(spec, &workspace, handed && phase == super::Phase::Author)
                    .map_err(|why| {
                        format!(
                            "{why}. Restore the original in the job worktree. A changed task needs a new queue from a new base."
                        )
                    })?;
            }
            Ok(runs::launch(
                &workspace,
                run_id,
                packages_root,
                identity,
                action,
                |_| program,
            )?)
        };
        prepare().unwrap_or_else(|e: Message| Launch::Unavailable {
            message: e.english(),
        })
    };
    Ok(Site { workspace, launch })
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
    ) -> Result<Event, Message> {
        let Launch::Git { identity } = &site.launch else {
            return Err("expected Git admission".into());
        };
        if matches!(self, Self::Verify) {
            let (workspace, actual) = git.path(root, queue, action)?;
            if workspace != site.workspace || actual != *identity {
                return Err("Git workspace changed".into());
            }
        }
        if let Some(owner) = identity
            && super::receipt::identity(std::path::Path::new(&site.workspace))
                .map_err(|e| e.to_string())?
                != *owner
        {
            return Err(format!("worktree changed: {}", site.workspace).into());
        }

        let diagnostics = Diagnostics {
            source_head: (!queue.chains.is_empty()
                && matches!(
                    action.work.as_ref().unwrap().phase,
                    super::Phase::CheckTarget | super::Phase::Cleanup
                ))
            .then(|| {
                git.source_head(root, &queue.git().branch)
                    .map_err(|e| e.english())
            }),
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
                .unwrap_or_else(|e| Outcome::Failed {
                    message: e.english(),
                })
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
    ) -> Result<(), Message> {
        let site = site.clone();
        let worker = self.spawn_git(plan, action, move |git, root, queue, action| {
            let event = task.run(git, root, queue, action, &site)?;
            Ok(Poll::Ready(Box::new(event)))
        })?;
        self.worker.working = Some(worker);
        Ok(())
    }

    fn spawn_git(
        &mut self,
        plan: &Plan,
        action: &Action,
        task: impl FnOnce(&G, &str, &super::Queue, &Action) -> Result<Poll, Message> + Send + 'static,
    ) -> Result<JobHandle, Message> {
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
        let action = action.clone();
        std::thread::Builder::new()
            .spawn(move || task(&git, &root, &queue, &action))
            .map_err(Into::into)
    }
}

impl<R: Programs, G: Workspace> Recovery for Environment<R, G> {
    fn working(&self) -> bool {
        self.worker.working.is_some() || self.worker.locating.is_some()
    }

    fn reconcile(
        &mut self,
        plan: &Plan,
        action: &Action,
        site: &Site,
        retry: bool,
    ) -> Result<Option<Event>, Message> {
        if !action.assignment.git() {
            let mut result = self.processes.reconcile(action, site)?;
            if let Some(Event::Reconciled {
                outcome,
                diagnostics,
                ..
            }) = &mut result
                && let Some(tools) = runs::PreparedTools::pinned(
                    &plan.workspace,
                    &self.run_id,
                    &self.root.join("packages"),
                    &action.assignment,
                )
            {
                tools.check(outcome, diagnostics);
            }
            return Ok(result);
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
    ) -> Result<Outcome, Message> {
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
                Phase::Capture => Fact::Defect(format!("Repair it in the job worktree. {why}")),
                Phase::InspectCandidate => {
                    Fact::Conflict(format!("Fix it in the integration worktree. {why}"))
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
