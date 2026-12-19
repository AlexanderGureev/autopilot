// A read model over committed records. Questions aren't actions and can
// disappear without an Answer, so retain their public fields during replay.
use serde_json::{Value, json};
use std::collections::BTreeMap;

use super::{
    Action, Answer, Diagnostics, Event, Intent, Map, Operation, Outcome, Plan, Question, Record,
    Session, State, Status, Turn,
};
use crate::core::RequestKind;

impl Question {
    pub fn resolution<'a>(&self, session: &'a Session) -> Option<(u64, Option<&'a Answer>)> {
        let record = &session.history[self.closed?];
        let answer = match &record.event {
            Event::Answer { request_id, answer } if request_id == &self.id => Some(answer),
            _ => None,
        };
        Some((record.time, answer))
    }
}

pub(crate) fn generation(plan: &Plan, id: &str) -> Option<usize> {
    plan.queue
        .as_ref()?
        .jobs
        .iter()
        .find(|job| job.job_id == plan.job(id))
        .map(|job| job.generation)
}

#[derive(Clone, Copy)]
pub(crate) enum Source<'a> {
    Git,
    Command(&'a [String]),
    External(&'a [String]),
    Agent(&'a str),
}

impl<'a> Source<'a> {
    pub fn executor(self) -> Value {
        match self {
            Self::Git => json!({"kind":"git"}),
            Self::Command(argv) => json!({"kind":"command","argv":argv}),
            Self::External(argv) => json!({"kind":"external","argv":argv}),
            Self::Agent(executor) => json!({"kind":"agent","executor":executor}),
        }
    }

    fn issued(action: &'a Action) -> Self {
        match &action.assignment.operation {
            Operation::Local => Self::Git,
            Operation::Command { argv } => Self::Command(argv),
            Operation::External { argv } => Self::External(argv),
            Operation::Agent { executor, .. } => Self::Agent(executor),
            _ => unreachable!("only executable operations issue actions"),
        }
    }
}

pub(crate) struct Attempt<'a> {
    pub plan: &'a Plan,
    pub issued: usize,
    pub action: &'a Action,
    pub site: Option<&'a super::Site>,
    pub source: Source<'a>,
    pub start: u64,
    pub result: Option<Completion<'a>>,
    pub(super) confirmation: Option<Completion<'a>>,
    pub active: bool,
    pub unknown: bool,
    pub expired: bool,
    pub(super) historical: bool,
}

impl Attempt<'_> {
    pub(super) fn diagnostics(&self, result: Completion) -> Value {
        let mut data = json!(result.diagnostics);
        if matches!(self.source, Source::Agent(_)) {
            let d = data.as_object_mut().unwrap();
            d.remove("stderr");
            d.remove("stderrTail");
        }
        data
    }

    pub fn end(&self) -> Option<u64> {
        if self.active {
            None
        } else {
            self.result.and_then(|r| r.finished)
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Completion<'a> {
    pub id: &'a str,
    pub record: &'a Record,
    pub finished: Option<u64>,
    pub outcome: &'a Outcome,
    pub diagnostics: &'a Diagnostics,
    pub(super) withdrawn: bool,
}

pub(crate) struct Step<'a> {
    pub attempts: Vec<Attempt<'a>>,
    pub questions: Vec<&'a Question>,
}

impl Step<'_> {
    pub fn preferred(&self) -> Option<usize> {
        self.attempts
            .iter()
            .rposition(|a| !matches!(a.source, Source::Git))
            .or_else(|| self.attempts.len().checked_sub(1))
    }
}

impl Session {
    pub(super) fn track_questions(&mut self, next: &State, record: &Record) {
        for (id, q) in self.state.requests() {
            if self.answerable()
                && (!next.requests().contains_key(id)
                    || next.closed()
                    || next.mode() == super::Mode::Abandon)
            {
                let history = self.questions.get_mut(&q.node_id).unwrap();
                history.last_mut().unwrap().closed = Some(self.history.len());
            }
        }

        for (id, q) in next.requests() {
            if self.state.requests().contains_key(id) {
                continue;
            }
            let approval = match &q.kind {
                RequestKind::Approval {
                    subject, revision, ..
                } => Some((subject.clone(), revision.clone())),
                RequestKind::Question => None,
            };
            self.questions
                .entry(q.node_id.clone())
                .or_default()
                .push(Question {
                    id: id.clone(),
                    message: q.message.clone(),
                    attempt: q.attempt_id.clone(),
                    approval,
                    retry: matches!(q.kind, RequestKind::Approval { retry: true, .. }),
                    opened: record.time,
                    index: self.history.len(),
                    closed: None,
                    generation: generation(&self.plan, &q.node_id),
                });
        }
    }

    pub(super) fn issues(&self) -> impl Iterator<Item = (&Plan, usize, &Action)> {
        let mut plan = &self.plan;
        self.history
            .iter()
            .enumerate()
            .flat_map(move |(index, record)| {
                if let Event::Revise { plan: revision, .. } = &record.event {
                    plan = revision;
                }
                record
                    .actions
                    .iter()
                    .filter_map(move |intent| match intent {
                        Intent::Start(action) => Some((plan, index, action.as_ref())),
                        Intent::Stop { .. } => None,
                    })
            })
    }

    pub(super) fn completions(&self) -> impl DoubleEndedIterator<Item = Completion<'_>> {
        self.history
            .iter()
            .filter_map(|record| match &record.event {
                Event::Finished { attempt_id, .. } | Event::Reconciled { attempt_id, .. } => {
                    let (outcome, diagnostics) = self.state.receipt(attempt_id).unwrap();
                    Some(Completion {
                        id: attempt_id,
                        withdrawn: self.state.withdrawn(attempt_id),
                        finished: matches!(record.event, Event::Finished { .. })
                            .then_some(record.time),
                        record,
                        outcome,
                        diagnostics,
                    })
                }
                _ => None,
            })
    }

    pub fn step(&self, node: &str) -> Step<'_> {
        let current = generation(&self.plan, node);
        let questions = self
            .questions
            .get(node)
            .into_iter()
            .flatten()
            .filter(|q| q.generation == current)
            .collect();

        let attempts = self
            .current_attempts()
            .filter(|a| a.action.node_id == node)
            .collect();
        Step {
            attempts,
            questions,
        }
    }

    pub(super) fn current_attempts(&self) -> impl Iterator<Item = Attempt<'_>> {
        self.attempts().into_iter().filter(|a| {
            let id = &a.action.node_id;
            self.plan.nodes.contains_key(id) && generation(a.plan, id) == generation(&self.plan, id)
        })
    }

    pub fn attempts(&self) -> Vec<Attempt<'_>> {
        let mut issued = BTreeMap::new();
        let mut attempts = Vec::new();
        for (plan, index, action) in self.issues() {
            issued.insert(action.attempt_id.as_str(), attempts.len());
            attempts.push(Attempt {
                action,
                plan,
                issued: index,
                source: Source::issued(action),
                site: None,
                start: self.history[index].time,
                result: None,
                confirmation: None,
                historical: false,
                expired: self.state.expired(&action.attempt_id),
                active: matches!(self.state.status(&action.node_id),
                    Some(Status::Running {attempt_id}) if *attempt_id == action.attempt_id),
                unknown: self.state.unresolved(&action.node_id) == Some(&action.attempt_id),
            });
        }

        for record in &self.history {
            if let Event::Admit { attempt_id, site } = &record.event {
                attempts[issued[attempt_id.as_str()]].site = Some(site);
            }
        }
        for mut result in self.completions() {
            let attempt = &mut attempts[issued[result.id]];
            // A later reconciliation cannot extend an observed interval.
            if let Some(prior) = attempt.result {
                result.finished = prior.finished;
            } else if matches!(result.record.event, Event::Reconciled { .. }) {
                let d = result.diagnostics;
                if d.duration_ms > 0 || d.exit_code.is_some() {
                    result.finished = self
                        .admitted_at(result.id)
                        .and_then(|start| start.checked_add(d.duration_ms));
                }
            }
            attempt.result = Some(result);
        }
        // For a checked copy the verdict is validated only on confirmation.
        // Link that record back to the process that produced the response.
        let mut confirmations = BTreeMap::new();
        for attempt in attempts.iter_mut().rev() {
            let node = &attempt.action.node_id;
            attempt.historical = self
                .state
                .latest(node)
                .is_none_or(|a| a.attempt_id != attempt.action.attempt_id);
            if !attempt.plan.nodes[node].check {
                continue;
            }
            if attempt
                .action
                .work
                .as_ref()
                .is_some_and(|w| w.report.is_some())
            {
                confirmations.entry(node).or_insert(attempt.result);
            } else if !matches!(attempt.source, Source::Git) {
                attempt.confirmation = confirmations.remove(node).flatten();
                if let Some(result) = attempt.confirmation
                    && self
                        .state
                        .latest(node)
                        .is_some_and(|a| a.attempt_id == result.id)
                {
                    attempt.historical = false;
                }
            }
        }
        attempts
    }

    pub fn attempt(&self, key: &str) -> Result<Attempt<'_>, String> {
        self.attempts()
            .into_iter()
            .find(|a| a.action.attempt_id == key)
            .ok_or_else(|| format!("unknown attempt {key}"))
    }

    pub fn ports(&self, node: &str) -> (Map<String>, Map<String>) {
        let step = &self.plan.nodes[node];
        let contract = &self.plan.definitions[&step.uses].contract;
        let describe = |m: &super::Material| format!("{} · v{}", m.source, m.version);
        let inputs = contract
            .inputs
            .keys()
            .map(|name| {
                let source = match step.inputs.get(name) {
                    Some(super::Resolved::Literal { source, .. }) => format!("{source} · v0"),
                    Some(super::Resolved::From { from }) => self
                        .state
                        .material(&self.plan, from)
                        .as_ref()
                        .map(describe)
                        .unwrap_or_else(|_| from.clone()),
                    None => "—".into(),
                };
                (name.clone(), source)
            })
            .collect();
        let outputs = contract
            .outputs
            .keys()
            .map(|name| {
                let source = match self.state.status(node) {
                    Some(Status::Succeeded { outputs }) => outputs.get(name).map(describe),
                    _ => None,
                };
                (
                    name.clone(),
                    source
                        .or_else(|| step.exports.get(name).cloned())
                        .unwrap_or_else(|| "—".into()),
                )
            })
            .collect();
        (inputs, outputs)
    }
}

pub(crate) const HIDDEN: &str = "Служебная диагностика агента скрыта";

pub(super) fn redact_recovery(action: &mut Value) -> bool {
    let mut hidden = false;
    if let Some(items) = action.get_mut("recovery").and_then(Value::as_array_mut) {
        for item in items {
            if let Some(fields) = item.as_object_mut() {
                hidden |= fields.remove("stderr").is_some();
            }
        }
    }
    hidden
}

impl Attempt<'_> {
    pub fn hidden(&self) -> bool {
        matches!(self.source, Source::Agent(_))
            && (self
                .action
                .recovery
                .iter()
                .any(|r| r.get("stderr").is_some())
                || self.result.is_some_and(|r| {
                    !r.diagnostics.stderr.is_empty() || r.diagnostics.stderr_tail.is_some()
                }))
    }

    pub fn session<'a>(&'a self, observed: Option<&'a str>) -> Option<&'a str> {
        if let Some(result) = self.result {
            return result.diagnostics.session.as_deref();
        }
        observed
            .filter(|s| {
                !s.trim().is_empty() && self.action.session.as_deref().is_none_or(|id| id == *s)
            })
            .or(self.action.session.as_deref())
    }

    pub fn output_done(&self, live: bool) -> bool {
        !self.active || !live || matches!(self.source, Source::Git)
    }

    pub fn duration(&self, live: bool, now: u64) -> Option<u64> {
        self.end()
            .or_else(|| (self.active && live).then_some(now))
            .map(|end| end.saturating_sub(self.start))
    }

    pub(super) fn address(&self, live: bool, now: u64) -> Value {
        let action = self.action;
        let node = &action.node_id;
        let job = self.plan.job(node);
        let phase = action.work.as_ref().map(|w| w.phase);
        let state = if !self.active {
            "finished"
        } else if live {
            "issued"
        } else {
            "needsReconciliation"
        };
        let unknown = json!({"status":"unknown","reason":"Время окончания не подтверждено"});
        let mut data = json!({
            "jobId":job,"nodeId":node,"attemptId":action.attempt_id,
            "operation":action.assignment.uses, "executor":self.source.executor(),"state":state,"site":self.site,
            "issuedAt":self.start,
            "finishedAt":self.end().map_or_else(||if state=="issued" {json!({"status":"pending"})}else{unknown.clone()},|t|json!(t)),
            "attemptDurationMs":self.duration(live,now).map_or(unknown, |ms|json!(ms)),
        });
        if let Some(ms) = action.timeout_ms {
            data["timeoutMs"] = json!(ms);
        }
        if self.expired {
            data["stopReason"] = json!("attempt_timeout");
        } else if self.result.is_some_and(|r| r.withdrawn) {
            data["stopReason"] = json!("stopped");
        }
        if let Some(result) = self.result {
            data["programStart"] = json!(result.diagnostics.program_start);
            data["groupStopped"] = json!(result.diagnostics.group_stopped);
            data["resultKnown"] = json!(!matches!(result.outcome, Outcome::Unknown { .. }));
        }
        if self.active {
            data["observedAt"] = json!(now);
        }
        if let Some(phase) = phase {
            data["phase"] = json!(phase);
        }
        data
    }
}

pub(crate) struct Issuance<'a> {
    pub cause: &'static str,
    previous: Option<&'a Action>,
    response: Option<(&'a Question, &'a Answer)>,
}

impl Session {
    pub fn issuance(&self, a: &Attempt) -> Issuance<'_> {
        let action = a.action;
        let node = &action.node_id;
        let plan = a.plan;

        let prior = self
            .issues()
            .take_while(|(_, _, x)| x.attempt_id != action.attempt_id)
            .filter(|(p, _, x)| x.node_id == *node && generation(p, node) == generation(plan, node))
            .last();
        let response = self
            .questions
            .get(node)
            .into_iter()
            .flatten()
            .rev()
            .find(|q| {
                q.generation == generation(plan, node)
                    && q.closed.is_some_and(|index| {
                        index <= a.issued && prior.is_some_and(|(_, i, _)| i < index)
                    })
            })
            .and_then(|q| Some((q, q.resolution(self)?.1?)));

        let changed = prior.is_none_or(|(_, _, p)| p.turn != action.turn);
        let cause = match &action.turn {
            _ if response.is_some_and(|(q, _)| q.retry) => "разрешение повтора владельцем",
            _ if !action.recovery.is_empty() => "восстановление сессии",
            Turn::Answer { .. } if changed => "ответ на вопрос",
            Turn::Repair { .. } if changed => "доработка по замечаниям",
            _ if prior.is_some_and(|(_, _, p)| p.inputs != action.inputs) => "новая редакция входа",
            _ if prior.is_some_and(|(_, _, p)| {
                p.work.as_ref().map(|w| w.phase) != action.work.as_ref().map(|w| w.phase)
            }) =>
            {
                "переход к следующей фазе"
            }
            _ if response.is_some() => "решение владельца",
            _ if prior.is_some() => "повторная выдача",
            _ => "первая выдача",
        };

        Issuance {
            cause,
            previous: prior.map(|(_, _, p)| p),
            response,
        }
    }

    pub fn inspect_attempt(&self, a: &Attempt, run: &str, live: bool, now: u64) -> Value {
        let action = a.action;
        let node = &action.node_id;
        let plan = a.plan;
        let job = plan.job(node);
        let step = &plan.nodes[node];
        let mut data = a.address(live, now);
        data["durationMs"] = data
            .as_object_mut()
            .unwrap()
            .remove("attemptDurationMs")
            .unwrap();
        data["workflow"] = json!(plan.queue.as_ref().map_or(&plan.workflow, |q| {
            q.jobs
                .iter()
                .find(|j| j.job_id == job)
                .map_or_else(|| &q.audits[job].workflow, |j| &j.workflow)
        }));
        if let Some(n) = generation(plan, node) {
            data["generation"] = json!(n);
        }

        let mut needs = Map::new();
        for id in &step.needs {
            let state = self.history[..=a.issued]
                .iter()
                .rev()
                .find_map(|r| r.changes.get(id));
            needs.insert(id.clone(), json!(state));
        }
        data["needs"] = json!(needs);
        data["when"] = step.when.as_ref().map_or_else(
            || json!({"status":"notApplicable"}),
            |w| json!({"from":w.from,"eq":w.eq,"matched":true}),
        );
        data["resources"] = json!(step.resources);
        data["inputs"] = json!(action.inputs);
        if let Some(info) = self.comparison(action, false) {
            data["delivery"] = info;
        }
        data["requestedOutputs"] = json!(action.assignment.outputs);
        data["requestedSession"] = json!(action.session);
        data["turn"] = json!(action.turn);
        if let Some(w) = &action.work {
            data["work"] = json!(w);
        }
        if matches!(a.source, Source::Agent(_)) {
            data["executor"] = json!(action.assignment.operation);
        }
        if !action.recovery.is_empty() {
            data["recovery"] = json!(action.recovery);
            redact_recovery(&mut data);
        }
        if a.hidden() {
            data["notice"] = json!(HIDDEN);
        }

        let issuance = self.issuance(a);
        if let Some((q, answer)) = issuance.response {
            data["response"] = json!({"requestId":q.id,"message":q.message,"answer":answer});
            if let Some((subject, revision)) = &q.approval {
                data["response"]["subject"] = json!(subject);
                data["response"]["revision"] = json!(revision);
            }
        }

        data["reason"] = json!(format!("{} · {}", issuance.cause, action.reason));
        if let Some(p) = issuance.previous {
            data["previousAttemptId"] = json!(p.attempt_id);
            if let Some(r) = self.completions().rev().find(|r| r.id == p.attempt_id) {
                data["previousOutcome"] = json!(r.outcome);
                if let Some(state) = r.record.changes.get(node) {
                    data["previousDecision"] = json!(state);
                }
            }
        }

        if let Some((_, _, next)) = self.issues().find(|(p, i, x)| {
            *i > a.issued && x.node_id == *node && generation(p, node) == generation(plan, node)
        }) {
            data["nextAttemptId"] = json!(next.attempt_id);
        }

        let pending = if live {
            json!({"status":"pending"})
        } else {
            json!({"status":"unknown","reason":"Нужна сверка"})
        };
        let na = json!({"status":"notApplicable"});
        data["session"] = match a.source {
            Source::Agent(_) => a.session(None).map_or_else(
                || {
                    if a.active {
                        pending.clone()
                    } else {
                        json!({"status":"unknown","reason":"Нет подтверждения провайдера"})
                    }
                },
                |id| json!(id),
            ),
            _ => na.clone(),
        };
        if let Some(result) = a.result {
            data["outcome"] = json!(result.outcome);
            data["decision"] = if a.active {
                pending.clone()
            } else {
                result
                    .record
                    .changes
                    .get(node)
                    .map_or_else(|| json!({"status":"empty"}), |s| json!(s))
            };
            data["recordedAt"] = json!(result.record.time);
            data["diagnostics"] = a.diagnostics(result);
            if let Some(problem) = a.problem(None) {
                data["problem"] = problem;
            }
            data["exitCode"] = result.diagnostics.exit_code.map_or_else(
                || json!({"status":"unknown","reason":"Код выхода не получен"}),
                |code| json!(code),
            );
        } else {
            data["outcome"] = pending.clone();
            data["decision"] = pending.clone();
            data["exitCode"] = pending;
        }
        if matches!(a.source, Source::Git) {
            data["exitCode"] = na;
        }

        let attention = self.attention(live);
        let current = self.plan.nodes.contains_key(node)
            && generation(&self.plan, node) == generation(plan, node);
        let issue = attention
            .iter()
            .find(|v| current && v["nodeId"] == *node)
            .or_else(|| attention.first());
        self.advise(&mut data, run, live, issue, None);
        data
    }
}
