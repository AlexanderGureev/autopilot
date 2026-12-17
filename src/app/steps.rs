// A read model over committed records. Questions aren't actions and can
// disappear without an Answer, so retain their public fields during replay.
use std::collections::BTreeMap;

use super::{
    Action, Answer, Diagnostics, Event, Intent, Map, Operation, Outcome, Plan, Question, Record,
    Session, State, Status, work,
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
    fn issued(plan: &'a Plan, action: &Action) -> Self {
        let phase = action.work.as_ref().map(|w| w.phase);
        match work::executor(plan, &action.node_id, phase) {
            work::Executor::Git => Self::Git,
            work::Executor::Command(argv) => Self::Command(argv),
            work::Executor::Operation(uses) => match &plan.definitions[uses].operation {
                Operation::Command { argv } => Self::Command(argv),
                Operation::External { argv } => Self::External(argv),
                Operation::Agent { executor, .. } => Self::Agent(executor),
                _ => unreachable!("only executable operations issue actions"),
            },
        }
    }
}

pub(crate) struct Attempt<'a> {
    pub action: &'a Action,
    pub source: Source<'a>,
    pub start: u64,
    pub result: Option<Completion<'a>>,
    pub unknown: bool,
}

impl Attempt<'_> {
    pub fn end(&self) -> Option<u64> {
        self.result.map(|r| r.finished)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Completion<'a> {
    pub id: &'a str,
    pub record: &'a Record,
    pub finished: u64,
    pub outcome: &'a Outcome,
    pub diagnostics: &'a Diagnostics,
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
        for (id, q) in &self.state.requests {
            if !next.requests.contains_key(id) || next.closed() {
                let history = self.questions.get_mut(&q.node_id).unwrap();
                history.last_mut().unwrap().closed = Some(self.history.len());
            }
        }

        for (id, q) in &next.requests {
            if self.state.requests.contains_key(id) {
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
                    opened: record.time,
                    closed: None,
                    generation: generation(&self.plan, &q.node_id),
                });
        }
    }

    pub(super) fn issues(&self) -> impl Iterator<Item = (&Plan, u64, &Action)> {
        let mut plan = &self.plan;
        self.history.iter().flat_map(move |record| {
            if let Event::Revise { plan: revision, .. } = &record.event {
                plan = revision;
            }
            record
                .actions
                .iter()
                .filter_map(move |intent| match intent {
                    Intent::Start(action) => Some((plan, record.time, action.as_ref())),
                    Intent::Stop { .. } => None,
                })
        })
    }

    pub(super) fn completions(&self) -> impl DoubleEndedIterator<Item = Completion<'_>> {
        self.history
            .iter()
            .filter_map(|record| match &record.event {
                Event::Finished {
                    attempt_id,
                    outcome,
                    diagnostics,
                }
                | Event::Reconciled {
                    attempt_id,
                    outcome,
                    diagnostics,
                } => Some(Completion {
                    id: attempt_id,
                    finished: record.time,
                    record,
                    outcome,
                    diagnostics,
                }),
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

        let mut attempts = Vec::new();
        let mut issued = BTreeMap::new();
        for (plan, start, action) in self.issues() {
            if action.node_id != node || generation(plan, node) != current {
                continue;
            }
            issued.insert(action.attempt_id.as_str(), attempts.len());
            attempts.push(Attempt {
                action,
                source: Source::issued(plan, action),
                start,
                result: None,
                unknown: self.state.unknown.get(node) == Some(&action.attempt_id),
            });
        }

        for mut result in self.completions() {
            if let Some(&index) = issued.get(result.id) {
                // Reconciliation updates the verdict, not the execution interval.
                if let Some(end) = attempts[index].end() {
                    result.finished = end;
                }
                attempts[index].result = Some(result);
            }
        }
        Step {
            attempts,
            questions,
        }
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
                let source = match self.state.nodes.get(node) {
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
