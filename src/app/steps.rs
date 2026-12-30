// A read model over committed records. Questions aren't actions and can
// disappear without an Answer, so retain their public fields during replay.
use crate::core::Evidence;
use crate::message::{Message, msg};
use std::collections::BTreeMap;

use super::{
    Action, Answer, Diagnostics, Event, Intent, Operation, Outcome, Phase, Plan, Question, Record,
    Session, State, Status, Turn,
};
use crate::core::RequestKind;

impl Plan {
    pub(super) fn approval_source(&self, node: &str) -> Option<&str> {
        let step = self.nodes.get(node)?;
        if matches!(self.definitions[&step.uses].operation, Operation::Approval)
            && let super::Resolved::From { from } = &step.inputs["subject"]
        {
            Some(self.origin(from).expect("validated approval"))
        } else {
            None
        }
    }
}

// The words people know the work by, shared by the screen and notifications.
// IDs stay the address in the CLI.
impl Plan {
    pub(crate) fn project(&self) -> &str {
        std::path::Path::new(&self.workspace)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&self.workspace)
    }

    pub(crate) fn task_key<'a>(&'a self, job: &'a str) -> &'a str {
        self.queue
            .as_ref()
            .and_then(|q| q.editions.get(job))
            .map_or(job, |spec| &spec.id)
    }

    // A committed notice can name work which a later plan no longer has.
    pub(crate) fn task_title<'a>(&'a self, id: &'a str) -> &'a str {
        let Some(queue) = &self.queue else {
            return &self.workflow;
        };
        let described = |workflow| {
            self.nodes
                .get(id)
                .and_then(|step| self.definitions[&step.uses].description.as_deref())
                .filter(|text| !text.trim().is_empty())
                .unwrap_or(workflow)
        };
        let Some(job) = queue.jobs.iter().find(|job| job.job_id == id) else {
            let audit = queue.audits.get(id);
            return audit.map_or(id, |audit| described(&audit.workflow));
        };
        match (queue.editions.get(id), &job.source) {
            (Some(spec), _) => spec.title().unwrap_or(&job.workflow),
            (None, Some(source)) => &source.key,
            (None, None) => described(&job.workflow),
        }
    }

    // Git checkout and cleanup are steps of the queue, named by their route.
    pub(crate) fn service(&self, id: &str) -> Option<Message> {
        let step = self.nodes.get(id)?;
        if !matches!(self.definitions[&step.uses].operation, Operation::Local) {
            return None;
        }
        match self.queue.as_ref()?.routes.get(id)?.first()? {
            Phase::Checkout => Some(msg!("Prepare")),
            Phase::GroupCheckout => Some(msg!("Prepare group")),
            Phase::Cleanup => Some(msg!("Clean up")),
            Phase::GroupRelease => Some(msg!("Release group")),
            _ => None,
        }
    }

    // The name of a step inside its own task.
    pub(crate) fn step_name(&self, id: &str) -> Message {
        self.service(id).unwrap_or_else(|| {
            id.strip_prefix(self.job(id))
                .and_then(|rest| rest.strip_prefix('/'))
                .unwrap_or(id)
                .into()
        })
    }
}

impl Question {
    pub fn outcome(&self, session: &Session) -> Message {
        match self.resolution(session) {
            None => msg!("Waiting for an answer"),
            Some((_, Some(Answer::Approve))) if self.retry => msg!("Retry approved"),
            Some((_, Some(Answer::Approve))) if self.invalidated.is_some() => {
                msg!("Approved, the consent is no longer valid")
            }
            Some((_, Some(Answer::Approve))) => msg!("Approved"),
            Some((_, Some(Answer::Reject))) => msg!("Rejected"),
            Some((_, Some(Answer::Text(_)))) => msg!("Answer accepted"),
            Some((_, None)) => msg!("Request withdrawn without an answer"),
        }
    }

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
    plan.queue.as_ref()?.generation(plan.job(id))
}

pub(crate) fn same_generation(current: Option<usize>, recorded: Option<usize>) -> bool {
    current.is_none() || recorded == current
}

#[derive(Clone, Copy)]
pub(crate) enum Source<'a> {
    Git,
    Command(&'a [String]),
    External(&'a [String]),
    Agent { agent: &'a str, executor: &'a str },
}

impl<'a> Source<'a> {
    fn issued(action: &'a Action) -> Self {
        match &action.assignment.operation {
            Operation::Local => Self::Git,
            Operation::Command { argv } => Self::Command(argv),
            Operation::External { argv, .. } => Self::External(argv),
            Operation::Agent {
                agent, executor, ..
            } => Self::Agent { agent, executor },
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
    pub fn reuse(&self) -> Option<&crate::core::Reuse> {
        self.result
            .and_then(|r| r.diagnostics.reuse.as_ref())
            .or(self.action.reuse.as_ref())
    }

    pub fn before_program(&self) -> bool {
        self.action.reuse.is_some()
            && !matches!(
                self.site.map(|s| &s.launch),
                Some(super::Launch::Program { .. })
            )
    }

    pub fn transferred(&self) -> bool {
        self.result.is_some_and(|r| r.diagnostics.transferred())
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
    pub(super) session: Option<&'a str>,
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
    pub fn question(&self, key: &str) -> Option<(&str, &Question)> {
        self.questions.iter().find_map(|(id, questions)| {
            let current = generation(&self.plan, id);
            let q = questions
                .iter()
                .find(|q| q.id == key && same_generation(current, q.generation))?;
            Some((id.as_str(), q))
        })
    }

    pub fn replacement_question(&self, key: &str) -> Option<&super::Request> {
        let (node, old) = self.question(key)?;
        old.closed?;
        self.state.requests().values().find(|q| {
            self.answerable()
                && q.node_id == node
                && q.replacement.is_none()
                && matches!(
                    q.kind,
                    RequestKind::Question | RequestKind::Approval { retry: false, .. }
                )
        })
    }

    // Read the producer's committed materials, including editions rejected
    // before any question could open. No second copy of their values.
    pub fn editions(&self, node: &str) -> Vec<&super::Material> {
        let Some(source) = self.plan.approval_source(node) else {
            return Vec::new();
        };
        let (producer, port) = source.split_once('.').unwrap();
        let mut editions = Vec::new();
        let mut current = None;
        for r in &self.history {
            if let Event::Revise { plan, .. } = &r.event {
                let next = generation(plan, node);
                if current != next {
                    editions.clear();
                    current = next;
                }
            }
            if let Some(Status::Succeeded { outputs }) = r.changes.get(producer)
                && let Some(m) = outputs.get(port)
            {
                editions.push(m);
            }
        }
        editions
    }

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

        // Changes to an answered approval have no second closure event.
        // Attach the loss to that same question at the actual return cursor.
        for id in record.changes.keys() {
            let Some(q) = self.questions.get_mut(id).and_then(|list| list.last_mut()) else {
                continue;
            };
            if q.invalidated.is_some()
                || q.retry
                || !same_generation(generation(&self.plan, id), q.generation)
            {
                continue;
            }
            let withdrawn = q.closed == Some(self.history.len())
                && !matches!(&record.event, Event::Answer{request_id,..} if request_id==&q.id);
            let lost = q.edition.is_some()
                && matches!(self.state.status(id), Some(Status::Succeeded { .. }));
            if !withdrawn && !lost {
                continue;
            }
            let mut reasons = Vec::new();
            for producer in record.changes.keys() {
                if let Some(Turn::Repair { repair, .. }) = next.turn(producer)
                    && next.turn(producer) != self.state.turn(producer)
                {
                    let checks = repair
                        .iter()
                        .map(|f| f.node_id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    reasons.push(msg!(
                        "{checks} returned {producer} for repair",
                        checks,
                        producer
                    ));
                }
            }
            // A manual snapshot returns to the owner without an author turn.
            if reasons.is_empty()
                && q.edition.is_some()
                && let Event::Finished { attempt_id, .. } | Event::Reconciled { attempt_id, .. } =
                    &record.event
            {
                reasons.push(msg!(
                    "A new check is required after {attempt_id}",
                    attempt_id
                ));
            }
            if !reasons.is_empty() {
                q.invalidated = Some((self.history.len(), Message::joined(". ", reasons)));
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
                    edition: self
                        .plan
                        .approval_source(&q.node_id)
                        .and_then(|_| q.inputs.get("subject"))
                        .map(|m| m.version),
                    invalidated: None,
                    retry: matches!(q.kind, RequestKind::Approval { retry: true, .. }),
                    opened: record.time,
                    index: self.history.len(),
                    closed: None,
                    generation: generation(&self.plan, &q.node_id),
                });
        }
    }

    pub(super) fn issues(&self) -> impl Iterator<Item = (&Plan, usize, &Action)> {
        let mut plan = &self.initial;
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

    // A switch may close several reservations in one record. The previous
    // running status identifies each of them even after the path is reused.
    pub(super) fn switched_reservations(
        &self,
        index: usize,
    ) -> impl DoubleEndedIterator<Item = &str> {
        let record = &self.history[index];
        record.changes.iter().filter_map(move |(node, status)| {
            if matches!(record.event, Event::Switch { .. })
                && matches!(status, Status::Waiting | Status::Failed { .. })
                && let Some(Status::Running { attempt_id }) = self.history[..index]
                    .iter()
                    .rev()
                    .find_map(|r| r.changes.get(node))
            {
                return Some(attempt_id.as_str());
            }
            None
        })
    }

    pub(super) fn completions(&self) -> impl DoubleEndedIterator<Item = Completion<'_>> {
        self.history
            .iter()
            .enumerate()
            .flat_map(move |(index, record)| {
                let single = match &record.event {
                    Event::Finished { attempt_id, .. } | Event::Reconciled { attempt_id, .. } => {
                        Some(attempt_id.as_str())
                    }
                    _ => None,
                };
                single
                    .into_iter()
                    .chain(self.switched_reservations(index))
                    .map(move |id| {
                        let (outcome, diagnostics) = self.state.receipt(id).unwrap();
                        Completion {
                            id,
                            session: self.state.confirmed_session(id),
                            withdrawn: self.state.withdrawn(id),
                            finished: (!matches!(record.event, Event::Reconciled { .. }))
                                .then_some(record.time),
                            record,
                            outcome,
                            diagnostics,
                        }
                    })
            })
    }

    pub fn step(&self, node: &str) -> Step<'_> {
        let current = generation(&self.plan, node);
        let questions = self
            .questions
            .get(node)
            .into_iter()
            .flatten()
            .filter(|q| same_generation(current, q.generation))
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

    pub fn current_attempts(&self) -> impl Iterator<Item = Attempt<'_>> {
        self.attempts().into_iter().filter(|a| {
            let id = &a.action.node_id;
            self.plan.nodes.contains_key(id)
                && same_generation(generation(&self.plan, id), generation(a.plan, id))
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
            if !attempt.plan.step(node).check {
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

    pub fn attempt(&self, key: &str) -> Result<Attempt<'_>, Message> {
        self.attempts()
            .into_iter()
            .find(|a| a.action.attempt_id == key)
            .ok_or_else(|| format!("unknown attempt {key}").into())
    }
}

pub(crate) fn hidden() -> Message {
    msg!("Internal agent diagnostics are hidden")
}

impl Action {
    pub(super) fn has_diagnostics(&self) -> bool {
        self.recovery.iter().any(|item| {
            matches!(
                item,
                Evidence::Attempt {
                    stderr: Some(text),
                    ..
                } if !text.is_empty()
            )
        })
    }

    pub(super) fn public_recovery(&self) -> Vec<Evidence> {
        let mut recovery = self.recovery.clone();
        hide_diagnostics(&mut recovery);
        recovery
    }
}

fn hide_diagnostics(items: &mut [Evidence]) {
    for item in items {
        if let Evidence::Attempt { stderr, .. } = item {
            *stderr = None;
        }
    }
}

pub(super) fn visible(a: &Action) -> Action {
    let mut action = a.clone();
    hide_diagnostics(&mut action.recovery);
    action
}

impl Attempt<'_> {
    pub fn hidden(&self) -> bool {
        matches!(self.source, Source::Agent { .. })
            && (self.action.has_diagnostics()
                || self.result.is_some_and(|r| {
                    !r.diagnostics.stderr.is_empty() || r.diagnostics.stderr_tail.is_some()
                }))
    }

    pub fn session<'a>(&'a self, observed: Option<&'a str>) -> Option<&'a str> {
        if let Some(result) = self.result {
            return result.session;
        }
        // A requested session is not a confirmation from the current process.
        observed.filter(|s| {
            !s.trim().is_empty() && self.action.session.as_deref().is_none_or(|id| id == *s)
        })
    }

    pub fn output_done(&self, live: bool) -> bool {
        !self.active || !live || matches!(self.source, Source::Git)
    }

    pub fn duration(&self, live: bool, now: u64) -> Option<u64> {
        self.end()
            .or_else(|| (self.active && live).then_some(now))
            .map(|end| end.saturating_sub(self.start))
    }
}
pub(crate) struct Issuance<'a> {
    pub cause: Message,
    pub(super) previous: Option<&'a Action>,
    pub(super) response: Option<(&'a Question, &'a Answer)>,
}

impl Session {
    pub fn issuance(&self, a: &Attempt) -> Issuance<'_> {
        let action = a.action;
        let node = &action.node_id;
        let plan = a.plan;

        let prior = self
            .issues()
            .take_while(|(_, _, x)| x.attempt_id != action.attempt_id)
            .filter(|(p, _, x)| {
                x.node_id == *node && same_generation(generation(plan, node), generation(p, node))
            })
            .last();
        let response = self
            .questions
            .get(node)
            .into_iter()
            .flatten()
            .rev()
            .find(|q| {
                same_generation(generation(plan, node), q.generation)
                    && q.closed.is_some_and(|index| {
                        index <= a.issued && prior.is_some_and(|(_, i, _)| i < index)
                    })
            })
            .and_then(|q| Some((q, q.resolution(self)?.1?)));

        let changed = prior.is_none_or(|(_, _, p)| p.turn != action.turn);
        let cause = match &action.turn {
            _ if matches!(
                action.retry,
                Some(crate::core::RetryOrigin::Automatic { .. })
            ) =>
            {
                msg!("automatic retry")
            }
            _ if action.retry.is_some() => msg!("retry approved by the owner"),
            _ if !action.recovery.is_empty() => msg!("session recovery"),
            Turn::Answer { .. } if changed => msg!("answer to a question"),
            Turn::Repair { .. } if changed => msg!("repair after feedback"),
            _ if prior.is_some_and(|(_, _, p)| p.inputs != action.inputs) => {
                msg!("new input version")
            }
            _ if prior.is_some_and(|(_, _, p)| {
                p.work.as_ref().map(|w| w.phase) != action.work.as_ref().map(|w| w.phase)
            }) =>
            {
                msg!("next phase")
            }
            _ if response.is_some() => msg!("owner decision"),
            _ if prior.is_some() => msg!("repeated dispatch"),
            _ => msg!("first dispatch"),
        };

        Issuance {
            cause,
            previous: prior.map(|(_, _, p)| p),
            response,
        }
    }
}
