// Serializable inputs and results shared by the process rule and its adapters.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
pub(crate) type Map<T> = BTreeMap<String, T>;
type Values = Map<serde_json::Value>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Git {
    pub prepare: Option<Vec<String>>,
    pub verify: Vec<String>,
    #[serde(default)]
    pub max_repairs: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Implementation {
    pub agent: String,
    #[serde(flatten, deserialize_with = "ModelSettings::read")]
    pub settings: ModelSettings,
}

// JSON Schema's \s differs from Rust's Unicode White_Space.
const AGENT_VALUE: &str =
    r"^(?!-)[^\u0000-\u0020\u007f-\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]+$";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct ModelSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(regex(pattern = AGENT_VALUE), extend("type" = "string"))]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(regex(pattern = AGENT_VALUE), extend("type" = "string"))]
    pub effort: Option<String>,
}

impl ModelSettings {
    // Flattening hides the field path from the outer deserializer.
    pub fn read<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let settings: Self = serde_path_to_error::deserialize(d).map_err(D::Error::custom)?;
        Self::validate::<D::Error>(&settings.model, &settings.effort)?;
        Ok(settings)
    }

    fn validate<E: serde::de::Error>(
        model: &Option<String>,
        effort: &Option<String>,
    ) -> Result<(), E> {
        for (field, value) in [("model", model), ("effort", effort)] {
            let Some(value) = value else { continue };
            if value.is_empty()
                || value.starts_with('-')
                || value.chars().any(|c| c.is_whitespace() || c.is_control())
            {
                return Err(E::custom(format!(
                    "{field}: expected nonempty string without whitespace, control characters or leading '-'"
                )));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct AgentSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(regex(pattern = AGENT_VALUE), extend("type" = "string"))]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(regex(pattern = AGENT_VALUE), extend("type" = "string"))]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("type" = "array", "items" = {"type":"string", "pattern":r"^[^\u0000]*$"}))]
    pub args: Option<Vec<String>>,
}

impl From<&ModelSettings> for AgentSettings {
    fn from(options: &ModelSettings) -> Self {
        Self::default().with(options)
    }
}

impl AgentSettings {
    pub fn with(&self, overrides: &ModelSettings) -> Self {
        Self {
            model: overrides.model.as_ref().or(self.model.as_ref()).cloned(),
            effort: overrides.effort.as_ref().or(self.effort.as_ref()).cloned(),
            args: self.args.clone(),
        }
    }

    pub fn read<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let settings: Self = serde_path_to_error::deserialize(d).map_err(D::Error::custom)?;
        ModelSettings::validate::<D::Error>(&settings.model, &settings.effort)?;
        for (index, arg) in settings.args.iter().flatten().enumerate() {
            if arg.contains('\0') {
                return Err(D::Error::custom(format!(
                    "args[{index}]: NUL is not allowed"
                )));
            }
            if matches!(arg.as_str(), "-" | "--") {
                return Err(D::Error::custom(format!(
                    "args[{index}]: reserved argument"
                )));
            }
        }
        Ok(settings)
    }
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

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Phase {
    Checkout,
    Prepare,
    PrepareBase,
    PrepareResolve,
    GroupCheckout,
    PrepareGroup,
    GroupExecute,
    GroupRelease,
    Author,
    Capture,
    Copy,
    Execute,
    AcceptCopy,
    Inspect,
    Verify,
    Commit,
    Integrate,
    Resolve,
    Seal,
    InspectCandidate,
    Recheck,
    Confirm,
    CheckCriteria,
    CheckTarget,
    Cleanup,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Work {
    pub phase: Phase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<usize>,
    pub pins: Map<String>,
    pub dependencies: Map<String>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub saved_files: Map<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<Submission>,
    pub slot: String,
    pub base: String,
    pub target: String,
    pub source: String,
    pub candidate: String,
    pub tree: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Fact {
    ReadyToSeal,
    Changed(String),
    Obstacle(String),
    Defect(String),
    Conflict(String),
    MergeConflict {
        paths: Vec<String>,
        message: String,
        dependency: bool,
    },
    Candidate {
        commit: String,
        job: Result<Counts, String>,
        series: Result<Counts, String>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Submission {
    pub message: String,
    pub outputs: Values,
    pub artifacts: Map<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Role {
    Snapshot,
    Verify,
    Candidate,
    Deliver,
}

impl Role {
    pub fn agent(self, integration: Option<&Integration>) -> Option<&str> {
        match self {
            Self::Candidate => Some(&integration?.resolve),
            _ => None,
        }
    }

    pub fn revision(self, work: &Work, value: &str) -> String {
        match self {
            Self::Candidate => format!(" {},{}", work.target, value),
            _ => format!(" {value}"),
        }
    }

    pub fn timed(self) -> bool {
        matches!(self, Self::Verify | Self::Candidate)
    }
    pub fn reviewable(self) -> bool {
        matches!(self, Self::Snapshot | Self::Candidate)
    }
}

impl Phase {
    pub fn producer(self) -> bool {
        matches!(self, Self::Execute | Self::Author | Self::GroupExecute)
    }
}

impl Work {
    pub fn protected(&self) -> bool {
        matches!(self.phase, Phase::Capture | Phase::Commit | Phase::Seal)
    }
    pub fn manual(&self) -> bool {
        matches!(self.phase, Phase::Seal | Phase::Capture)
    }
    pub fn producer(&self) -> bool {
        self.phase.producer()
    }
    pub fn resolving(&self) -> bool {
        self.phase == Phase::Resolve
    }
    pub fn group_member(&self) -> bool {
        self.phase == Phase::GroupExecute
    }
    pub fn group_checkout(&self) -> bool {
        self.phase == Phase::GroupCheckout
    }
    pub fn group_release(&self) -> bool {
        self.phase == Phase::GroupRelease
    }
}

// Diagnose the removed key before deserializing the required argv.
pub(crate) fn settings<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Git>, D::Error> {
    use serde::de::Error;
    let value = serde_json::Value::deserialize(d)?;
    if value.get("autoMerge").is_some() {
        return Err(D::Error::custom(
            "git.autoMerge removed. Use an approval node before git.deliver for a decision.",
        ));
    }
    serde_json::from_value(value).map_err(D::Error::custom)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Edition {
    pub id: String,
    pub path: String,
    pub text: String,
    pub executable: bool,
    pub owner_criteria: Vec<i64>,
    pub review_paths: [String; 2],
}

impl Edition {
    pub fn file_change(&self, current: &Self) -> Option<String> {
        if self.path != current.path {
            Some(format!(
                "document paths differ: {:?} and {:?}",
                self.path, current.path
            ))
        } else if self.executable != current.executable {
            Some("document executable mode changed".into())
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Proof {
    pub revision: String,
    pub path: String,
    pub executable: bool,
    pub log_revision: String,
    pub log_executable: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Delivery {
    #[serde(flatten)]
    pub git: Git,
    pub resolve: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Counts {
    pub files_changed: u64,
    pub additions: u64,
    pub deletions: u64,
    pub binary_files: u64,
}
