use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::source::{Condition, Execution};

pub(crate) use super::source::{Map, Values};
pub(crate) type Names = BTreeSet<String>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Target {
    pub base: String,
    pub repository: String,
    #[serde(rename = "repositoryId")]
    pub repository_id: String,
    pub branch: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Plan {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue: Option<Queue>,
    #[schemars(range(min = 2, max = 2))]
    pub version: u8,
    pub workspace: String,
    pub workflow: String,
    #[serde(rename = "jobId")]
    pub job_id: String,
    pub inputs: Values,
    #[serde(rename = "inputArtifacts")]
    pub input_artifacts: Map<String>,
    pub outputs: Map<String>,
    pub execution: Execution,
    pub notifications: Notifications,
    pub resources: Map<usize>,
    pub definitions: Map<Definition>,
    pub nodes: Map<Step>,
    pub reviews: Map<Review>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Review {
    pub max_repairs: usize,
    pub groups: Vec<Map<String>>,
    pub repeat: Names,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum Resolved {
    From { from: String },
    Literal { value: Value, source: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
pub(crate) struct Step {
    #[serde(rename = "timeoutMs", skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(rename = "timedPhases", default, skip_serializing_if = "Vec::is_empty")]
    pub timed_phases: Vec<Phase>,
    pub parent: Option<String>,
    pub check: bool,
    #[serde(rename = "maxRepairs", skip_serializing_if = "Option::is_none")]
    pub max_repairs: Option<usize>,
    #[serde(
        rename = "revokeWith",
        default,
        skip_serializing_if = "Names::is_empty"
    )]
    pub revoke_with: Names,
    pub uses: String,
    pub inputs: Map<Resolved>,
    pub after: Names,
    pub when: Option<Condition>,
    pub resources: Names,
    // Immediate dependencies include calls whose outputs have been traced to a leaf.
    pub needs: Names,
    pub exports: Map<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Definition {
    #[serde(flatten)]
    pub operation: Operation,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(flatten)]
    pub contract: Contract,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(crate) enum Operation {
    Local,
    Command {
        argv: Vec<String>,
    },
    External {
        argv: Vec<String>,
    },
    Approval,
    Agent {
        executor: String,
        #[serde(flatten)]
        task: Task,
    },
    Workflow {
        workflow: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Task {
    Instruction(String),
    Skill(String),
}

impl Operation {
    pub fn argv(&self) -> Option<&[String]> {
        match self {
            Self::Command { argv } | Self::External { argv } => Some(argv),
            Self::Local | Self::Approval | Self::Workflow { .. } | Self::Agent { .. } => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Contract {
    pub inputs: Map<InputSchema>,
    pub outputs: Values,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum InputSchema {
    Intersection {
        #[serde(rename = "type")]
        kind: String,
        schemas: Vec<Value>,
    },
    Single(Value),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Material {
    pub value: Value,
    pub source: String,
    pub attempt_id: Option<String>,
    pub version: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Assignment {
    pub uses: String,
    pub operation: Operation,
    pub outputs: Values,
}

impl Assignment {
    pub fn provider(&self) -> Option<&str> {
        match &self.operation {
            Operation::Agent { executor, .. } => Some(executor),
            _ => None,
        }
    }

    pub fn git(&self) -> bool {
        matches!(self.operation, Operation::Local)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Site {
    pub workspace: String,
    #[serde(flatten)]
    pub launch: Launch,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Launch {
    Git { identity: Option<String> },
    Program { program: String, identity: String },
    Unavailable { message: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Action {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    pub job_id: String,
    pub assignment: Assignment,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work: Option<Work>,
    pub node_id: String,
    pub attempt_id: String,
    pub inputs: Map<Material>,
    pub reason: String,
    pub turn: Turn,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recovery: Vec<Value>,
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub(crate) enum Turn {
    Initial,
    Answer {
        #[serde(rename = "requestId")]
        request_id: String,
        answer: String,
    },
    Repair {
        #[serde(rename = "previousOutputs")]
        previous_outputs: Map<Material>,
        repair: Vec<Feedback>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Feedback {
    pub attempt_id: String,
    pub output: String,
    pub node_id: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub(crate) enum Intent {
    Start(Box<Action>),
    Stop {
        #[serde(rename = "attemptId")]
        attempt_id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub(crate) enum Event {
    ReviewReplacement {
        revision: usize,
        review: Replacement,
    },
    Revise {
        revision: usize,
        plan: Box<Plan>,
    },
    Begin {
        #[serde(rename = "runId")]
        run_id: String,
    },
    Admit {
        #[serde(rename = "attemptId")]
        attempt_id: String,
        site: Site,
    },
    #[serde(rename = "attempt_timeout")]
    AttemptTimeout {
        #[serde(rename = "attemptId")]
        attempt_id: String,
        #[serde(rename = "elapsedMs")]
        elapsed_ms: u64,
    },
    Pause,
    Stop,
    Resume,
    Wake,
    Activity,
    Reconciled {
        #[serde(rename = "attemptId")]
        attempt_id: String,
        outcome: Outcome,
        diagnostics: Diagnostics,
    },
    Answer {
        #[serde(rename = "requestId")]
        request_id: String,
        answer: Answer,
    },
    Cancel,
    Finished {
        #[serde(rename = "attemptId")]
        attempt_id: String,
        outcome: Outcome,
        diagnostics: Diagnostics,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub(crate) enum Outcome {
    Fact { fact: Fact },
    Completed { message: String, outputs: Values },
    Unstarted { message: String, temporary: bool },
    Unknown { message: String },
    Lost { message: String },
    Failed { message: String },
    Blocked { message: String },
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ProgramStart {
    Confirmed,
    NotStarted,
    Unknown,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Diagnostics {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub irreversible_effect: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub program_start: Option<ProgramStart>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_stopped: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pipe_errors: Vec<String>,
    pub duration_ms: u64,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stderr_tail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stdout_tail: Option<String>,
    pub directory: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    pub session: Option<String>,
    pub artifacts: Map<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub(crate) enum Status {
    #[default]
    Waiting,
    Active,
    Running {
        #[serde(rename = "attemptId")]
        attempt_id: String,
    },
    Skipped {
        reason: String,
    },
    Failed {
        reason: String,
    },
    Held {
        reason: String,
    },
    Blocked {
        reason: String,
    },
    Cancelled,
    Succeeded {
        outputs: Map<Material>,
    },
}

impl Status {
    pub(super) fn cause(&self, id: &str) -> String {
        match self {
            Self::Failed { reason }
            | Self::Held { reason }
            | Self::Blocked { reason }
            | Self::Skipped { reason } => format!("{id} → {reason}"),
            Self::Cancelled => format!("{id} cancelled"),
            _ => format!("{id} has no accepted result"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Record {
    pub time: u64,
    pub event: Event,
    pub changes: Map<Status>,
    pub actions: Vec<Intent>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notifications: Vec<Notice>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Answer {
    Text(String),
    Approve,
    Reject,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Request {
    pub request_id: String,
    pub job_id: String,
    pub node_id: String,
    pub operation: String,
    pub attempt_id: Option<String>,
    pub message: String,
    pub inputs: Map<Material>,
    pub workspace: String,
    pub session: Option<String>,
    pub log: Option<String>,
    pub turn: Option<Turn>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replacement: Option<Replacement>,
    #[serde(flatten)]
    pub kind: RequestKind,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum RequestKind {
    Question,
    Approval {
        subject: String,
        revision: String,
        retry: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Chain {
    pub author: String,
    pub verify: String,
    pub candidate: String,
    pub deliver: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Edition {
    pub id: String,
    pub path: String,
    pub text: String,
    pub owner_criteria: Vec<String>,
    pub dependencies: Names,
    pub archived: Map<Archive>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Archive {
    pub text: String,
    pub log: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Sources {
    pub project: String,
    pub workflows: Map<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Replacement {
    pub run_id: String,
    pub job_id: String,
    pub generation: usize,
    pub attempts: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Origin {
    pub name: String,
    pub key: String,
    pub revision: String,
    pub provenance: String,
    pub fields: Map<String>,
    pub requires: Map<String>,
    pub proofs: Map<String>,
    pub document: Option<Document>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Document {
    pub path: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Job {
    pub job_id: String,
    pub workflow: String,
    pub inputs: Names,
    pub source: Option<Origin>,
    pub after: Names,
    pub generation: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Audit {
    pub workflow: String,
    pub group: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Queue {
    pub target: Option<Target>,
    pub editions: Map<Edition>,
    pub retired: Map<Names>,
    pub catalog: Sources,
    pub jobs: Vec<Job>,
    pub revision: usize,
    pub next_id: usize,
    pub order: Vec<String>,
    pub chains: Map<Chain>,
    pub routes: Map<Vec<Phase>>,
    pub audits: Map<Audit>,
    pub auto_merge: bool,
    pub implementation: Option<super::source::Implementation>,
    pub resolve: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Phase {
    Checkout,
    Prepare,
    PrepareBase,
    PrepareResolve,
    Author,
    Capture,
    Copy,
    CheckCopy,
    Execute,
    AcceptCopy,
    Inspect,
    Verify,
    Commit,
    Compare,
    Integrate,
    Resolve,
    Seal,
    Recheck,
    Confirm,
    CheckCriteria,
    CheckTarget,
    FastForward,
    FinishUpdate,
    Cleanup,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Work {
    pub phase: Phase,
    pub answers: Map<String>,
    pub dependencies: Map<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<Submission>,
    pub slot: String,
    pub base: String,
    pub target: String,
    pub source: String,
    pub candidate: String,
    pub tree: String,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Fact {
    ReadyToSeal,
    Partial,
    Changed(String),
    Obstacle(String),
    Defect(String),
    Moved(String),
    Comparison {
        target: String,
        integrated: bool,
        reusable: bool,
    },
    Conflict(String),
    DependencyConflict(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Submission {
    pub message: String,
    pub outputs: Values,
    pub artifacts: Map<String>,
}

pub(crate) enum Next {
    Finish(Outcome),
    Continue(Work),
    Repair(String, String),
    Invalidate(String),
    Wait(String),
    Approval {
        subject: String,
        revision: String,
        message: String,
        approved: Work,
    },
    Resolve(Work, String),
}

pub(crate) type ProcessRule = fn(&Plan, &Action, &Outcome, &Diagnostics) -> Next;

impl Plan {
    pub(crate) fn is_call(&self, node: &str) -> bool {
        matches!(
            self.definitions[&self.nodes[node].uses].operation,
            Operation::Workflow { .. }
        )
    }

    pub(super) fn affected(&self, root: &str) -> Names {
        let mut repeat = Names::from([root.to_owned()]);
        let mut conditional = Names::new();
        loop {
            let size = (repeat.len(), conditional.len());
            for (id, n) in &self.nodes {
                let affected =
                    |reference: &str| repeat.contains(reference.split_once('.').unwrap().0);
                // Expanded inputs point at the producing leaf. A call's own
                // condition, in contrast, controls every descendant.
                if n.when.as_ref().is_some_and(|w| affected(&w.from))
                    || n.parent.as_ref().is_some_and(|p| conditional.contains(p))
                {
                    conditional.insert(id.clone());
                }

                if n.inputs
                    .values()
                    .any(|v| matches!(v,Resolved::From{from} if affected(from)))
                    || !n.revoke_with.is_disjoint(&repeat)
                    || conditional.contains(id)
                {
                    repeat.insert(id.clone());
                }
            }
            if size == (repeat.len(), conditional.len()) {
                return repeat;
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Notifications {
    pub channels: Names,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub long_running_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Notice {
    #[serde(flatten)]
    pub kind: NoticeKind,
    pub job_id: Option<String>,
    pub node_id: Option<String>,
    pub duration_ms: u64,
    pub last_activity: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum NoticeKind {
    LongRunning { threshold_ms: u64 },
    Decision { request_id: String },
    Obstacle,
    Failed,
    Completed,
    Cancelled,
}

#[derive(Debug)]
pub(crate) enum Rejection {
    Request(String),
    Project(String),
    Stale,
    Conflict,
}

impl From<Rejection> for String {
    fn from(error: Rejection) -> Self {
        match error {
            Rejection::Request(message) | Rejection::Project(message) => message,
            Rejection::Conflict => "Изменилась версия запуска".into(),
            Rejection::Stale => "Устаревший запрос".into(),
        }
    }
}
