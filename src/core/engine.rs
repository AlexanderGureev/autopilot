use serde::Serialize;
use serde_json::{Value, json};

#[derive(Default, Debug, PartialEq, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Mode {
    #[default]
    Normal,
    Paused,
    Stopped,
    Abandon,
}

use super::development::Next;
use super::model::*;
use super::ports::validate_outputs;
use super::scheduler::{Readiness, candidates, dependencies};

#[derive(Debug, PartialEq, Clone, Serialize)]
struct SessionOwner {
    provider: String,
    id: String,
}

#[derive(Default, Debug, PartialEq, Clone, Serialize)]
pub(crate) struct State {
    pub nodes: Map<Status>,
    pub work: Map<Work>,
    approvals: Map<Option<Work>>,
    reconsider: Map<Request>,
    pub obstacles: Names,
    answered: Map<Map<String>>,
    #[serde(skip)]
    workspaces: Map<String>,
    result: Status,
    pub waits: Map<String>,
    pub mode: Mode,
    pub unknown: Map<String>,
    pub verify: Names,
    pub retries: Map<usize>,
    charged: Names,
    started: Names,
    evidence: Map<Vec<Value>>,
    recover: Names,
    version: u64,
    #[serde(skip)]
    run_id: String,
    next_request: u64,
    withdrawn: Names,
    pub expired: Names,
    // Ordered reservations. Only an Admit record permits a submission.
    #[serde(skip)]
    pending: Vec<String>,
    pub replaced: Names,
    pub attempts: Map<u64>,
    sessions: Map<SessionOwner>,
    retired: Map<Names>,
    pub repairs: Map<usize>,
    pub turns: Map<Turn>,
    messages: Map<String>,
    // The check process and Git confirmation of its copy are separate
    // attempts. Keep the origin of the verdict until the edition changes.
    #[serde(skip)]
    check_attempts: Map<String>,
    pub requests: Map<Request>,
    pub decisions: Map<Answer>,
    pub latest: Map<Action>,
    // Runtime paths are part of diagnostics and the owning request.
    #[serde(skip)]
    logs: Map<String>,
}

impl Plan {
    pub fn check_begin(&self) -> Result<(), Rejection> {
        if self.queue.as_ref().is_some_and(|q| q.jobs.is_empty()) {
            return Err(Rejection::Request("empty queue, use add".into()));
        }
        Ok(())
    }
}

impl State {
    pub fn begun(&self) -> bool {
        !self.run_id.is_empty()
    }

    fn revise(&mut self, old: &Plan, plan: &Plan) -> Result<(), String> {
        let q = plan.queue.as_ref().ok_or("expected queue")?;
        let mut reset = Names::new();
        for id in &self.replaced {
            if !plan.nodes.contains_key(id)
                || q.jobs.iter().find(|j| &j.job_id == id).is_some_and(|j| {
                    old.queue
                        .as_ref()
                        .unwrap()
                        .jobs
                        .iter()
                        .any(|prior| prior.job_id == j.job_id && prior.generation != j.generation)
                })
            {
                reset.insert(id.clone());
            }
        }
        let removed: Vec<_> = self
            .nodes
            .keys()
            .filter(|id| !plan.nodes.contains_key(*id) || reset.contains(plan.job(id)))
            .cloned()
            .collect();
        for id in removed {
            if matches!(self.nodes[&id], Status::Running { .. }) {
                return Err(format!("{id}: active"));
            }
            self.clear_edition(&id);

            // An assignment ends here. Attempt numbers stay unique in this run.
            self.nodes.remove(&id);
            self.latest.remove(&id);
            self.repairs.remove(&id);
            self.replaced.remove(&id);
        }
        self.waits.clear();
        self.release();
        for id in plan.nodes.keys() {
            self.nodes.entry(id.clone()).or_default();
        }
        Ok(())
    }

    pub fn issued(&self, job: &str) -> bool {
        self.latest.contains_key(&format!("{job}/@base"))
    }

    pub fn removable(&self, job: &str) -> bool {
        let prefix = format!("{job}/");
        !matches!(self.nodes[job], Status::Succeeded { .. })
            && (self.paused()
                || matches!(
                    self.nodes[job],
                    Status::Blocked { .. } | Status::Held { .. } | Status::Failed { .. }
                ))
            && !self.nodes.iter().any(|(id, s)| {
                id.starts_with(&prefix)
                    && (matches!(s, Status::Running { .. }) || self.unknown.contains_key(id))
            })
    }

    pub fn running(&self) -> impl Iterator<Item = &String> {
        self.nodes.values().filter_map(|s| match s {
            Status::Running { attempt_id } => Some(attempt_id),
            _ => None,
        })
    }

    pub fn pending(&self, attempt: &str) -> bool {
        self.pending.iter().any(|id| id == attempt)
    }

    pub fn reservations(&self) -> impl Iterator<Item = &Action> {
        self.pending.iter().map(|attempt| {
            self.latest
                .values()
                .find(|a| &a.attempt_id == attempt)
                .unwrap()
        })
    }

    pub fn reservation(&self) -> Option<&Action> {
        self.reservations().next()
    }

    pub fn withdrawn(&self, attempt: &str) -> bool {
        self.withdrawn.contains(attempt)
    }

    pub fn finished(&self) -> bool {
        self.running().next().is_none()
    }

    pub fn closed(&self) -> bool {
        matches!(self.result, Status::Succeeded { .. } | Status::Cancelled)
    }

    pub fn redundant(&self, event: &Event) -> Result<bool, Rejection> {
        match event {
            Event::Answer { request_id, answer } => {
                if let Some(previous) = self.decisions.get(request_id) {
                    if answer == previous {
                        return Ok(true);
                    }
                    return Err(Rejection::Stale);
                }
                Ok(false)
            }
            Event::AttemptTimeout { attempt_id, .. } => {
                Ok(self.withdrawn(attempt_id) || !self.running().any(|a| a == attempt_id))
            }
            Event::Pause => Ok(self.paused() || self.closed()),
            Event::Stop => Ok(matches!(self.mode, Mode::Stopped | Mode::Abandon) || self.closed()),
            Event::Cancel | Event::Resume => Ok(self.mode == Mode::Abandon || self.closed()),
            _ => Ok(false),
        }
    }

    pub fn paused(&self) -> bool {
        self.mode != Mode::Normal
    }

    pub fn result(&self) -> &Status {
        &self.result
    }

    pub(crate) fn material(&self, plan: &Plan, reference: &str) -> Result<Material, String> {
        let (id, port) = reference.split_once('.').unwrap();

        if id == "input" {
            return Ok(Material {
                source: reference.into(),
                value: plan.inputs[port].clone(),
                attempt_id: None,
                version: 0,
                artifact: None,
            });
        }

        let status = &self.nodes[id];

        if let Status::Succeeded { outputs } = status {
            return Ok(outputs[port].clone());
        }

        Err(format!(
            "{reference} unavailable because {}",
            status.cause(id)
        ))
    }

    fn inputs(&self, plan: &Plan, id: &str) -> Result<Map<Material>, String> {
        let node = &plan.nodes[id];
        let contract = &plan.definitions[&node.uses].contract;
        let mut inputs = Map::new();

        for (port, binding) in &node.inputs {
            let material = match binding {
                Resolved::From { from } => self.material(plan, from)?,
                Resolved::Literal { value, source } => Material {
                    value: value.clone(),
                    source: source.clone(),
                    attempt_id: None,
                    version: 0,
                    artifact: None,
                },
            };

            contract.inputs[port]
                .validate(&material.value)
                .map_err(|e| format!("{id}.inputs.{port} from {}: {e}", material.source))?;
            inputs.insert(port.clone(), material);
        }

        Ok(inputs)
    }

    fn close(&self, plan: &Plan, parent: Option<&str>, exports: &Map<String>) -> Status {
        let mut failure = None;

        for (id, status) in &self.nodes {
            if plan.nodes[id].parent.as_deref() != parent {
                continue;
            }

            match status {
                Status::Waiting | Status::Running { .. } | Status::Active => return Status::Active,
                Status::Skipped { .. } | Status::Succeeded { .. } => {}
                Status::Cancelled => failure = Some(Status::Cancelled),
                Status::Blocked { reason } if !matches!(failure, Some(Status::Cancelled)) => {
                    failure = Some(Status::Blocked {
                        reason: format!("{id}: {reason}"),
                    });
                }
                Status::Held { .. } if failure.is_none() => {
                    failure = Some(Status::Held {
                        reason: status.cause(id),
                    })
                }
                Status::Failed { .. } if matches!(failure, Some(Status::Held { .. })) => {
                    failure = Some(Status::Failed {
                        reason: status.cause(id),
                    })
                }
                other if failure.is_none() => {
                    failure = Some(Status::Failed {
                        reason: other.cause(id),
                    })
                }
                _ => {}
            }
        }

        if let Some(status) = failure {
            return status;
        }

        let mut outputs = Map::new();

        for (name, reference) in exports {
            match self.material(plan, reference) {
                Ok(value) => {
                    outputs.insert(name.clone(), value);
                }
                Err(e) => {
                    return Status::Failed {
                        reason: format!("required output {name}: {e}"),
                    };
                }
            }
        }

        Status::Succeeded { outputs }
    }

    fn decision_inputs(
        &self,
        plan: &Plan,
        id: &str,
        kind: &RequestKind,
    ) -> Result<Map<Material>, String> {
        if matches!(kind, RequestKind::Approval { retry: true, .. }) {
            // Selection itself can fail. Such a retry only authorizes
            // re-selection under the same plan, never bypasses validation.
            return Ok(self
                .latest
                .get(id)
                .map(|a| a.inputs.clone())
                .unwrap_or_default());
        }
        self.inputs(plan, id)
    }

    fn ask(
        &mut self,
        plan: &Plan,
        id: &str,
        message: String,
        kind: RequestKind,
    ) -> Result<Status, String> {
        let inputs = self.decision_inputs(plan, id, &kind)?;
        self.next_request += 1;
        let request_id = format!("Q{}-{}", self.next_request, self.run_id);
        let request = Request {
            request_id: request_id.clone(),
            job_id: plan.job(id).into(),
            node_id: id.into(),
            operation: self.latest.get(id).map_or_else(
                || plan.nodes[id].uses.clone(),
                |a| a.assignment.uses.clone(),
            ),
            attempt_id: self.latest.get(id).map(|a| a.attempt_id.clone()),
            message: message.clone(),
            inputs,
            workspace: self.workspaces.get(id).unwrap_or(&plan.workspace).clone(),
            session: self
                .latest
                .get(id)
                .and_then(|a| a.assignment.provider())
                .and_then(|provider| {
                    self.sessions
                        .get(id)
                        .filter(|owner| owner.provider == provider)
                })
                .map(|s| s.id.clone()),
            log: self.logs.get(id).cloned(),
            turn: self.turns.get(id).cloned(),
            kind,
        };
        self.requests.insert(request_id, request);
        Ok(Status::Blocked { reason: message })
    }

    fn answer(&mut self, plan: &Plan, key: &str, answer: &Answer) -> Result<(), Rejection> {
        let request = self.requests.remove(key).ok_or(Rejection::Stale)?;
        let id = &request.node_id;

        if !matches!(self.nodes[id], Status::Blocked { .. })
            || self
                .decision_inputs(plan, id, &request.kind)
                .map_err(Rejection::Request)?
                != request.inputs
        {
            return Err(Rejection::Stale);
        }

        let status = match (&request.kind, answer) {
            (RequestKind::Question, Answer::Text(text)) if !text.trim().is_empty() => {
                self.retries.remove(id);
                self.answered
                    .entry(id.clone())
                    .or_default()
                    .insert(key.into(), text.clone());
                self.evidence
                    .entry(id.clone())
                    .or_default()
                    .push(json!({"question":request.message,"answer":text}));
                self.turns.insert(
                    id.clone(),
                    Turn::Answer {
                        request_id: key.into(),
                        answer: text.clone(),
                    },
                );
                Status::Waiting
            }
            (RequestKind::Approval { retry: true, .. }, Answer::Approve) => {
                if self.unknown.contains_key(id) {
                    self.verify.insert(id.clone());
                    Status::Blocked {
                        reason: "repeat approved, reconciliation required".into(),
                    }
                } else {
                    Status::Waiting
                }
            }
            (RequestKind::Approval { retry: false, .. }, Answer::Approve)
                if self.approvals.contains_key(id) =>
            {
                if let Some(work) = self.approvals.remove(id).unwrap() {
                    self.work.insert(id.clone(), work);
                    Status::Waiting
                } else {
                    self.replaced.insert(plan.job(id).into());
                    Status::Blocked {
                        reason: "assignment withdrawn, use add --replace or remove".into(),
                    }
                }
            }
            (RequestKind::Approval { .. }, Answer::Reject)
                if self
                    .approvals
                    .get(id)
                    .is_some_and(|w| w.as_ref().is_some_and(super::development::manual)) =>
            {
                self.reconsider.insert(id.clone(), request.clone());
                Status::Blocked {
                    reason: format!("{key} rejected, resume for reconsideration"),
                }
            }
            (RequestKind::Approval { .. }, Answer::Reject)
                if self.approvals.remove(id).is_some() =>
            {
                self.obstacles.insert(id.clone());
                Status::Blocked {
                    reason: format!("{key} rejected, resume to check again"),
                }
            }
            (RequestKind::Approval { retry: false, .. }, Answer::Approve) => Status::Succeeded {
                outputs: Map::from([("subject".into(), request.inputs["subject"].clone())]),
            },
            (RequestKind::Approval { .. }, Answer::Reject) => Status::Blocked {
                reason: format!("{key} rejected, resume for reconsideration"),
            },
            _ => {
                return Err(Rejection::Request(
                    "wrong answer kind or empty answer".into(),
                ));
            }
        };

        self.reopen(plan, id);
        self.nodes.insert(id.clone(), status);
        self.decisions.insert(key.into(), answer.clone());
        self.release();
        Ok(())
    }

    fn release(&mut self) {
        // A held call has not entered its children. Its inputs must be
        // selected again before any child can become ready.
        for status in self.nodes.values_mut() {
            if matches!(status, Status::Held { .. }) {
                *status = Status::Waiting;
            }
        }
    }

    fn select(&mut self, plan: &Plan, id: &str) -> Result<Option<Status>, String> {
        let node = &plan.nodes[id];

        match dependencies(node, &self.nodes) {
            Readiness::Waiting(_) => return Ok(None),
            Readiness::Held(reason) => return Ok(Some(Status::Held { reason })),
            Readiness::Skipped(reason) => return Ok(Some(Status::Skipped { reason })),
            Readiness::Ready => {}
        }

        if let Some(when) = &node.when {
            let material = self.material(plan, &when.from)?;

            if !jsonschema::ext::cmp::equal(&material.value, &when.eq) {
                return Ok(Some(Status::Skipped {
                    reason: format!("{} != {}", when.from, when.eq),
                }));
            }
        }

        if matches!(plan.definitions[&node.uses].operation, Operation::Approval) {
            let inputs = self.inputs(plan, id)?;
            let subject = &inputs["subject"];
            let attempt = subject
                .attempt_id
                .as_ref()
                .ok_or("approval requires versioned material")?;
            let revision = format!("{attempt}:{}:{}", subject.source, subject.version);
            return self
                .ask(
                    plan,
                    id,
                    inputs["question"].value.as_str().unwrap().into(),
                    RequestKind::Approval {
                        subject: format!("{id} {}", subject.source),
                        revision,
                        retry: false,
                    },
                )
                .map(Some);
        }

        if matches!(
            plan.definitions[&node.uses].operation,
            Operation::Workflow { .. }
        ) {
            self.inputs(plan, id)?;
            return Ok(Some(Status::Active));
        }

        Ok(None)
    }

    fn advance(&mut self, plan: &Plan, actions: &mut Vec<Intent>) {
        loop {
            let mut changed = false;

            for (id, node) in &plan.nodes {
                let next = match &self.nodes[id] {
                    Status::Waiting => match self.select(plan, id) {
                        Ok(Some(status)) => status,
                        Err(reason) => Status::Failed { reason },
                        Ok(None) => continue,
                    },
                    Status::Active => self.close(plan, Some(id), &node.exports),
                    _ => continue,
                };

                if self.nodes[id] != next {
                    self.nodes.insert(id.clone(), next);
                    changed = true;
                }
            }

            if changed {
                continue;
            }

            let (ready, waits) = candidates(&self.nodes, plan);
            self.waits = waits;

            if ready.is_empty() {
                break;
            }

            let ids: Vec<String> = ready.into_iter().map(str::to_owned).collect();

            for id in ids {
                let inputs = match self.inputs(plan, &id) {
                    Ok(inputs) => inputs,
                    Err(reason) => {
                        self.nodes.insert(id, Status::Failed { reason });
                        // Discard provisional reservations before choosing another candidate.
                        break;
                    }
                };

                let attempt = self.attempts.entry(id.clone()).or_default();
                *attempt += 1;
                let attempt_id = format!("{}:{id}:{attempt}", plan.job(&id));
                let turn = self.turns.get(&id).cloned().unwrap_or(Turn::Initial);
                let mut work = self.work.get(&id).cloned().or_else(|| {
                    super::development::initial(
                        plan,
                        &self.nodes,
                        &self.work,
                        &id,
                        &inputs,
                        self.attempts[&id],
                    )
                });
                if let Some(w) = &mut work {
                    if let Some(author) = super::development::author(plan, &id) {
                        w.answers = self.answered.get(author).cloned().unwrap_or_default();
                    }
                    self.work.insert(id.clone(), w.clone());
                }
                let owner = work
                    .as_ref()
                    .and_then(|w| super::development::budget(plan, &id, w))
                    .or_else(|| {
                        (matches!(turn, Turn::Repair { .. })
                            && super::development::producer(work.as_ref()))
                        .then_some(&id)
                    });
                if let Some(owner) = owner
                    && self.charged.insert(id.clone())
                {
                    *self.repairs.entry(owner.into()).or_default() += 1;
                }
                let assignment = plan.assignment(&id, work.as_ref().map(|w| w.phase));
                let provider = assignment.provider();
                let session = self
                    .sessions
                    .get(&id)
                    .filter(|s| Some(s.provider.as_str()) == provider)
                    .map(|s| s.id.clone());
                self.nodes.insert(
                    id.clone(),
                    Status::Running {
                        attempt_id: attempt_id.clone(),
                    },
                );
                let action = Action {
                    timeout_ms: if assignment.git() {
                        None
                    } else {
                        plan.nodes[&id].timeout_ms
                    },
                    job_id: plan.job(&id).into(),
                    work,
                    recovery: if provider.is_some() && self.recover.contains(&id) {
                        self.evidence[&id].clone()
                    } else {
                        Vec::new()
                    },
                    assignment,
                    node_id: id,
                    attempt_id,
                    inputs,
                    session,
                    turn,
                    reason: "dependencies satisfied, selected, inputs valid, resources granted"
                        .into(),
                };
                self.pending.push(action.attempt_id.clone());
                self.latest.insert(action.node_id.clone(), action.clone());
                actions.push(Intent::Start(Box::new(action)));
            }
        }

        self.result = self.close(plan, None, &plan.outputs);
    }

    fn refund(&mut self, plan: &Plan, id: &str) {
        if !self.started.contains(id) && self.charged.remove(id) {
            let owner = self
                .work
                .get(id)
                .and_then(|w| super::development::budget(plan, id, w))
                .unwrap_or(id);
            *self.repairs.get_mut(owner).unwrap() -= 1;
        }
    }

    fn accept(
        &mut self,
        plan: &Plan,
        attempt: &str,
        outcome: &Outcome,
        diagnostics: &Diagnostics,
    ) -> Result<(), String> {
        if self.pending(attempt) {
            return Err("attempt not admitted".into());
        }

        let Some((id, _)) = self
            .nodes
            .iter_mut()
            .find(|(_, s)| matches!(s,Status::Running{attempt_id} if attempt_id==attempt))
        else {
            return Err(format!("unknown or closed attempt {attempt}"));
        };

        if let Some(path) = &diagnostics.workspace {
            self.workspaces.insert(id.clone(), path.clone());
        }
        self.logs.remove(id);
        if let Some(log) = &diagnostics.directory {
            self.logs.insert(id.clone(), log.clone());
        }
        let id = id.clone();
        if matches!(outcome, Outcome::Unstarted { .. })
            || diagnostics.program_start == Some(ProgramStart::NotStarted)
        {
            self.refund(plan, &id);
        }

        if self.charged.contains(&id)
            && !matches!(outcome, Outcome::Unstarted { .. } | Outcome::Lost { .. })
        {
            self.started.insert(id.clone());
        }

        if self.withdrawn(attempt) && !super::development::protected(&self.latest[&id]) {
            let cause = if self.expired.contains(attempt) {
                "attempt_timeout"
            } else {
                "stopped"
            };
            let status = if self.mode == Mode::Abandon {
                if matches!(outcome, Outcome::Unknown { .. }) {
                    self.unknown.insert(id.clone(), attempt.into());
                }
                Status::Cancelled
            } else if !self.expired.contains(attempt)
                && let Outcome::Unstarted { message, .. } = outcome
            {
                Status::Blocked {
                    reason: message.clone(),
                }
            } else if let Outcome::Unstarted { message, .. } | Outcome::Failed { message } = outcome
            {
                Status::Failed {
                    reason: format!("{cause}: {message}"),
                }
            } else {
                self.unknown.insert(id.clone(), attempt.into());
                self.retry(plan, &id, &format!("{cause}, external effects unknown"))?
            };
            self.nodes.insert(id, status);
            return Ok(());
        }

        if let Some(previous) = &self.latest[&id].session
            && diagnostics.session.as_ref().is_some_and(|s| s != previous)
        {
            self.nodes.insert(
                id,
                Status::Failed {
                    reason: "provider session mismatch".into(),
                },
            );
            return Ok(());
        }

        let provider = self.latest[&id].assignment.provider();
        if let (Some(session), Some(provider)) = (&diagnostics.session, provider) {
            if self.sessions.iter().any(|(other, existing)| {
                other != &id && existing.id == *session && existing.provider == provider
            }) || self
                .retired
                .get(provider)
                .is_some_and(|ids| ids.contains(session))
            {
                self.nodes.insert(
                    id,
                    Status::Failed {
                        reason: "provider reused a session from another assignment".into(),
                    },
                );
                return Ok(());
            }
            self.sessions.insert(
                id.clone(),
                SessionOwner {
                    provider: provider.into(),
                    id: session.clone(),
                },
            );
            self.recover.remove(&id);
        }

        if provider.is_some() {
            self.evidence.entry(id.clone()).or_default().push(json!({
                "attemptId":attempt,"outcome":outcome,"log":diagnostics.directory,
                "stderr":diagnostics.stderr,"artifacts":diagnostics.artifacts,"turn":self.latest[&id].turn
            }));
        }

        if plan.nodes[&id].check && super::development::producer(self.latest[&id].work.as_ref()) {
            self.check_attempts.insert(id.clone(), attempt.into());
        }

        let action = &self.latest[&id];
        if let Outcome::Completed { outputs, .. } = outcome
            && let Err(reason) =
                validate_outputs(&action.assignment.outputs, outputs, &diagnostics.artifacts)
        {
            let status = if self.mode == Mode::Abandon {
                Status::Cancelled
            } else {
                Status::Failed { reason }
            };
            self.nodes.insert(id, status);
            return Ok(());
        }

        let next = super::development::transition(plan, action, outcome, diagnostics);
        let Next::Finish(outcome) = next else {
            if self.mode == Mode::Abandon {
                self.nodes.insert(id, Status::Cancelled);
                return Ok(());
            }
            return self.progress(plan, &id, next);
        };
        let next = match &outcome {
            Outcome::Fact { .. } => return Err("unexpected process fact".into()),
            Outcome::Unstarted { message, temporary } => {
                let count = self.retries.entry(id.clone()).or_default();
                if *temporary && *count < plan.execution.max_retries {
                    *count += 1;
                    Status::Waiting
                } else {
                    Status::Failed {
                        reason: message.clone(),
                    }
                }
            }
            Outcome::Lost { message } => {
                if self.retire(&id) {
                    self.recover.insert(id.clone());
                    Status::Waiting
                } else {
                    Status::Failed {
                        reason: message.clone(),
                    }
                }
            }
            Outcome::Unknown { message } => {
                self.unknown.insert(id.clone(), attempt.into());
                self.retry(plan, &id, message)?
            }
            Outcome::Cancelled => Status::Cancelled,
            Outcome::Blocked { message } => {
                self.ask(plan, &id, message.clone(), RequestKind::Question)?
            }
            Outcome::Failed { message } => Status::Failed {
                reason: message.clone(),
            },
            Outcome::Completed { outputs, message } => {
                self.messages.insert(id.clone(), message.clone());
                let schemas = &plan.definitions[&plan.nodes[&id].uses].contract.outputs;

                let artifacts = self.latest[&id]
                    .work
                    .as_ref()
                    .and_then(|w| w.report.as_ref())
                    .map_or(&diagnostics.artifacts, |report| &report.artifacts);
                // Reports were validated on receipt. Check logical outputs
                // assembled by the engine when they differ from the action.
                let check = if action.assignment.outputs != *schemas
                    && action.work.as_ref().is_some_and(|w| w.report.is_none())
                {
                    validate_outputs(schemas, outputs, artifacts)
                } else {
                    Ok(())
                };
                match check {
                    Err(reason) => Status::Failed { reason },
                    Ok(()) => Status::Succeeded {
                        outputs: outputs
                            .iter()
                            .map(|(name, value)| {
                                (
                                    name.clone(),
                                    Material {
                                        value: value.clone(),
                                        source: format!("{id}.{name}"),
                                        attempt_id: Some(attempt.into()),
                                        version: self.version,
                                        artifact: artifacts.get(name).cloned(),
                                    },
                                )
                            })
                            .collect(),
                    },
                }
            }
        };

        let next = if self.mode == Mode::Abandon && !matches!(next, Status::Succeeded { .. }) {
            Status::Cancelled
        } else {
            next
        };
        self.nodes.insert(id, next);
        Ok(())
    }

    // Drop decisions tied to the old edition, retaining the assignment's
    // attempt sequence, repair budget and historical diagnostics.
    fn clear_edition(&mut self, id: &str) {
        self.retire(id);
        self.requests.retain(|_, request| request.node_id != id);
        self.answered.remove(id);
        self.approvals.remove(id);
        self.obstacles.remove(id);
        self.reconsider.remove(id);
        self.verify.remove(id);
        self.unknown.remove(id);

        self.work.remove(id);
        self.workspaces.remove(id);
        self.logs.remove(id);
        self.turns.remove(id);
        self.retries.remove(id);
        self.recover.remove(id);
        self.evidence.remove(id);
        self.messages.remove(id);
        self.check_attempts.remove(id);
        self.charged.remove(id);
        self.started.remove(id);
    }

    fn repeat(&mut self, plan: &Plan, nodes: &Names) {
        for id in nodes {
            self.clear_edition(id);
            if plan.nodes[id]
                .parent
                .as_ref()
                .is_some_and(|p| nodes.contains(p))
            {
                self.nodes.insert(id.clone(), Status::Waiting);
            } else {
                self.reopen(plan, id);
            }
        }
    }

    fn invalidate(&mut self, plan: &Plan, root: &str, keep_root: bool) {
        let mut repeat = plan.affected(root, true);
        repeat.retain(|id| plan.job(id) == plan.job(root));
        if keep_root {
            repeat.remove(root);
        }

        self.repeat(plan, &repeat);
        self.release();
    }

    fn repair(
        &mut self,
        plan: &Plan,
        id: &str,
        previous_outputs: Map<Material>,
        repair: Vec<Feedback>,
    ) {
        self.reopen(plan, id);
        self.work.remove(id);
        self.charged.remove(id);
        self.started.remove(id);
        self.retries.remove(id);
        self.turns.insert(
            id.into(),
            Turn::Repair {
                previous_outputs,
                repair,
            },
        );
        self.limit(plan, id, id);
    }

    fn limit(&mut self, plan: &Plan, id: &str, owner: &str) {
        let max = plan.nodes[owner].max_repairs;
        if self.repairs.get(owner).copied().unwrap_or_default() >= max {
            let cause = if id == owner {
                let Turn::Repair {
                    repair,
                    previous_outputs,
                } = &self.turns[id]
                else {
                    unreachable!("repair turn is recorded before checking its budget")
                };
                repair
                    .iter()
                    .map(|f| {
                        let version = previous_outputs
                            .get(&f.output)
                            .map_or(String::new(), |m| format!(" v{}", m.version));
                        let verdict = if plan.nodes[&f.node_id].check {
                            " accepted=false"
                        } else {
                            ""
                        };
                        let attempt = self
                            .check_attempts
                            .get(&f.node_id)
                            .unwrap_or(&self.latest[&f.node_id].attempt_id);
                        let message = f.message.lines().next().unwrap_or_default();

                        format!(
                            "{attempt}{verdict} · {}.{}{version} · {message}",
                            f.attempt_id, f.output
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" · ")
            } else {
                let detail = self.work[id].detail.lines().next().unwrap_or_default();
                format!("{} · {detail}", self.latest[id].attempt_id)
            };

            self.nodes.insert(
                id.into(),
                Status::Failed {
                    reason: format!("{cause} · maxRepairs={max} exhausted"),
                },
            );
        }
    }

    fn progress(&mut self, plan: &Plan, id: &str, next: Next) -> Result<(), String> {
        self.nodes.insert(id.into(), Status::Waiting);
        match next {
            Next::Continue(work) => {
                self.work.insert(id.into(), work);
            }
            Next::Wait(reason) => {
                self.obstacles.insert(id.into());
                self.nodes.insert(id.into(), Status::Blocked { reason });
            }
            Next::Approval {
                subject,
                revision,
                message,
                approved,
            } => {
                let status = self.ask(
                    plan,
                    id,
                    message,
                    RequestKind::Approval {
                        subject,
                        revision,
                        retry: false,
                    },
                )?;
                self.approvals.insert(id.into(), approved);
                self.nodes.insert(id.into(), status);
            }
            Next::Invalidate(root) => self.invalidate(plan, &root, false),
            Next::Repair(author, message) => {
                let prior = match &self.nodes[&author] {
                    Status::Succeeded { outputs } => outputs.clone(),
                    _ => Map::new(),
                };
                let feedback = Feedback {
                    attempt_id: self.latest[&author].attempt_id.clone(),
                    output: plan.definitions[&plan.nodes[&author].uses]
                        .contract
                        .outputs
                        .keys()
                        .next()
                        .unwrap()
                        .clone(),
                    node_id: id.into(),
                    message,
                };
                self.invalidate(plan, &author, true);
                self.repair(plan, &author, prior, vec![feedback]);
            }
            Next::Resolve(work, owner) => {
                self.work.insert(id.into(), work);
                self.started.remove(id);
                self.charged.remove(id);
                self.limit(plan, id, &owner);
            }
            Next::Finish(_) => unreachable!(),
        }
        Ok(())
    }

    fn retire(&mut self, id: &str) -> bool {
        let Some(session) = self.sessions.remove(id) else {
            return false;
        };
        self.retired
            .entry(session.provider)
            .or_default()
            .insert(session.id);
        true
    }

    fn reopen(&mut self, plan: &Plan, id: &str) {
        self.nodes.insert(id.into(), Status::Waiting);
        let mut parent = plan.nodes[id].parent.as_ref();
        while let Some(p) = parent {
            self.nodes.insert(p.clone(), Status::Active);
            parent = plan.nodes[p].parent.as_ref();
        }
    }

    fn reviews(&mut self, plan: &Plan) {
        for (author, review) in &plan.reviews {
            let Status::Succeeded { outputs } = &self.nodes[author] else {
                continue;
            };
            let previous_outputs = outputs.clone();

            for group in &review.groups {
                let mut repair = Vec::new();

                if !group
                    .keys()
                    .all(|id| matches!(self.nodes[id], Status::Succeeded { .. }))
                {
                    break;
                }

                for (check, output) in group {
                    let Status::Succeeded { outputs } = &self.nodes[check] else {
                        unreachable!()
                    };
                    if outputs["accepted"].value == false {
                        repair.push(Feedback {
                            attempt_id: previous_outputs[output].attempt_id.clone().unwrap(),
                            output: output.clone(),
                            node_id: check.clone(),
                            message: self.messages[check].clone(),
                        });
                    }
                }

                if repair.is_empty() {
                    continue;
                }

                self.repair(plan, author, previous_outputs, repair);

                self.repeat(plan, &review.repeat);
                break;
            }
        }
    }

    fn retry(&mut self, plan: &Plan, id: &str, reason: &str) -> Result<Status, String> {
        let revision = match self.turns.get(id) {
            Some(Turn::Repair { repair, .. }) => {
                format!("{} repair {}", repair[0].attempt_id, self.version)
            }
            _ => format!(
                "{}:{}",
                self.latest.get(id).map_or(id, |a| a.attempt_id.as_str()),
                self.version
            ),
        };
        let operation = self
            .latest
            .get(id)
            .map_or(&plan.nodes[id].uses, |a| &a.assignment.uses);
        let subject = format!("{id} {operation}");
        self.ask(
            plan,
            id,
            format!("{reason}\nРазрешить один повтор {subject}? Возможен повтор внешнего эффекта."),
            RequestKind::Approval {
                subject,
                revision,
                retry: true,
            },
        )
    }

    fn resume(&mut self, plan: &Plan) -> Result<(), String> {
        self.mode = Mode::Normal;

        for (id, status) in self.nodes.clone() {
            if plan.is_call(&id)
                || self.requests.values().any(|q| q.node_id == id)
                || self.verify.contains(&id)
            {
                continue;
            }

            if self.replaced.contains(plan.job(&id)) {
                continue;
            }
            let next = match status {
                Status::Blocked { .. } if self.reconsider.contains_key(&id) => {
                    let r = self.reconsider.remove(&id).unwrap();
                    self.ask(plan, &id, r.message, r.kind)?
                }
                Status::Blocked { .. } if self.obstacles.remove(&id) => Status::Waiting,
                Status::Blocked { .. }
                    if matches!(
                        plan.definitions[&plan.nodes[&id].uses].operation,
                        Operation::Approval
                    ) =>
                {
                    Status::Waiting
                }
                Status::Failed { reason } | Status::Blocked { reason } => {
                    self.retry(plan, &id, &reason)?
                }
                _ => continue,
            };
            self.reopen(plan, &id);
            self.nodes.insert(id, next);
        }

        self.release();
        Ok(())
    }

    fn reconcile(
        &mut self,
        plan: &Plan,
        attempt: &str,
        outcome: &Outcome,
        diagnostics: &Diagnostics,
    ) -> Result<(), String> {
        if self.pending(attempt) {
            if !matches!(outcome, Outcome::Unstarted { .. }) {
                return Err("expected an unstarted reservation".into());
            }
            let id = self
                .latest
                .values()
                .find(|a| a.attempt_id == attempt)
                .ok_or("missing reservation")?
                .node_id
                .clone();
            self.refund(plan, &id);
            self.withdrawn.insert(attempt.into());
            self.pending.retain(|a| a != attempt);
            let status = if self.mode == Mode::Abandon {
                Status::Cancelled
            } else {
                Status::Waiting
            };
            self.nodes.insert(id, status);
            return Ok(());
        }

        if let Some(id) = self
            .unknown
            .iter()
            .find_map(|(id, a)| (a == attempt).then(|| id.clone()))
        {
            if !self.verify.remove(&id) {
                return Err("unexpected verification".into());
            }
            self.unknown.remove(&id);
            self.reopen(plan, &id);
            self.release();
            if self.withdrawn(attempt) || matches!(outcome, Outcome::Unknown { .. }) {
                return Ok(());
            }
            self.nodes.insert(
                id,
                Status::Running {
                    attempt_id: attempt.into(),
                },
            );
        }

        self.accept(plan, attempt, outcome, diagnostics)
    }

    fn cancel(&mut self) {
        self.mode = Mode::Abandon;
        self.waits.clear();

        for status in self.nodes.values_mut() {
            match status {
                Status::Waiting | Status::Active => *status = Status::Cancelled,
                _ => {}
            }
        }
    }
}

pub(crate) fn decide(
    plan: &Plan,
    previous: &State,
    time: u64,
    event: Event,
) -> Result<(State, Record), Rejection> {
    let mut state = previous.clone();
    let mut actions = Vec::new();
    state.version += 1;

    if matches!(event, Event::Stop | Event::Cancel) {
        for attempt in previous.running() {
            if state.withdrawn.insert(attempt.clone()) && !previous.pending(attempt) {
                actions.push(Intent::Stop {
                    attempt_id: attempt.clone(),
                });
            }
        }
    }

    match &event {
        Event::Begin { run_id } if state.result == Status::Waiting => {
            plan.check_begin()?;
            state.run_id = run_id.clone();
            state.nodes = plan
                .nodes
                .keys()
                .map(|id| (id.clone(), Status::Waiting))
                .collect();
        }
        Event::Answer { .. } if previous.closed() || state.mode == Mode::Abandon => {
            return Err(Rejection::Stale);
        }
        _ if previous.closed() => return Err(Rejection::Request("closed run".into())),
        Event::Revise {
            revision,
            plan: new,
        } if *revision as u64 == previous.version => {
            state.revise(plan, new).map_err(Rejection::Request)?;
        }
        Event::Revise { .. } => return Err(Rejection::Conflict),
        Event::Cancel if plan.queue.is_some() || previous.begun() => state.cancel(),
        _ if !previous.begun() => {
            return Err(Rejection::Request("queue has not started, use run".into()));
        }
        Event::Answer { request_id, answer } if state.mode != Mode::Abandon => {
            state.answer(plan, request_id, answer)?
        }
        Event::AttemptTimeout {
            attempt_id,
            elapsed_ms,
        } if !state.pending(attempt_id)
            && !state.withdrawn(attempt_id)
            && state.running().any(|a| a == attempt_id)
            && state.latest.values().any(|a| {
                a.attempt_id == *attempt_id
                    && a.timeout_ms.is_some_and(|limit| *elapsed_ms >= limit)
            }) =>
        {
            state.expired.insert(attempt_id.clone());
            state.withdrawn.insert(attempt_id.clone());
            actions.push(Intent::Stop {
                attempt_id: attempt_id.clone(),
            });
        }
        Event::Pause if state.mode == Mode::Normal => state.mode = Mode::Paused,
        Event::Stop if state.mode != Mode::Abandon => {
            state.mode = Mode::Stopped;
        }
        Event::Admit { attempt_id, site }
            if state.mode == Mode::Normal
                && !state.withdrawn(attempt_id)
                && state.pending(attempt_id) =>
        {
            let action = state
                .reservations()
                .find(|a| a.attempt_id == *attempt_id)
                .unwrap();
            if site.workspace.is_empty()
                || action.assignment.git() != matches!(site.launch, Launch::Git { .. })
                || action.work.is_none() && site.workspace != plan.workspace
            {
                return Err(Rejection::Request("invalid execution site".into()));
            }
            state.pending.retain(|id| id != attempt_id);
        }
        Event::Resume if state.mode != Mode::Abandon => {
            state.resume(plan).map_err(Rejection::Request)?
        }
        Event::Wake | Event::Activity => {}
        Event::Reconciled {
            attempt_id,
            outcome,
            diagnostics,
        } => {
            state
                .reconcile(plan, attempt_id, outcome, diagnostics)
                .map_err(Rejection::Request)?;
        }
        Event::Finished {
            attempt_id,
            outcome,
            diagnostics,
        } => {
            state
                .accept(plan, attempt_id, outcome, diagnostics)
                .map_err(Rejection::Request)?;
        }
        _ => {
            return Err(Rejection::Request(
                "Переход недоступен в текущем состоянии".into(),
            ));
        }
    }

    let plan = match &event {
        Event::Revise { plan, .. } => plan.as_ref(),
        _ => plan,
    };
    if state.mode == Mode::Abandon {
        if state.finished() {
            state.result = Status::Cancelled;
        }
    } else if !state.begun() {
        state.result = Status::Waiting;
    } else {
        state.reviews(plan);
        if !state.paused()
            && matches!(
                event,
                Event::Begin { .. } | Event::Finished { .. } | Event::Wake
            )
        {
            state.advance(plan, &mut actions);
        } else {
            state.result = state.close(plan, None, &plan.outputs);
        }
    }

    let changes = state
        .nodes
        .iter()
        .filter(|(id, s)| previous.nodes.get(*id) != Some(s))
        .map(|(id, s)| (id.clone(), s.clone()))
        .collect();

    Ok((
        state,
        Record {
            time,
            event,
            changes,
            actions,
            notifications: Vec::new(),
        },
    ))
}
