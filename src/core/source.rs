use crate::contract::{AgentSettings, Git, Implementation, Integration, Milestone, ModelSettings};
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
    #[serde(default)]
    pub agents: Map<Agent>,
    pub implementation: Option<Implementation>,
    pub integration: Option<Integration>,
    #[serde(default)]
    pub milestones: Vec<Milestone>,
    #[serde(default)]
    pub resources: Map<usize>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub packages: Map<Package>,
    #[serde(default)]
    pub operations: Map<Declaration>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Agent {
    pub executor: String,
    #[serde(flatten, deserialize_with = "AgentSettings::read")]
    pub settings: AgentSettings,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Package {
    #[schemars(length(min = 1))]
    pub git: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1), extend("type" = "string"))]
    pub rev: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GitScheme {
    Https,
    File,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PackageRev<'a> {
    Head,
    Commit(&'a str),
    Branch(&'a str),
    Tag(String),
}

pub(crate) fn segment(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
}

pub(crate) fn is_commit_oid(text: &str) -> bool {
    matches!(text.len(), 40 | 64)
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid_ref_part(rest: &str) -> bool {
    if rest.is_empty()
        || rest.starts_with(['/', '-'])
        || rest.ends_with(['/', '.'])
        || rest.contains("//")
        || rest.contains("..")
        || rest.contains("@{")
    {
        return false;
    }
    if rest.chars().any(|c| {
        c <= ' '
            || c == '\x7f'
            || c.is_control()
            || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\')
    }) {
        return false;
    }
    rest.split('/')
        .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
}

pub(crate) fn parse_rev(rev: Option<&str>) -> Result<PackageRev<'_>, String> {
    let Some(raw) = rev else {
        return Ok(PackageRev::Head);
    };
    if raw.is_empty() {
        return Err("rev: expected nonempty string".into());
    }
    if let Some(rest) = raw.strip_prefix("refs/heads/") {
        if valid_ref_part(rest) {
            return Ok(PackageRev::Branch(raw));
        }
        return Err(format!("rev: invalid branch reference {raw:?}"));
    }
    if let Some(rest) = raw.strip_prefix("refs/tags/") {
        if valid_ref_part(rest) {
            return Ok(PackageRev::Tag(raw.into()));
        }
        return Err(format!("rev: invalid tag reference {raw:?}"));
    }
    if raw.starts_with("refs/") {
        return Err(format!(
            "rev: unsupported reference {raw:?}, expected commit, tag, refs/tags/NAME or refs/heads/NAME"
        ));
    }
    if is_commit_oid(raw) {
        return Ok(PackageRev::Commit(raw));
    }
    if matches!(raw.len(), 40 | 64) && raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("rev: commit hashes must use lowercase hexadecimal digits".into());
    }
    if matches!(raw, "HEAD" | "@") {
        return Err(format!("rev: invalid revision {raw:?}"));
    }
    if valid_ref_part(raw) {
        return Ok(PackageRev::Tag(format!("refs/tags/{raw}")));
    }
    Err(format!("rev: invalid revision {raw:?}"))
}

pub(crate) fn validate_git_url(url: &str) -> Result<GitScheme, String> {
    if url.is_empty() || url.contains('\0') || url.chars().any(|c| c.is_control()) {
        return Err("git: expected nonempty URL without control characters".into());
    }
    if url.contains('?') || url.contains('#') {
        return Err("git: query parameters and URL fragments are not allowed".into());
    }
    if let Some(rest) = url.strip_prefix("https://") {
        if rest.chars().any(|c| c.is_whitespace() || c == '\\') {
            return Err("git: invalid https:// URL".into());
        }
        let Some((authority, path)) = rest.split_once('/') else {
            return Err("git: expected https:// repository URL with path".into());
        };
        if authority.is_empty() {
            return Err("git: expected host in https:// URL".into());
        }
        if authority.contains('@') {
            return Err("git: embedded credentials are not allowed".into());
        }
        let valid_authority = if let Some(after) = authority.strip_prefix('[') {
            let Some((host, tail)) = after.split_once(']') else {
                return Err("git: invalid host in https:// URL".into());
            };
            !host.is_empty()
                && (tail.is_empty()
                    || tail
                        .strip_prefix(':')
                        .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())))
        } else {
            match authority.split_once(':') {
                Some((host, port)) => {
                    !host.is_empty() && !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())
                }
                None => true,
            }
        };
        if !valid_authority || path.is_empty() {
            return Err("git: invalid https:// repository URL".into());
        }
        return Ok(GitScheme::Https);
    }
    if let Some(rest) = url.strip_prefix("file://") {
        if !rest.starts_with('/') {
            let authority = rest.split('/').next().unwrap_or_default();
            if authority.contains('@') {
                return Err("git: embedded credentials are not allowed".into());
            }
            return Err("git: local file:// URL must be an absolute path".into());
        }
        if rest.len() <= 1 || rest.split('/').any(|part| part == "..") {
            return Err("git: invalid local file:// repository path".into());
        }
        return Ok(GitScheme::File);
    }
    Err("git: expected https:// or file:// URL".into())
}

pub(crate) fn validate_packages(packages: &Map<Package>, file: &str) -> Result<(), String> {
    let mut seen = Map::<String>::new();
    for (name, pkg) in packages {
        if !segment(name) {
            return Err(format!(
                "{file} packages.{name}: expected package name segment"
            ));
        }
        let lower = name.to_lowercase();
        if let Some(other) = seen.insert(lower, name.clone()) {
            return Err(format!(
                "{file} packages: ambiguous package names {other:?} and {name:?}"
            ));
        }
        validate_git_url(&pkg.git).map_err(|e| format!("{file} packages.{name}.{e}"))?;
        parse_rev(pkg.rev.as_deref()).map_err(|e| format!("{file} packages.{name}.{e}"))?;
    }
    Ok(())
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
        agent: String,
        #[serde(flatten, deserialize_with = "ModelSettings::read")]
        settings: ModelSettings,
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
    #[serde(flatten, deserialize_with = "ModelSettings::read")]
    pub settings: ModelSettings,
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

// Show a pasteable replacement for one declaration. After the first change,
// other operations with the same settings can reference the new agent.
fn agent_replacement(
    raw: &toml::Value,
    op: &toml::Value,
    executor: &toml::Value,
) -> Result<String, String> {
    let fields = ["executor", "model", "effort", "args"]
        .into_iter()
        .filter_map(|key| op.get(key).map(|value| (key.to_owned(), value.clone())))
        .collect::<toml::Table>();
    let agents = raw.get("agents").and_then(toml::Value::as_table);
    if let Some((name, _)) = agents
        .into_iter()
        .flatten()
        .find(|(name, value)| segment(name) && value.as_table() == Some(&fields))
    {
        return Ok(format!("agent = {name:?}"));
    }

    let base = executor.as_str().filter(|s| segment(s)).unwrap_or("worker");
    let mut name = base.to_owned();
    let mut suffix = 2;
    while agents.is_some_and(|map| map.contains_key(&name)) {
        name = format!("{base}-{suffix}");
        suffix += 1;
    }

    let table = toml::to_string(&fields).map_err(|e| e.to_string())?;
    Ok(format!(
        "agent = {name:?}\n\nAdd a section to autopilot.toml\n[agents.{name}]\n{}",
        table.trim_end()
    ))
}

const AGENT_ARGS: &str = "set args in the agent declaration. For a call with different permissions, define a separate agent and operation";

fn removed(file: &str, location: &str, hint: &str) -> String {
    if let Some((package, _)) = file
        .strip_prefix("autopilot.vendor/")
        .and_then(|s| s.split_once('/'))
    {
        format!("{file} {location}: package {package} needs an updated version with [agents]")
    } else {
        format!("{file} {location}: {hint}")
    }
}

impl Workflow {
    pub(super) fn read(
        file: &str,
        text: &str,
        candidate: impl Fn(&str) -> bool,
    ) -> Result<Self, String> {
        parse_with(file, text, |raw| {
            for node in raw
                .get("nodes")
                .and_then(toml::Value::as_array)
                .into_iter()
                .flatten()
            {
                if node.get("args").is_some() {
                    let id = node
                        .get("id")
                        .and_then(toml::Value::as_str)
                        .unwrap_or("nodes");
                    let hint = if node
                        .get("uses")
                        .and_then(toml::Value::as_str)
                        .is_some_and(&candidate)
                    {
                        "there are no per-candidate args. All candidates use the agent of the shared integration.resolve operation"
                    } else {
                        AGENT_ARGS
                    };
                    return Err(removed(file, &format!("{id}.args"), hint));
                }
            }

            Ok(())
        })
    }
}

fn check_agent_fields(file: &str, raw: &toml::Value) -> Result<(), String> {
    let operations = raw
        .get("operations")
        .and_then(toml::Value::as_table)
        .into_iter()
        .flatten()
        .filter(|(_, op)| op.get("kind").and_then(toml::Value::as_str) == Some("agent"))
        .map(|(name, op)| (format!("operations.{name}"), op));
    let author = raw
        .get("implementation")
        .map(|op| ("implementation".to_owned(), op));
    for (location, op) in author.into_iter().chain(operations) {
        if let Some(executor) = op.get("executor") {
            let replacement = agent_replacement(raw, op, executor)
                .map_err(|e| format!("{file} {location}.executor: {e}"))?;
            let note = if op.get("args").is_some() {
                format!("{AGENT_ARGS}. ")
            } else {
                String::new()
            };
            return Err(removed(
                file,
                &format!("{location}.executor"),
                &format!("{note}Replace the executor and its settings with\n{replacement}"),
            ));
        }
        if op.get("args").is_some() {
            return Err(removed(file, &format!("{location}.args"), AGENT_ARGS));
        }
        // A tagged enum loses the field path on a type mismatch.
        if op.get("agent").is_some_and(|value| !value.is_str()) {
            return Err(format!("{file} {location}.agent: expected a string"));
        }
    }
    Ok(())
}

pub(crate) fn parse<T: DeserializeOwned>(file: &str, text: &str) -> Result<T, String> {
    parse_with(file, text, |_| Ok(()))
}

pub(super) fn parse_with<T: DeserializeOwned>(
    file: &str,
    text: &str,
    prepare: impl FnOnce(&mut toml::Value) -> Result<(), String>,
) -> Result<T, String> {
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
    let mut raw: toml::Value =
        serde_path_to_error::deserialize(toml::de::Deserializer::from(document)).map_err(|e| {
            let path = e.path().to_string();
            format!(
                "{file} {} {path}: expected TOML: {}",
                node(&path),
                e.inner().message()
            )
        })?;

    if file.ends_with("autopilot.toml")
        && let Some(old) = raw.get("execution").and_then(|e| e.get("maxRetries"))
    {
        let hint = match old.as_integer() {
            Some(n) if n > 0 => format!("retry = {{ limit = {n}, on = [\"unstarted\"] }}"),
            _ => "remove the field".into(),
        };
        return Err(format!("{file} execution.maxRetries: {hint}"));
    }

    prepare(&mut raw)?;
    check_json(&raw, file)?;
    if file.ends_with("autopilot.toml") {
        check_agent_fields(file, &raw)?;
    }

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
