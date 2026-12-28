use std::collections::VecDeque;

use super::{
    Map, Outcome, Status,
    activity::{Line, Observed},
    inspection::DiagnosticView,
};
use crate::core::Notice;
use crate::message::Message;
use schemars::JsonSchema;
use serde::Serialize;

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum Entry {
    Record(Box<EventView>),
    Activity(Box<Line>),
}
#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum PublicEvent {
    Full(Event),
    Result {
        #[serde(rename = "type")]
        kind: String,
        #[serde(rename = "attemptId")]
        attempt_id: String,
        outcome: Outcome,
        diagnostics: DiagnosticView,
    },
}
#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EventView {
    pub cursor: usize,
    pub time: u64,
    pub event: PublicEvent,
    pub changes: Map<Status>,
    #[serde(skip)]
    pub editions: Vec<String>,
    pub actions: Vec<Intent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notifications: Option<Vec<Notice>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<Message>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result_known: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_read: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub questions: Option<Vec<QuestionEvent>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<Message>,
}

#[derive(Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct QuestionEvent {
    pub node_id: String,
    pub request_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt_id: Option<String>,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<Message>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}

use super::activity::{Open, Output, Range, Shown, Tail};
use super::steps::{Attempt, Source, visible};
use super::{Event, Intent, Record, Session};

pub(crate) struct Timeline<'a> {
    pub run: &'a str,
    pub live: bool,
    pub open: Open,
}

struct Stream<'a> {
    attempt: Attempt<'a>,
    output: Output,
    pending: VecDeque<Line>,
    prior: u64,
}

impl<'a> Stream<'a> {
    fn new(attempt: Attempt<'a>, timeline: &Timeline, range: Range) -> Self {
        let output = Output::new(timeline.run, &attempt, range, timeline.open);
        let mut stream = Self {
            prior: attempt.start,
            attempt,
            output,
            pending: VecDeque::new(),
        };

        // Freeze the boundary of live files before any potentially slow write.
        if stream.attempt.active {
            stream.pending = stream.output.batch(&stream.attempt, timeline.live);
        }
        stream
    }

    fn fill(&mut self, live: bool) {
        while self.pending.is_empty() && self.output.more {
            self.pending = self.output.batch(&self.attempt, live);
        }
    }

    fn pop(&mut self, bound: u64) -> Line {
        let mut v = self.pending.pop_front().unwrap();
        if let Some(time) = v.time.as_ref().and_then(Observed::get).copied() {
            if time < self.prior || time > bound {
                v.clock_skew = Some(true);
            }
            self.prior = self.prior.max(time);
        } else if v.kind != "notice" {
            v.order = Some("unknown".into());
        }
        v
    }
}

fn result(record: &Record) -> Option<&str> {
    match &record.event {
        Event::Finished { attempt_id, .. } | Event::Reconciled { attempt_id, .. } => {
            Some(attempt_id)
        }
        _ => None,
    }
}

fn matches_attempt(record: &Record, key: &str, questions: &[QuestionEvent]) -> bool {
    matches!(&record.event, Event::Admit {attempt_id, ..} | Event::Retry {attempt_id, ..} | Event::AttemptTimeout{attempt_id,..} if attempt_id == key)
        || result(record) == Some(key)
        || questions
            .iter()
            .any(|q| q.attempt_id.as_deref() == Some(key))
        || record.actions.iter().any(|intent| match intent {
            Intent::Start(a) => a.attempt_id == key,
            Intent::Stop { attempt_id } => attempt_id == key,
        })
}

#[derive(Clone, Default)]
struct QuestionChanges {
    events: Vec<QuestionEvent>,
    reasons: Vec<Message>,
}

impl Session {
    fn question_events(&self) -> Vec<QuestionChanges> {
        let mut changes = vec![QuestionChanges::default(); self.history.len()];
        for (node, questions) in &self.questions {
            for q in questions {
                if let Some((index, why)) = &q.invalidated {
                    changes[*index].reasons.push(Message::joined(
                        " · ",
                        [
                            node.as_str().into(),
                            q.id.as_str().into(),
                            q.outcome(self),
                            why.clone(),
                        ],
                    ));
                }
                let mut address = QuestionEvent {
                    node_id: node.clone(),
                    request_id: q.id.clone(),
                    attempt_id: q.attempt.clone(),
                    status: "opened".into(),
                    message: None,
                    subject: None,
                    revision: None,
                };
                if let Some(i) = q.closed {
                    changes[i].events.push(QuestionEvent {
                        status: if q.resolution(self).is_some_and(|(_, a)| a.is_some()) {
                            "answered"
                        } else {
                            "withdrawn"
                        }
                        .into(),
                        ..address.clone()
                    });
                }
                address.message = Some(q.message.clone());
                if let Some((subject, revision)) = &q.approval {
                    address.subject = Some(subject.clone());
                    address.revision = Some(revision.clone());
                }
                changes[q.index].events.push(address);
            }
        }
        changes
    }

    pub fn logs(&self, name: &str, limit: usize, timeline: Timeline) -> Result<Vec<Line>, Message> {
        let attempts = self.attempts();
        let (job, ids) = match self.selection(name) {
            Ok(selection) => selection,
            // A revision may have removed the original job or step.
            Err(_)
                if attempts
                    .iter()
                    .any(|a| a.plan.job(&a.action.node_id) == name) =>
            {
                (name.into(), super::Names::new())
            }
            Err(_) if attempts.iter().any(|a| a.action.node_id == name) => (
                self.plan.job(name).into(),
                super::Names::from([name.into()]),
            ),
            Err(e) => return Err(e),
        };

        let mut logs = super::Map::new();
        let mut streams = Vec::new();
        for attempt in attempts {
            let node = &attempt.action.node_id;
            let selected = if name == job {
                job == self.plan.job_id || attempt.plan.job(node) == job
            } else {
                ids.contains(node)
            };
            if selected {
                let directory = attempt
                    .result
                    .and_then(|r| r.diagnostics.directory.as_deref());
                logs.insert(
                    attempt.action.attempt_id.clone(),
                    (directory, attempt.rejection(), Shown::default()),
                );
                streams.push(Stream::new(attempt, &timeline, Range::Tail(limit)));
            }
        }

        let mut tail = Tail::new(limit);
        let mut collect = |row| {
            tail.push(row);
            true
        };
        for (index, record) in self.history.iter().enumerate() {
            drain(
                &mut streams,
                index,
                record.time,
                result(record),
                timeline.live,
                &mut collect,
            );
        }
        drain(
            &mut streams,
            self.history.len(),
            u64::MAX,
            None,
            timeline.live,
            &mut collect,
        );

        let mut rows = tail.rows();
        let mut git = Vec::new();
        rows.retain_mut(|row| {
            let id = row.attempt_id.as_str();
            if row.source.as_deref() == Some("git") {
                git.push(id.to_owned());
                if git.len() > 1 {
                    return false;
                }
            }
            let (directory, rejection, shown) = logs.get_mut(id).unwrap();
            shown.present(row, *rejection);
            row.directory = directory.map(str::to_owned);
            true
        });
        if git.len() > 1 {
            let note = rows
                .iter_mut()
                .find(|v| v.source.as_deref() == Some("git"))
                .unwrap();
            note.attempt_ids = Some(git);
        }
        Ok(rows)
    }

    pub fn events(
        &self,
        filter: Option<&str>,
        since: usize,
        timeline: Option<Timeline>,
        mut emit: impl FnMut(Entry) -> bool,
    ) {
        let mut questions = self.question_events();
        let subjects = |plan: &super::Plan| {
            plan.nodes
                .keys()
                .filter_map(|node| plan.approval_source(node).map(str::to_owned))
                .collect::<super::Names>()
        };
        let mut sources = subjects(&self.plan);
        let run = self.history.iter().find_map(|r| match &r.event {
            Event::Begin { run_id } => Some(run_id),
            _ => None,
        });
        let mut streams = Vec::new();
        let mut agents = super::Names::new();
        if let Some(t) = &timeline {
            for attempt in self.attempts() {
                let id = &attempt.action.attempt_id;
                if matches!(attempt.source, Source::Agent { .. }) {
                    agents.insert(id.clone());
                }
                if filter.is_some_and(|key| key != id)
                    || matches!(attempt.source, Source::Git)
                    || attempt.transferred()
                {
                    continue;
                }
                streams.push(Stream::new(attempt, t, Range::All));
            }
        }

        for (index, r) in self.history.iter().enumerate() {
            if let Event::Revise { plan, .. } = &r.event {
                sources = subjects(plan);
            }
            if index < since {
                continue;
            }
            let q = &mut questions[index];
            if filter.is_some_and(|key| {
                !matches_attempt(r, key, &q.events)
                    && !self.switched_reservations(index).any(|id| id == key)
            }) {
                continue;
            }
            if let Some(t) = &timeline
                && !drain(
                    &mut streams,
                    index,
                    r.time,
                    result(r),
                    t.live,
                    &mut |line| emit(Entry::Activity(Box::new(line))),
                )
            {
                return;
            }
            let mut hidden = false;
            let stop = result(r).filter(|id| self.state.expired(id));
            let mut result_known = None;
            let event = match &r.event {
                Event::Finished {
                    attempt_id,
                    outcome,
                    diagnostics,
                }
                | Event::Reconciled {
                    attempt_id,
                    outcome,
                    diagnostics,
                } => {
                    result_known = stop.map(|_| !matches!(outcome, Outcome::Unknown { .. }));
                    if timeline.is_some() || diagnostics.transferred() {
                        hidden = agents.contains(attempt_id)
                            && (!diagnostics.stderr.is_empty()
                                || diagnostics.stderr_tail.is_some());
                        PublicEvent::Result {
                            kind: if matches!(r.event, Event::Finished { .. }) {
                                "finished"
                            } else {
                                "reconciled"
                            }
                            .into(),
                            attempt_id: attempt_id.clone(),
                            outcome: outcome.clone(),
                            diagnostics: DiagnosticView::new(diagnostics, false, false),
                        }
                    } else {
                        PublicEvent::Full(r.event.clone())
                    }
                }
                _ => PublicEvent::Full(r.event.clone()),
            };
            let actions = r
                .actions
                .iter()
                .map(|intent| match intent {
                    Intent::Start(a) if timeline.is_some() => {
                        hidden |= a.has_diagnostics();
                        Intent::Start(Box::new(visible(a)))
                    }
                    _ => intent.clone(),
                })
                .collect();
            let data = EventView {
                cursor: index + 1,
                time: r.time,
                event,
                actions,
                changes: r.changes.clone(),
                editions: r
                    .changes
                    .iter()
                    .flat_map(|(id, status)| {
                        let mut versions = Vec::new();
                        if timeline.is_some()
                            && let Status::Succeeded { outputs } = status
                        {
                            for material in outputs.values() {
                                if sources.contains(&material.source)
                                    && material.source.split_once('.').unwrap().0 == id
                                    && let Some(version) = material.revision()
                                {
                                    versions.push(version);
                                }
                            }
                        }
                        versions
                    })
                    .collect(),
                notifications: (!r.notifications.is_empty()).then(|| r.notifications.clone()),
                reason: if r.event == Event::Cancel {
                    Some("run abandoned".into())
                } else if timeline.is_some() && !q.reasons.is_empty() {
                    Some(Message::joined(" · ", q.reasons.clone()))
                } else {
                    None
                },
                stop_reason: stop.map(|_| "attempt_timeout".into()),
                result_known,
                next_read: stop.zip(run).map(|(id, run)| {
                    vec![
                        "inspect".into(),
                        "--run".into(),
                        run.clone(),
                        "--attempt".into(),
                        id.into(),
                        "--json".into(),
                    ]
                }),
                questions: (timeline.is_some() && !q.events.is_empty())
                    .then(|| std::mem::take(&mut q.events)),
                notice: hidden.then(super::steps::hidden),
            };
            if !emit(Entry::Record(Box::new(data))) {
                return;
            }
        }
        if let Some(t) = timeline {
            drain(
                &mut streams,
                self.history.len(),
                u64::MAX,
                None,
                t.live,
                &mut |line| emit(Entry::Activity(Box::new(line))),
            );
        }
    }
}

// Merge one head per issued attempt. A completion is a hard upper bound
// for its own stream even if a clock has moved past the commit time.
fn drain(
    streams: &mut Vec<Stream>,
    index: usize,
    time: u64,
    finishing: Option<&str>,
    live: bool,
    emit: &mut impl FnMut(Line) -> bool,
) -> bool {
    loop {
        let mut choice = None;
        for (i, stream) in streams.iter_mut().enumerate() {
            if stream.attempt.issued >= index {
                break;
            }
            stream.fill(live);
            let Some(v) = stream.pending.front() else {
                continue;
            };
            let at = v
                .time
                .as_ref()
                .and_then(Observed::get)
                .copied()
                .unwrap_or(stream.prior);
            let forced = finishing == Some(&stream.attempt.action.attempt_id);
            if (forced || at <= time) && choice.is_none_or(|(best, _)| at < best) {
                choice = Some((at, i));
            }
        }
        let Some((_, i)) = choice else {
            streams.retain(|s| s.output.more || !s.pending.is_empty());
            return true;
        };
        if !emit(streams[i].pop(time)) {
            return false;
        }
    }
}

pub(crate) struct ActionView<'a> {
    pub kind: &'static str,
    pub attempt_id: &'a str,
    pub operation: Option<&'a super::Operation>,
    pub timeout_ms: Option<u64>,
    pub retry: Option<&'a crate::core::RetryOrigin>,
    pub reuse: Option<&'a super::Reuse>,
}

impl EventView {
    pub fn actions(&self) -> impl Iterator<Item = ActionView<'_>> {
        self.actions.iter().map(|intent| match intent {
            Intent::Start(a) => ActionView {
                kind: if a.reuse.is_some() {
                    "reserve"
                } else {
                    "start"
                },
                attempt_id: &a.attempt_id,
                operation: Some(&a.assignment.operation),
                timeout_ms: a.timeout_ms,
                retry: a.retry.as_ref(),
                reuse: a.reuse.as_ref(),
            },
            Intent::Stop { attempt_id } => ActionView {
                kind: "stop",
                attempt_id,
                operation: None,
                timeout_ms: None,
                retry: None,
                reuse: None,
            },
        })
    }
}

impl Event {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Switch { .. } => "switch",
            Self::ReviewReplacement { .. } => "reviewReplacement",
            Self::Revise { .. } => "revise",
            Self::Begin { .. } => "begin",
            Self::Admit { .. } => "admit",
            Self::AttemptTimeout { .. } => "attempt_timeout",
            Self::Pause => "pause",
            Self::Stop => "stop",
            Self::Resume => "resume",
            Self::Retry { .. } => "retry",
            Self::Wake => "wake",
            Self::Activity => "activity",
            Self::Reconciled { .. } => "reconciled",
            Self::Answer { .. } => "answer",
            Self::Cancel => "cancel",
            Self::Finished { .. } => "finished",
        }
    }
}
impl Outcome {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Fact { .. } => "fact",
            Self::Completed { .. } => "completed",
            Self::Unstarted { .. } => "unstarted",
            Self::Unknown { .. } => "unknown",
            Self::Lost { .. } => "lost",
            Self::Failed { .. } => "failed",
            Self::Blocked { .. } => "blocked",
            Self::Cancelled => "cancelled",
        }
    }
}
