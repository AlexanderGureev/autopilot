use schemars::JsonSchema;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

pub(crate) type Map<T> = std::collections::BTreeMap<String, T>;
pub(crate) type Values = Map<Value>;

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Project {
    #[schemars(range(min = 2, max = 2))]
    pub version: u8,
    #[serde(default)]
    pub execution: Execution,
    pub notifications: Option<NotificationSettings>,
    pub source: Option<Source>,
    pub git: Option<Git>,
    pub implementation: Option<Implementation>,
    pub integration: Option<Integration>,
    #[serde(default)]
    pub milestones: Vec<Milestone>,
    #[serde(default)]
    pub resources: Map<usize>,
    #[serde(default)]
    pub operations: Map<Declaration>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase", default)]
pub(crate) struct Execution {
    pub queue_workspace: QueueWorkspace,
    #[schemars(range(min = 1))]
    pub max_parallel: usize,
    pub max_retries: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum QueueWorkspace {
    #[default]
    Local,
    Git,
}

impl Default for Execution {
    fn default() -> Self {
        Self {
            queue_workspace: QueueWorkspace::Local,
            max_parallel: 1,
            max_retries: 0,
            workflow: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub(crate) enum Declaration {
    Command {
        description: Option<String>,
        argv: Vec<String>,
    },
    External {
        description: Option<String>,
        argv: Vec<String>,
        #[serde(default)]
        inputs: Values,
        #[serde(default)]
        outputs: Values,
    },
    Approval {
        description: Option<String>,
    },
    #[schemars(extend("oneOf" = [{"required":["instruction"]},{"required":["skill"]}]))]
    Agent {
        description: Option<String>,
        executor: String,
        instruction: Option<String>,
        skill: Option<String>,
        #[serde(default)]
        inputs: Values,
        #[serde(default)]
        outputs: Values,
    },
    Workflow {
        description: Option<String>,
        workflow: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Workflow {
    #[schemars(range(min = 1, max = 1))]
    pub version: u8,
    pub description: Option<String>,
    #[serde(default)]
    pub inputs: Vec<String>,
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub outputs: Map<Reference>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Node {
    pub id: String,
    #[schemars(regex(pattern = "^[1-9][0-9]*[smh]$"))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<String>,
    #[serde(default)]
    pub check: bool,
    #[serde(rename = "maxRepairs")]
    pub max_repairs: Option<usize>,
    pub uses: String,
    #[serde(default)]
    pub inputs: Map<Binding>,
    #[serde(default)]
    pub after: Vec<String>,
    pub when: Option<Condition>,
    #[serde(default)]
    pub resources: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
pub(crate) enum Binding {
    From { from: String },
    Literal { value: Value },
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reference {
    pub from: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Condition {
    pub from: String,
    pub eq: Value,
}

pub(super) fn parse<T: DeserializeOwned>(file: &str, text: &str) -> Result<T, String> {
    let raw = toml::from_str::<toml::Value>(text)
        .map_err(|e| format!("{file}: expected TOML: {}", e.message()))?;

    check_json(&raw, file)?;

    let data = serde_json::to_value(raw).map_err(|e| format!("{file}: {e}"))?;

    serde_path_to_error::deserialize(&data).map_err(|e| {
        let path = e.path().to_string();
        let id = path
            .strip_prefix("nodes[")
            .and_then(|s| s.split_once(']'))
            .and_then(|(s, _)| s.parse::<usize>().ok())
            .and_then(|i| data["nodes"][i]["id"].as_str())
            .unwrap_or("");

        let hint = if path.contains("inputs.") {
            " (expected { from = ... } or { value = ... })"
        } else if path.contains("outputs.") {
            " (expected { from = ... })"
        } else {
            ""
        };

        format!("{file} {id} {e}{hint}")
    })
}

fn check_json(value: &toml::Value, path: &str) -> Result<(), String> {
    match value {
        toml::Value::Datetime(_) => {
            return Err(format!("{path}: expected JSON value, got TOML date/time"));
        }
        toml::Value::Float(n) if !n.is_finite() => {
            return Err(format!("{path}: expected finite number, got {n}"));
        }
        toml::Value::Table(t) => {
            for (k, v) in t {
                check_json(v, &format!("{path}.{k}"))?;
            }
        }
        toml::Value::Array(a) => {
            for (i, v) in a.iter().enumerate() {
                check_json(v, &format!("{path}[{i}]"))?;
            }
        }
        _ => {}
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Source {
    pub adapter: String,
    pub directory: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Git {
    #[serde(default)]
    pub auto_merge: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Implementation {
    pub executor: String,
    pub prepare: Option<Vec<String>>,
    pub verify: Vec<String>,
    #[serde(default)]
    pub max_repairs: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Integration {
    pub resolve: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Milestone {
    #[schemars(range(min = 1))]
    pub every: usize,
    pub workflow: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct NotificationSettings {
    pub channels: Vec<String>,
    #[schemars(regex(pattern = "^[1-9][0-9]*[smh]$"))]
    pub long_running_after: Option<String>,
}
