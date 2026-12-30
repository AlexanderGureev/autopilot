use super::activity::{Missing, Observation, Observed, unknown};
use super::delivery::{Candidate, GitResult, Stage};
use super::steps::{Attempt, Source, generation, same_generation};
use super::{
    Build, Origin, Phase, ProgramStart, QueueWorkspace, Site, Target, WaitKind, WaitReason,
};
use crate::core::{Notice, Replacement, Request};
use crate::message::{Message, msg};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Event, Map, Mode, Names, Plan, Session, Status};
use crate::core::{RepairLimit, RepairScope};

impl Plan {
    pub fn display_order(&self) -> Result<(Vec<&String>, Map<Names>), String> {
        let mut ancestors = self.predecessors()?;
        let mut depths = Map::new();

        for (id, step) in &self.nodes {
            let mut depth = 0;
            let mut parent = step.parent.as_ref();
            while let Some(p) = parent {
                ancestors.get_mut(id).unwrap().insert(p.clone());
                parent = self.nodes[p].parent.as_ref();
                depth += 1;
            }
            depths.insert(id.clone(), depth);
        }
        // Prefer the deepest ready group so its children stay together.
        let mut pending = self.nodes.keys().collect::<Vec<_>>();
        let mut blocked = Map::<usize>::new();
        let mut dependents = Map::<Vec<&String>>::new();
        for &id in &pending {
            for a in &ancestors[id] {
                *blocked.entry(id.clone()).or_default() += 1;
                dependents.entry(a.clone()).or_default().push(id);
            }
        }

        // Jobs that do not depend on each other follow the priority.
        let jobs = self.queue.as_ref().map_or(&[][..], |q| &q.jobs);
        let priority: Map<_> = jobs
            .iter()
            .enumerate()
            .map(|(i, j)| (j.job_id.clone(), i))
            .collect();
        let rank: Map<_> = pending
            .iter()
            .map(|&id| {
                let job = priority.get(self.job(id)).copied().unwrap_or(usize::MAX);
                let depth = std::cmp::Reverse(depths[id]);
                (id.clone(), (depth, ancestors[id].len(), job))
            })
            .collect();

        let mut order = Vec::with_capacity(pending.len());
        while !pending.is_empty() {
            let next = pending
                .iter()
                .enumerate()
                .filter(|(_, id)| blocked.get(**id).is_none_or(|n| *n == 0))
                .min_by_key(|(_, id)| rank[**id])
                .expect("acyclic plan")
                .0;

            let id = pending.remove(next);
            for d in dependents.get(id).into_iter().flatten() {
                *blocked.get_mut(*d).unwrap() -= 1;
            }
            order.push(id);
        }
        Ok((order, ancestors))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Kind {
    Running,
    Waiting,
    Paused,
    NeedsAttention,
    Failed,
    Completed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum RunState {
    Queued,
    Running,
    Attention,
    Paused,
    Succeeded,
    Cancelled,
}

impl RunState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Attention => "attention",
            Self::Paused => "paused",
            Self::Succeeded => "succeeded",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Progress {
    pub kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<Message>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Attention {
    #[serde(flatten)]
    pub progress: Progress,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repair_limit: Option<RepairLimit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_read: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StepCounts {
    pub total: usize,
    pub succeeded: usize,
    pub skipped: usize,
}

impl StepCounts {
    pub fn ready(&self) -> usize {
        self.succeeded + self.skipped
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Totals {
    pub steps: StepCounts,
    pub jobs: usize,
    pub active: usize,
    pub nodes: usize,
    pub attempts: usize,
    pub succeeded: usize,
    pub waiting: usize,
    pub requests: usize,
    pub repairs: Map<usize>,
    pub retries: Map<usize>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Artifact {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    pub job_id: String,
    pub name: String,
    pub sha256: String,
    pub version: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Advice {
    pub workspace: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<Target>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue_workspace: Option<QueueWorkspace>,
    pub resolution: Message,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_read: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_step: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Notification {
    pub cursor: usize,
    pub channel: String,
    pub notice: Notice,
    pub delivery: super::Delivery,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Executor {
    Git,
    Command { program: String },
    External { program: String },
    Agent { agent: String, executor: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Address {
    pub job_id: String,
    pub node_id: String,
    pub attempt_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation: Option<usize>,
    pub operation: String,
    pub state: String,
    pub site: Option<Site>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase: Option<Phase>,
    pub issued_at: u64,
    pub finished_at: Observed<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub program_start: Option<ProgramStart>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_stopped: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result_known: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Active {
    #[serde(flatten)]
    pub address: Address,
    pub executor: Executor,
    pub duration_ms: u64,
    pub attempt_duration_ms: Observed<u64>,
    #[serde(flatten)]
    pub activity: Option<Observation<super::activity::Marker>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Job {
    pub job_id: String,
    pub workflow: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<usize>,
    pub dependencies: Names,
    pub after: Names,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spec: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<Origin>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<Status>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accepted: Option<Candidate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<Names>,
    pub progress: Progress,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_for: Option<Message>,
}

// Accepted commits outside the series, by job. Nothing else points at them.
pub(crate) fn independent(jobs: &[Job]) -> impl Iterator<Item = (&str, &Candidate)> {
    jobs.iter().filter_map(|job| {
        let accepted = job.accepted.as_ref().filter(|v| v.independent)?;
        Some((job.job_id.as_str(), accepted))
    })
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Summary {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build: Option<Build>,
    pub state: RunState,
    pub active: bool,
    pub workflow: String,
    pub progress: Progress,
    pub mode: Mode,
    pub plan_version: u8,
    pub storage_version: u32,
    pub cursor: usize,
    pub attention: Vec<Attention>,
    pub running: Vec<String>,
    pub executors: Vec<Active>,
    pub unknown: Map<String>,
    pub live: bool,
    pub counts: Totals,
    pub notifications: Vec<Notification>,
    pub waits: Map<Vec<WaitReason>>,
    pub wait_order: Vec<String>,
    pub started_at: Observed<u64>,
    pub finished_at: Observed<u64>,
    pub duration_ms: Observed<u64>,
    pub artifacts: Vec<Artifact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approved_replacements: Option<Map<Replacement>>,
    pub jobs: Vec<Job>,
    pub audits: Vec<Job>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<usize>,
    pub order: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_result: Option<GitResult>,
    #[serde(flatten)]
    pub advice: Advice,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct QueueView {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build: Option<Build>,
    pub revision: usize,
    pub state: RunState,
    pub mode: Mode,
    pub live: bool,
    pub active: bool,
    pub jobs: Vec<Job>,
    pub audits: Vec<Job>,
    pub order: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approved_replacements: Option<Map<Replacement>>,
    #[serde(flatten)]
    pub advice: Advice,
}

// Only a reading of the queue itself also tells which definitions add and
// available will use.
#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct QueueReading {
    #[serde(flatten)]
    pub queue: QueueView,
    pub sources: Vec<String>,
    pub definitions_changed: bool,
}

impl QueueView {
    pub fn reading(self, catalog: &super::Catalog, definitions_changed: bool) -> QueueReading {
        QueueReading {
            queue: self,
            sources: catalog.config.sources.keys().cloned().collect(),
            definitions_changed,
        }
    }
}

impl Summary {
    pub fn admitted(&self) -> impl Iterator<Item = &str> {
        self.executors
            .iter()
            .filter(|a| a.address.site.is_some() && a.address.result_known.is_none())
            .map(|a| a.address.node_id.as_str())
    }

    pub fn control_status(&self) -> Option<Message> {
        if matches!(self.state, RunState::Cancelled | RunState::Succeeded) {
            return None;
        }
        let active = self.counts.active;
        let n = self.admitted().count();
        Some(match self.mode {
            Mode::Abandon if !self.live => msg!("Cancellation incomplete · check the executors"),
            Mode::Abandon => msg!("Cancelling · awaiting release of {active}", active),
            _ if !self.live && active > 0 => {
                msg!("No driver · reconcile {active} dispatches", active)
            }
            Mode::Stopped if active > 0 => msg!("Stopping · awaiting release of {active}", active),
            Mode::Stopped => msg!("Stopped"),
            Mode::Paused if n == 0 => msg!("Paused · no steps running"),
            Mode::Paused => msg!("New steps paused · finishing {n}", n),
            Mode::Normal => return None,
        })
    }

    pub fn tasks(&self) -> impl Iterator<Item = &Job> {
        self.jobs.iter().chain(&self.audits)
    }

    pub fn into_queue(mut self) -> QueueView {
        // Queue rows stand alone, without the summary's attention list.
        for row in self.jobs.iter_mut().chain(&mut self.audits) {
            if let Some(item) = self
                .attention
                .iter()
                .find(|a| a.progress.job_id.as_ref() == Some(&row.job_id))
            {
                row.progress = item.progress.clone();
            }
        }
        if let Some(run) = &self.run_id {
            self.advice.next_read = Some(args(["status", "--run", run, "--json"]));
        }
        QueueView {
            run_id: self.run_id,
            build: self.build,
            revision: self.revision.expect("queue plan"),
            state: self.state,
            mode: self.mode,
            live: self.live,
            active: self.active,
            jobs: self.jobs,
            audits: self.audits,
            order: self.order,
            approved_replacements: self.approved_replacements,
            advice: self.advice,
        }
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct QuestionView {
    #[serde(flatten)]
    pub request: Request,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivery: Option<Candidate>,
    pub remaining_requests: usize,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AnswerView {
    pub request_id: String,
    pub accepted: bool,
    pub needs_resume: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replace_assignment: Option<String>,
    #[serde(default, skip_serializing_if = "Names::is_empty")]
    pub pending_replacements: Names,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_requests: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_read: Option<Vec<String>>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InboxItem {
    pub request_id: String,
    pub job_id: String,
    pub node_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(flatten)]
    pub kind: super::RequestKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replacement: Option<Replacement>,
}

impl super::Diagnostics {
    pub(super) fn agent_failure(&self) -> Message {
        match self.agent_fact {
            Some(super::AgentFact::ReportedFailure) => msg!("The agent reported a failure"),
            Some(super::AgentFact::Transient { status }) => format!("HTTP {status}").into(),
            Some(super::AgentFact::InvalidResponse) => msg!("The agent outputs failed the check"),
            _ => msg!("Agent call error"),
        }
    }
}

impl Progress {
    fn new(kind: Kind, reason: impl Into<Message>) -> Self {
        let reason = reason.into();
        Self {
            kind,
            reason: (!reason.is_empty()).then_some(reason),
            job_id: None,
            node_id: None,
            request_id: None,
            attempt_id: None,
            duration_ms: None,
        }
    }
}
impl Attempt<'_> {
    pub(super) fn address(&self, live: bool, now: u64) -> Address {
        let action = self.action;
        Address {
            job_id: action.job_id.clone(),
            node_id: action.node_id.clone(),
            attempt_id: action.attempt_id.clone(),
            generation: generation(self.plan, &action.node_id),
            operation: action.assignment.uses.clone(),
            state: if !self.active {
                "finished"
            } else if live {
                "issued"
            } else {
                "needsReconciliation"
            }
            .into(),
            site: self.site.cloned(),
            phase: action.work.as_ref().map(|w| w.phase),
            issued_at: self.start,
            finished_at: match self.end() {
                Some(t) => Observed::Known(t),
                None if self.active && live => Observed::Missing(Missing::Pending),
                None => unknown(msg!("The end time is not confirmed")),
            },
            timeout_ms: action.timeout_ms,
            stop_reason: if self.expired {
                Some("attempt_timeout".into())
            } else if self
                .result
                .is_some_and(|r| matches!(r.record.event, Event::Switch { .. }))
            {
                Some("switch".into())
            } else if self.result.is_some_and(|r| r.withdrawn) {
                Some("stopped".into())
            } else {
                None
            },
            program_start: self.result.and_then(|r| r.diagnostics.program_start),
            group_stopped: self.result.and_then(|r| r.diagnostics.group_stopped),
            result_known: self
                .result
                .map(|r| !matches!(r.outcome, super::Outcome::Unknown { .. })),
            observed_at: self.active.then_some(now),
        }
    }
    pub(super) fn elapsed(&self, live: bool, now: u64) -> Observed<u64> {
        self.duration(live, now).map_or_else(
            || unknown(msg!("The end time is not confirmed")),
            Observed::Known,
        )
    }
}

pub(super) fn args<const N: usize>(words: [&str; N]) -> Vec<String> {
    words.map(String::from).into()
}
pub(crate) fn attempt_args(run: &str, id: &str) -> Vec<String> {
    args(["inspect", "--run", run, "--attempt", id, "--json"])
}

pub(crate) fn inspect_args(run: &str, key: &str) -> Vec<String> {
    step_args("inspect", run, key)
}

pub(super) fn step_args(command: &str, run: &str, key: &str) -> Vec<String> {
    if key.starts_with('-') {
        args([command, "--run", run, "--json", "--", key])
    } else {
        args([command, key, "--run", run, "--json"])
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum AfterAnswer {
    Questions(usize),

    Status,
    Resume { rejected: bool },
    None,
}

pub(crate) struct AnswerResult {
    pub replace_assignment: Option<String>,
    pub replacements: Names,
    pub next: AfterAnswer,
    pub needs_resume: bool,
}

impl AnswerResult {
    pub fn data(&self, request: &str, run: &str) -> AnswerView {
        let remaining_requests = match self.next {
            AfterAnswer::Questions(n) => Some(n),
            _ => None,
        };
        AnswerView {
            request_id: request.into(),
            accepted: true,
            needs_resume: self.needs_resume,
            replace_assignment: self.replace_assignment.clone(),
            pending_replacements: self.replacements.clone(),
            remaining_requests,
            next_read: remaining_requests.map(|_| args(["inbox", "--run", run])),
        }
    }
}

impl Session {
    pub fn answer_result(&self, live: bool, request: &str) -> AnswerResult {
        let replacements = self.replacements();
        let needs_resume =
            replacements.is_empty() && !self.closed() && (!live || self.state.paused());
        let next = if self.answerable() && !self.state.requests().is_empty() {
            AfterAnswer::Questions(self.state.requests().len())
        } else if self
            .attention(live)
            .iter()
            .any(|item| self.barrier(item).is_some())
        {
            AfterAnswer::Status
        } else if needs_resume {
            AfterAnswer::Resume {
                rejected: self.pending_rejection(),
            }
        } else {
            AfterAnswer::None
        };

        AnswerResult {
            next,
            needs_resume,
            replacements,
            replace_assignment: self
                .state
                .withdrawals()
                .get(request)
                .map(|r| r.job_id.clone()),
        }
    }

    fn replacements(&self) -> Names {
        self.state
            .withdrawals()
            .values()
            .map(|r| r.job_id.clone())
            .collect()
    }

    fn rejected(&self, id: &str) -> bool {
        let Some(q) = self.questions.get(id).and_then(|v| v.last()) else {
            return false;
        };
        matches!(self.state.status(id), Some(Status::Blocked { .. }))
            && same_generation(generation(&self.plan, id), q.generation)
            && matches!(q.resolution(self), Some((_, Some(super::Answer::Reject))))
            && q.closed.is_some_and(|index| {
                !self.history[index..]
                    .iter()
                    .any(|r| matches!(r.event, Event::Resume))
            })
    }
    pub(super) fn pending_rejection(&self) -> bool {
        self.questions.keys().any(|id| self.rejected(id))
    }

    fn barrier(&self, item: &Attention) -> Option<Message> {
        let node = item.progress.node_id.as_deref();
        if item.progress.kind == Kind::Failed
            && item.progress.attempt_id.is_none()
            && item.repair_limit.is_none()
        {
            Some(msg!(
                "A pinned input or a required output is wrong. A retry with the same input will not help. The operator needs a corrected plan."
            ))
        } else if node.is_some_and(|id| self.state.obstacle(id)) {
            Some(msg!(
                "The operator has to remove the obstacle and resume the run."
            ))
        } else {
            None
        }
    }

    pub fn inbox(&self) -> Vec<InboxItem> {
        self.state
            .requests()
            .values()
            .filter(|_| self.answerable())
            .map(|q| InboxItem {
                request_id: q.request_id.clone(),
                job_id: q.job_id.clone(),
                node_id: q.node_id.clone(),
                attempt_id: q.attempt_id.clone(),
                session: q.session.clone(),
                kind: q.kind.clone(),
                replacement: q.replacement.clone(),
            })
            .collect()
    }

    pub fn show(&self, key: &str) -> Option<QuestionView> {
        let request = self
            .state
            .requests()
            .get(key)
            .filter(|_| self.answerable())?;
        let delivery = if self.concerns_version(&request.job_id, &request.node_id) {
            self.delivery(&request.job_id)
        } else {
            None
        };
        Some(QuestionView {
            request: request.clone(),
            delivery,
            remaining_requests: self.state.requests().len().saturating_sub(1),
        })
    }

    pub fn answerable(&self) -> bool {
        !self.closed() && self.state.mode() != Mode::Abandon
    }

    pub fn can_stop(&self, live: bool) -> bool {
        live && !self.closed() && matches!(self.state.mode(), Mode::Normal | Mode::Paused)
    }

    fn stopped_retry(&self, q: &Request) -> bool {
        self.state.mode() == Mode::Stopped
            && self.answerable()
            && matches!(q.kind, super::RequestKind::Approval { retry: true, .. })
            && q.attempt_id.as_ref().is_some_and(|attempt| {
                self.state.unresolved(&q.node_id) == Some(attempt)
                    && self.state.withdrawn(attempt)
                    && !self.state.expired(attempt)
            })
    }

    pub fn retry_and_resume(&self, live: bool) -> Option<&Request> {
        let requests = self.state.requests();
        if live || requests.len() != 1 || !self.state.withdrawals().is_empty() {
            return None;
        }
        requests
            .values()
            .next()
            .filter(|q| q.replacement.is_none() && self.stopped_retry(q))
    }

    pub fn step_question(&self, step: &str) -> Option<&Request> {
        self.state
            .requests()
            .values()
            .find(|q| self.answerable() && q.node_id == step)
    }

    pub(super) fn primary_failure(&self, plan: &Plan, state: &super::State, id: &str) -> bool {
        // A call may fail on its own required export, even if every child
        // succeeded or was skipped. Suppress only propagated failures.
        !state.nodes().any(|(child, status)| {
            matches!(status, Status::Failed { .. })
                && plan.nodes[child].parent.as_deref() == Some(id)
        })
    }

    pub(super) fn primary_block(&self, plan: &Plan, state: &super::State, id: &str) -> bool {
        !plan.is_call(id) && !state.requests().values().any(|q| q.node_id == id)
    }

    fn issue(&self, progress: Progress, repair_limit: Option<RepairLimit>) -> Attention {
        let receipt = progress
            .attempt_id
            .as_deref()
            .and_then(|id| self.state.receipt(id));
        Attention {
            next_read: None,
            progress,
            repair_limit,
            outcome: receipt.map(|(o, _)| o.label().into()),
            exit_code: receipt.and_then(|(_, d)| d.exit_code),
        }
    }

    pub(super) fn attention(&self, live: bool) -> Vec<Attention> {
        use Kind::*;
        if self.closed() || !self.state.begun() {
            return vec![];
        }
        if self.state.mode() == Mode::Abandon {
            let mut items = Vec::new();
            for (id, status) in self.state.nodes() {
                let kind = match status {
                    Status::Blocked { .. } if self.primary_block(&self.plan, &self.state, id) => {
                        NeedsAttention
                    }
                    Status::Failed { .. } if self.primary_failure(&self.plan, &self.state, id) => {
                        Failed
                    }
                    _ => continue,
                };
                let attempt_id = self.state.current_attempt(id).map(|a| a.attempt_id.clone());
                let cause = match attempt_id.as_deref().and_then(|a| self.state.receipt(a)) {
                    Some((
                        super::Outcome::Fact {
                            fact: super::Fact::Obstacle(why),
                        },
                        _,
                    )) => why.as_str().into(),
                    _ if kind == Failed => msg!("The step was not accepted"),
                    _ => msg!("Obstacle"),
                };
                items.push(self.issue(
                    Progress {
                        job_id: Some(self.plan.job(id).into()),
                        node_id: Some(id.clone()),
                        attempt_id,
                        ..Progress::new(kind, cause)
                    },
                    None,
                ));
            }
            if items.is_empty() {
                items.push(self.issue(Progress::new(Paused, "abandoning"), None));
            }
            return items;
        }
        let mut items: Vec<_> = self
            .state
            .requests()
            .values()
            .map(|q| {
                self.issue(
                    Progress {
                        job_id: Some(q.job_id.clone()),
                        node_id: Some(q.node_id.clone()),
                        request_id: Some(q.request_id.clone()),
                        attempt_id: q.attempt_id.clone(),
                        ..Progress::new(
                            NeedsAttention,
                            if self.state.unresolved(&q.node_id).is_some() {
                                "unknown outcome"
                            } else {
                                "owner decision"
                            },
                        )
                    },
                    None,
                )
            })
            .collect();
        let mut obstacles = Vec::new();
        for (id, status) in self.state.nodes() {
            let (list, kind) = match status {
                Status::Blocked { .. } if self.primary_block(&self.plan, &self.state, id) => {
                    (&mut obstacles, NeedsAttention)
                }
                Status::Failed { .. } if self.primary_failure(&self.plan, &self.state, id) => {
                    (&mut items, Failed)
                }
                _ => continue,
            };
            let attempt_id = self.state.current_attempt(id).map(|a| a.attempt_id.clone());
            let limit = if kind == Failed {
                self.state.repair_limit(&self.plan, id)
            } else {
                None
            };
            // Only structured evidence belongs in the summary. Executor
            // messages and the engine's detailed refusal stay in inspect.
            let cause = match attempt_id.as_deref().and_then(|a| self.state.receipt(a)) {
                _ if self.state.dialogue_stop(id).is_some() => {
                    msg!("The dialogue inputs have changed")
                }
                _ if self.rejected(id) => msg!("The owner rejected the request."),
                _ if let Some(budget) = &limit => {
                    let limit = budget.limit;
                    match budget.scope {
                        RepairScope::Author => {
                            msg!("The author has no repairs left ({limit})", limit)
                        }
                        RepairScope::Git => msg!("Git has no repairs left ({limit})", limit),
                    }
                }
                Some((_, d)) if let Some(tool) = &d.missing_tool => {
                    format!("missing_tool after prepare · {tool}").into()
                }
                Some((
                    super::Outcome::Fact {
                        fact: super::Fact::Obstacle(why),
                    },
                    _,
                )) => why.as_str().into(),
                _ if self.state.verifying(id) => msg!("The effects have to be reconciled"),
                _ if self.state.obstacle(id) => msg!("Obstacle"),
                _ if let Some(block) = attempt_id
                    .as_deref()
                    .and_then(|a| self.state.retry_block(a)) =>
                {
                    block.clone()
                }
                Some((super::Outcome::Failed { .. }, d))
                    if kind == Failed
                        && self
                            .state
                            .current_attempt(id)
                            .is_some_and(|a| a.assignment.provider().is_some()) =>
                {
                    d.agent_failure()
                }
                _ if attempt_id.is_some() && kind == Failed => msg!("The step was not accepted"),
                _ if kind == Failed => msg!("Input or required output error"),
                _ => msg!("The owner has to decide"),
            };
            list.push(self.issue(
                Progress {
                    job_id: Some(self.plan.job(id).into()),
                    node_id: Some(id.clone()),
                    attempt_id,
                    ..Progress::new(kind, cause)
                },
                limit,
            ));
        }
        items.extend(obstacles);
        if items.is_empty() {
            let progress = if let Status::Failed { .. } = self.state.result() {
                Progress {
                    job_id: Some(self.plan.job_id.clone()),
                    ..Progress::new(Failed, msg!("Required output error"))
                }
            } else if self.state.paused() {
                Progress::new(Paused, self.state.mode().label())
            } else if self.plan.empty_queue() && !self.state.has_pending_group_release() {
                Progress::new(NeedsAttention, "empty queue")
            } else if !live {
                Progress::new(Paused, "no driver, resume for reconciliation")
            } else if self.state.finished() && self.state.retry_deadlines().next().is_none() {
                Progress::new(Waiting, "resume required")
            } else {
                return items;
            };
            items.push(self.issue(progress, None));
        }
        items
    }

    pub(super) fn wait_reasons(&self) -> Map<Message> {
        if !self.state.begun() {
            return Map::new();
        }

        self.graph_waits(self.time())
            .0
            .into_iter()
            .filter_map(|(id, reasons)| Some((id, reasons.first()?.reason.clone())))
            .collect()
    }

    fn graph_waits(&self, now: u64) -> (Map<Vec<WaitReason>>, Vec<&String>) {
        if self.closed() {
            return (Map::new(), Vec::new());
        }
        let (mut order, ancestors) = self.plan.display_order().expect("checked plan");
        let waits = crate::core::waits(
            &self.plan,
            &self.state.statuses(),
            self.state.integration(&self.plan),
            |id, time| self.state.delay(id, time),
            now.max(self.time()),
            &ancestors,
        );
        order.retain(|id| waits.contains_key(*id));
        (waits, order)
    }

    pub(super) fn waits(&self, live: bool, now: u64) -> (Map<Vec<WaitReason>>, Vec<&String>) {
        let (mut waits, order) = self.graph_waits(now);
        for reasons in waits.values_mut() {
            if !self.state.begun() {
                if reasons.is_empty() {
                    reasons.push(WaitReason::new(
                        WaitKind::Queued,
                        msg!("The run has not started yet"),
                    ));
                }
                continue;
            }
            if self.state.paused() {
                reasons.push(WaitReason::new(
                    WaitKind::Pause,
                    msg!(
                        "Dispatch is stopped ({mode})",
                        mode = format!("{:?}", self.state.mode())
                    ),
                ));
            }
            if !live {
                reasons.push(WaitReason::new(
                    WaitKind::NoDriver,
                    msg!("There is no driver"),
                ));
            }
            if reasons.is_empty() {
                reasons.push(WaitReason::new(
                    WaitKind::Dispatch,
                    msg!("Waiting for dispatch"),
                ));
            }
        }
        (waits, order)
    }

    pub(super) fn exports(&self, job: Option<&str>) -> Vec<Artifact> {
        self.plan
            .exported(&self.state)
            .filter(|(id, ..)| job.is_none_or(|key| key == *id))
            .map(|(id, name, index, version, hash)| Artifact {
                index,
                job_id: id.into(),
                name: name.into(),
                sha256: hash.into(),
                version,
                path: None,
                size_bytes: None,
            })
            .collect()
    }

    pub fn member_counts(&self, members: &[String]) -> StepCounts {
        let mut counts = StepCounts {
            total: members.len(),
            succeeded: 0,
            skipped: 0,
        };
        for id in members {
            match self.state.status(id) {
                Some(Status::Succeeded { .. }) => counts.succeeded += 1,
                Some(Status::Skipped { .. }) => counts.skipped += 1,
                _ => {}
            }
        }
        counts
    }

    pub fn step_counts<'a>(&self, ids: impl IntoIterator<Item = &'a String>) -> StepCounts {
        let mut counts = StepCounts {
            total: 0,
            succeeded: 0,
            skipped: 0,
        };
        for id in ids.into_iter().filter(|id| !self.plan.is_call(id)) {
            counts.total += 1;
            match self.state.status(id) {
                Some(Status::Succeeded { .. }) => counts.succeeded += 1,
                Some(Status::Skipped { .. }) => counts.skipped += 1,
                _ => {}
            }
        }
        counts
    }

    pub fn summary(&self, id: &str, live: bool, now: u64) -> Summary {
        self.snapshot(id, live, now, None)
    }

    pub fn snapshot(
        &self,
        id: &str,
        live: bool,
        now: u64,
        open: Option<super::activity::Open>,
    ) -> Summary {
        self.snapshot_with_attention(id, live, now, open, self.attention(live))
    }

    fn snapshot_with_attention(
        &self,
        id: &str,
        live: bool,
        now: u64,
        open: Option<super::activity::Open>,
        mut attention: Vec<Attention>,
    ) -> Summary {
        for item in &mut attention {
            if item.progress.kind == Kind::Failed {
                item.next_read = Some(inspect_args(
                    id,
                    item.progress
                        .node_id
                        .as_deref()
                        .unwrap_or(&self.plan.job_id),
                ));
            }
        }
        let durations = self.durations(self.observed_time(live, now));
        let executors: Vec<_> = self
            .attempts()
            .into_iter()
            .filter(|a| a.active)
            .map(|a| {
                let executor = match a.source {
                    Source::Git => Executor::Git,
                    Source::Command(argv) => Executor::Command {
                        program: argv[0].clone(),
                    },
                    Source::External(argv) => Executor::External {
                        program: argv[0].clone(),
                    },
                    Source::Agent { agent, executor } => Executor::Agent {
                        agent: agent.into(),
                        executor: executor.into(),
                    },
                };
                Active {
                    address: a.address(live, now),
                    executor,
                    duration_ms: durations
                        .get(&a.action.node_id)
                        .copied()
                        .unwrap_or_default(),
                    attempt_duration_ms: a.elapsed(live, now),
                    activity: open.map(|read| {
                        a.observe(
                            id,
                            live,
                            read,
                            None,
                            super::activity::Entry::marker,
                            |line| super::activity::Marker {
                                kind: line.kind,
                                time: line
                                    .time
                                    .unwrap_or_else(|| unknown(msg!("No receipt mark"))),
                                success: line.success,
                            },
                        )
                    }),
                }
            })
            .collect();
        let (waits, order) = self.waits(live, now);
        let queue = self.plan.queue.as_ref();
        let progress = |job: Option<&str>| {
            use Kind::*;
            let belongs = |node: &str| job.is_none_or(|j| self.plan.job(node) == j);
            let result = job
                .and_then(|j| self.state.status(j))
                .unwrap_or(self.state.result());
            if matches!(result, Status::Succeeded { .. })
                && (job.is_none()
                    || self
                        .state
                        .nodes()
                        .filter(|(id, _)| belongs(id))
                        .all(|(_, s)| {
                            matches!(s, Status::Succeeded { .. } | Status::Skipped { .. })
                        }))
            {
                return Progress::new(Completed, "");
            }
            if matches!(self.state.result(), Status::Cancelled) {
                return Progress::new(Cancelled, "run abandoned");
            }
            if !self.state.begun() {
                return Progress::new(Waiting, "run");
            }
            if let Some(p) = attention
                .iter()
                .map(|item| &item.progress)
                .find(|p| job.is_none() || p.job_id.as_deref() == job)
            {
                return Progress {
                    reason: None,
                    ..p.clone()
                };
            }
            if self.state.paused() {
                return Progress::new(Paused, self.state.mode().label());
            }
            if let Some(a) = executors.iter().find(|a| belongs(&a.address.node_id)) {
                return Progress {
                    job_id: Some(a.address.job_id.clone()),
                    node_id: Some(a.address.node_id.clone()),
                    attempt_id: Some(a.address.attempt_id.clone()),
                    duration_ms: live.then_some(a.duration_ms),
                    ..if live {
                        Progress::new(Running, "")
                    } else {
                        Progress::new(Paused, "no driver, resume for reconciliation")
                    }
                };
            }
            // A call that has been entered is held by its steps. They know why.
            let explained = |id: &&String| {
                !self.plan.is_call(id)
                    || !matches!(waits[*id][0].kind, WaitKind::Held | WaitKind::Call)
            };
            let steps = || order.iter().copied().filter(|id| belongs(id));
            if let Some(node) = steps().find(explained).or_else(|| steps().next()) {
                return Progress {
                    node_id: Some(node.clone()),
                    job_id: Some(self.plan.job(node).into()),
                    ..Progress::new(Waiting, waits[node][0].reason.clone())
                };
            }
            Progress::new(Waiting, if live { "scheduler" } else { "resume" })
        };
        let overall = progress(None);
        let job = |key: &str, workflow: &str| {
            let p = if queue.is_some() {
                progress(Some(key))
            } else {
                overall.clone()
            };
            let waiting_for = if self.state.begun() && p.kind == Kind::Waiting {
                p.reason.clone()
            } else {
                None
            };
            Job {
                job_id: key.into(),
                workflow: workflow.into(),
                generation: queue.and_then(|q| q.generation(key)),
                priority: None,
                dependencies: Names::new(),
                after: Names::new(),
                spec: None,
                path: None,
                source: None,
                base: self
                    .state
                    .status(&format!("{key}/@base"))
                    .filter(|s| matches!(s, Status::Succeeded { .. }))
                    .cloned(),
                accepted: self.delivery(key).filter(|v| v.stage == Stage::Included),
                group: None,
                progress: p,
                waiting_for,
            }
        };
        let (jobs, audits) = if let Some(q) = queue {
            (
                q.jobs
                    .iter()
                    .enumerate()
                    .map(|(i, j)| {
                        let edition = q.editions.get(&j.job_id);
                        Job {
                            priority: Some(i + 1),
                            source: j.source.clone(),
                            spec: edition.map(|s| s.id.clone()),
                            path: edition.map(|s| s.path.clone()),
                            dependencies: q.dependencies(j).expect("compiled dependencies"),
                            after: j.after.clone(),
                            ..job(&j.job_id, &j.workflow)
                        }
                    })
                    .collect::<Vec<_>>(),
                q.audits
                    .iter()
                    .map(|(id, a)| Job {
                        group: Some(a.group.clone()),
                        ..job(id, &a.workflow)
                    })
                    .collect(),
            )
        } else {
            (vec![job(&self.plan.job_id, &self.plan.workflow)], vec![])
        };
        let started = self
            .history
            .iter()
            .find(|r| matches!(r.event, Event::Begin { .. }))
            .map(|r| r.time);
        let finished = self.closed().then(|| self.time());
        let time = |v: Option<u64>| {
            v.map_or(
                Observed::Missing(if self.closed() {
                    Missing::NotApplicable
                } else {
                    Missing::Pending
                }),
                Observed::Known,
            )
        };
        let state = match self.state.result() {
            Status::Cancelled => RunState::Cancelled,
            Status::Succeeded { .. } => RunState::Succeeded,
            _ if queue.is_some() && !self.state.begun() => RunState::Queued,
            _ if self.state.paused() => RunState::Paused,
            _ if !attention.is_empty() => RunState::Attention,
            _ => RunState::Running,
        };
        let counts = Totals {
            steps: self.step_counts(self.plan.nodes.keys()),
            jobs: jobs.len(),
            active: executors.len(),
            nodes: self.plan.nodes.len(),
            attempts: self.state.attempts().values().sum(),
            succeeded: self
                .state
                .nodes()
                .filter(|(_, s)| matches!(s, Status::Succeeded { .. }))
                .count(),
            waiting: waits.len(),
            requests: if self.answerable() {
                self.state.requests().len()
            } else {
                0
            },
            repairs: self.state.repairs(),
            retries: self.state.retries(),
        };
        let mut advice = self.advise(id, live, attention.first(), None);
        if queue.is_none()
            && attention.iter().any(|item| {
                item.progress.node_id.as_ref() == Some(&self.plan.job_id)
                    && item.progress.request_id.is_none()
            })
        {
            advice.resolution = Message::sentences([
                advice.resolution,
                msg!(
                    "The result of the step with the same name is in nodes[{name}].state.",
                    name = format!("{:?}", self.plan.job_id)
                ),
            ]);
        }
        Summary {
            run_id: (!self.history.is_empty()).then(|| id.into()),
            build: self.build.clone(),
            state,
            active: !self.closed() && state != RunState::Queued,
            workflow: self.plan.workflow.clone(),
            mode: self.state.mode(),
            plan_version: self.plan.version,
            storage_version: super::FORMAT,
            cursor: self.history.len(),
            running: self.state.running().cloned().collect(),
            executors,
            unknown: self.state.unknown(),
            live,
            counts,
            notifications: self.delivery_status(),
            wait_order: order.into_iter().cloned().collect(),
            waits,
            started_at: time(started),
            finished_at: time(finished),
            duration_ms: time(started.map(|t| finished.unwrap_or(now).saturating_sub(t))),
            artifacts: self.exports(None),
            approved_replacements: (!self.state.withdrawals().is_empty())
                .then(|| self.state.withdrawals().clone()),
            jobs,
            audits,
            revision: queue.map(|q| q.revision),
            order: self.accepted(),
            git_result: self.git_result(),
            advice,
            attention,
            progress: overall,
        }
    }

    pub(super) fn advise(
        &self,
        run: &str,
        live: bool,
        issue: Option<&Attention>,
        selected: Option<&str>,
    ) -> Advice {
        let node = issue.and_then(|p| p.progress.node_id.as_deref());
        let resume = args(["resume", "--run", run]);
        let wait = args([
            "wait",
            "--run",
            run,
            "--for",
            "attention,completed",
            "--json",
        ]);
        let mut data = Advice {
            workspace: self.plan.workspace.clone(),
            target: self.plan.queue.as_ref().and_then(|q| q.target.clone()),
            queue_workspace: self
                .plan
                .queue
                .as_ref()
                .map(|_| self.plan.execution.queue_workspace),
            resolution: Message::default(),
            next_read: None,
            next_step: None,
        };

        if self.closed() {
            data.resolution = if self.state.unknown().is_empty() {
                msg!("The run is closed. There is nothing to resume.")
            } else {
                msg!(
                    "The run is closed. Check the unknown external effects {effects}. There is nothing to resume.",
                    effects = format!("{:?}", self.state.unknown())
                )
            };
            return data;
        }
        if self.state.mode() == Mode::Abandon {
            data.resolution = if live {
                data.next_read = Some(args(["wait", "--run", run, "--for", "completed", "--json"]));
                msg!(
                    "The final cancellation is in progress. Wait until the dispatched actions stop. Answers are unavailable."
                )
            } else {
                if let Some(key) = node
                    && Some(key) != selected
                {
                    data.next_read = Some(inspect_args(run, key));
                }
                data.next_step = Some(args(["cancel", "--run", run]));
                msg!(
                    "The operator has to reconcile the dispatched actions to finish the cancellation. Answers are unavailable."
                )
            };
            return data;
        }
        if self.plan.empty_queue() && !self.state.has_pending_group_release() {
            data.next_read = Some(args(["get", "add", "--json"]));
            data.resolution = if self.state.begun() {
                msg!(
                    "The queue is empty. Fill it with add or cancel the run with ap cancel --run {run}.",
                    run
                )
            } else {
                msg!(
                    "The queue is empty. The operator has to choose a job in the project and run add KEY or add --workflow NAME."
                )
            };
            return data;
        }
        if !self.state.begun() {
            data.next_step = Some(args(["run"]));
            data.resolution = msg!("The operator has to start the project queue.");
            return data;
        }

        if let Some(key) = node.or_else(|| {
            issue
                .is_some_and(|p| p.progress.kind == Kind::Failed)
                .then_some(&self.plan.job_id)
        }) && Some(key) != selected
        {
            data.next_read = Some(inspect_args(run, key));
        }

        if let Some(path) = node
            && self.state.retryable(&self.plan, path).is_ok()
        {
            data.resolution = msg!(
                "Step {path} can be retried on its own. Check the attempt and the costs. A plain resume will reconsider the other obstacles too.",
                path
            );
            if selected == Some(path) {
                data.next_read = Some(step_args("retry", run, path));
            }
            return data;
        }

        let replacements = self.replacements();
        let count = self.state.requests().len();
        let mut text = Vec::new();
        if count > 1 && selected.is_none() && issue.is_some_and(|p| p.progress.request_id.is_some())
        {
            data.next_read = Some(args(["inbox", "--run", run]));
            text.push(msg!("Open questions: {count}.", count));
            text.push(msg!("Check each version with show."));
            if self
                .state
                .requests()
                .values()
                .any(|q| q.replacement.is_some())
                || !self.state.withdrawals().is_empty()
            {
                text.push(msg!(
                    "After approving the withdrawals repeat add --replace for each file before resume."
                ));
            } else if !live || self.state.paused() {
                text.push(msg!("Resume is needed after the answers."));
            }
        } else if let Some(request) = issue.and_then(|p| p.progress.request_id.as_deref()) {
            data.next_read = Some(args(["show", request, "--run", run, "--json"]));
            let question = &self.state.requests()[request];
            text.push(
                if let Some(attempt) = self.state.unresolved(&question.node_id) {
                    msg!(
                        "The outcome of {attempt} is unknown. The owner has to check the external effects before allowing a retry.",
                        attempt
                    )
                } else {
                    msg!("The owner has to answer.")
                },
            );
            match &question.kind {
                crate::core::RequestKind::Approval { revision, .. } => {
                    text.push(msg!(
                        "Check version {revision} in show. Answer with --approve or --reject.",
                        revision
                    ));
                }
                crate::core::RequestKind::Question => {
                    data.next_step = Some(args(["answer", request, "--run", run, "--file", "-"]));
                }
            }
            if question.replacement.is_some() {
                text.push(msg!("After approval repeat add --replace before resume."));
            } else if replacements.is_empty() && (!live || self.state.paused()) {
                text.push(msg!("Resume is needed after the answer."));
            }
        } else if !replacements.is_empty() {
            data.next_read = Some(args(["queue", "--json"]));
        } else if let Some(reason) = node.and_then(|id| self.state.dialogue_stop(id)) {
            text.push(reason.clone());
        } else if node.is_some_and(|id| self.rejected(id)) {
            data.next_step = Some(resume.clone());
            text.push(msg!(
                "The rejection is recorded. To reconsider, check the new question and its version."
            ));
        } else if let Some(barrier) = issue.and_then(|p| self.barrier(p)) {
            if node.is_some_and(|n| self.state.obstacle(n)) {
                data.next_step = Some(resume.clone());
            }
            text.push(barrier);
        } else if let Some(n) = node {
            data.next_step = Some(resume.clone());
            text.push(if issue.is_some_and(|item| item.repair_limit.is_some()) {
                msg!(
                    "Check the feedback on the rejected version in inspect of the step. The owner has to decide on a reconsideration."
                )
            } else if self.state.verifying(n) {
                msg!("The effects have to be reconciled before a retry.")
            } else {
                msg!("Remove the cause before asking for a retry.")
            });
        } else if self.state.paused()
            || !live
            || self.state.finished() && self.state.retry_deadlines().next().is_none()
        {
            data.next_step = Some(resume.clone());
            text.push(msg!("Resume is needed to continue."));
        } else {
            data.next_read = Some(wait);
            text.push(msg!("The owner is not needed."));
        }

        if !replacements.is_empty() {
            let ids = replacements.into_iter().collect::<Vec<_>>().join(", ");
            text.push(msg!(
                "Withdrawals {ids} are approved. Repeat add --replace for each file before resume. Resuming without a replacement drops the consent.",
                ids
            ));
        } else if !live && !self.state.finished() && count == 0 {
            text.push(msg!(
                "Unfinished dispatches have to be reconciled with resume."
            ));
            data.next_step = Some(resume);
        }
        if data
            .next_step
            .as_ref()
            .is_some_and(|args| args[0] == "resume")
        {
            text.push(msg!("Resuming may start other permitted actions too."));
        }
        if live
            && !self.state.paused()
            && selected.is_some_and(|n| matches!(self.state.status(n), Some(Status::Waiting)))
            && issue.is_none()
        {
            text.insert(
                0,
                msg!(
                    "The step will be chosen automatically once its dependencies are met and resources are free."
                ),
            );
        }
        if let Some(n) = selected {
            match self.state.status(n) {
                Some(Status::Running { attempt_id }) => text.insert(
                    0,
                    msg!(
                        "{attempt_id} is dispatched. Wait for a confirmed outcome.",
                        attempt_id
                    ),
                ),
                Some(Status::Skipped { .. } | Status::Succeeded { .. }) => {
                    text.insert(0, msg!("The step is done. For the run as a whole —"))
                }
                Some(Status::Waiting | Status::Held { .. }) if issue.is_some() => {
                    text.insert(0, msg!("The step is still waiting."))
                }
                _ => {}
            }
        }
        data.resolution = Message::sentences(text);
        data
    }

    pub fn wait(
        &self,
        id: &str,
        live: bool,
        attention: bool,
        now: u64,
        open: Option<super::activity::Open>,
    ) -> Option<(u8, Summary)> {
        if !self.closed() && !attention {
            return None;
        }
        let issues = self.attention(live);
        (self.closed() || !issues.is_empty()).then(|| {
            (
                self.exit_code(),
                self.snapshot_with_attention(id, live, now, open, issues),
            )
        })
    }

    fn resolve(&self, name: &str) -> Result<String, Message> {
        if self.plan.nodes.contains_key(name) {
            return Ok(name.into());
        }
        let choices: Vec<_> = self
            .plan
            .nodes
            .keys()
            .filter(|id| id.ends_with(&format!("/{name}")))
            .cloned()
            .collect();
        match choices.as_slice() {
            [id] => Ok(id.clone()),
            [] => Err(format!("unknown node {name}, choose {:?}", self.plan.nodes.keys()).into()),
            _ => Err(format!("ambiguous node {name}, choose {choices:?}").into()),
        }
    }

    pub(super) fn selection(&self, name: &str) -> Result<(String, super::Names), Message> {
        let job = name == self.plan.job_id
            || self.plan.queue.is_some()
                && self.plan.nodes.contains_key(name)
                && !name.contains('/');
        let ids = if job {
            self.plan
                .nodes
                .keys()
                .filter(|id| name == self.plan.job_id || self.plan.job(id) == name)
                .cloned()
                .collect()
        } else {
            let node = self.resolve(name)?;
            return Ok((self.plan.job(&node).into(), super::Names::from([node])));
        };

        Ok((name.into(), ids))
    }
}
