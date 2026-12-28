use super::activity::{Line, Missing, Observation, Observed, unknown};
use super::delivery::Candidate;
use super::steps::{Attempt, Source, generation, hidden, same_generation};
use super::view::{Address, Advice, Artifact};
use super::{
    Answer, Map, Material, Mode, Operation, Outcome, ProgramStart, Session, Site, Status, Turn,
    Values, WaitReason, Work,
};
use crate::core::Step;
use crate::message::{Message, msg};
use Observed::Known;
use schemars::JsonSchema;
use serde::Serialize;

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum Inspection {
    Nodes(Box<Details>),
    Attempt(Box<AttemptView>),
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum Executor {
    Operation(Operation),
    Git { kind: Git },
}
#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Git {
    Git,
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum Verdict {
    Decided(bool),
    Undecided(Undecided),
}
#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Undecided {
    Pending,
    Skipped,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Details {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    pub job_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation: Option<usize>,
    pub result: Status,
    pub mode: Mode,
    pub nodes: Map<Node>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivery: Option<Candidate>,
    pub artifacts: Vec<Artifact>,
    #[serde(flatten)]
    pub advice: Advice,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Output {
    #[serde(flatten)]
    pub collection: Option<crate::core::Collection>,
    pub source: String,
    pub version: u64,
    pub attempt_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<serde_json::Value>,
}

fn outputs(materials: &Map<Material>, include_value: bool) -> Map<Output> {
    materials
        .iter()
        .map(|(k, m)| {
            (
                k.clone(),
                Output {
                    collection: m.collection.clone(),
                    source: m.source.clone(),
                    version: m.version,
                    attempt_id: m.attempt_id.clone(),
                    artifact: m.artifact.clone(),
                    value: include_value.then(|| m.value.clone()),
                },
            )
        })
        .collect()
}

fn state(status: &Status, include_value: bool) -> Status<Output> {
    match status {
        Status::Succeeded { outputs: ports } => Status::Succeeded {
            outputs: outputs(ports, include_value),
        },
        Status::Running { attempt_id } => Status::Running {
            attempt_id: attempt_id.clone(),
        },
        Status::Skipped { reason } => Status::Skipped {
            reason: reason.clone(),
        },
        Status::Failed { reason } => Status::Failed {
            reason: reason.clone(),
        },
        Status::Blocked { reason } => Status::Blocked {
            reason: reason.clone(),
        },
        Status::Held { reason } => Status::Held {
            reason: reason.clone(),
        },
        Status::Active => Status::Active,
        Status::Waiting => Status::Waiting,
        Status::Cancelled => Status::Cancelled,
    }
}

fn compact_turn(turn: &Turn) -> Turn<Output> {
    match turn {
        Turn::Repair {
            previous_outputs,
            repair,
        } => Turn::Repair {
            previous_outputs: outputs(previous_outputs, false),
            repair: repair.clone(),
        },
        Turn::Answer { request_id, answer } => Turn::Answer {
            request_id: request_id.clone(),
            answer: answer.clone(),
        },
        Turn::Initial => Turn::Initial,
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Node {
    pub attempt_ids: Vec<String>,
    pub state: Status<Output>,
    pub waits: Vec<WaitReason>,
    pub current_turn: Option<Turn<Output>>,
    pub operation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<super::PackageBinding>,
    pub planned: Step,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_agent: Option<super::AgentAssignment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_retry: Option<super::RetryPolicy>,
    pub executor: Executor,
    pub request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site: Option<Site>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<Message>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<DiagnosticFacts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<Line>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<Review>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Review {
    pub author: String,
    pub submission: Status<Output>,
    pub used: usize,
    pub remaining: usize,
    pub max_repairs: usize,
    pub current: bool,
    pub pending: Vec<String>,
    pub verdicts: Map<Check>,
    pub groups: Vec<Map<String>>,
    pub repair: Option<Turn<Output>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolver: Option<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Check {
    pub output: String,
    pub accepted: Verdict,
    pub status: Status<Output>,
    pub version: Option<u64>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Condition {
    #[serde(flatten)]
    pub condition: super::Condition,
    pub matched: bool,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Response {
    pub request_id: String,
    pub message: Message,
    pub answer: Answer,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AttemptView {
    #[serde(flatten)]
    pub address: Address,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<super::PackageBinding>,
    pub executor: Executor,
    pub duration_ms: Observed<u64>,
    pub workflow: String,
    pub needs: Map<Option<Status>>,
    pub when: Observed<Condition>,
    pub resources: super::Names,
    pub inputs: Map<Material>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivery: Option<Candidate>,
    pub requested_outputs: Values,
    pub requested_session: Option<String>,
    pub turn: Turn,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work: Option<Work>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery: Option<Vec<crate::core::Evidence>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response: Option<Response>,
    pub reason: Message,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry: Option<crate::core::RetryOrigin>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_cause: Option<super::RetryCause>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_block: Option<Message>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_attempt_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_outcome: Option<Outcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_decision: Option<Status>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_attempt_id: Option<String>,
    pub session: Observed<String>,
    pub outcome: Observed<Outcome>,
    pub decision: Observed<Status>,
    pub exit_code: Observed<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recorded_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<DiagnosticView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<Line>,
    #[serde(flatten)]
    pub activity: Option<Observation>,
    #[serde(flatten)]
    pub advice: Advice,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiagnosticView {
    #[serde(flatten)]
    pub facts: DiagnosticFacts,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stdout: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stderr: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stdout_tail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stderr_tail: Option<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiagnosticFacts {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reuse: Option<crate::core::Reuse>,
    pub duration_ms: u64,
    pub exit_code: Option<i32>,
    pub directory: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    pub session: Option<String>,
    pub artifacts: Map<String>,
    pub irreversible_effect: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_fact: Option<super::AgentFact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub program_start: Option<ProgramStart>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_stopped: Option<bool>,
    pub pipe_errors: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_head: Option<Result<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conflict_versions: Option<Result<[String; 2], String>>,
}

impl DiagnosticView {
    pub(super) fn new(d: &super::Diagnostics, show_stdout: bool, show_stderr: bool) -> Self {
        Self {
            facts: DiagnosticFacts::from(d),
            stdout: show_stdout.then(|| d.stdout.clone()),
            stderr: show_stderr.then(|| d.stderr.clone()),
            stdout_tail: d.stdout_tail.clone().filter(|_| show_stdout),
            stderr_tail: d.stderr_tail.clone().filter(|_| show_stderr),
        }
    }
}

impl From<&super::Diagnostics> for DiagnosticFacts {
    fn from(d: &super::Diagnostics) -> Self {
        Self {
            reuse: d.reuse.clone(),
            duration_ms: d.duration_ms,
            exit_code: d.exit_code,
            directory: d.directory.clone(),
            workspace: d.workspace.clone(),
            session: d.session.clone(),
            artifacts: d.artifacts.clone(),
            irreversible_effect: d.irreversible_effect,
            agent_fact: d.agent_fact,
            program_start: d.program_start,
            group_stopped: d.group_stopped,
            pipe_errors: d.pipe_errors.clone(),
            source_head: d.source_head.clone(),
            conflict_versions: d.conflict_versions.clone(),
            missing_tool: d.missing_tool.clone(),
        }
    }
}

impl Attempt<'_> {
    fn executor(&self) -> Executor {
        if matches!(self.source, Source::Git) {
            Executor::Git { kind: Git::Git }
        } else {
            Executor::Operation(self.action.assignment.operation.clone())
        }
    }
    fn diagnostics(&self, result: super::steps::Completion) -> DiagnosticView {
        DiagnosticView::new(
            result.diagnostics,
            !self.transferred(),
            !self.transferred() && !matches!(self.source, Source::Agent { .. }),
        )
    }
}

// What the last result of a step says, or the earlier report it confirms.
fn reported<'a>(attempts: &[Attempt<'a>]) -> Option<&'a super::Outcome> {
    let result = attempts.last()?.result.as_ref()?;
    let report = attempts
        .iter()
        .rev()
        .find(|prior| prior.confirmation.is_some_and(|r| r.id == result.id))
        .and_then(|prior| prior.result.as_ref());
    Some(report.unwrap_or(result).outcome)
}

impl Session {
    // One line of the screen does not need the whole inspection.
    pub fn reported(&self, node: &str) -> Option<&str> {
        let attempts: Vec<_> = self
            .current_attempts()
            .filter(|a| a.action.node_id == node)
            .collect();
        match reported(&attempts)? {
            super::Outcome::Completed { message, .. } => Some(message),
            _ => None,
        }
    }

    pub fn inspect(&self, name: &str, run: &str, live: bool) -> Result<Details, Message> {
        self.inspect_at(name, run, live, self.time())
    }

    pub fn inspect_at(
        &self,
        name: &str,
        run: &str,
        live: bool,
        now: u64,
    ) -> Result<Details, Message> {
        let (job, ids) = self.selection(name)?;
        let mut nodes = Map::new();

        let (waits, _) = self.waits(live, now);
        let attention = self.attention(live);
        let node_id = (name != job).then(|| ids.first().unwrap().clone());
        let selected = node_id.as_deref().unwrap_or(&job);
        let issue = attention
            .iter()
            .find(|item| {
                item.progress
                    .node_id
                    .as_deref()
                    .is_some_and(|id| ids.contains(id))
            })
            .or_else(|| attention.first());

        // A direct plan is inspectable before Begin creates its node states.
        let planned_status = |id: &str| self.state.status(id).unwrap_or(&Status::Waiting);
        let mut by_node = Map::<Vec<_>>::new();
        for a in self.current_attempts() {
            by_node.entry(a.action.node_id.clone()).or_default().push(a);
        }
        for id in &ids {
            let step = &self.plan.nodes[id];
            let attempts = by_node.remove(id).unwrap_or_default();
            let package = attempts
                .last()
                .and_then(|a| {
                    let name = a.action.assignment.package.as_ref()?;
                    let info = a.plan.packages.get(name)?;
                    Some(super::PackageBinding::new(name.clone(), info))
                })
                .or_else(|| {
                    let name = self.plan.definitions.get(&step.uses)?.package.as_ref()?;
                    let info = self.plan.packages.get(name)?;
                    Some(super::PackageBinding::new(name.clone(), info))
                });
            let mut info = Node {
                attempt_ids: attempts
                    .iter()
                    .map(|a| a.action.attempt_id.clone())
                    .collect(),
                state: state(planned_status(id), id == &self.plan.job_id),
                waits: waits.get(id).cloned().unwrap_or_default(),
                current_turn: self.state.turn(id).map(compact_turn),
                operation: step.uses.clone(),
                package,
                planned: Step {
                    next_agent: None,
                    next_retry: None,
                    ..step.clone()
                },
                next_agent: self.plan.agent(id),
                next_retry: step.next_retry.clone(),
                executor: attempts.last().map_or_else(
                    || Executor::Operation(self.plan.assignment(id, None).operation),
                    Attempt::executor,
                ),
                request_id: self
                    .state
                    .requests()
                    .values()
                    .find(|q| q.node_id == *id && self.answerable())
                    .map(|q| q.request_id.clone()),
                site: None,
                stop_reason: None,
                notice: None,
                diagnostics: None,
                problem: None,
                message: None,
                review: None,
            };
            if let Some(a) = attempts.last() {
                info.site = a.site.cloned();
                info.notice = a.hidden().then(hidden);
                info.stop_reason = a.expired.then(|| "attempt_timeout".into());
                if let Some(result) = a.result {
                    info.diagnostics = Some(DiagnosticFacts::from(result.diagnostics));
                    let report = attempts
                        .iter()
                        .rev()
                        .find(|prior| prior.confirmation.is_some_and(|r| r.id == result.id));
                    if let Some(problem) = a.problem(None).or_else(|| report?.problem(None)) {
                        info.problem = Some(problem);
                    }
                    if let Some(super::Outcome::Completed { message, .. }) = reported(&attempts) {
                        info.message = Some(message.clone());
                    }
                }
            }
            // Another producer may also repeat this node through a secondary input.
            let reviews = &self.plan.reviews;
            if let Some((author, review)) = reviews
                .iter()
                .find(|(author, r)| {
                    *author == id || &r.owner == id || r.groups.iter().any(|g| g.contains_key(id))
                })
                .or_else(|| match self.plan.approval_source(id) {
                    Some(source) => reviews.get_key_value(source.split_once('.').unwrap().0),
                    None => reviews.iter().find(|(_, r)| r.repeat.contains(id)),
                })
            {
                let owner = &review.owner;
                let mut verdicts = Map::new();
                let mut pending = Vec::new();
                let queue = self.plan.queue.as_ref();
                let chain = queue.and_then(|q| q.chains.get(self.plan.job(author)));
                let integration = chain.filter(|c| c.candidate.as_ref() == Some(author));
                // The author of a Git job also spends the budget of the job. The
                // engine stops at whichever ends first, so show that one.
                let shared = chain
                    .filter(|c| integration.is_some() || c.writers.contains(owner))
                    .map(|c| {
                        let repairs = self.state.repairs();
                        (
                            repairs.get(c.owner()).copied().unwrap_or_default(),
                            c.budget,
                        )
                    });
                let own = (self.state.author_repairs(owner), review.max_repairs);
                let left = |(used, limit): (usize, usize)| limit.saturating_sub(used);
                let (used, max_repairs) = match shared {
                    Some(job) if integration.is_some() || left(job) < left(own) => job,
                    _ => own,
                };
                let turn = self.state.turn(owner);
                let (versions, current) = match (planned_status(author), turn) {
                    (Status::Succeeded { outputs }, _) => (Some(outputs), true),
                    (
                        _,
                        Some(Turn::Repair {
                            previous_outputs, ..
                        }),
                    ) if owner == author => (Some(previous_outputs), false),
                    _ => (None, false),
                };
                for group in &review.groups {
                    for (check, port) in group {
                        let subject = versions.and_then(|v| v.get(port));
                        let status = if self.state.begun() {
                            self.state.review_status(author, subject, check)
                        } else {
                            planned_status(check)
                        };
                        let verdict = match status {
                            Status::Skipped { .. } => Verdict::Undecided(Undecided::Skipped),
                            Status::Succeeded { outputs } => {
                                Verdict::Decided(outputs["accepted"].value == true)
                            }
                            _ => match turn {
                                Some(Turn::Repair { repair, .. })
                                    if !current
                                        && owner != author
                                        && repair.iter().any(|f| f.node_id == *check) =>
                                {
                                    Verdict::Decided(false)
                                }
                                Some(Turn::Repair {
                                    previous_outputs,
                                    repair,
                                }) if !matches!(
                                    planned_status(author),
                                    Status::Succeeded { .. }
                                ) && self.state.latest(check).is_some_and(|a| {
                                    a.inputs.get("subject") == previous_outputs.get(port)
                                }) =>
                                {
                                    Verdict::Decided(repair.iter().all(|f| f.node_id != *check))
                                }
                                _ => Verdict::Undecided(Undecided::Pending),
                            },
                        };
                        if current && matches!(verdict, Verdict::Undecided(Undecided::Pending)) {
                            pending.push(check.clone());
                        }
                        verdicts.insert(
                            check.clone(),
                            Check {
                                output: port.clone(),
                                accepted: verdict,
                                status: state(status, false),
                                version: subject.map(|m| m.version),
                            },
                        );
                    }
                }
                info.review = Some(Review {
                    author: owner.clone(),
                    submission: state(planned_status(author), false),
                    used,
                    remaining: left((used, max_repairs)),
                    max_repairs,
                    current,
                    pending,
                    verdicts,
                    groups: review.groups.clone(),
                    repair: turn.map(compact_turn),
                    resolver: integration
                        .map(|_| queue.and_then(|q| q.resolver()).unwrap_or("manual").into()),
                });
            }
            nodes.insert(id.clone(), info);
        }
        let result = if let Some(id) = &node_id {
            planned_status(id)
        } else if job == self.plan.job_id {
            self.state.result()
        } else {
            planned_status(&job)
        };

        let delivery = self
            .plan
            .queue
            .as_ref()
            .and_then(|q| q.chains.get(&job))
            .filter(|c| name == job || ids.contains(c.version()) || ids.contains(&c.deliver))
            .and_then(|_| self.delivery(&job));
        let mut advice = self.advise(run, live, issue, Some(selected));
        if node_id.is_none() && ids.contains(&job) && self.state.retryable(&self.plan, &job).is_ok()
        {
            advice = self.advise(
                run,
                live,
                attention
                    .iter()
                    .find(|item| item.progress.node_id.as_ref() == Some(&job)),
                Some(&job),
            );
        }
        if let Some(id) = &node_id
            && self.state.automatic(id).is_none()
            && self.state.retryable(&self.plan, id).is_err()
            && issue.is_none_or(|item| {
                item.progress.request_id.is_none()
                    && item.progress.node_id.as_ref().is_none_or(|path| path == id)
            })
            && let Some(attempt) = self.state.current_attempt(id)
        {
            advice.next_read = Some(super::view::attempt_args(run, &attempt.attempt_id));
        }
        Ok(Details {
            node_id,
            generation: generation(&self.plan, &job),
            delivery,
            artifacts: self.exports(Some(&job)),
            job_id: job,
            result: result.clone(),
            mode: self.state.mode(),
            nodes,
            advice,
        })
    }

    pub fn inspect_attempt(&self, a: &Attempt, run: &str, live: bool, now: u64) -> AttemptView {
        let action = a.action;
        let node = &action.node_id;
        let plan = a.plan;
        let job = plan.job(node);
        let step = plan.step(node);
        let workflow = plan
            .queue
            .as_ref()
            .and_then(|q| q.owners().find(|(id, _, _)| *id == job).map(|(_, w, _)| w))
            .unwrap_or(&plan.workflow);
        let needs = step
            .needs
            .iter()
            .map(|id| {
                (
                    id.clone(),
                    self.history[..=a.issued]
                        .iter()
                        .rev()
                        .find_map(|r| r.changes.get(id))
                        .cloned(),
                )
            })
            .collect();
        let when = step
            .when
            .as_ref()
            .map_or(Observed::Missing(Missing::NotApplicable), |w| {
                Known(Condition {
                    condition: w.clone(),
                    matched: true,
                })
            });
        let issuance = self.issuance(a);
        let response = issuance.response.map(|(q, answer)| Response {
            request_id: q.id.clone(),
            message: q.message.clone(),
            answer: answer.clone(),
            subject: q.approval.as_ref().map(|p| p.0.clone()),
            revision: q.approval.as_ref().map(|p| p.1.clone()),
        });
        let previous = issuance
            .previous
            .and_then(|p| self.completions().rev().find(|r| r.id == p.attempt_id));
        let next_attempt_id = self
            .issues()
            .find(|(p, i, x)| {
                *i > a.issued
                    && x.node_id == *node
                    && same_generation(generation(p, node), generation(plan, node))
            })
            .map(|(_, _, x)| x.attempt_id.clone());
        let pending = if live {
            Missing::Pending
        } else {
            Missing::Unknown {
                reason: msg!("Reconciliation is needed"),
            }
        };
        let session = match a.source {
            Source::Agent { .. } => match a.session(None) {
                Some(id) => Known(id.into()),
                None if a.active => Observed::Missing(pending.clone()),
                None => unknown(msg!("The provider did not confirm it")),
            },
            _ => Observed::Missing(Missing::NotApplicable),
        };
        let exit_code = match a.result {
            _ if matches!(a.source, Source::Git) || a.transferred() => {
                Observed::Missing(Missing::NotApplicable)
            }
            Some(r) => r
                .diagnostics
                .exit_code
                .map_or_else(|| unknown(msg!("The exit code was not received")), Known),
            None => Observed::Missing(pending.clone()),
        };
        let decision = match a.result {
            Some(r) if !a.active => r
                .record
                .changes
                .get(node)
                .cloned()
                .map_or(Observed::Missing(Missing::Empty), Known),
            _ => Observed::Missing(pending.clone()),
        };
        let attention = self.attention(live);
        let current = self.plan.nodes.contains_key(node)
            && same_generation(generation(&self.plan, node), generation(plan, node));
        let issue = attention
            .iter()
            .find(|p| current && p.progress.node_id.as_ref() == Some(node))
            .or_else(|| attention.first());
        let package = action.assignment.package.as_ref().and_then(|name| {
            let info = plan.packages.get(name)?;
            Some(super::PackageBinding::new(name.clone(), info))
        });
        AttemptView {
            address: a.address(live, now),
            package,
            executor: a.executor(),
            duration_ms: a.elapsed(live, now),
            workflow: workflow.clone(),
            needs,
            when,
            resources: step.resources.clone(),
            inputs: action.inputs.clone(),
            delivery: self.version(plan, action),
            requested_outputs: action.assignment.outputs.clone(),
            requested_session: action.session.clone(),
            turn: action.turn.clone(),
            work: action.work.clone(),
            recovery: (!action.recovery.is_empty()).then(|| action.public_recovery()),
            response,
            reason: Message::joined(" · ", [issuance.cause, action.reason.as_str().into()]),
            retry: a.action.retry.clone(),
            retry_cause: self.state.retry_cause(&action.attempt_id),
            retry_block: self.state.retry_block(&action.attempt_id).cloned(),
            previous_attempt_id: issuance.previous.map(|p| p.attempt_id.clone()),
            previous_outcome: previous.map(|r| r.outcome.clone()),
            previous_decision: previous.and_then(|r| r.record.changes.get(node)).cloned(),
            next_attempt_id,
            session,
            outcome: a
                .result
                .map_or(Observed::Missing(pending), |r| Known(r.outcome.clone())),
            decision,
            exit_code,
            recorded_at: a.result.map(|r| r.record.time),
            diagnostics: a.result.map(|r| a.diagnostics(r)).or_else(|| {
                a.reuse().map(|policy| {
                    DiagnosticView::new(
                        &super::Diagnostics {
                            reuse: Some(policy.clone()),
                            ..Default::default()
                        },
                        false,
                        false,
                    )
                })
            }),
            problem: a.problem(None),
            activity: None,
            advice: self.advise(run, live, issue, None),
        }
    }
}
