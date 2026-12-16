use super::runs::PreparedTools;
use super::{
    Action, Diagnostics, Event, Intent, Operation, Outcome, Phase, Plan, Poll, Recovery, Runtime,
    Work,
};
use std::collections::VecDeque;

pub(crate) trait Workspace {
    fn path(&self, plan: &Plan, action: &Action) -> String;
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

fn program(w: &Work) -> bool {
    matches!(
        w.phase,
        Phase::Prepare
            | Phase::PrepareResolve
            | Phase::PrepareBase
            | Phase::Author
            | Phase::Execute
            | Phase::Verify
            | Phase::Resolve
            | Phase::Recheck
    )
}

impl<R: Runtime, G: Workspace> Runtime for Environment<R, G> {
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
        let path = self.git.path(plan, a);
        if !program(w) {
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
        let q = plan.queue.as_ref().unwrap();
        let node = local.nodes.get_mut(&a.node_id).unwrap();
        if w.phase == Phase::Resolve {
            node.uses = q.resolve.clone().unwrap();
        }
        let def = local.definitions.get_mut(&node.uses).unwrap();
        match w.phase {
            Phase::Prepare
            | Phase::PrepareResolve
            | Phase::PrepareBase
            | Phase::Verify
            | Phase::Recheck => {
                let cfg = q.implementation.as_ref().unwrap();
                let argv = if matches!(
                    w.phase,
                    Phase::Prepare | Phase::PrepareBase | Phase::PrepareResolve
                ) {
                    cfg.prepare.clone().unwrap()
                } else {
                    cfg.verify.clone()
                };
                def.operation = Operation::Command { argv };
                def.contract.outputs.clear();
            }
            Phase::Author => {
                def.contract.outputs.clear();
            }
            _ => {}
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
        let path = self.git.path(plan, action);
        if program(w) {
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
