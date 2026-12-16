use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

use super::source::{Condition, Execution};

pub(crate) use super::source::{Map, Values};
pub(crate) type Names = BTreeSet<String>;

#[derive(Clone, Debug, Serialize, JsonSchema)]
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
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum Resolved {
    From { from: String },
    Literal { value: Value, source: String },
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub(crate) struct Step {
    pub parent: Option<String>,
    pub uses: String,
    pub inputs: Map<Resolved>,
    pub after: Names,
    pub when: Option<Condition>,
    pub resources: Names,
    // Immediate dependencies include calls whose outputs have been traced to a leaf.
    pub needs: Names,
    pub exports: Map<String>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub(crate) struct Definition {
    #[serde(flatten)]
    pub operation: Operation,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(flatten)]
    pub contract: Contract,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(crate) enum Operation {
    Command { argv: Vec<String> },
    External { argv: Vec<String> },
    Workflow { workflow: String },
}

impl Operation {
    pub fn argv(&self) -> Option<&[String]> {
        match self {
            Self::Command { argv } | Self::External { argv } => Some(argv),
            Self::Workflow { .. } => None,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, JsonSchema)]
pub(crate) struct Contract {
    pub inputs: Map<InputSchema>,
    pub outputs: Values,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum InputSchema {
    Single(Value),
    Intersection {
        #[serde(rename = "type")]
        kind: String,
        schemas: Vec<Value>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Material {
    pub value: Value,
    pub source: String,
    pub attempt_id: Option<String>,
    pub version: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Action {
    pub node_id: String,
    pub attempt_id: String,
    pub inputs: Map<Material>,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub(crate) enum Intent {
    Start(Action),
    Stop {
        #[serde(rename = "attemptId")]
        attempt_id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub(crate) enum Event {
    Begin,
    Cancel,
    Finished {
        #[serde(rename = "attemptId")]
        attempt_id: String,
        outcome: Outcome,
        diagnostics: Diagnostics,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub(crate) enum Outcome {
    Completed { message: String, outputs: Values },
    Failed { message: String },
    Blocked { message: String },
    Cancelled,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Diagnostics {
    pub duration_ms: u64,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub directory: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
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

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Record {
    pub time: u64,
    pub event: Event,
    pub changes: Map<Status>,
    pub actions: Vec<Intent>,
}
