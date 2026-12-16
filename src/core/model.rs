use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::source::{Condition, Execution};

pub(crate) use super::source::{Map, Values};
pub(crate) type Names = BTreeSet<String>;

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Plan {
    pub version: u8,
    pub workspace: String,
    pub workflow: String,
    #[serde(rename = "jobId")]
    pub job_id: String,
    pub inputs: Values,
    pub outputs: Map<String>,
    pub execution: Execution,
    pub resources: Map<usize>,
    pub definitions: Map<Definition>,
    pub nodes: Map<Step>,
    pub reviews: Map<Review>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Review {
    pub max_repairs: usize,
    pub groups: Vec<Map<String>>,
    pub repeat: Names,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum Resolved {
    From { from: String },
    Literal { value: Value, source: String },
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Step {
    pub parent: Option<String>,
    pub check: bool,
    #[serde(rename = "maxRepairs")]
    pub max_repairs: usize,
    pub uses: String,
    pub inputs: Map<Resolved>,
    pub after: Names,
    pub when: Option<Condition>,
    pub resources: Names,
    // Immediate dependencies include calls whose outputs have been traced to a leaf.
    pub needs: Names,
    pub exports: Map<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Definition {
    #[serde(flatten)]
    pub operation: Operation,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(flatten)]
    pub contract: Contract,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(crate) enum Operation {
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

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Task {
    Instruction(String),
    Skill(String),
}

impl Operation {
    pub fn argv(&self) -> Option<&[String]> {
        match self {
            Self::Command { argv } | Self::External { argv } => Some(argv),
            Self::Approval | Self::Workflow { .. } | Self::Agent { .. } => None,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Contract {
    pub inputs: Map<InputSchema>,
    pub outputs: Values,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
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
pub(crate) struct Action {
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
    Start(Action),
    Stop {
        #[serde(rename = "attemptId")]
        attempt_id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub(crate) enum Event {
    Begin {
        #[serde(rename = "runId")]
        run_id: String,
    },
    Pause,
    Stop,
    Resume,
    Wake,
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
    Completed { message: String, outputs: Values },
    Unstarted { message: String, temporary: bool },
    Unknown { message: String },
    Lost { message: String },
    Failed { message: String },
    Blocked { message: String },
    Cancelled,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Diagnostics {
    pub duration_ms: u64,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stderr_tail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stdout_tail: Option<String>,
    pub directory: Option<String>,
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
