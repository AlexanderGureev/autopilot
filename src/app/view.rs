use super::activity::{Missing, Observation, Observed, unknown};
use super::delivery::{Candidate, GitResult, Stage};
use super::steps::{Attempt, Source, generation};
use super::{
    Build, Origin, Phase, ProgramStart, QueueWorkspace, Site, Target, WaitKind, WaitReason,
};
use crate::core::{Notice, Replacement, Request};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Event, Map, Mode, Names, Plan, Session, Status};
use crate::core::Operation;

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

        // Candidate steps cross job boundaries. Present their enclosing groups
        // in delivery order without adding dependencies to the graph.
        if let Some(queue) = &self.queue {
            for pair in queue.order.windows(2) {
                *blocked.entry(pair[1].clone()).or_default() += 1;
                dependents
                    .entry(pair[0].clone())
                    .or_default()
                    .push(&pair[1]);
            }
        }

        let mut order = Vec::with_capacity(pending.len());
        while !pending.is_empty() {
            let next = pending
                .iter()
                .enumerate()
                .filter(|(_, id)| blocked.get(**id).is_none_or(|n| *n == 0))
                .min_by_key(|(_, id)| (std::cmp::Reverse(depths[**id]), ancestors[**id].len()))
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
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Totals {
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
    pub resolution: String,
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
    Agent { executor: String },
}

impl Executor {
    pub fn name(&self) -> &str {
        match self {
            Self::Git => "git",
            Self::Command { program } | Self::External { program } => program,
            Self::Agent { executor } => executor,
        }
    }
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
    pub group: Option<Vec<String>>,
    pub progress: Progress,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_for: Option<String>,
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
    pub attention: Vec<Progress>,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(flatten)]
    pub advice: Advice,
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

impl Progress {
    fn new(kind: Kind, reason: impl Into<String>) -> Self {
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
                None => unknown("Время окончания не подтверждено"),
            },
            timeout_ms: action.timeout_ms,
            stop_reason: if self.expired {
                Some("attempt_timeout".into())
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
            || unknown("Время окончания не подтверждено"),
            Observed::Known,
        )
    }
}

fn args<const N: usize>(words: [&str; N]) -> Vec<String> {
    words.map(String::from).into()
}
fn inspect_args(run: &str, key: &str) -> Vec<String> {
    if key.starts_with('-') {
        args(["inspect", "--run", run, "--json", "--", key])
    } else {
        args(["inspect", key, "--run", run, "--json"])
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
            && q.generation == generation(&self.plan, id)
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

    fn barrier(&self, item: &Progress) -> Option<&'static str> {
        let node = item.node_id.as_deref();
        if item.kind == Kind::Failed
            && node.is_none_or(|n| self.plan.is_call(n) || self.state.latest(n).is_none())
        {
            Some(
                "Ошибка зафиксированного входа или обязательного выхода. Повтор с тем же входом не поможет. Оператору нужен исправленный план.",
            )
        } else if node.is_some_and(|id| self.state.obstacle(id)) {
            Some("Оператору нужно устранить препятствие и продолжить запуск.")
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
        let delivery = if self.concerns_candidate(&request.job_id, &request.node_id) {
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

    pub(super) fn primary_failure(&self, state: &super::State, id: &str) -> bool {
        // A call may fail on its own required export, even if every child
        // succeeded or was skipped. Suppress only propagated failures.
        !state.nodes().any(|(child, status)| {
            matches!(status, Status::Failed { .. })
                && self.plan.nodes[child].parent.as_deref() == Some(id)
        })
    }

    pub(super) fn primary_block(&self, state: &super::State, id: &str) -> bool {
        !matches!(
            self.plan.definitions[&self.plan.nodes[id].uses].operation,
            Operation::Workflow { .. }
        ) && !state.requests().values().any(|q| q.node_id == id)
    }

    pub(super) fn attention(&self, live: bool) -> Vec<Progress> {
        use Kind::*;
        if self.closed() || !self.state.begun() {
            return vec![];
        }
        if self.state.mode() == Mode::Abandon {
            return vec![Progress::new(Paused, "abandoning")];
        }
        let mut items: Vec<_> = self
            .state
            .requests()
            .values()
            .map(|q| Progress {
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
            })
            .collect();
        let mut obstacles = Vec::new();
        for (id, status) in self.state.nodes() {
            let (list, kind, reason) = match status {
                Status::Blocked { reason } if self.primary_block(&self.state, id) => {
                    (&mut obstacles, NeedsAttention, reason)
                }
                Status::Failed { reason } if self.primary_failure(&self.state, id) => {
                    (&mut items, Failed, reason)
                }
                _ => continue,
            };
            // Free-form failures may include documents, conversation or program output.
            let cause = match self
                .state
                .latest(id)
                .and_then(|a| self.state.receipt(&a.attempt_id))
            {
                _ if self.rejected(id) => "Владелец отклонил запрос.".into(),
                Some((_, d)) if let Some(tool) = &d.missing_tool => {
                    format!("missing_tool after prepare · {tool}")
                }
                Some((
                    super::Outcome::Fact {
                        fact: super::Fact::Obstacle(why),
                    },
                    _,
                )) => why.clone(),
                Some((super::Outcome::Unstarted { .. }, _)) => reason.clone(),
                Some((outcome, d)) => format!(
                    "{}{} · подробности в inspect",
                    outcome.label(),
                    d.exit_code
                        .map_or(String::new(), |c| format!(" · exit {c}"))
                ),
                None if kind == Failed => "Ошибка входа или обязательного выхода".into(),
                None => "Требуется решение владельца".into(),
            };
            list.push(Progress {
                job_id: Some(self.plan.job(id).into()),
                node_id: Some(id.clone()),
                attempt_id: self.state.latest(id).map(|a| a.attempt_id.clone()),
                ..Progress::new(kind, cause)
            });
        }
        items.extend(obstacles);
        if items.is_empty() {
            if let Status::Failed { .. } = self.state.result() {
                items.push(Progress {
                    job_id: Some(self.plan.job_id.clone()),
                    ..Progress::new(Failed, "Ошибка обязательного выхода")
                })
            } else if self.state.paused() {
                items.push(Progress::new(Paused, self.state.mode().label()))
            } else if !live {
                items.push(Progress::new(
                    Paused,
                    "no driver, resume for reconciliation",
                ))
            } else if self.state.finished() {
                items.push(Progress::new(Waiting, "resume required"))
            }
        }
        items
    }

    pub(super) fn wait_reasons(&self) -> Map<String> {
        if !self.state.begun() {
            return Map::new();
        }

        self.graph_waits()
            .0
            .into_iter()
            .filter_map(|(id, reasons)| Some((id, reasons.first()?.reason.clone())))
            .collect()
    }

    fn graph_waits(&self) -> (Map<Vec<WaitReason>>, Vec<&String>) {
        if self.closed() {
            return (Map::new(), Vec::new());
        }
        let (mut order, ancestors) = self.plan.display_order().expect("checked plan");
        let waits = crate::core::waits(&self.plan, &self.state.statuses(), &ancestors);
        order.retain(|id| waits.contains_key(*id));
        (waits, order)
    }

    pub(super) fn waits(&self, live: bool) -> (Map<Vec<WaitReason>>, Vec<&String>) {
        let (mut waits, order) = self.graph_waits();
        for reasons in waits.values_mut() {
            if !self.state.begun() {
                if reasons.is_empty() {
                    reasons.push(WaitReason::new(WaitKind::Queued, "Запуск ещё не начат"));
                }
                continue;
            }
            if self.state.paused() {
                reasons.push(WaitReason::new(
                    WaitKind::Pause,
                    format!("Выдача остановлена ({:?})", self.state.mode()),
                ));
            }
            if !live {
                reasons.push(WaitReason::new(WaitKind::NoDriver, "Нет ведущего процесса"));
            }
            if reasons.is_empty() {
                reasons.push(WaitReason::new(WaitKind::Dispatch, "Ожидается выдача"));
            }
        }
        (waits, order)
    }

    pub(super) fn exports(&self, job: Option<&str>) -> Vec<Artifact> {
        let mut rows = Vec::new();
        let mut collect = |id: &str, status: Option<&Status>| {
            if job.is_some_and(|key| key != id) {
                return;
            }
            if let Some(Status::Succeeded { outputs }) = status {
                for (name, material) in outputs {
                    if let Some(hash) = &material.artifact {
                        rows.push(Artifact {
                            job_id: id.into(),
                            name: name.clone(),
                            sha256: hash.clone(),
                            version: material.version,
                            path: None,
                            size_bytes: None,
                        });
                    }
                }
            }
        };
        if let Some(q) = &self.plan.queue {
            for j in &q.jobs {
                collect(&j.job_id, self.state.status(&j.job_id));
            }
        } else {
            collect(&self.plan.job_id, Some(self.state.result()));
        }
        rows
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
        let attention = self.attention(live);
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
                    Source::Agent(name) => Executor::Agent {
                        executor: name.into(),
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
                                time: line.time.unwrap_or_else(|| unknown("Нет метки приёма")),
                                success: line.success,
                            },
                        )
                    }),
                }
            })
            .collect();
        let (waits, order) = self.waits(live);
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
                .find(|p| job.is_none() || p.job_id.as_deref() == job)
            {
                return p.clone();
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
            if let Some(node) = order.iter().copied().find(|id| belongs(id)) {
                return Progress {
                    node_id: Some(node.clone()),
                    job_id: Some(self.plan.job(node).into()),
                    ..Progress::new(Waiting, &waits[node][0].reason)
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
                generation: None,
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
                            generation: Some(j.generation),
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
        let first = attention.first();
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
            order: queue.map(|q| q.order.clone()).unwrap_or_default(),
            git_result: self.git_result(),
            reason: first
                .or_else(|| (state == RunState::Cancelled).then_some(&overall))
                .and_then(|p| p.reason.clone()),
            node_id: first.and_then(|p| p.node_id.clone()),
            advice: self.advise(id, live, first, None),
            attention,
            progress: overall,
        }
    }

    pub(super) fn advise(
        &self,
        run: &str,
        live: bool,
        issue: Option<&Progress>,
        selected: Option<&str>,
    ) -> Advice {
        let node = issue.and_then(|p| p.node_id.as_deref());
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
            resolution: String::new(),
            next_read: None,
            next_step: None,
        };

        if self.closed() {
            data.resolution = if self.state.unknown().is_empty() {
                String::from("Запуск закрыт. Продолжение не требуется.")
            } else {
                format!(
                    "Запуск закрыт. Проверьте неизвестные внешние эффекты {:?}. Продолжение не требуется.",
                    self.state.unknown()
                )
            };
            return data;
        }
        if self.state.mode() == Mode::Abandon {
            data.resolution = if live {
                data.next_read = Some(args(["wait", "--run", run, "--for", "completed", "--json"]));
                String::from(
                    "Идёт окончательная отмена. Дождитесь остановки выданных действий. Ответы недоступны.",
                )
            } else {
                data.next_step = Some(resume.clone());
                String::from(
                    "Оператору нужна сверка выданных действий для завершения отмены. Ответы недоступны.",
                )
            };
            return data;
        }
        if !self.state.begun() {
            data.resolution = if self.plan.queue.as_ref().is_some_and(|q| q.jobs.is_empty()) {
                data.next_read = Some(args(["get", "add", "--json"]));
                String::from(
                    "Очередь пуста. Оператору нужно выбрать задачу в проекте и выполнить add КЛЮЧ или add --workflow ИМЯ.",
                )
            } else {
                data.next_step = Some(args(["run"]));
                String::from("Оператору нужно запустить очередь проекта.")
            };
            return data;
        }

        if let Some(key) = node.or_else(|| {
            issue
                .is_some_and(|p| p.kind == Kind::Failed)
                .then_some(&self.plan.job_id)
        }) && Some(key) != selected
        {
            data.next_read = Some(inspect_args(run, key));
        }

        let replacements = self.replacements();
        let count = self.state.requests().len();
        let mut text = if count > 1
            && selected.is_none()
            && issue.is_some_and(|p| p.request_id.is_some())
        {
            data.next_read = Some(args(["inbox", "--run", run]));
            let resume = if self
                .state
                .requests()
                .values()
                .any(|q| q.replacement.is_some())
                || !self.state.withdrawals().is_empty()
            {
                " После одобрения отзывов повторите add --replace для каждого файла до resume."
            } else if !live || self.state.paused() {
                " После ответов потребуется resume."
            } else {
                ""
            };
            format!(
                "Открытых вопросов: {count}. Проверьте последствия и предмет каждого решения через show.{resume}"
            )
        } else if let Some(request) = issue.and_then(|p| p.request_id.as_deref()) {
            data.next_read = Some(args(["show", request, "--run", run, "--json"]));
            let question = &self.state.requests()[request];
            let mut text = if let Some(a) = self.state.unresolved(&question.node_id) {
                format!(
                    "Исход {a} неизвестен. До разрешения повтора владелец должен проверить внешние последствия."
                )
            } else {
                "Требуется ответ владельца.".into()
            };
            match &question.kind {
                crate::core::RequestKind::Approval { revision, .. } => {
                    text.push_str(&format!(" Проверьте версию {revision} и выберите --approve или --reject для answer {request} --run {run}."));
                }
                crate::core::RequestKind::Question => {
                    data.next_step = Some(args(["answer", request, "--run", run, "--file", "-"]));
                }
            }
            if question.replacement.is_some() {
                text.push_str(" После согласия повторите add --replace до resume.");
            } else if replacements.is_empty() && (!live || self.state.paused()) {
                text.push_str(" После ответа потребуется resume.");
            }
            text
        } else if !replacements.is_empty() {
            data.next_read = Some(args(["queue", "--json"]));
            String::new()
        } else if node.is_some_and(|id| self.rejected(id)) {
            data.next_step = Some(resume.clone());
            "Решение об отказе записано. При пересмотре проверьте новый вопрос и его версию.".into()
        } else if let Some(barrier) = issue.and_then(|p| self.barrier(p)) {
            if node.is_some_and(|n| self.state.obstacle(n)) {
                data.next_step = Some(resume.clone());
            }
            barrier.into()
        } else if let Some(n) = node {
            data.next_step = Some(resume.clone());
            if self.state.verifying(n) {
                "Нужна сверка последствий перед повтором.".into()
            } else {
                "Оператору нужно изучить причину и устранить её. Для пересмотра решения или запроса повтора выполните resume.".into()
            }
        } else if self.state.paused() || !live || self.state.finished() {
            data.next_step = Some(resume.clone());
            "Для продолжения оператору нужно выполнить resume.".into()
        } else {
            data.next_read = Some(wait);
            "Участие владельца не требуется.".into()
        };

        if !replacements.is_empty() {
            let ids = replacements.into_iter().collect::<Vec<_>>().join(", ");
            text.push_str(&format!(" Одобрены отзывы {ids}. Повторите add --replace для каждого файла до resume. Продолжение без замены отменит согласие."));
        } else if !live && !self.state.finished() {
            text.push_str(
                " Ведущий процесс отсутствует. Требуется сверка незавершённых выдач через resume.",
            );
            data.next_step = Some(resume.clone());
        } else if self.state.paused() {
            text.push_str(" Новые выдачи приостановлены.");
        }
        if live
            && !self.state.paused()
            && selected.is_some_and(|n| matches!(self.state.status(n), Some(Status::Waiting)))
            && issue.is_none()
        {
            text.insert_str(0, "Шаг будет выбран автоматически после выполнения зависимостей и освобождения ресурсов. ");
        }
        if let Some(n) = selected {
            match self.state.status(n) {
                Some(Status::Running { attempt_id }) => text.insert_str(
                    0,
                    &format!("Выдано {attempt_id}. Дождитесь подтверждённого исхода. "),
                ),
                Some(Status::Skipped { .. } | Status::Succeeded { .. }) => {
                    text.insert_str(0, "Шаг завершён. Для запуска в целом — ")
                }
                Some(Status::Waiting | Status::Held { .. }) if issue.is_some() => {
                    text.insert_str(0, "Шаг остаётся в ожидании. ")
                }
                _ => {}
            }
        }
        data.resolution = text;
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
        if self.closed() || attention && !self.attention(live).is_empty() {
            return Some((self.exit_code(), self.snapshot(id, live, now, open)));
        }
        None
    }

    fn resolve(&self, name: &str) -> Result<String, String> {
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
            [] => Err(format!(
                "unknown node {name}, choose {:?}",
                self.plan.nodes.keys()
            )),
            _ => Err(format!("ambiguous node {name}, choose {choices:?}")),
        }
    }

    pub(super) fn selection(&self, name: &str) -> Result<(String, super::Names), String> {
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
