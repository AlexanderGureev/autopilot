use crate::contract::{AgentSettings, Git, Implementation, Integration, Milestone};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

pub(crate) use crate::contract::Map;
pub(crate) type Values = Map<Value>;

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Project {
    #[schemars(range(min = 2, max = 2))]
    pub version: u8,
    #[serde(default)]
    pub execution: Execution<RetryConfig>,
    pub notifications: Option<NotificationSettings>,
    #[serde(default)]
    pub sources: Map<Source>,
    #[serde(default, deserialize_with = "crate::contract::settings")]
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
pub(crate) struct Execution<R> {
    pub queue_workspace: QueueWorkspace,
    #[schemars(range(min = 1))]
    pub max_parallel: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry: Option<R>,
    // Names only. No value ever reaches a plan, the history or a reply.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<String>,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum QueueWorkspace {
    #[default]
    Local,
    Git,
}

impl<R> Default for Execution<R> {
    fn default() -> Self {
        Self {
            queue_workspace: QueueWorkspace::Local,
            max_parallel: 1,
            retry: None,
            env: Vec::new(),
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
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        reuse: bool,
        description: Option<String>,
        argv: Vec<String>,
        #[serde(default, deserialize_with = "schemas")]
        inputs: Values,
        #[serde(default, deserialize_with = "schemas")]
        outputs: Values,
    },
    Approval {
        description: Option<String>,
    },
    #[schemars(extend("oneOf" = [{"required":["instruction"]},{"required":["skill"]}]))]
    Agent {
        description: Option<String>,
        executor: String,
        #[serde(flatten, deserialize_with = "AgentSettings::read")]
        settings: AgentSettings,
        instruction: Option<String>,
        skill: Option<String>,
        #[serde(default, deserialize_with = "schemas")]
        inputs: Values,
        #[serde(default, deserialize_with = "schemas")]
        outputs: Values,
    },
    Workflow {
        description: Option<String>,
        workflow: String,
    },
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub(crate) enum RetryCause {
    Unstarted,
    Transient,
    InvalidResponse,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(extend("oneOf" = [
    {"properties":{"limit":{"const":0}},"not":{"anyOf":[{"required":["on"]},{"required":["delay"]}]}},
    {"properties":{"limit":{"minimum":1}},"required":["on"],"anyOf":[{"required":["delay"]},{"properties":{"on":{"const":["unstarted"]}}}]}
]))]
pub(crate) struct RetryConfig {
    pub limit: usize,
    #[schemars(length(min = 1), extend("uniqueItems" = true, "type" = "array"))]
    pub on: Option<Vec<RetryCause>>,
    #[schemars(regex(pattern = "^[1-9][0-9]*[smh]$"), extend("type" = "string"))]
    pub delay: Option<String>,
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
pub(crate) struct Foreach {
    #[schemars(regex(pattern = r"^input\.[\w-]+$"))]
    pub from: String,
    #[serde(rename = "as")]
    pub item: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Node {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub foreach: Option<Foreach>,
    pub id: String,
    #[serde(flatten, deserialize_with = "AgentSettings::read")]
    pub settings: AgentSettings,
    #[schemars(regex(pattern = "^[1-9][0-9]*[smh]$"))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry: Option<RetryConfig>,
    #[serde(default)]
    pub check: bool,
    #[serde(rename = "maxRepairs")]
    pub max_repairs: Option<usize>,
    pub uses: String,
    #[serde(default)]
    pub inputs: Map<NodeInput>,
    #[serde(default)]
    pub after: Vec<String>,
    pub when: Option<Condition>,
    #[serde(default)]
    pub resources: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
pub(crate) enum NodeInput {
    Direct(Binding),
    Rejections {
        #[schemars(length(min = 1), extend("uniqueItems" = true))]
        rejections: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
pub(crate) enum Binding {
    From {
        from: String,
    },
    Literal {
        #[serde(deserialize_with = "literal")]
        value: Value,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reference {
    pub from: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
pub(crate) enum Condition {
    Equal {
        from: String,
        #[serde(deserialize_with = "literal")]
        eq: Value,
    },
    NonEmpty {
        #[serde(rename = "nonEmpty")]
        non_empty: String,
    },
}

// The source language is TOML, so these maps cannot be the private
// representation of a precise JSON number. Preserve every literal key.
fn literal<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Value, D::Error> {
    serde_json::to_value(toml::Value::deserialize(d)?).map_err(serde::de::Error::custom)
}

fn schemas<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Values, D::Error> {
    Map::<toml::Value>::deserialize(d)?
        .into_iter()
        .map(|(key, raw)| {
            let value = serde_json::to_value(raw).map_err(serde::de::Error::custom)?;
            Ok((key, value))
        })
        .collect()
}

pub(crate) fn parse<T: DeserializeOwned>(file: &str, text: &str) -> Result<T, String> {
    // Numeric overflow can occur while constructing the TOML value, before
    // the typed project or workflow is available for field diagnostics.
    let document = toml::de::DeTable::parse(text)
        .map_err(|e| format!("{file}: expected TOML: {}", e.message()))?;
    let ids = document
        .get_ref()
        .get("nodes")
        .and_then(|v| v.get_ref().as_array())
        .into_iter()
        .flat_map(|nodes| nodes.iter())
        .map(|node| {
            node.get_ref()
                .get("id")
                .and_then(|id| id.get_ref().as_str())
                .unwrap_or_default()
                .to_owned()
        })
        .collect::<Vec<_>>();
    let node = |path: &str| {
        path.strip_prefix("nodes[")
            .and_then(|s| s.split_once(']'))
            .and_then(|(s, _)| s.parse::<usize>().ok())
            .and_then(|i| ids.get(i))
            .map_or("", String::as_str)
    };
    let raw: toml::Value = serde_path_to_error::deserialize(toml::de::Deserializer::from(document))
        .map_err(|e| {
            let path = e.path().to_string();
            format!(
                "{file} {} {path}: expected TOML: {}",
                node(&path),
                e.inner().message()
            )
        })?;

    if file == "autopilot.toml"
        && let Some(old) = raw.get("execution").and_then(|e| e.get("maxRetries"))
    {
        let hint = match old.as_integer() {
            Some(n) if n > 0 => format!("retry = {{ limit = {n}, on = [\"unstarted\"] }}"),
            _ => "remove the field".into(),
        };
        return Err(format!("{file} execution.maxRetries: {hint}"));
    }

    check_json(&raw, file)?;

    let data = serde_json::to_value(raw).map_err(|e| format!("{file}: {e}"))?;

    serde_path_to_error::deserialize(&data).map_err(|e| {
        let path = e.path().to_string();
        let id = node(&path);

        let hint = if path.starts_with("nodes[") && path.contains("inputs.") {
            " (expected from, value or rejections)"
        } else if path.ends_with(".when") {
            " (expected from and eq, or nonEmpty)"
        } else if path.contains("inputs.") {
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
                let mut item = format!("{path}[{i}]");
                if path.ends_with(".nodes")
                    && let Some(id) = v.get("id").and_then(toml::Value::as_str)
                {
                    item.push_str(&format!(" {id}"));
                }
                check_json(v, &item)?;
            }
        }
        _ => {}
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "SourceFields")]
pub(crate) struct Source {
    pub adapter: String,
    #[serde(flatten)]
    pub location: Location,
    pub workflow: String,
    pub inputs: Map<Binding>,
}

// Where the records come from. The adapter decides which of the two it reads.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Location {
    Directory(String),
    Argv(Vec<String>),
}

impl Location {
    pub fn field(&self) -> &'static str {
        match self {
            Self::Directory(_) => "directory",
            Self::Argv(_) => "argv",
        }
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "Source", extend("oneOf" = [{"required":["directory"]},{"required":["argv"]}]))]
struct SourceFields {
    adapter: String,
    #[schemars(extend("type" = "string"))]
    directory: Option<String>,
    #[schemars(length(min = 1), extend("type" = "array",
        "items" = {"type":"string","pattern":r"^[^\x00]*$"},
        "prefixItems" = [{"type":"string","pattern":r"^[^\x00]+$"}]))]
    argv: Option<Vec<String>>,
    workflow: String,
    #[serde(default)]
    inputs: Map<Binding>,
}

impl TryFrom<SourceFields> for Source {
    type Error = String;

    fn try_from(fields: SourceFields) -> Result<Self, String> {
        let location = match (fields.directory, fields.argv) {
            (Some(directory), None) => Location::Directory(directory),
            (None, Some(argv)) => {
                check_argv(&argv).map_err(|e| format!("argv: {e}"))?;
                Location::Argv(argv)
            }
            (Some(_), Some(_)) => return Err("directory excludes argv".into()),
            (None, None) => return Err("expected directory or argv".into()),
        };
        Ok(Self {
            adapter: fields.adapter,
            location,
            workflow: fields.workflow,
            inputs: fields.inputs,
        })
    }
}

pub(super) fn check_argv(argv: &[String]) -> Result<(), String> {
    if argv.first().is_none_or(String::is_empty) || argv.iter().any(|arg| arg.contains('\0')) {
        return Err("expected nonempty argv without NUL".into());
    }
    Ok(())
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct NotificationSettings {
    pub channels: Vec<String>,
    #[schemars(regex(pattern = "^[1-9][0-9]*[smh]$"))]
    pub long_running_after: Option<String>,
}
