use super::runs::PreparedTools;
use super::{
    Action, Diagnostics, Event, Intent, Operation, Outcome, Phase, Plan, Poll, Recovery, Runtime,
    Work,
};
use std::collections::VecDeque;

pub(crate) trait Workspace {
    fn path(&self, plan: &Plan, action: &Action) -> Result<String, String>;
    fn perform(&self, plan: &Plan, action: &Action) -> Result<Outcome, String>;
    fn recover(&self, plan: &Plan, action: &Action) -> Result<Option<Outcome>, String>;
}

pub(crate) struct Environment<R, G> {
    processes: R,
    git: G,
    ready: VecDeque<Event>,
    preparing: super::Map<PreparedTools>,
}

impl<R, G> Environment<R, G> {
    pub fn new(processes: R, git: G) -> Self {
        Self {
            processes,
            git,
            ready: VecDeque::new(),
            preparing: super::Map::new(),
        }
    }
}

pub(crate) enum Executor<'a> {
    Git,
    Command(&'a [String]),
    Operation(&'a str),
}

// The live view and dispatch must agree even when a single step switches
// between preparing a checkout, running a program and recording a snapshot.
pub(crate) fn executor<'a>(plan: &'a Plan, id: &str, phase: Option<Phase>) -> Executor<'a> {
    let Some(phase) = phase else {
        return Executor::Operation(&plan.nodes[id].uses);
    };

    let queue = plan.queue.as_ref().unwrap();
    match phase {
        Phase::Prepare | Phase::PrepareBase | Phase::PrepareResolve => Executor::Command(
            queue
                .implementation
                .as_ref()
                .unwrap()
                .prepare
                .as_ref()
                .unwrap(),
        ),
        Phase::Verify | Phase::Recheck => {
            Executor::Command(&queue.implementation.as_ref().unwrap().verify)
        }
        Phase::Resolve => Executor::Operation(queue.resolve.as_deref().unwrap()),
        Phase::Author | Phase::Execute => Executor::Operation(&plan.nodes[id].uses),
        _ => Executor::Git,
    }
}

impl<R: Runtime, G: Workspace> Runtime for Environment<R, G> {
    fn interrupted(&mut self) -> bool {
        self.processes.interrupted()
    }

    fn now(&self) -> Result<u64, String> {
        self.processes.now()
    }

    fn submit(&mut self, plan: &Plan, intent: &Intent) -> Result<(), String> {
        let Intent::Start(a) = intent else {
            return self.processes.submit(plan, intent);
        };
        let Some(w) = &a.work else {
            return self.processes.submit(plan, intent);
        };
        let path = self.git.path(plan, a)?;
        let target = executor(plan, &a.node_id, Some(w.phase));
        if matches!(target, Executor::Git) {
            let outcome = self
                .git
                .perform(plan, a)
                .unwrap_or_else(|message| Outcome::Failed { message });
            self.ready.push_back(Event::Finished {
                attempt_id: a.attempt_id.clone(),
                outcome,
                diagnostics: Diagnostics {
                    workspace: Some(path),
                    ..Default::default()
                },
            });
            return Ok(());
        }

        let mut local = plan.clone();
        local.workspace = path;
        let node = local.nodes.get_mut(&a.node_id).unwrap();
        match target {
            Executor::Operation(uses) => {
                node.uses = uses.into();
                if w.phase == Phase::Author {
                    local
                        .definitions
                        .get_mut(uses)
                        .unwrap()
                        .contract
                        .outputs
                        .clear();
                }
            }
            Executor::Command(argv) => {
                let def = local.definitions.get_mut(&node.uses).unwrap();
                def.operation = Operation::Command {
                    argv: argv.to_vec(),
                };
                def.contract.outputs.clear();
            }
            Executor::Git => unreachable!(),
        }

        self.processes.submit(&local, intent)?;
        if let Some(tools) = PreparedTools::for_action(plan, a, local.workspace) {
            self.preparing.insert(a.attempt_id.clone(), tools);
        }

        Ok(())
    }

    fn next(&mut self) -> Result<Poll, String> {
        let mut process = self.processes.next()?;
        if let Poll::Ready(event) = &mut process
            && let Event::Finished {
                attempt_id,
                outcome,
                ..
            } = event.as_mut()
            && let Some(tools) = self.preparing.remove(attempt_id)
        {
            tools.check(outcome);
        }
        if !matches!(process, Poll::Pending) {
            return Ok(process);
        }
        if let Some(event) = self.ready.pop_front() {
            return Ok(Poll::Ready(Box::new(event)));
        }
        Ok(Poll::Pending)
    }
}

impl<R: Recovery, G: Workspace> Recovery for Environment<R, G> {
    fn reconcile(&self, plan: &Plan, action: &Action) -> Result<Option<Event>, String> {
        let Some(w) = &action.work else {
            return self.processes.reconcile(plan, action);
        };
        let path = self.git.path(plan, action)?;
        if !matches!(
            executor(plan, &action.node_id, Some(w.phase)),
            Executor::Git
        ) {
            let mut local = plan.clone();
            local.workspace = path;
            let mut event = self.processes.reconcile(&local, action)?;
            if let Some(Event::Reconciled { outcome, .. }) = &mut event
                && let Some(tools) = PreparedTools::for_action(plan, action, local.workspace)
            {
                tools.check(outcome);
            }
            return Ok(event);
        }
        let outcome = self
            .git
            .recover(plan, action)?
            .unwrap_or_else(|| Outcome::Unknown {
                message: format!("unconfirmed {:?} in {path}", w.phase),
            });
        Ok(Some(Event::Reconciled {
            attempt_id: action.attempt_id.clone(),
            outcome,
            diagnostics: Diagnostics {
                workspace: Some(path),
                ..Default::default()
            },
        }))
    }
}

pub(crate) struct Inspection<'a> {
    pub queue: &'a super::Queue,
    pub job: &'a str,
    pub work: &'a Work,
}

impl Inspection<'_> {
    fn spec(&self) -> Option<&super::Edition> {
        self.queue
            .jobs
            .iter()
            .find(|j| j.job_id == self.job)?
            .spec
            .as_ref()
    }

    pub fn validate_changes(
        &self,
        before: &super::Map<String>,
        after: &super::Map<String>,
    ) -> Result<(), String> {
        let spec = self.spec().ok_or("expected assigned spec")?;
        super::specs::validate_changes(spec, before, after)
    }

    pub fn folders(&self) -> Option<[String; 2]> {
        let spec = self.spec()?;
        let dir = spec.path.rsplit_once('/').unwrap().0;
        Some([dir.into(), super::specs::archive(dir)])
    }

    pub fn validate(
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
