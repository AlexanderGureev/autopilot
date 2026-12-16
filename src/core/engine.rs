use serde::Serialize;
use serde_json::{Value, json};

#[derive(Default, Debug, PartialEq, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Mode {
    #[default]
    Running,
    Paused,
    Stopped,
    Abandon,
}

use super::model::*;
use super::ports::validate_outputs;
use super::scheduler::{Readiness, candidates, dependencies};

#[derive(Default, Debug, PartialEq, Clone, Serialize)]
pub(crate) struct State {
    pub nodes: Map<Status>,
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
    pub attempts: Map<u64>,
    sessions: Map<String>,
    retired: Map<Names>,
    pub repairs: Map<usize>,
    pub turns: Map<Turn>,
    messages: Map<String>,
    pub requests: Map<Request>,
    pub decisions: Map<Answer>,
    pub latest: Map<Action>,
    // Runtime paths are part of diagnostics and the owning request.
    #[serde(skip)]
    logs: Map<String>,
}

impl State {
    pub fn running(&self) -> impl Iterator<Item = &String> {
        self.nodes.values().filter_map(|s| match s {
            Status::Running { attempt_id } => Some(attempt_id),
            _ => None,
        })
    }

    pub fn finished(&self) -> bool {
        self.running().next().is_none()
    }

    pub fn closed(&self) -> bool {
        matches!(self.result, Status::Succeeded { .. } | Status::Cancelled)
    }

    pub fn redundant(&self, event: &Event) -> Result<bool, String> {
        match event {
            Event::Answer { request_id, answer } => {
                if let Some(previous) = self.decisions.get(request_id) {
                    if answer == previous && self.mode != Mode::Abandon {
                        return Ok(true);
                    }
                    return Err("stale_request".into());
                }
                Ok(false)
            }
            Event::Pause => Ok(self.paused() || self.closed()),
            Event::Stop => Ok(matches!(self.mode, Mode::Stopped | Mode::Abandon) || self.closed()),
            Event::Cancel | Event::Resume => Ok(self.mode == Mode::Abandon || self.closed()),
            _ => Ok(false),
        }
    }

    pub fn paused(&self) -> bool {
        self.mode != Mode::Running
    }

    pub fn result(&self) -> &Status {
        &self.result
    }

    fn material(&self, plan: &Plan, reference: &str) -> Result<Material, String> {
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
            job_id: plan.job_id.clone(),
            node_id: id.into(),
            operation: plan.nodes[id].uses.clone(),
            attempt_id: self.latest.get(id).map(|a| a.attempt_id.clone()),
            message: message.clone(),
            inputs,
            workspace: plan.workspace.clone(),
            session: self.sessions.get(id).cloned(),
            log: self.logs.get(id).cloned(),
            turn: self.turns.get(id).cloned(),
            kind,
        };
        self.requests.insert(request_id, request);
        Ok(Status::Blocked { reason: message })
    }

    fn answer(&mut self, plan: &Plan, key: &str, answer: &Answer) -> Result<(), String> {
        let request = self.requests.remove(key).ok_or("stale_request")?;
        let id = &request.node_id;

        if !matches!(self.nodes[id], Status::Blocked { .. })
            || self.decision_inputs(plan, id, &request.kind)? != request.inputs
        {
            return Err("stale_request".into());
        }

        let status = match (&request.kind, answer) {
            (RequestKind::Question, Answer::Text(text)) if !text.trim().is_empty() => {
                self.retries.remove(id);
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
            (RequestKind::Approval { retry: false, .. }, Answer::Approve) => Status::Succeeded {
                outputs: Map::from([("subject".into(), request.inputs["subject"].clone())]),
            },
            (RequestKind::Approval { .. }, Answer::Reject) => Status::Blocked {
                reason: format!("{key} rejected, resume for reconsideration"),
            },
            _ => return Err("wrong answer kind or empty answer".into()),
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
                let attempt_id = format!("{}:{id}:{attempt}", plan.job_id);
                let turn = self.turns.get(&id).cloned().unwrap_or(Turn::Initial);
                if matches!(turn, Turn::Repair { .. }) && self.charged.insert(id.clone()) {
                    *self.repairs.entry(id.clone()).or_default() += 1;
                }
                let session = self.sessions.get(&id).cloned();
                self.nodes.insert(
                    id.clone(),
                    Status::Running {
                        attempt_id: attempt_id.clone(),
                    },
                );
                let action = Action {
                    recovery: if self.recover.contains(&id) {
                        self.evidence[&id].clone()
                    } else {
                        Vec::new()
                    },
                    node_id: id,
                    attempt_id,
                    inputs,
                    session,
                    turn,
                    reason: "dependencies satisfied, selected, inputs valid, resources granted"
                        .into(),
                };
                self.latest.insert(action.node_id.clone(), action.clone());
                actions.push(Intent::Start(action));
            }
        }

        self.result = self.close(plan, None, &plan.outputs);
    }

    fn accept(
        &mut self,
        plan: &Plan,
        attempt: &str,
        outcome: &Outcome,
        diagnostics: &Diagnostics,
    ) -> Result<(), String> {
        let Some((id, _)) = self
            .nodes
            .iter_mut()
            .find(|(_, s)| matches!(s,Status::Running{attempt_id} if attempt_id==attempt))
        else {
            return Err(format!("unknown or closed attempt {attempt}"));
        };

        if let Some(log) = &diagnostics.directory {
            self.logs.insert(id.clone(), log.clone());
        }
        let id = id.clone();
        if self.withdrawn.contains(attempt) {
            self.unknown.insert(id.clone(), attempt.into());
            let status = if self.mode == Mode::Abandon {
                Status::Cancelled
            } else {
                self.retry(plan, &id, "stopped, external effects unknown")?
            };
            self.nodes.insert(id, status);
            return Ok(());
        }

        if let Some(previous) = self.sessions.get(&id)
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

        if let Some(session) = &diagnostics.session {
            let executor = |node: &str| match &plan.definitions[&plan.nodes[node].uses].operation {
                Operation::Agent { executor, .. } => Some(executor),
                _ => None,
            };

            if self.sessions.iter().any(|(other, existing)| {
                other != &id && existing == session && executor(other) == executor(&id)
            }) || executor(&id).is_some_and(|name| {
                self.retired
                    .get(name)
                    .is_some_and(|ids| ids.contains(session))
            }) {
                self.nodes.insert(
                    id,
                    Status::Failed {
                        reason: "provider reused a session from another assignment".into(),
                    },
                );
                return Ok(());
            }
            self.sessions.insert(id.clone(), session.clone());
            self.recover.remove(&id);
        }

        if matches!(self.turns.get(&id), Some(Turn::Repair { .. }))
            && !matches!(outcome, Outcome::Unstarted { .. } | Outcome::Lost { .. })
        {
            self.started.insert(id.clone());
        }

        if matches!(
            plan.definitions[&plan.nodes[&id].uses].operation,
            Operation::Agent { .. }
        ) {
            self.evidence.entry(id.clone()).or_default().push(json!({
                "attemptId":attempt,"outcome":outcome,"log":diagnostics.directory,
                "stderr":diagnostics.stderr,"artifacts":diagnostics.artifacts,"turn":self.latest[&id].turn
            }));
        }

        let next = match outcome {
            Outcome::Unstarted { message, temporary } => {
                let count = self.retries.entry(id.clone()).or_default();
                if *temporary && *count < plan.execution.max_retries {
                    *count += 1;
                    Status::Waiting
                } else {
                    if !self.started.contains(&id) && self.charged.remove(&id) {
                        *self.repairs.get_mut(&id).unwrap() -= 1;
                    }
                    Status::Failed {
                        reason: message.clone(),
                    }
                }
            }
            Outcome::Lost { message } => {
                if self.retire(plan, &id) {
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

                let check = validate_outputs(schemas, outputs).and_then(|()| {
                    for (name, schema) in schemas {
                        if schema["format"] == "artifact"
                            && !diagnostics.artifacts.contains_key(name)
                        {
                            return Err(format!("{id}.{name}: missing artifact revision"));
                        }
                    }
                    Ok(())
                });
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
                                        artifact: diagnostics.artifacts.get(name).cloned(),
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

    fn retire(&mut self, plan: &Plan, id: &str) -> bool {
        let Some(session) = self.sessions.remove(id) else {
            return false;
        };
        if let Operation::Agent { executor, .. } = &plan.definitions[&plan.nodes[id].uses].operation
        {
            self.retired
                .entry(executor.clone())
                .or_default()
                .insert(session);
        }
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

                self.reopen(plan, author);
                self.charged.remove(author);
                self.started.remove(author);
                self.retries.remove(author);
                self.turns.insert(
                    author.clone(),
                    Turn::Repair {
                        previous_outputs,
                        repair,
                    },
                );
                if self.repairs.get(author).copied().unwrap_or_default() >= review.max_repairs {
                    self.nodes.insert(
                        author.clone(),
                        Status::Failed {
                            reason: format!("maxRepairs={} exhausted", review.max_repairs),
                        },
                    );
                }

                for id in &review.repeat {
                    if let Some(parent) = &plan.nodes[id].parent
                        && review.repeat.contains(parent)
                    {
                        self.nodes.insert(id.clone(), Status::Waiting);
                    } else {
                        self.reopen(plan, id);
                    }
                    self.turns.remove(id);
                    self.requests.retain(|_, request| &request.node_id != id);
                    self.retries.remove(id);
                    self.recover.remove(id);
                    self.evidence.remove(id);

                    self.retire(plan, id);
                    self.messages.remove(id);
                }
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
        let subject = format!("{id} {}", plan.nodes[id].uses);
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
        self.mode = Mode::Running;

        for (id, status) in self.nodes.clone() {
            if matches!(
                plan.definitions[&plan.nodes[&id].uses].operation,
                Operation::Workflow { .. }
            ) || self.requests.values().any(|q| q.node_id == id)
                || self.verify.contains(&id)
            {
                continue;
            }

            let next = match status {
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
            if self.withdrawn.contains(attempt) || matches!(outcome, Outcome::Unknown { .. }) {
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

    fn cancel(&mut self, actions: &mut Vec<Intent>) {
        self.mode = Mode::Abandon;
        self.waits.clear();

        for status in self.nodes.values_mut() {
            match status {
                Status::Running { attempt_id } => actions.push(Intent::Stop {
                    attempt_id: attempt_id.clone(),
                }),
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
) -> Result<(State, Record), String> {
    let mut state = previous.clone();
    let mut actions = Vec::new();
    state.version += 1;

    if matches!(event, Event::Stop | Event::Cancel) {
        state.withdrawn.extend(previous.running().cloned());
    }

    match &event {
        Event::Begin { run_id } if state.result == Status::Waiting => {
            state.run_id = run_id.clone();
            state.nodes = plan
                .nodes
                .keys()
                .map(|id| (id.clone(), Status::Waiting))
                .collect();
        }
        _ if previous.closed() => return Err("closed run".into()),
        Event::Answer { request_id, answer } if state.mode != Mode::Abandon => {
            state.answer(plan, request_id, answer)?
        }
        Event::Pause if state.mode == Mode::Running => state.mode = Mode::Paused,
        Event::Stop if state.mode != Mode::Abandon => {
            state.mode = Mode::Stopped;
            actions.extend(state.running().map(|a| Intent::Stop {
                attempt_id: a.clone(),
            }));
        }
        Event::Resume if state.mode != Mode::Abandon => state.resume(plan)?,
        Event::Wake => {}
        Event::Reconciled {
            attempt_id,
            outcome,
            diagnostics,
        } => {
            state.reconcile(plan, attempt_id, outcome, diagnostics)?;
        }
        Event::Finished {
            attempt_id,
            outcome,
            diagnostics,
        } => {
            state.accept(plan, attempt_id, outcome, diagnostics)?;
        }
        Event::Cancel => state.cancel(&mut actions),
        _ => return Err(format!("event {event:?} not allowed in {:?}", state.result)),
    }

    if state.mode == Mode::Abandon {
        if state.finished() {
            state.result = Status::Cancelled;
        }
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
        },
    ))
}
