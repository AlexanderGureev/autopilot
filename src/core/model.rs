pub(crate) use crate::contract::{
    AgentSettings, Counts, Edition, Fact, ModelSettings, Phase, Proof, Role, Submission, Work,
};
use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::source::Execution;
pub(crate) use super::source::{Condition, RetryCause};
use crate::message::{Message, msg};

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

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schemars(extend("oneOf" = [
    {"properties":{"limit":{"const":0}},"not":{"anyOf":[{"required":["on"]},{"required":["delayMs"]}]}},
    {"properties":{"limit":{"minimum":1}},"required":["on","delayMs"]}
]))]
pub(crate) struct RetryPolicy {
    pub limit: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("type" = "integer"))]
    pub delay_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    #[schemars(length(min = 1))]
    pub on: BTreeSet<RetryCause>,
}

impl RetryPolicy {
    pub fn filtered(&self, supports: impl Fn(&RetryCause) -> bool) -> Self {
        let on = self
            .on
            .iter()
            .copied()
            .filter(supports)
            .collect::<BTreeSet<_>>();
        if on.is_empty() {
            Self::default()
        } else {
            Self { on, ..*self }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct ServiceRetry {
    pub phases: Vec<Phase>,
    pub retry: RetryPolicy,
}

pub(super) const PLAN_VERSION: u8 = 3;

fn plan_version<'de, D: serde::Deserializer<'de>>(input: D) -> Result<u8, D::Error> {
    let version: u8 = Deserialize::deserialize(input)?;
    if version != PLAN_VERSION {
        return Err(serde::de::Error::custom(format!(
            "unsupported plan version {version}, expected {PLAN_VERSION}"
        )));
    }
    Ok(version)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct PackageInfo {
    pub commit: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct PackageBinding {
    pub name: String,
    pub commit: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<String>,
}

impl PackageBinding {
    pub fn new(name: String, info: &PackageInfo) -> Self {
        Self {
            name,
            commit: info.commit.clone(),
            sha256: info.sha256.clone(),
            rev: info.rev.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PackageSources {
    pub source_sha256: String,
    pub commit: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<String>,
    pub project: String,
    pub workflows: Map<String>,
}

impl PackageSources {
    pub fn info(&self) -> PackageInfo {
        PackageInfo {
            commit: self.commit.clone(),
            sha256: self.sha256.clone(),
            rev: self.rev.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct AgentAssignment {
    pub name: String,
    pub executor: String,
    #[serde(flatten)]
    pub settings: AgentSettings,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SwitchScope {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
pub(crate) enum SwitchChange {
    Replace {
        agent: AgentAssignment,
        #[serde(skip_serializing_if = "Option::is_none")]
        overrides: Option<ModelSettings>,
    },
    Tune {
        settings: AgentTuning,
    },
    Reset {
        #[schemars(extend("const" = true))]
        reset: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct AgentTuning {
    pub agent: String,
    #[serde(flatten)]
    pub values: ModelSettings,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Membership {
    pub generation: Option<usize>,
    pub version: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Switch {
    pub scope: SwitchScope,
    pub change: SwitchChange,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member: Option<Membership>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Plan {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue: Option<Queue>,
    #[serde(deserialize_with = "plan_version")]
    #[schemars(range(min = PLAN_VERSION, max = PLAN_VERSION))]
    pub version: u8,
    pub workspace: String,
    pub workflow: String,
    #[serde(rename = "jobId")]
    pub job_id: String,
    pub inputs: Values,
    #[serde(rename = "inputArtifacts")]
    pub input_artifacts: Map<String>,
    pub outputs: Map<String>,
    pub execution: Execution<RetryPolicy>,
    pub notifications: Notifications,
    pub resources: Map<usize>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub packages: Map<PackageInfo>,
    #[serde(
        rename = "agentOperations",
        default,
        skip_serializing_if = "Map::is_empty"
    )]
    pub agent_operations: Map<String>,
    #[serde(
        rename = "retryCapabilities",
        default,
        skip_serializing_if = "Map::is_empty"
    )]
    pub retry_capabilities: Map<Vec<RetryCause>>,
    pub definitions: Map<Definition>,
    pub nodes: Map<Step>,
    pub reviews: Map<Review>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Review {
    pub owner: String,
    pub max_repairs: usize,
    pub groups: Vec<Map<String>>,
    pub repeat: Names,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
pub(crate) enum Resolved {
    Shared {
        node: String,
        port: String,
    },
    Rejections {
        #[schemars(length(min = 1))]
        rejections: Names,
    },
    From {
        from: String,
    },
    Literal {
        value: Value,
        source: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
pub(crate) struct Group {
    pub from: String,
    #[serde(rename = "as")]
    pub item: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("type" = "array"))]
    pub members: Option<Vec<String>>,
}

pub(crate) fn group_prepare_node(group_id: &str, version: u64) -> String {
    format!("{group_id}/@prepare/{version}")
}

pub(crate) fn group_release_node(group_id: &str, version: u64) -> String {
    format!("{group_id}/@release/{version}")
}

pub(crate) fn split_group_prepare(id: &str) -> Option<(&str, u64)> {
    let (group, version) = id.rsplit_once("/@prepare/")?;
    let parsed = version
        .parse::<u64>()
        .ok()
        .filter(|n| n.to_string() == version)?;
    Some((group, parsed))
}

pub(crate) fn split_group_release(id: &str) -> Option<(&str, u64)> {
    let (group, version) = id.rsplit_once("/@release/")?;
    let parsed = version
        .parse::<u64>()
        .ok()
        .filter(|n| n.to_string() == version)?;
    Some((group, parsed))
}

pub(crate) fn group_prepare_step(
    group_id: &str,
    attached: bool,
    service_retry: Option<ServiceRetry>,
) -> Step {
    Step {
        uses: "@group-prepare".into(),
        parent: attached.then(|| group_id.to_owned()),
        internal_to: attached.then(|| group_id.to_owned()),
        service_retry,
        ..Default::default()
    }
}

pub(crate) fn group_release_step(group_id: &str, attached: bool, needs: Names) -> Step {
    Step {
        uses: "@group-release".into(),
        parent: attached.then(|| group_id.to_owned()),
        internal_to: attached.then(|| group_id.to_owned()),
        needs,
        ..Default::default()
    }
}

pub(crate) fn group_prepare_definition() -> Definition {
    Definition::local(
        &[],
        &["base"],
        msg!("Create and prepare a temporary worktree for the foreach group"),
        None,
    )
}

pub(crate) fn group_release_definition() -> Definition {
    Definition::local(
        &[],
        &[],
        msg!("Release the temporary worktree of the foreach group"),
        None,
    )
}

pub(crate) fn member_step(group_id: &str, template: &Step, index: usize) -> Step {
    let group = template.foreach.as_ref().expect("foreach template");
    let mut inputs = Map::new();
    for (port, binding) in &template.inputs {
        inputs.insert(
            port.clone(),
            match binding {
                Resolved::Literal { .. } => Resolved::Shared {
                    node: group_id.to_owned(),
                    port: port.clone(),
                },
                _ => binding.clone(),
            },
        );
    }
    inputs.insert(
        group.item.clone(),
        Resolved::From {
            from: format!("{}/{index}", group.from),
        },
    );
    Step {
        timeout_ms: template.timeout_ms,
        retry: template.retry.clone(),
        parent: Some(group_id.to_owned()),
        uses: template.uses.clone(),
        settings: template.settings.clone(),
        agent_call: template.agent_call.clone(),
        next_agent: template.next_agent.clone(),
        next_retry: template.next_retry.clone(),
        inputs,
        resources: template.resources.clone(),
        ..Default::default()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentCall {
    pub operation: String,
    #[serde(flatten)]
    pub overrides: ModelSettings,
    pub inherit_retry: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
pub(crate) struct Step {
    #[serde(rename = "agentCall", skip_serializing_if = "Option::is_none")]
    pub agent_call: Option<Box<AgentCall>>,
    // Only populated in a view of an open run, never in the pinned plan.
    #[serde(rename = "nextAgent", skip_serializing_if = "Option::is_none")]
    pub next_agent: Option<Box<AgentAssignment>>,
    #[serde(rename = "nextRetry", skip_serializing_if = "Option::is_none")]
    pub next_retry: Option<RetryPolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub foreach: Option<Group>,
    #[serde(rename = "internalTo", skip_serializing_if = "Option::is_none")]
    pub internal_to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry: Option<RetryPolicy>,
    #[serde(rename = "serviceRetry", skip_serializing_if = "Option::is_none")]
    pub service_retry: Option<ServiceRetry>,
    #[serde(rename = "timeoutMs", skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(rename = "timedPhases", default, skip_serializing_if = "Vec::is_empty")]
    pub timed_phases: Vec<Phase>,
    #[schemars(extend("type" = "string"))]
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
    #[serde(flatten)]
    pub settings: AgentSettings,
    pub inputs: Map<Resolved>,
    pub after: Names,
    #[schemars(extend("type" = "object"))]
    pub when: Option<Condition>,
    pub resources: Names,
    // Immediate dependencies include calls whose outputs have been traced to a leaf.
    pub needs: Names,
    pub exports: Map<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Definition {
    #[serde(rename = "agentOverrides", skip_serializing_if = "Option::is_none")]
    pub agent_overrides: Option<ModelSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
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
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        reuse: bool,
        #[serde(rename = "programSha256", skip_serializing_if = "Option::is_none")]
        program_sha256: Option<String>,
    },
    Approval,
    Agent {
        agent: String,
        executor: String,
        #[serde(flatten)]
        settings: AgentSettings,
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
    pub fn reusable(&self) -> bool {
        matches!(self, Self::External { reuse: true, .. })
    }

    pub fn pin(&self) -> Option<&str> {
        match self {
            Self::External {
                reuse: true,
                program_sha256,
                ..
            } => program_sha256.as_deref(),
            _ => None,
        }
    }

    pub fn is_program(&self) -> bool {
        match self {
            Self::Command { .. } | Self::External { .. } | Self::Agent { .. } => true,
            Self::Local | Self::Approval | Self::Workflow { .. } => false,
        }
    }

    pub fn argv(&self) -> Option<&[String]> {
        match self {
            Self::Command { argv } | Self::External { argv, .. } => Some(argv),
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Member {
    pub source: String,
    pub version: u64,
    pub attempt_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Collection {
    pub generation: usize,
    pub members: Vec<Member>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Material {
    #[serde(flatten)]
    pub collection: Option<Collection>,
    pub value: Value,
    pub source: String,
    pub attempt_id: Option<String>,
    pub version: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Assignment {
    pub uses: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_sha256: Option<String>,
    pub operation: Operation,
    pub outputs: Values,
}

impl Step {
    pub fn planned_agent_retry(&self) -> Option<&RetryPolicy> {
        let call = self.agent_call.as_ref()?;
        if call.operation == self.uses {
            self.retry.as_ref()
        } else {
            self.service_retry.as_ref().map(|s| &s.retry)
        }
    }

    pub fn retry_change(&self, policy: Option<RetryPolicy>) -> Option<RetryPolicy> {
        policy.filter(|p| Some(p) != self.planned_agent_retry())
    }

    pub fn retry_for(&self, action: &Action) -> Option<&RetryPolicy> {
        match &action.work {
            Some(work) if !work.producer() => self
                .service_retry
                .as_ref()
                .filter(|s| s.phases.contains(&work.phase))
                .map(|s| &s.retry),
            _ => self.retry.as_ref(),
        }
    }
}

impl Material {
    pub fn files(&self) -> impl Iterator<Item = (Option<usize>, u64, &str)> {
        self.artifact
            .as_deref()
            .map(|hash| (None, self.version, hash))
            .into_iter()
            .chain(
                self.collection
                    .iter()
                    .flat_map(|c| c.members.iter().enumerate())
                    .filter_map(|(index, m)| {
                        Some((Some(index), m.version, m.artifact.as_deref()?))
                    }),
            )
    }

    pub fn revision(&self) -> Option<String> {
        if let Some(c) = &self.collection {
            // The journal revision pins exactly one ordered composition per port.
            return Some(format!(
                "g{}:{}:{}",
                c.generation, self.source, self.version
            ));
        }
        Some(format!(
            "{}:{}:{}",
            self.attempt_id.as_deref()?,
            self.source,
            self.version
        ))
    }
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Site {
    pub workspace: String,
    #[serde(flatten)]
    pub launch: Launch,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Launch {
    Git { identity: Option<String> },
    Program { program: String, identity: String },
    Unavailable { message: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Automatic {
    pub cause: RetryCause,
    pub number: usize,
    pub limit: usize,
    pub due_at: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SessionMode {
    Continue,
    New,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum RetryOrigin {
    Automatic {
        #[serde(rename = "attemptId")]
        attempt_id: String,
        #[serde(flatten)]
        details: Automatic,
    },
    Manual {
        #[serde(rename = "attemptId")]
        attempt_id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Action {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reuse: Option<Reuse>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry: Option<RetryOrigin>,
    // Unlike the retry charge this follows a replacement reservation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_mode: Option<SessionMode>,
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
    pub recovery: Vec<Evidence>,
    pub session: Option<String>,
}

// A fresh session receives prior attempts and the owner's explicit answers.
// The transcript keeps the same typed outcomes and turns as the journal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
pub(crate) enum Evidence {
    Answer {
        question: String,
        answer: String,
    },
    Attempt {
        #[serde(rename = "attemptId")]
        attempt_id: String,
        outcome: Box<Outcome>,
        #[serde(skip_serializing_if = "Option::is_none")]
        log: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        stderr: Option<String>,
        artifacts: Map<String>,
        turn: Turn,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "camelCase")]
pub(crate) enum Turn<M = Material> {
    Initial,
    Answer {
        #[serde(rename = "requestId")]
        request_id: String,
        answer: String,
    },
    Repair {
        #[serde(rename = "previousOutputs")]
        previous_outputs: Map<M>,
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "camelCase")]
pub(crate) enum Intent {
    Start(Box<Action>),
    Stop {
        #[serde(rename = "attemptId")]
        attempt_id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "camelCase")]
pub(crate) enum Event {
    Switch {
        #[serde(flatten)]
        rule: Box<Switch>,
    },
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
    Retry {
        #[serde(rename = "nodeId")]
        node_id: String,
        #[serde(rename = "attemptId")]
        attempt_id: String,
        #[serde(rename = "sessionMode")]
        session_mode: SessionMode,
        cursor: usize,
        resume: bool,
    },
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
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

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ProgramStart {
    Confirmed,
    NotStarted,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum AgentFact {
    Transient { status: u16 },
    InvalidResponse,
    ReportedFailure,
    Response,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "decision", rename_all = "camelCase")]
pub(crate) enum ReuseDecision {
    Executed,
    Reused {
        #[serde(rename = "runId")]
        run_id: String,
        #[serde(rename = "attemptId")]
        attempt_id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ReuseReason {
    Pending,
    Continuation,
    Matched,
    NoMatch,
    WithdrawnBeforeAdmission,
    NotStarted,
    UnknownStart,
    Unconfirmed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Reuse {
    pub reason: ReuseReason,
    #[serde(flatten)]
    pub decision: Option<ReuseDecision>,
}

impl Action {
    pub fn is_group_release(&self) -> bool {
        self.work.as_ref().is_some_and(Work::group_release)
    }

    pub fn can_reuse(&self) -> bool {
        matches!(
            &self.reuse,
            Some(Reuse {
                reason: ReuseReason::Pending,
                decision: None
            })
        )
    }

    pub fn artifact_ports(&self) -> impl Iterator<Item = &String> {
        self.assignment
            .outputs
            .iter()
            .filter(|(_, schema)| schema["format"] == "artifact")
            .map(|(port, _)| port)
    }

    pub fn same_inputs(&self, other: &Action, contract: &Contract) -> bool {
        self.inputs.keys().eq(contract.inputs.keys())
            && other.inputs.keys().eq(contract.inputs.keys())
            && contract.inputs.iter().all(|(name, schema)| {
                let left = &self.inputs[name];
                let right = &other.inputs[name];
                if schema.artifact() {
                    left.artifact.is_some() && left.artifact == right.artifact
                } else if schema.artifact_list() {
                    fn hashes(m: &Material) -> Option<Vec<&String>> {
                        let members = &m.collection.as_ref()?.members;
                        (members.len() == m.value.as_array()?.len()).then_some(())?;
                        members
                            .iter()
                            .map(|item| item.artifact.as_ref())
                            .collect::<Option<Vec<_>>>()
                    }
                    matches!((hashes(left), hashes(right)), (Some(a), Some(b)) if a == b)
                } else {
                    left.value == right.value
                }
            })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Diagnostics {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reuse: Option<Reuse>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_fact: Option<AgentFact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conflict_versions: Option<Result<[String; 2], String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_head: Option<Result<String, String>>,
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
    #[schemars(default)]
    pub stdout: String,
    #[schemars(default)]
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

impl Outcome {
    pub fn withdrawn_reservation() -> (Self, Diagnostics) {
        (
            Self::Unstarted {
                message: "withdrawn before admission".into(),
                temporary: false,
            },
            Diagnostics {
                program_start: Some(ProgramStart::NotStarted),
                ..Default::default()
            },
        )
    }
}

impl Diagnostics {
    pub fn transferred(&self) -> bool {
        matches!(
            self.reuse.as_ref().and_then(|r| r.decision.as_ref()),
            Some(ReuseDecision::Reused { .. })
        )
    }

    // A later inspection often knows only the start and the release. What it
    // does not mention stays as the earlier receipt recorded it.
    pub fn or(self, earlier: &Self) -> Self {
        let text = |now: String, before: &String| if now.is_empty() { before.clone() } else { now };
        Self {
            reuse: self.reuse.or_else(|| earlier.reuse.clone()),
            agent_fact: self.agent_fact.or(earlier.agent_fact),
            missing_tool: self.missing_tool.or_else(|| earlier.missing_tool.clone()),
            conflict_versions: self
                .conflict_versions
                .or_else(|| earlier.conflict_versions.clone()),
            source_head: self.source_head.or_else(|| earlier.source_head.clone()),
            irreversible_effect: self.irreversible_effect || earlier.irreversible_effect,
            program_start: self.program_start.or(earlier.program_start),
            group_stopped: self.group_stopped.or(earlier.group_stopped),
            pipe_errors: if self.pipe_errors.is_empty() {
                earlier.pipe_errors.clone()
            } else {
                self.pipe_errors
            },
            duration_ms: self.duration_ms.max(earlier.duration_ms),
            exit_code: self.exit_code.or(earlier.exit_code),
            // The tail continues the head, so the two come from one receipt.
            stderr_tail: self.stderr_tail.or_else(|| {
                earlier
                    .stderr_tail
                    .clone()
                    .filter(|_| self.stderr.is_empty())
            }),
            stdout_tail: self.stdout_tail.or_else(|| {
                earlier
                    .stdout_tail
                    .clone()
                    .filter(|_| self.stdout.is_empty())
            }),
            stdout: text(self.stdout, &earlier.stdout),
            stderr: text(self.stderr, &earlier.stderr),
            directory: self.directory.or_else(|| earlier.directory.clone()),
            workspace: self.workspace.or_else(|| earlier.workspace.clone()),
            session: self.session.or_else(|| earlier.session.clone()),
            artifacts: if self.artifacts.is_empty() {
                earlier.artifacts.clone()
            } else {
                self.artifacts
            },
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "status", rename_all = "camelCase")]
pub(crate) enum Status<M = Material> {
    #[default]
    Waiting,
    Active,
    Running {
        #[serde(rename = "attemptId")]
        attempt_id: String,
    },
    Skipped {
        reason: Message,
    },
    Failed {
        reason: Message,
    },
    Held {
        reason: Message,
    },
    Blocked {
        reason: Message,
    },
    Cancelled,
    Succeeded {
        outputs: Map<M>,
    },
}

impl<M> Status<M> {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Active => "active",
            Self::Running { .. } => "running",
            Self::Skipped { .. } => "skipped",
            Self::Failed { .. } => "failed",
            Self::Held { .. } => "held",
            Self::Blocked { .. } => "blocked",
            Self::Cancelled => "cancelled",
            Self::Succeeded { .. } => "succeeded",
        }
    }

    pub(super) fn cause(&self, id: &str) -> Message {
        match self {
            Self::Failed { reason }
            | Self::Held { reason }
            | Self::Blocked { reason }
            | Self::Skipped { reason } => Message::joined(" → ", [id.into(), reason.clone()]),
            Self::Cancelled => format!("{id} cancelled").into(),
            _ => format!("{id} has no accepted result").into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Record {
    pub time: u64,
    pub event: Event,
    pub changes: Map<Status>,
    pub actions: Vec<Intent>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notifications: Vec<Notice>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Answer {
    Text(String),
    Approve,
    Reject,
}

#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Request {
    pub request_id: String,
    pub job_id: String,
    pub node_id: String,
    pub operation: String,
    pub attempt_id: Option<String>,
    pub message: Message,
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

#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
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
    pub check_documents: bool,
    pub snapshot: String,
    pub output: String,
    pub writers: Names,
    pub author: Option<String>,
    pub budget: usize,
    pub verify: String,
    // An independent delivery accepts the commit of its own verify step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate: Option<String>,
    pub deliver: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Sources {
    pub project: String,
    pub workflows: Map<String>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub packages: Map<PackageSources>,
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
    pub proofs: Map<Proof>,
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
    pub group: Names,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Queue {
    pub target: Option<Target>,
    pub editions: Map<Edition>,
    pub protected: Names,
    pub retired: Map<Names>,
    pub catalog: Sources,
    pub jobs: Vec<Job>,
    pub revision: usize,
    pub next_id: usize,
    pub chains: Map<Chain>,
    pub routes: Map<Vec<Phase>>,
    pub audits: Map<Audit>,
    pub settings: Option<crate::contract::Delivery>,
}

pub(crate) enum Next {
    Finish(Outcome),
    Continue(Work),
    Repair(String, String),
    Accept {
        base: String,
        commit: String,
        message: String,
    },
    Wait(Message),
    Approval {
        subject: String,
        revision: String,
        message: Message,
        approved: Work,
    },
    Resolve(Work, String),
}

type InitialWork = for<'a> fn(
    &Plan,
    &dyn Fn(&str) -> &'a Status,
    &dyn Fn(&str) -> Option<&'a Work>,
    &str,
    &Map<Material>,
    usize,
) -> Option<Work>;

#[derive(Clone, Copy)]
pub(crate) struct ProcessRule {
    pub initial: InitialWork,
    pub assignment: fn(&Plan, &str, Option<Phase>) -> Assignment,
    pub transition: fn(&Plan, &Action, &Outcome, &Diagnostics) -> Next,
    pub reject: fn(&Plan, &str, &Work, String) -> Next,
}

impl Chain {
    pub fn owner(&self) -> &str {
        self.author.as_deref().unwrap_or(&self.snapshot)
    }

    // The step whose commit is accepted.
    pub fn version(&self) -> &str {
        self.candidate.as_deref().unwrap_or(&self.verify)
    }
}

pub(crate) fn input_at<'a>(inputs: &'a Values, key: &str) -> Option<&'a Value> {
    if let Some(value) = inputs.get(key) {
        return Some(value);
    }
    let (name, index) = key.rsplit_once('/')?;
    inputs.get(name)?.get(index.parse::<usize>().ok()?)
}

pub(super) fn is_output_ref(reference: &str) -> bool {
    !reference.starts_with("input.")
        && reference
            .split_once('.')
            .is_some_and(|(_, port)| !port.contains('.'))
}

impl Plan {
    pub(crate) fn dynamic_template<'a>(
        &'a self,
        id: &'a str,
    ) -> Option<(&'a str, &'a Step, usize)> {
        let (group, index) = id.rsplit_once('/')?;
        let index = index
            .parse::<usize>()
            .ok()
            .filter(|n| n.to_string() == index)?;
        let step = self.nodes.get(group)?;
        step.foreach
            .as_ref()
            .filter(|g| g.members.is_none())
            .map(|_| (group, step, index))
    }

    pub(crate) fn step<'a>(&'a self, id: &str) -> std::borrow::Cow<'a, Step> {
        if let Some(step) = self.nodes.get(id) {
            return std::borrow::Cow::Borrowed(step);
        }
        if let Some((group, _)) = split_group_prepare(id) {
            return std::borrow::Cow::Owned(group_prepare_step(group, true, None));
        }
        if let Some((group, _)) = split_group_release(id) {
            return std::borrow::Cow::Owned(group_release_step(group, false, Names::new()));
        }
        let (group, index) = id.rsplit_once('/').expect("planned step");
        let index = index.parse::<usize>().expect("planned member index");
        std::borrow::Cow::Owned(member_step(group, &self.nodes[group], index))
    }

    pub(crate) fn is_call(&self, node: &str) -> bool {
        self.nodes[node].foreach.is_some()
            || matches!(
                self.definitions[&self.nodes[node].uses].operation,
                Operation::Workflow { .. }
            )
    }

    // Data inputs are already traced into consuming leaves. Only a call's
    // condition gates all of its descendants, including independent branches.
    pub(super) fn conditions(&self, id: &str) -> impl Iterator<Item = &str> {
        std::iter::successors(Some(&self.nodes[id]), |n| {
            n.parent.as_ref().map(|p| &self.nodes[p])
        })
        .filter_map(|step| match &step.when {
            Some(Condition::Equal { from, .. }) => Some(from.as_str()),
            _ => None,
        })
    }

    pub(crate) fn affected(&self, root: &str) -> Names {
        let mut repeat = Names::from([root.to_owned()]);
        loop {
            let size = repeat.len();
            for (id, n) in &self.nodes {
                let affected =
                    |reference: &str| repeat.contains(reference.split_once('.').unwrap().0);
                if n.inputs
                    .values()
                    .any(|v| matches!(v, Resolved::From { from } if affected(from)))
                    || n.foreach
                        .as_ref()
                        .is_some_and(|g| is_output_ref(&g.from) && affected(&g.from))
                    || !n.revoke_with.is_disjoint(&repeat)
                    || self.conditions(id).any(affected)
                {
                    repeat.insert(id.clone());
                }
            }
            if size == repeat.len() {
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Notice {
    #[serde(flatten)]
    pub kind: NoticeKind,
    pub job_id: Option<String>,
    pub node_id: Option<String>,
    pub duration_ms: u64,
    pub last_activity: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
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
    Request(Message),
    Project(Message),
    Stale,
    Conflict,
}

impl From<Rejection> for Message {
    fn from(error: Rejection) -> Self {
        match error {
            Rejection::Request(message) | Rejection::Project(message) => message,
            Rejection::Conflict => msg!("The run version has changed"),
            Rejection::Stale => msg!("Stale request"),
        }
    }
}
