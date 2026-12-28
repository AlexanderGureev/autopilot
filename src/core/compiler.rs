use serde_json::{Value, json};

use super::model::*;
use super::ports::{validate_schema, validate_value};
use super::source::{
    Binding, Declaration, Execution, NodeInput, Project, RetryConfig, Workflow, check_argv, parse,
    segment,
};
use crate::contract::ModelSettings;
use crate::message::{Message, msg};

#[derive(Debug)]
pub(crate) enum ProjectError {
    Message(Message),
    Reference(Box<ReferenceError>),
}

impl From<String> for ProjectError {
    fn from(message: String) -> Self {
        Self::Message(message.into())
    }
}

impl From<Message> for ProjectError {
    fn from(message: Message) -> Self {
        Self::Message(message)
    }
}

#[derive(Debug, serde::Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReferenceError {
    pub kind: ReferenceKind,
    pub file: String,
    pub node: String,
    pub field: String,
    pub received: String,
    pub available: Names,
}

#[derive(Debug, serde::Serialize, schemars::JsonSchema)]
pub(crate) enum ReferenceKind {
    #[serde(rename = "unknown_operation")]
    Operation,
    #[serde(rename = "unknown_node")]
    Node,
    #[serde(rename = "unknown_output")]
    Output,
    #[serde(rename = "unknown_input")]
    Input,
}

impl Definition {
    pub fn local(
        inputs: &[&str],
        outputs: &[&str],
        description: Message,
        role: Option<Role>,
    ) -> Self {
        let schema = json!({"type":"string","minLength":1});
        Self {
            agent_overrides: None,
            package: None,
            role,
            description: Some(description.english()),
            operation: Operation::Local,
            contract: Contract {
                inputs: inputs
                    .iter()
                    .map(|&s| (s.into(), InputSchema::Single(schema.clone())))
                    .collect(),
                outputs: outputs
                    .iter()
                    .map(|&s| (s.into(), schema.clone()))
                    .collect(),
            },
        }
    }

    pub fn can_check(&self) -> bool {
        matches!(
            self.operation,
            Operation::External { .. } | Operation::Agent { .. }
        ) && self.contract.inputs.contains_key("subject")
            && self
                .contract
                .outputs
                .get("accepted")
                .is_some_and(|schema| schema["type"] == "boolean")
    }
}

impl RetryConfig {
    fn compile(
        &self,
        field: &str,
        supports: impl Fn(RetryCause) -> bool,
    ) -> Result<RetryPolicy, String> {
        if self.limit == 0 {
            if self.on.is_some() || self.delay.is_some() {
                return Err(format!("{field}: on and delay forbidden with limit = 0"));
            }
            return Ok(RetryPolicy::default());
        }
        let mut on = std::collections::BTreeSet::new();
        for (i, &cause) in self.on.iter().flatten().enumerate() {
            if !on.insert(cause) || !supports(cause) {
                return Err(format!(
                    "{field}.on[{i}]: duplicate or unsupported {}",
                    json!(cause)
                ));
            }
        }
        if on.is_empty() {
            return Err(format!("{field}.on: expected nonempty array"));
        }
        let delay = match &self.delay {
            Some(value) => duration_ms(value),
            None if on.iter().eq([&RetryCause::Unstarted]) => Some(0),
            None => None,
        }
        .ok_or_else(|| format!("{field}.delay: expected positive duration with s, m or h"))?;
        Ok(RetryPolicy {
            limit: self.limit,
            delay_ms: Some(delay),
            on,
        })
    }
}

pub(crate) fn workflow_file(name: &str) -> String {
    match name.split_once('.') {
        Some((pkg, wf)) => format!("autopilot.vendor/{pkg}/workflows/{wf}.toml"),
        None => format!("workflows/{name}.toml"),
    }
}

pub(crate) struct Catalog {
    pub(super) execution: Execution<RetryPolicy>,
    capabilities: Map<Vec<RetryCause>>,
    pub(super) configure: fn(&Catalog, &mut Plan, &mut Queue) -> Result<(), String>,
    pub(super) check_calls: fn(&Catalog, &Plan) -> Result<(), String>,
    pub(super) routes: fn(&mut Plan),
    pub config: Project,
    pub protected: Names,
    pub notifications: Notifications,
    pub sources: Sources,
    pub packages: Map<PackageInfo>,
    pub definitions: Map<Definition>,
    pub graphs: Map<Graph>,
}

#[derive(Clone)]
struct ListConsumer {
    path: String,
    item: InputSchema,
    static_only: bool,
}

pub(crate) struct Graph {
    timeouts: Map<u64>,
    retries: Map<RetryPolicy>,
    agents: Map<(AgentSettings, AgentCall)>,
    pub package: Option<String>,
    pub file: String,
    pub source: Workflow,
    pub contract: Contract,
    order: Vec<usize>,
    lists: Map<Vec<ListConsumer>>,
    repeats: bool,
    collected: Names,
    forwarded: Map<String>,
    checked: Names,
}

const INPUT_LIMIT: usize = 128 * 1024;
const PLAN_LIMIT: usize = 8 * 1024 * 1024;

fn limit(bound: String, file: bool) -> String {
    let advice = if file {
        ", use an explicit artifact port"
    } else {
        ""
    };
    format!("limit {bound}{advice}")
}

// The bytes a value takes in the plan. Only a file has another way in.
pub(crate) fn input_size(value: &Value, file: bool) -> Result<usize, String> {
    let size = match value {
        Value::String(text) => text.len(),
        _ => value.to_string().len(),
    };
    if size > INPUT_LIMIT {
        return Err(limit(format!("{INPUT_LIMIT} bytes"), file));
    }
    Ok(size)
}

impl Graph {
    pub(super) fn bind(&self, job: &str, args: &[String]) -> Result<Values, String> {
        let expected = &self.contract.inputs;
        let forms = || {
            expected
                .iter()
                .map(|(name, schema)| format!("--input {name}=<{}>", schema.kind().unwrap()))
                .collect::<Vec<_>>()
        };

        let mut values = Values::new();
        for arg in args {
            let (name, raw) = arg.split_once('=').ok_or_else(|| {
                format!("{job}: expected --input name=value, inputs {:?}", forms())
            })?;
            let schema = expected
                .get(name)
                .ok_or_else(|| format!("{job} input.{name}: unexpected, expected {:?}", forms()))?;
            let kind = schema.kind().unwrap();
            let problem = |reason: &str| {
                format!("{job} input.{name}: {reason}, expected --input {name}=<{kind}>")
            };
            if values.contains_key(name) {
                return Err(problem("duplicate input"));
            }

            let value = match kind {
                "string" | "artifact" => Value::String(raw.into()),
                _ => super::ports::json_value(raw).map_err(|e| problem(&format!("type: {e}")))?,
            };
            self.validate_input(name, &value).map_err(|e| problem(&e))?;
            values.insert(name.into(), value);
        }

        if let Some(name) = expected.keys().find(|k| !values.contains_key(*k)) {
            return Err(format!(
                "{job} input.{name}: missing, expected {:?}",
                forms()
            ));
        }

        Ok(values)
    }

    pub(crate) fn validate_input(&self, name: &str, value: &Value) -> Result<(), String> {
        if let Some(consumers) = self.lists.get(name) {
            for ListConsumer { path, item, .. } in consumers {
                let items = value
                    .as_array()
                    .ok_or_else(|| format!("{path}: expected array"))?;
                for (index, value) in items.iter().enumerate() {
                    item.validate(value)
                        .map_err(|e| format!("{path}[{index}]: {e}"))?;
                }
            }
        } else if self.contract.inputs[name].artifact_list() {
            return Err("artifact items require foreach".into());
        }
        self.contract.inputs[name].validate(value)
    }

    pub(super) fn assign(
        &self,
        plan: &mut Plan,
        job: &str,
        source: Option<&Origin>,
        values: Values,
        total: &mut usize,
    ) -> Result<Map<Resolved>, Rejection> {
        let mut bindings = Map::new();
        for (name, value) in values {
            let key = if plan.queue.is_some() {
                format!("{job}/{name}")
            } else {
                name.clone()
            };
            if !self.contract.inputs[&name].artifact() {
                let file = source.is_none_or(|s| s.document.is_some());
                let place =
                    || source.map_or_else(|| job.to_owned(), |s| format!("{}:{}", s.name, s.key));
                let refused =
                    |e| Rejection::Request(format!("{} input.{name}: {e}", place()).into());
                *total += input_size(&value, file).map_err(refused)?;
                if *total > PLAN_LIMIT {
                    let bound = format!("{PLAN_LIMIT} bytes for all inputs of the plan");
                    return Err(refused(limit(bound, file)));
                }
            }

            bindings.insert(
                name,
                Resolved::From {
                    from: format!("input.{key}"),
                },
            );
            plan.inputs.insert(key, value);
        }

        Ok(bindings)
    }
}

impl Project {
    pub(crate) fn read(project: &str) -> Result<Self, String> {
        Self::read_file("autopilot.toml", project)
    }

    pub(crate) fn read_agents(text: &str) -> Result<Self, String> {
        let file = "autopilot.toml";
        let project = super::source::parse_with(file, text, |raw| {
            if let Some(table) = raw.as_table_mut() {
                table.remove("packages");
            }
            Ok(())
        })?;
        Self::validate(file, project)
    }

    fn read_file(file: &str, project: &str) -> Result<Self, String> {
        Self::validate(file, parse(file, project)?)
    }

    fn validate(file: &str, project: Self) -> Result<Self, String> {
        if project.version != 2 || project.execution.max_parallel == 0 {
            return Err(format!(
                "{file}: expected version 2 and positive maxParallel, got {} and {}",
                project.version, project.execution.max_parallel
            ));
        }

        for (index, name) in project.execution.env.iter().enumerate() {
            let valid = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
            // It can be a whole NAME=secret by mistake, so do not repeat it.
            if !valid {
                return Err(format!(
                    "{file} execution.env[{index}]: expected only the name of a variable, without its value"
                ));
            }
            if name.starts_with("AUTOPILOT_") {
                return Err(format!(
                    "{file} execution.env[{index}]: names beginning with AUTOPILOT_ are reserved"
                ));
            }
        }

        super::source::validate_packages(&project.packages, file)?;

        Ok(project)
    }

    pub(crate) fn check_agents(
        &self,
        file: &str,
        check: &impl Fn(&str, &AgentSettings) -> Result<(), String>,
    ) -> Result<(), String> {
        for (name, agent) in &self.agents {
            if !segment(name) {
                return Err(format!("{file} agents.{name}: expected agent name"));
            }
            if !segment(&agent.executor) {
                return Err(format!(
                    "{file} agents.{name}.executor: expected executor name"
                ));
            }
            check(&agent.executor, &agent.settings)
                .map_err(|e| format!("{file} agents.{name} {}: {e}", agent.executor))?;
        }

        let reference = |location: &str, name: &str, settings: &ModelSettings| {
            let agent = self.agents.get(name).ok_or_else(|| {
                format!(
                    "{file} {location}.agent: unknown agent {name:?}, available {:?}",
                    self.agents.keys()
                )
            })?;
            check(&agent.executor, &AgentSettings::from(settings))
                .map_err(|e| format!("{file} {location} {}: {e}", agent.executor))
        };
        if let Some(author) = &self.implementation {
            reference("implementation", &author.agent, &author.settings)?;
        }
        for (key, op) in &self.operations {
            if let Declaration::Agent {
                agent, settings, ..
            } = op
            {
                reference(&format!("operations.{key}"), agent, settings)?;
            }
        }
        Ok(())
    }

    pub(crate) fn agent_operation(
        &self,
        name: &str,
        settings: &ModelSettings,
        package: Option<&str>,
        task: Task,
    ) -> Operation {
        let agent = &self.agents[name];
        Operation::Agent {
            agent: package.map_or_else(|| name.into(), |pkg| format!("{pkg}.{name}")),
            executor: agent.executor.clone(),
            settings: agent.settings.with(settings),
            task,
        }
    }
}

impl Catalog {
    pub(crate) fn compile(
        sources: &Sources,
        capabilities: Map<Vec<RetryCause>>,
        check_agent: impl Fn(&str, &AgentSettings) -> Result<(), String>,
        register: fn(&Project, &mut Map<Definition>) -> Result<Map<Workflow>, String>,
        configure: fn(&Catalog, &mut Plan, &mut Queue) -> Result<(), String>,
        check_calls: fn(&Catalog, &Plan) -> Result<(), String>,
        routes: fn(&mut Plan),
    ) -> Result<Self, ProjectError> {
        let mut project = Project::read(&sources.project)?;
        project.check_agents("autopilot.toml", &check_agent)?;

        for (name, count) in &project.resources {
            if !segment(name) || *count == 0 {
                return Err(format!(
                    "autopilot.toml resources.{name}: expected positive capacity, got {count}"
                )
                .into());
            }
        }

        let declarations = std::mem::take(&mut project.operations);
        let execution = &project.execution;
        let mut catalog = Self {
            capabilities,
            execution: Execution {
                queue_workspace: execution.queue_workspace,
                max_parallel: execution.max_parallel,
                retry: execution
                    .retry
                    .as_ref()
                    .map(|r| r.compile("autopilot.toml execution.retry", |_| true))
                    .transpose()?,
                env: execution.env.clone(),
            },
            configure,
            check_calls,
            routes,
            notifications: notifications(project.notifications.take())
                .map_err(|e| format!("autopilot.toml notifications: {e}"))?,
            config: project,
            protected: Names::new(),
            sources: sources.clone(),
            packages: Map::new(),
            definitions: Map::new(),
            graphs: Map::new(),
        };

        let mut op_origins = Map::<String>::new();
        for (uses, decl) in declarations {
            let Some((name, version)) = uses.split_once('@') else {
                return Err(format!("autopilot.toml: expected name@version, got {uses}").into());
            };

            if !name.split('.').all(segment) || !version.split('.').all(segment) {
                return Err(format!("autopilot.toml: expected name@version, got {uses}").into());
            }

            let def = definition(&catalog.config, decl, None)
                .map_err(|e| format!("autopilot.toml operations.{uses}: {e}"))?;

            op_origins.insert(uses.clone(), "autopilot.toml".into());
            catalog.definitions.insert(uses, def);
        }

        let mut seen_packages = Map::<String>::new();
        let mut pkg_local_ops = Map::<Map<String>>::new();
        let mut pkg_workflows = Map::<Map<(String, String, Workflow)>>::new();
        for (pkg_name, pkg_src) in &sources.packages {
            if !segment(pkg_name) {
                return Err(format!("packages.{pkg_name}: expected package name segment").into());
            }
            let lower = pkg_name.to_lowercase();
            if let Some(other) = seen_packages.insert(lower, pkg_name.clone()) {
                return Err(format!(
                    "packages: ambiguous package names {other:?} and {pkg_name:?}"
                )
                .into());
            }

            let pkg_file = format!("autopilot.vendor/{pkg_name}/autopilot.toml");
            let mut pkg_project = Project::read_file(&pkg_file, &pkg_src.project)?;
            pkg_project.check_agents(&pkg_file, &check_agent)?;
            if !pkg_project.packages.is_empty() {
                return Err(format!(
                    "{pkg_file}: package {pkg_name} cannot declare its own [packages]"
                )
                .into());
            }

            catalog.packages.insert(pkg_name.clone(), pkg_src.info());
            let mut local_ops = Map::new();
            let origin = format!("package {pkg_name} ({pkg_file})");
            for (raw_uses, decl) in std::mem::take(&mut pkg_project.operations) {
                let Some((name, version)) = raw_uses.split_once('@') else {
                    return Err(format!("{pkg_file}: expected name@version, got {raw_uses}").into());
                };
                if !name.split('.').all(segment) || !version.split('.').all(segment) {
                    return Err(format!("{pkg_file}: expected name@version, got {raw_uses}").into());
                }

                let def = definition(&pkg_project, decl, Some(pkg_name))
                    .map_err(|e| format!("{pkg_file} operations.{raw_uses}: {e}"))?;
                let qualified = format!("{pkg_name}.{raw_uses}");
                if let Some(previous) = op_origins.insert(qualified.clone(), origin.clone()) {
                    return Err(format!(
                        "operation {qualified} conflicts between {previous} and {origin}"
                    )
                    .into());
                }
                local_ops.insert(raw_uses, qualified.clone());
                catalog.definitions.insert(qualified, def);
            }
            pkg_local_ops.insert(pkg_name.clone(), local_ops);

            let mut workflows = Map::new();
            for (raw_wf, text) in &pkg_src.workflows {
                let wf_file = format!("autopilot.vendor/{pkg_name}/workflows/{raw_wf}.toml");
                let wf = Workflow::read(&wf_file, text, |_| false)?;
                if !segment(raw_wf) || wf.version != 1 {
                    return Err(format!(
                        "{wf_file}: expected workflow name and version 1, got {raw_wf}@{}",
                        wf.version
                    )
                    .into());
                }
                workflows.insert(
                    raw_wf.clone(),
                    (format!("{pkg_name}.{raw_wf}"), wf_file, wf),
                );
            }
            pkg_workflows.insert(pkg_name.clone(), workflows);
        }

        let non_builtin_ops: Names = catalog.definitions.keys().cloned().collect();
        let builtin_wfs = register(&catalog.config, &mut catalog.definitions)?;
        let builtin_ops: Names = catalog
            .definitions
            .keys()
            .filter(|k| !non_builtin_ops.contains(*k))
            .cloned()
            .collect();
        let builtin_wf_names: Names = builtin_wfs.keys().cloned().collect();

        for (pkg_name, local_ops) in &pkg_local_ops {
            let pkg_file = format!("autopilot.vendor/{pkg_name}/autopilot.toml");
            let own_wfs = &pkg_workflows[pkg_name];
            for (raw_uses, qualified) in local_ops {
                if let Operation::Workflow { workflow } =
                    &mut catalog.definitions.get_mut(qualified).unwrap().operation
                {
                    if let Some((qualified_wf, ..)) = own_wfs.get(workflow.as_str()) {
                        *workflow = qualified_wf.clone();
                    } else if !builtin_wf_names.contains(workflow.as_str()) {
                        return Err(format!(
                            "{pkg_file} operations.{raw_uses}: package {pkg_name} requires workflow {workflow:?}, which is missing from package {pkg_name} and consumer built-in workflows"
                        )
                        .into());
                    }
                }
            }
        }

        let mut wf_origins = Map::<String>::new();
        let mut pending = Map::<(Option<String>, String, Workflow)>::new();
        for (name, source) in builtin_wfs {
            wf_origins.insert(name.clone(), "built-in".into());
            pending.insert(
                name.clone(),
                (None, format!("workflows/{name}.toml"), source),
            );
        }

        for (name, text) in &sources.workflows {
            let file = format!("workflows/{name}.toml");
            let source = Workflow::read(&file, text, |uses| {
                catalog
                    .definitions
                    .get(uses)
                    .is_some_and(|d| d.role == Some(Role::Candidate))
            })?;
            if !segment(name) || source.version != 1 {
                return Err(format!(
                    "{file}: expected workflow name and version 1, got {name}@{}",
                    source.version
                )
                .into());
            }

            if let Some(previous) = wf_origins.insert(name.clone(), file.clone()) {
                return Err(format!(
                    "{file}: workflow name {name} already registered by {previous}"
                )
                .into());
            }
            pending.insert(name.clone(), (None, file, source));
        }

        for (pkg_name, workflows) in pkg_workflows {
            let own_ops = &pkg_local_ops[&pkg_name];
            for (_, (qualified_wf, wf_file, mut wf)) in workflows {
                for node in &mut wf.nodes {
                    if let Some(qualified_op) = own_ops.get(&node.uses) {
                        node.uses = qualified_op.clone();
                    } else if !builtin_ops.contains(&node.uses) {
                        let stem = node.uses.split('@').next().unwrap();
                        let available = own_ops
                            .keys()
                            .chain(builtin_ops.iter())
                            .filter(|key| key.split('@').next() == Some(stem))
                            .cloned()
                            .collect();
                        return Err(ProjectError::Reference(Box::new(ReferenceError {
                            kind: ReferenceKind::Operation,
                            file: wf_file,
                            node: node.id.clone(),
                            field: "uses".into(),
                            received: node.uses.clone(),
                            available,
                        })));
                    }
                }
                let origin = format!("package {pkg_name} ({wf_file})");
                if let Some(previous) = wf_origins.insert(qualified_wf.clone(), origin.clone()) {
                    return Err(format!(
                        "workflow {qualified_wf} conflicts between {previous} and {origin}"
                    )
                    .into());
                }
                pending.insert(qualified_wf, (Some(pkg_name.clone()), wf_file, wf));
            }
        }

        for (uses, def) in &catalog.definitions {
            if def.package.is_none()
                && let Operation::Workflow { workflow } = &def.operation
                && !pending.contains_key(workflow)
            {
                return Err(
                    format!("autopilot.toml {uses}: missing {}", workflow_file(workflow)).into(),
                );
            }
        }

        // Resolve the contracts of callees before checking their callers.
        while !pending.is_empty() {
            let unresolved = |uses: &str| {
                matches!(
                    catalog.definitions.get(uses).map(|d| &d.operation),
                    Some(Operation::Workflow { workflow }) if pending.contains_key(workflow)
                )
            };

            let ready = pending
                .iter()
                .find(|(_, (_, _, g))| g.nodes.iter().all(|n| !unresolved(&n.uses)));

            let Some((name, _)) = ready else {
                let (_, (_, file, g)) = pending.first_key_value().unwrap();
                let node = g.nodes.iter().find(|n| unresolved(&n.uses)).unwrap();

                return Err(format!(
                    "{file} {}: expected acyclic calls, recursion via {} among {:?}",
                    node.id,
                    node.uses,
                    pending.keys()
                )
                .into());
            };

            let name = name.clone();
            let (package, file, source) = pending.remove(&name).unwrap();
            let graph = catalog
                .check(&file, package, source, &check_agent)
                .map_err(|error| match error {
                    ProjectError::Message(message) => {
                        ProjectError::Message(Message::joined(" ", [file.as_str().into(), message]))
                    }
                    other => other,
                })?;

            for def in catalog.definitions.values_mut() {
                if let Operation::Workflow { workflow } = &def.operation
                    && workflow == &name
                {
                    def.contract = graph.contract.clone();
                }
            }

            catalog.graphs.insert(name, graph);
        }

        Ok(catalog)
    }

    fn check(
        &self,
        file: &str,
        package: Option<String>,
        source: Workflow,
        check_agent: &impl Fn(&str, &AgentSettings) -> Result<(), String>,
    ) -> Result<Graph, ProjectError> {
        let unknown = |kind, node: &str, field: &str, received: &str, available| {
            ProjectError::Reference(Box::new(ReferenceError {
                kind,
                file: file.into(),
                node: node.into(),
                field: field.into(),
                received: received.into(),
                available,
            }))
        };

        let mut contract = Contract::default();
        for name in &source.inputs {
            if !segment(name)
                || contract
                    .inputs
                    .insert(name.clone(), InputSchema::Single(json!({})))
                    .is_some()
            {
                return Err(format!("inputs: expected unique port name, got {name:?}").into());
            }
        }

        let mut nodes = Map::new();

        for (index, node) in source.nodes.iter().enumerate() {
            let id = &node.id;

            if !segment(id) || id == "input" || nodes.insert(id.clone(), index).is_some() {
                return Err(format!("expected unique non-reserved node id, got {id:?}").into());
            }

            if !self.definitions.contains_key(&node.uses) {
                let name = node.uses.split('@').next().unwrap();
                let versions = self
                    .definitions
                    .keys()
                    .filter(|key| key.split('@').next() == Some(name))
                    .cloned()
                    .collect();
                return Err(unknown(
                    ReferenceKind::Operation,
                    id,
                    "uses",
                    &node.uses,
                    versions,
                ));
            }

            for r in &node.resources {
                if !self.config.resources.contains_key(r) {
                    let message = match &package {
                        Some(pkg) => format!(
                            "{id}: package {pkg} requires consumer resource {r} with capacity >= 1"
                        ),
                        None => {
                            format!(
                                "{id}: expected resource with capacity >= 1, got undeclared {r}"
                            )
                        }
                    };
                    return Err(message.into());
                }
            }
        }

        let output =
            |reference: &str, node: Option<&str>, field: &str| -> Result<&Value, ProjectError> {
                let invalid = || {
                    let location =
                        node.map_or_else(|| field.to_owned(), |id| format!("{id}.{field}"));
                    ProjectError::from(format!(
                        "{location}: expected local node.output, got {reference:?}"
                    ))
                };
                let (id, port) = reference
                    .split_once('.')
                    .filter(|(id, port)| segment(id) && segment(port))
                    .ok_or_else(invalid)?;
                let Some(&index) = nodes.get(id) else {
                    let consumer = node.ok_or_else(invalid)?;
                    let available = source
                        .nodes
                        .iter()
                        .filter(|n| {
                            n.id != consumer
                                && self.definitions[&n.uses]
                                    .contract
                                    .outputs
                                    .contains_key(port)
                        })
                        .map(|n| format!("{}.{port}", n.id))
                        .collect();
                    return Err(unknown(
                        ReferenceKind::Node,
                        consumer,
                        field,
                        reference,
                        available,
                    ));
                };

                let producer = &source.nodes[index];
                let outputs = &self.definitions[&producer.uses].contract.outputs;
                if let Some(schema) = outputs.get(port) {
                    return Ok(schema);
                }
                let consumer = node.ok_or_else(invalid)?;
                let available = outputs.keys().map(|key| format!("{id}.{key}")).collect();
                Err(unknown(
                    ReferenceKind::Output,
                    consumer,
                    field,
                    reference,
                    available,
                ))
            };

        let mut retries = Map::new();
        let mut timeouts = Map::new();
        let mut agents = Map::new();
        let mut incoming = Map::new();
        let mut lists: Map<Vec<ListConsumer>> = Map::new();
        let mut repeats = false;
        let mut checked = Names::new();

        for node in &source.nodes {
            let id = &node.id;
            let def = &self.definitions[&node.uses];
            let operation = def
                .role
                .and_then(|role| role.agent(self.config.integration.as_ref()))
                .unwrap_or(&node.uses);
            if let Operation::Agent {
                executor, settings, ..
            } = &self.definitions[operation].operation
            {
                check_agent(executor, &AgentSettings::from(&node.settings))
                    .map_err(|e| format!("{id} {executor}: {e}"))?;
                agents.insert(
                    id.clone(),
                    (
                        settings.with(&node.settings),
                        AgentCall {
                            operation: operation.into(),
                            overrides: node.settings.clone(),
                            inherit_retry: node.retry.is_none() && def.operation.is_program(),
                        },
                    ),
                );
            } else if node.settings.model.is_some() {
                return Err(format!("{id}.model requires an agent").into());
            } else if node.settings.effort.is_some() {
                return Err(format!("{id}.effort requires an agent").into());
            }

            if def.operation.is_program() {
                let supports = |cause| {
                    cause == RetryCause::Unstarted
                        || matches!(&def.operation,
                    Operation::Agent { executor, .. } if self.capabilities.get(executor).is_some_and(|causes| causes.contains(&cause)))
                };
                if let Some(config) = &node.retry {
                    retries.insert(
                        id.clone(),
                        config.compile(&format!("{id}.retry"), supports)?,
                    );
                } else if let Some(project) = &self.execution.retry {
                    retries.insert(id.clone(), project.filtered(|c| supports(*c)));
                }
            } else if node.retry.is_some() {
                return Err(format!("{id}.retry requires a declared program").into());
            }

            if let Some(value) = &node.timeout {
                if !def.operation.is_program() && !def.role.is_some_and(Role::timed) {
                    return Err(format!("{id}.timeout requires a managed program").into());
                }
                let ms = duration_ms(value).ok_or_else(|| {
                    format!("{id}.timeout: expected positive duration with s, m or h")
                })?;
                timeouts.insert(id.clone(), ms);
            }
            let expected = &def.contract.inputs;
            let external = matches!(
                def.operation,
                Operation::External { .. } | Operation::Agent { .. }
            );

            if matches!(def.operation, Operation::Approval)
                && (!matches!(
                    node.inputs.get("question"),
                    Some(NodeInput::Direct(Binding::Literal { .. }))
                ) || !matches!(
                    node.inputs.get("subject"),
                    Some(NodeInput::Direct(Binding::From { .. }))
                ))
            {
                return Err(format!(
                    "{id}: approval requires inputs.question value and inputs.subject from a result"
                )
                .into());
            }

            if node.check && def.operation.reusable() {
                return Err(format!("{id}: {} cannot use reuse for check", node.uses).into());
            }

            if node.max_repairs.is_some() && (node.check || !external) {
                return Err(format!("{id}: maxRepairs belongs to the producer").into());
            }
            if node.check
                && (!def.can_check()
                    || !matches!(
                        node.inputs.get("subject"),
                        Some(NodeInput::Direct(Binding::From { .. }))
                    ))
            {
                return Err(format!(
                    "{id}: check requires inputs.subject reference and boolean accepted"
                )
                .into());
            }

            let mut deps = Names::new();
            let child = match &def.operation {
                Operation::Workflow { workflow } => Some(&self.graphs[workflow]),
                _ => None,
            };
            repeats |= child.is_some_and(|g| g.repeats);
            if let Some(each) = &node.foreach {
                repeats = true;
                if node.check
                    || node.max_repairs.is_some()
                    || def.role.is_some()
                    || !(external || child.is_some())
                    || child.is_some_and(|g| g.repeats)
                    || matches!(&def.operation, Operation::Workflow{workflow} if self.requires_assignment(workflow))
                {
                    return Err(format!("{id}.foreach: expected external, agent or workflow without Git, nested foreach, check or maxRepairs on the repeated node").into());
                }
                if let Some((port, _)) = def
                    .contract
                    .outputs
                    .iter()
                    .find(|(_, s)| super::ports::artifact_list(s))
                {
                    return Err(format!(
                        "{id}.foreach: cannot collect nested artifact arrays from {port}"
                    )
                    .into());
                }
                let Some(item) = expected.get(&each.item) else {
                    return Err(
                        format!("{id}.foreach.as: expected one of {:?}", expected.keys()).into(),
                    );
                };
                if child.is_some_and(|g| g.checked.contains(&each.item)) {
                    return Err(format!(
                        "{id}.foreach.as: input {} has no producer to repair",
                        each.item
                    )
                    .into());
                }
                if node.inputs.contains_key(&each.item) || item.artifact_list() {
                    return Err(format!(
                        "{id}.foreach.as: invalid or duplicate inputs.{}",
                        each.item
                    )
                    .into());
                }
                if let Some(name) = each.from.strip_prefix("input.") {
                    let Some(current) = contract.inputs.get_mut(name) else {
                        if !segment(name) {
                            return Err(format!(
                                "{id}.foreach.from: expected declared input, got {}",
                                each.from.escape_debug()
                            )
                            .into());
                        }
                        let available =
                            source.inputs.iter().map(|s| format!("input.{s}")).collect();
                        return Err(unknown(
                            ReferenceKind::Input,
                            id,
                            "foreach.from",
                            &each.from,
                            available,
                        ));
                    };
                    current
                        .require(&item.list())
                        .map_err(|e| format!("{id}.foreach.from: {e}"))?;
                    lists.entry(name.into()).or_default().push(ListConsumer {
                        path: format!("{file} {id}.foreach.from"),
                        item: item.clone(),
                        static_only: child.is_some(),
                    });
                } else {
                    output(&each.from, Some(id), "foreach.from")?;
                    deps.insert(owner(&each.from).into());
                }
            }
            if node.inputs.keys().ne(expected
                .keys()
                .filter(|k| node.foreach.as_ref().is_none_or(|e| **k != e.item)))
            {
                return Err(format!(
                    "{id}.inputs: expected {:?}, got {:?}",
                    expected.keys(),
                    node.inputs.keys()
                )
                .into());
            }

            for (index, name) in node.after.iter().enumerate() {
                if !nodes.contains_key(name) {
                    let available = nodes.keys().filter(|other| *other != id).cloned().collect();
                    return Err(unknown(
                        ReferenceKind::Node,
                        id,
                        &format!("after[{index}]"),
                        name,
                        available,
                    ));
                }

                deps.insert(name.clone());
            }

            match &node.when {
                Some(Condition::Equal { from, eq }) if !node.check => {
                    let schema = output(from, Some(id), "when.from")?;
                    let kind = if source.nodes[nodes[owner(from)]].foreach.is_some() {
                        Some("array")
                    } else {
                        schema["type"].as_str()
                    };
                    if let Some(kind) = kind {
                        validate_value(&json!({"type":kind}), eq)
                            .map_err(|e| format!("{id}.when: {e}"))?;
                    }
                    deps.insert(owner(from).into());
                }
                Some(Condition::Equal { .. }) => {
                    return Err(format!("{id}.when: check only allows nonEmpty").into());
                }
                Some(Condition::NonEmpty { non_empty })
                    if !node.check
                        || !matches!(
                            node.inputs.get(non_empty),
                            Some(NodeInput::Rejections { .. })
                        ) =>
                {
                    return Err(format!(
                        "{id}.when.nonEmpty: expected check input with rejections, got {non_empty:?}"
                    ).into());
                }
                _ => {}
            }

            for (port, binding) in &node.inputs {
                let schema = &expected[port];
                let field = format!("inputs.{port}");
                let location = format!("{id}.{field}");

                if let Some(consumers) = child.and_then(|g| g.lists.get(port)) {
                    match binding {
                        NodeInput::Direct(Binding::From { from }) if from.starts_with("input.") => {
                            lists
                                .entry(from[6..].into())
                                .or_default()
                                .extend(consumers.iter().cloned());
                        }
                        NodeInput::Direct(Binding::From { .. }) => {}
                        NodeInput::Direct(Binding::Literal { value })
                            if !schema.artifact_list() =>
                        {
                            input_size(value, false)
                                .and_then(|_| child.unwrap().validate_input(port, value))
                                .map_err(|e| format!("{location}: {e}"))?;
                        }
                        _ => {}
                    }
                }
                match binding {
                    NodeInput::Rejections { rejections } => {
                        if !node.check || rejections.is_empty() {
                            return Err(format!(
                                "{location}.rejections: expected nonempty list on check"
                            ).into());
                        }

                        let mut selected = Names::new();
                        for (index, check) in rejections.iter().enumerate() {
                            let Some(&producer) = nodes.get(check) else {
                                let available = source.nodes.iter()
                                    .filter(|other| other.check && other.id != *id)
                                    .map(|other| other.id.clone()).collect();
                                return Err(unknown(
                                    ReferenceKind::Node,
                                    id,
                                    &format!("{field}.rejections[{index}]"),
                                    check,
                                    available,
                                ));
                            };
                            if check == id
                                || !source.nodes[producer].check
                                || !selected.insert(check.clone())
                            {
                                return Err(format!(
                                    "{location}.rejections: expected unique other local check, got {check:?}"
                                ).into());
                            }
                        }
                        deps.extend(selected);
                        schema.accepts("array")
                    }
                    NodeInput::Direct(Binding::Literal { .. }) if schema.artifact() || schema.artifact_list() => {
                        Err("artifact requires a result reference".into())
                    }
                    NodeInput::Direct(Binding::Literal { value }) => schema.validate(value),
                    NodeInput::Direct(Binding::From { from }) => {
                        if let Some(name) = from.strip_prefix("input.") {
                            let Some(current) = contract.inputs.get_mut(name) else {
                                if !segment(name) {
                                    return Err(format!(
                                        "{location}: expected declared input, got {}",
                                        from.escape_debug()
                                    ).into());
                                }
                                let available = source.inputs.iter().map(|s| format!("input.{s}")).collect();
                                return Err(unknown(ReferenceKind::Input, id, &field, from, available));
                            };
                            current.require(schema)
                        } else {
                            output(from, Some(id), &field)?;
                            deps.insert(owner(from).into());
                            Ok(())
                        }
                    }
                }
                .map_err(|e| format!("{location}: {e}"))?;
            }

            incoming.insert(id.clone(), deps);
        }

        for (name, schema) in &contract.inputs {
            if schema.kind().is_none() {
                return Err(format!("input.{name}: expected a consumer with a typed port").into());
            }
        }

        for (name, reference) in &source.outputs {
            if !segment(name) {
                return Err(format!("outputs: expected port name, got {name:?}").into());
            }

            output(&reference.from, None, &format!("outputs.{name}"))?;
        }

        let mut order = Vec::new();

        while !incoming.is_empty() {
            let Some((id, _)) = incoming.iter().find(|(_, deps)| deps.is_empty()) else {
                let mut reason =
                    format!("expected acyclic links, cycle among {:?}", incoming.keys());
                for (id, deps) in &incoming {
                    for (port, binding) in &source.nodes[nodes[id]].inputs {
                        if let NodeInput::Rejections { rejections } = binding
                            && rejections.iter().any(|check| deps.contains(check))
                        {
                            reason.push_str(&format!(" ({id}.inputs.{port}.rejections)"));
                        }
                    }
                }
                return Err(reason.into());
            };

            let id = id.clone();
            order.push(nodes[&id]);
            incoming.remove(&id);

            for deps in incoming.values_mut() {
                deps.remove(&id);
            }
        }

        // Follow collected ports through approvals and ordinary calls, even
        // when the list is empty and no member will appear in the plan.
        let mut schemas = Values::new();
        let mut aliases = Map::new();
        for (name, input) in &contract.inputs {
            let key = format!("input.{name}");
            aliases.insert(key.clone(), name.clone());
            schemas.insert(key, input.forwarded());
        }
        let mut groups = Names::new();
        for &index in &order {
            let node = &source.nodes[index];
            let id = &node.id;
            let def = &self.definitions[&node.uses];
            let child = match &def.operation {
                Operation::Workflow { workflow } => Some(&self.graphs[workflow]),
                _ => None,
            };
            if let Some(Condition::Equal { from, eq }) = &node.when
                && matches!(
                    self.definitions[&source.nodes[nodes[owner(from)]].uses].operation,
                    Operation::Approval
                )
            {
                validate_value(&json!({"type":schemas[from]["type"]}), eq)
                    .map_err(|e| format!("{id}.when: {e}"))?;
            }
            if let Some(each) = &node.foreach
                && !each.from.starts_with("input.")
            {
                if child.is_some() {
                    return Err(format!(
                        "{id}.foreach: repeated workflow requires a list known at plan time"
                    )
                    .into());
                }
                def.contract.inputs[&each.item]
                    .accepts_dynamic_list(&schemas[&each.from])
                    .map_err(|e| format!("{id}.foreach.from: {e}"))?;
            }
            for (port, binding) in &node.inputs {
                let NodeInput::Direct(Binding::From { from }) = binding else {
                    continue;
                };
                if node.check && port == "subject"
                    || child.is_some_and(|g| g.checked.contains(port))
                {
                    if groups.contains(from) {
                        return Err(format!(
                            "{id}.inputs.{port}: a collection has no single producer to repair"
                        )
                        .into());
                    }
                    if let Some(name) = aliases.get(from) {
                        checked.insert(name.clone());
                    }
                }
                if !from.starts_with("input.") {
                    def.contract.inputs[port]
                        .accepts_output(&schemas[from], groups.contains(from))
                        .map_err(|e| format!("{id}.inputs.{port}: {e}"))?;
                    if let Some(consumers) = child.and_then(|g| g.lists.get(port)) {
                        if consumers.iter().any(|c| c.static_only) {
                            return Err(format!(
                                "{id}.inputs.{port}: repeated workflow requires a list known at plan time"
                            )
                            .into());
                        }
                        for consumer in consumers {
                            consumer
                                .item
                                .accepts_dynamic_list(&schemas[from])
                                .map_err(|e| format!("{id}.inputs.{port}: {e}"))?;
                        }
                    }
                }
            }
            for (port, schema) in &def.contract.outputs {
                let key = format!("{id}.{port}");
                let via = if matches!(def.operation, Operation::Approval) {
                    Some("subject")
                } else {
                    child.and_then(|g| g.forwarded.get(port).map(String::as_str))
                };
                let actual = if node.foreach.is_some() {
                    groups.insert(key.clone());
                    json!({"type":"array","items":schema})
                } else if let Some(NodeInput::Direct(Binding::From { from })) =
                    via.and_then(|input| node.inputs.get(input))
                {
                    if let Some(name) = aliases.get(from) {
                        aliases.insert(key.clone(), name.clone());
                    }
                    if groups.contains(from) {
                        groups.insert(key.clone());
                    }
                    schemas[from].clone()
                } else {
                    if child.is_some_and(|g| g.collected.contains(port)) {
                        groups.insert(key.clone());
                    }
                    schema.clone()
                };
                schemas.insert(key, actual);
            }
        }
        let mut collected = Names::new();
        let mut forwarded = Map::new();
        for (port, reference) in &source.outputs {
            if let Some(name) = aliases.get(&reference.from) {
                forwarded.insert(port.clone(), name.clone());
            }
            if groups.contains(&reference.from) {
                collected.insert(port.clone());
            }
            contract
                .outputs
                .insert(port.clone(), schemas[&reference.from].clone());
        }

        Ok(Graph {
            package,
            file: file.into(),
            lists,
            repeats,
            collected,
            forwarded,
            checked,
            retries,
            timeouts,
            agents,
            source,
            contract,
            order,
        })
    }

    fn performs(&self, name: &str, wanted: fn(Role) -> bool) -> bool {
        self.graphs[name].source.nodes.iter().any(|node| {
            match &self.definitions[&node.uses].operation {
                Operation::Workflow { workflow } => self.performs(workflow, wanted),
                _ => self.definitions[&node.uses].role.is_some_and(wanted),
            }
        })
    }

    pub fn requires_assignment(&self, name: &str) -> bool {
        self.performs(name, |_| true)
    }

    // The links of the graph choose the way of delivery. Only an integration
    // puts the commit into the common series.
    pub fn integrates(&self, name: &str) -> bool {
        self.performs(name, |role| role == Role::Candidate)
    }

    // A commit made from the base of the queue never contains the result of
    // another job, so such a dependency needs both jobs in the series.
    pub fn separate<'a>(&self, workflows: impl IntoIterator<Item = &'a str>) -> Option<String> {
        let apart = workflows
            .into_iter()
            .find(|name| self.requires_assignment(name) && !self.integrates(name))?;
        Some(format!(
            "{apart} delivers independent commits from the queue base, the dependency needs a workflow with git.candidate@1 for both jobs"
        ))
    }

    pub fn workflow(&self, name: &str) -> Result<&Graph, Message> {
        self.graphs.get(name).ok_or_else(|| {
            msg!(
                "Unknown workflow {name}. See autopilot get workflows",
                name = format!("{name:?}")
            )
        })
    }

    pub(super) fn agent_operations(&self) -> Map<String> {
        self.definitions
            .iter()
            .filter_map(|(name, def)| match &def.operation {
                Operation::Agent { agent, .. } => Some((name.clone(), agent.clone())),
                _ => None,
            })
            .collect()
    }

    pub(super) fn retry_capabilities(&self) -> Map<Vec<RetryCause>> {
        if self
            .definitions
            .values()
            .any(|d| matches!(d.operation, Operation::Agent { .. }))
        {
            self.capabilities.clone()
        } else {
            Map::new()
        }
    }

    pub fn plan(&self, workspace: String, name: &str, input: &[String]) -> Result<Plan, Rejection> {
        let graph = self.workflow(name).map_err(Rejection::Request)?;
        let file = &graph.file;
        let values = graph
            .bind("1", input)
            .map_err(|e| Rejection::Request(format!("{file}: {e}").into()))?;

        let mut plan = Plan {
            version: PLAN_VERSION,
            queue: None,
            workspace,
            workflow: name.into(),
            job_id: "1".into(),
            inputs: Map::new(),
            input_artifacts: Map::new(),
            outputs: Map::new(),
            execution: self.execution.clone(),
            notifications: self.notifications.clone(),
            agent_operations: self.agent_operations(),
            retry_capabilities: self.retry_capabilities(),
            resources: self.config.resources.clone(),
            packages: Map::new(),
            definitions: Map::new(),
            nodes: Map::new(),
            reviews: Map::new(),
        };

        let bindings = graph.assign(&mut plan, "1", None, values, &mut 0)?;
        plan.outputs = self.expand(graph, None, None, &bindings, &Names::new(), &mut plan);
        for def in plan.definitions.values() {
            if let Some(pkg) = &def.package {
                plan.packages
                    .insert(pkg.clone(), self.packages[pkg].clone());
            }
        }
        approvals(&plan).map_err(|e| Rejection::Project(format!("{file} {e}").into()))?;
        reviews(&mut plan).map_err(|e| Rejection::Project(format!("{file} {e}").into()))?;
        if self.requires_assignment(name) {
            return Err(Rejection::Project(
                format!("{name}: requires Git queue, use add --workflow {name}").into(),
            ));
        }
        Ok(plan)
    }

    pub(super) fn expand(
        &self,
        graph: &Graph,
        parent: Option<&str>,
        first: Option<&str>,
        inputs: &Map<Resolved>,
        inherited: &Names,
        plan: &mut Plan,
    ) -> Map<String> {
        if let Some(pkg) = &graph.package {
            plan.packages
                .insert(pkg.clone(), self.packages[pkg].clone());
        }
        let path = |id: &str| match parent {
            Some(p) => format!("{p}/{id}"),
            None => id.into(),
        };
        let trace = |reference: &str, steps: &Map<Step>| {
            let (id, port) = reference.split_once('.').unwrap();
            let producer = path(id);

            steps[&producer]
                .exports
                .get(port)
                .cloned()
                .unwrap_or_else(|| format!("{producer}.{port}"))
        };

        for &index in &graph.order {
            let node = &graph.source.nodes[index];
            let id = path(&node.id);
            // A repeated workflow shares its static bindings with the first
            // instance. This address points at plan data, never an output.
            let template = first.map(|p| format!("{p}/{}", node.id));
            let after: Names = node.after.iter().map(|s| path(s)).collect();
            let mut needs = after.clone();
            let mut bound = Map::new();

            for (port, binding) in &node.inputs {
                let actual = match binding {
                    NodeInput::Rejections { rejections } => {
                        let rejections: Names = rejections.iter().map(|s| path(s)).collect();
                        needs.extend(rejections.iter().cloned());
                        Resolved::Rejections { rejections }
                    }
                    NodeInput::Direct(Binding::From { from }) => {
                        if let Some(name) = from.strip_prefix("input.") {
                            inputs[name].clone()
                        } else {
                            needs.insert(path(owner(from)));
                            Resolved::From {
                                from: trace(from, &plan.nodes),
                            }
                        }
                    }
                    NodeInput::Direct(Binding::Literal { .. }) if let Some(node) = &template => {
                        Resolved::Shared {
                            node: node.clone(),
                            port: port.clone(),
                        }
                    }
                    NodeInput::Direct(Binding::Literal { value }) => Resolved::Literal {
                        value: value.clone(),
                        source: format!("{id}.inputs.{port}"),
                    },
                };

                bound.insert(port.clone(), actual);
            }

            let when = node.when.as_ref().map(|w| match w {
                Condition::Equal { from, eq } => {
                    needs.insert(path(owner(from)));
                    Condition::Equal {
                        from: trace(from, &plan.nodes),
                        eq: eq.clone(),
                    }
                }
                Condition::NonEmpty { .. } => w.clone(),
            });

            let resources = inherited.iter().chain(&node.resources).cloned().collect();
            let def = &self.definitions[&node.uses];
            plan.definitions
                .entry(node.uses.clone())
                .or_insert_with(|| def.clone());

            let instance = |path: &str,
                            parent: Option<&str>,
                            first: Option<&str>,
                            inputs: Map<Resolved>,
                            plan: &mut Plan| {
                let exports = match &def.operation {
                    Operation::Workflow { workflow } => self.expand(
                        &self.graphs[workflow],
                        Some(path),
                        first,
                        &inputs,
                        &resources,
                        plan,
                    ),
                    _ => Map::new(),
                };
                Step {
                    timeout_ms: graph.timeouts.get(&node.id).copied(),
                    retry: graph.retries.get(&node.id).cloned(),
                    parent: parent.map(String::from),
                    check: node.check,
                    max_repairs: node.max_repairs,
                    uses: node.uses.clone(),
                    settings: graph
                        .agents
                        .get(&node.id)
                        .map(|(settings, _)| settings.clone())
                        .unwrap_or_default(),
                    agent_call: graph
                        .agents
                        .get(&node.id)
                        .map(|(_, call)| Box::new(call.clone())),
                    inputs,
                    resources: resources.clone(),
                    exports,
                    ..Default::default()
                }
            };
            let mut step = if let Some(each) = &node.foreach {
                let list = if let Some(name) = each.from.strip_prefix("input.") {
                    inputs[name].clone()
                } else {
                    needs.insert(path(owner(&each.from)));
                    Resolved::From {
                        from: trace(&each.from, &plan.nodes),
                    }
                };
                let fixed = match &list {
                    Resolved::From { from } if from.starts_with("input.") => Some((
                        from.clone(),
                        plan.inputs[&from[6..]].as_array().unwrap().len(),
                    )),
                    Resolved::Literal { source, value } => {
                        Some((source.clone(), value.as_array().unwrap().len()))
                    }
                    Resolved::From { .. } => None,
                    _ => unreachable!("checked foreach source"),
                };
                if let Some((source, count)) = fixed {
                    let mut members = Vec::with_capacity(count);
                    let mut shared = Map::new();
                    for (port, binding) in &bound {
                        shared.insert(
                            port.clone(),
                            match binding {
                                Resolved::Literal { .. } => Resolved::Shared {
                                    node: id.clone(),
                                    port: port.clone(),
                                },
                                _ => binding.clone(),
                            },
                        );
                    }
                    for index in 0..count {
                        let path = format!("{id}/{index}");
                        let from = format!("{source}/{index}");
                        let element = match &list {
                            Resolved::Literal { value, .. } => Resolved::Literal {
                                value: value[index].clone(),
                                source: from,
                            },
                            _ => Resolved::From { from },
                        };
                        let mut values = shared.clone();
                        values.insert(each.item.clone(), element);
                        let member = instance(
                            &path,
                            Some(&id),
                            members.first().map(String::as_str),
                            values,
                            plan,
                        );
                        plan.nodes.insert(path.clone(), member);
                        members.push(path);
                    }
                    Step {
                        foreach: Some(Group {
                            from: source,
                            item: each.item.clone(),
                            members: Some(members),
                        }),
                        uses: node.uses.clone(),
                        parent: parent.map(String::from),
                        inputs: bound,
                        ..Default::default()
                    }
                } else {
                    let Resolved::From { from } = list else {
                        unreachable!()
                    };
                    Step {
                        foreach: Some(Group {
                            from,
                            item: each.item.clone(),
                            members: None,
                        }),
                        timeout_ms: graph.timeouts.get(&node.id).copied(),
                        retry: graph.retries.get(&node.id).cloned(),
                        parent: parent.map(String::from),
                        uses: node.uses.clone(),
                        settings: graph
                            .agents
                            .get(&node.id)
                            .map(|(settings, _)| settings.clone())
                            .unwrap_or_default(),
                        agent_call: graph
                            .agents
                            .get(&node.id)
                            .map(|(_, call)| Box::new(call.clone())),
                        inputs: bound,
                        resources,
                        ..Default::default()
                    }
                }
            } else {
                instance(&id, parent, template.as_deref(), bound, plan)
            };
            step.after = after;
            step.needs = needs;
            step.when = when;
            plan.nodes.insert(id, step);
        }

        graph
            .source
            .outputs
            .iter()
            .map(|(name, r)| (name.clone(), trace(&r.from, &plan.nodes)))
            .collect()
    }
}

fn owner(reference: &str) -> &str {
    reference.split_once('.').unwrap().0
}

fn definition(
    project: &Project,
    decl: Declaration,
    package: Option<&str>,
) -> Result<Definition, String> {
    let mut agent_overrides = None;
    let (description, operation, contract) = match decl {
        Declaration::Command { description, argv } => (
            description,
            Operation::Command { argv },
            Contract::default(),
        ),
        Declaration::External {
            reuse,
            description,
            argv,
            inputs,
            outputs,
        } => (
            description,
            Operation::External {
                argv,
                reuse,
                program_sha256: None,
            },
            ports(inputs, outputs)?,
        ),
        Declaration::Approval { description } => (
            description,
            Operation::Approval,
            Contract {
                inputs: Map::from([
                    (
                        "question".into(),
                        InputSchema::Single(json!({"type":"string","pattern":r"\S"})),
                    ),
                    ("subject".into(), InputSchema::Single(json!({}))),
                ]),
                outputs: Map::from([("subject".into(), json!({}))]),
            },
        ),
        Declaration::Agent {
            description,
            agent,
            settings,
            instruction,
            skill,
            inputs,
            outputs,
        } => {
            if settings != ModelSettings::default() {
                agent_overrides = Some(settings.clone());
            }
            let task = match (instruction, skill) {
                (Some(text), None) if !text.trim().is_empty() => Task::Instruction(text),
                (None, Some(name)) if !name.trim().is_empty() => Task::Skill(name),
                _ => return Err("agent requires exactly one nonempty instruction or skill".into()),
            };

            (
                description,
                project.agent_operation(&agent, &settings, package, task),
                ports(inputs, outputs)?,
            )
        }
        Declaration::Workflow {
            description,
            workflow,
        } => (
            description,
            Operation::Workflow { workflow },
            Contract::default(),
        ),
    };

    operation.argv().map_or(Ok(()), check_argv)?;
    if package.is_some()
        && let Some(argv) = operation.argv()
    {
        let path = &argv[0];
        if path.contains('/') && !path.starts_with('/') {
            let mut seen = false;
            for part in path.split('/') {
                match part {
                    "" | "." => {}
                    ".." => {
                        return Err(
                            "argv[0]: relative package program cannot leave package root".into(),
                        );
                    }
                    p if p.eq_ignore_ascii_case(".git") => {
                        return Err("argv[0]: invalid package path".into());
                    }
                    _ => seen = true,
                }
            }
            if !seen {
                return Err("argv[0]: expected relative file inside package".into());
            }
        }
    }
    if let Operation::External {
        reuse: true, argv, ..
    } = &operation
    {
        let path = &argv[0];
        if contract.inputs.is_empty() || contract.outputs.is_empty() {
            return Err("reuse requires declared inputs and outputs".into());
        }
        if !path.contains('/') || path.starts_with('/') || path.split('/').any(|part| part == "..")
        {
            return Err("reuse requires a relative project program such as ./bin/resize".into());
        }
    }

    Ok(Definition {
        agent_overrides,
        package: package.map(str::to_owned),
        role: None,
        description,
        operation,
        contract,
    })
}

fn ports(inputs: Values, outputs: Values) -> Result<Contract, String> {
    if let Some((port, _)) = outputs.iter().find(|(_, s)| super::ports::artifact_list(s)) {
        return Err(format!(
            "outputs.{port}: only foreach produces artifact arrays"
        ));
    }
    for (name, schema) in inputs.iter().chain(&outputs) {
        validate_schema(name, schema)?;
    }

    Ok(Contract {
        inputs: inputs
            .into_iter()
            .map(|(key, schema)| (key, InputSchema::Single(schema)))
            .collect(),
        outputs,
    })
}

impl Plan {
    pub fn origin<'a>(&'a self, from: &'a str) -> Result<&'a str, String> {
        let mut source = from;
        while let Some((producer, _)) = source.split_once('.')
            && let Some(step) = self.nodes.get(producer)
            && matches!(self.definitions[&step.uses].operation, Operation::Approval)
        {
            let Resolved::From { from } = &step.inputs["subject"] else {
                return Err(format!("{producer}: approval needs result"));
            };
            source = from;
        }
        Ok(source)
    }

    // Waiting for a call waits for all its children. Entering a child, on the
    // other hand, only waits for the prerequisites of that call.
    pub(crate) fn predecessors(&self) -> Result<Map<Names>, String> {
        self.dependencies(true)
    }

    // Cycle detection needs only the expanded edges, not their transitive closure.
    fn dependencies(&self, transitive: bool) -> Result<Map<Names>, String> {
        let mut edges = Map::new();

        for (id, step) in &self.nodes {
            let mut deps = step.needs.clone();
            let mut parent = step.parent.as_ref();

            while let Some(p) = parent {
                deps.extend(self.nodes[p].needs.iter().cloned());
                parent = self.nodes[p].parent.as_ref();
            }

            for dep in deps.clone() {
                let prefix = format!("{dep}/");
                deps.extend(
                    self.nodes
                        .range(prefix.clone()..)
                        .take_while(|(k, _)| k.starts_with(&prefix))
                        .map(|(k, _)| k.clone()),
                );
            }
            edges.insert(id.clone(), deps);
        }

        let mut resolved: Map<Names> = Map::new();
        while !edges.is_empty() {
            let Some(id) = edges
                .iter()
                .find(|(_, deps)| deps.iter().all(|p| resolved.contains_key(p)))
                .map(|(id, _)| id.clone())
            else {
                return Err(format!("cyclic review wait among {:?}", edges.keys()));
            };

            let mut deps = edges.remove(&id).unwrap();
            if transitive {
                for dep in deps.clone() {
                    deps.extend(resolved[&dep].iter().cloned());
                }
            }
            resolved.insert(id, deps);
        }
        Ok(resolved)
    }
}

pub(super) fn reviews(plan: &mut Plan) -> Result<(), String> {
    let mut by_author: Map<Map<String>> = Map::new();

    for (id, node) in plan.nodes.iter().filter(|(_, n)| n.check) {
        let mut ancestor = node.parent.as_ref();
        while let Some(p) = ancestor {
            if plan.nodes[p].when.is_some() && plan.nodes[p].foreach.is_none() {
                return Err(format!("{id}: check cannot be skipped by {p}.when"));
            }
            ancestor = plan.nodes[p].parent.as_ref();
        }

        let bad = || format!("{id}.inputs.subject: expected unambiguous producer output");
        let Resolved::From { from } = &node.inputs["subject"] else {
            return Err(bad());
        };
        let from = plan.origin(from)?;
        for (name, binding) in &node.inputs {
            if let Resolved::Rejections { rejections } = binding {
                for source in rejections {
                    let subject = &plan.nodes[source].inputs["subject"];
                    if !matches!(subject, Resolved::From{from: other} if plan.origin(other)? == from)
                    {
                        let workflow = node.parent.as_ref().map_or(&plan.workflow, |p| {
                            let Operation::Workflow { workflow } =
                                &plan.definitions[&plan.nodes[p].uses].operation
                            else {
                                unreachable!()
                            };
                            workflow
                        });
                        return Err(format!(
                            "{} {id}.inputs.{name}.rejections: {source} must check {from}",
                            workflow_file(workflow)
                        ));
                    }
                }
            }
        }
        let (author, port) = from.split_once('.').ok_or_else(bad)?;
        let producer = plan.nodes.get(author).ok_or_else(bad)?;

        if producer.check
            || producer.foreach.is_some()
            || !plan.definitions[&producer.uses]
                .role
                .is_some_and(Role::reviewable)
                && !matches!(
                    plan.definitions[&producer.uses].operation,
                    Operation::Agent { .. } | Operation::External { .. }
                )
        {
            return Err(bad());
        }

        by_author
            .entry(author.into())
            .or_default()
            .insert(id.clone(), port.into());
    }

    if by_author.is_empty() {
        return plan.dependencies(false).map(drop);
    }
    let before = plan.predecessors()?;
    let mut changed = false;

    for (author, mut pending) in by_author {
        let checks: Names = pending.keys().cloned().collect();
        let mut groups = Vec::new();
        while !pending.is_empty() {
            let layer: Map<_> = pending
                .iter()
                .filter(|(id, _)| before[*id].iter().all(|k| !pending.contains_key(k)))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            pending.retain(|k, _| !layer.contains_key(k));
            groups.push(layer);
        }

        // Only work consuming this edition and leading to a check is replayed.
        let mut repeat = checks.clone();
        let recipient = plan
            .queue
            .as_ref()
            .and_then(|q| q.chains.get(plan.job(&author)))
            .filter(|chain| chain.snapshot == author)
            .map_or(author.as_str(), Chain::owner);
        let affected = plan.affected(recipient);

        for (id, node) in &plan.nodes {
            if id == recipient || id == &author || checks.contains(id) || !affected.contains(id) {
                continue;
            }
            if (!matches!(plan.definitions[&node.uses].operation, Operation::Approval)
                || plan.definitions[&plan.nodes[&author].uses].role.is_some())
                && checks
                    .iter()
                    .any(|check| before[check].contains(id) || check.starts_with(&format!("{id}/")))
            {
                repeat.insert(id.clone());
            } else if !checks.is_subset(&before[id])
                && !(plan.definitions[&plan.nodes[&author].uses].role.is_some()
                    && matches!(&node.when, Some(Condition::Equal {from,..}) if checks.contains(owner(from)))
                    && !node.inputs.values().any(
                        |v| matches!(v,Resolved::From{from} if affected.contains(owner(from))),
                    ))
            {
                return Err(format!(
                    "{id}: bypasses checks {:?} for {author}",
                    checks.difference(&before[id]).collect::<Vec<_>>()
                ));
            }
        }

        for (id, node) in &mut plan.nodes {
            let mut required = Names::new();
            for group in &groups {
                if group.contains_key(id)
                    || group.keys().any(|check| {
                        before[check].contains(id) || check.starts_with(&format!("{id}/"))
                    })
                {
                    break;
                }
                if checks.iter().any(|c| before[id].contains(c)) || repeat.contains(id) {
                    required.extend(group.keys().cloned());
                }
            }
            let previous = node.needs.len();
            node.needs.extend(required);
            changed |= node.needs.len() != previous;
        }

        plan.reviews.insert(
            author.clone(),
            Review {
                owner: recipient.into(),
                max_repairs: plan.nodes[recipient].max_repairs.unwrap_or_default(),
                groups,
                repeat,
            },
        );
    }

    if changed {
        plan.dependencies(false)?;
    }
    approval_repeats(plan)
}

// Calls forward their inputs and approvals forward the same material. A program
// producing its own output ends this chain, even if its input was approved.
fn approval_repeats(plan: &mut Plan) -> Result<(), String> {
    let mut bases = Map::new();
    for (id, step) in &plan.nodes {
        let approval = matches!(plan.definitions[&step.uses].operation, Operation::Approval);
        if !approval && !plan.is_call(id) {
            continue;
        }

        let mut sources = Names::new();
        for binding in step.inputs.values() {
            if let Resolved::From { from } = binding {
                sources.insert(owner(from).into());
            }
        }
        if let Some(group) = &step.foreach {
            if is_output_ref(&group.from) {
                sources.insert(owner(&group.from).into());
            }
            for member in group.members.iter().flatten() {
                sources.insert(member.clone());
                sources.extend(
                    plan.nodes[member]
                        .exports
                        .values()
                        .map(|from| owner(from).to_owned()),
                );
            }
        }
        sources.extend(plan.conditions(id).map(|from| owner(from).to_owned()));

        if approval
            && let Resolved::From { from } = &step.inputs["subject"]
            && let Some(review) = plan.reviews.get(owner(plan.origin(from)?))
        {
            for group in &review.groups {
                sources.extend(group.keys().filter(|c| step.needs.contains(*c)).cloned());
            }
        }
        bases.insert(id.clone(), sources);
    }

    for (author, review) in &mut plan.reviews {
        loop {
            let size = review.repeat.len();
            for (id, sources) in &bases {
                if sources.contains(author) || !sources.is_disjoint(&review.repeat) {
                    review.repeat.insert(id.clone());
                }
            }
            if review.repeat.len() == size {
                break;
            }
        }
    }
    Ok(())
}

// An approval is polymorphic. At the call site the expanded reference
// identifies the concrete schema, including through nested calls.
fn approved_schema(plan: &Plan, from: &str) -> Result<Option<(Value, bool)>, String> {
    let (producer, name) = plan.origin(from)?.split_once('.').unwrap();
    Ok(plan.nodes.get(producer).map(|n| {
        let schema = &plan.definitions[&n.uses].contract.outputs[name];
        if n.foreach.is_some() {
            (json!({"type":"array","items":schema}), true)
        } else {
            (schema.clone(), false)
        }
    }))
}

pub(super) fn approvals(plan: &Plan) -> Result<(), String> {
    for (id, node) in &plan.nodes {
        let def = &plan.definitions[&node.uses];
        if matches!(def.operation, Operation::Approval)
            && !matches!(&node.inputs["subject"],Resolved::From{from} if !from.starts_with("input."))
        {
            return Err(format!("{id}: approval needs result"));
        }

        let approval = |source: &str| {
            plan.nodes
                .get(owner(source))
                .is_some_and(|n| matches!(plan.definitions[&n.uses].operation, Operation::Approval))
        };
        if let Some(Condition::Equal { from, eq }) = &node.when
            && approval(from)
            && let Some((schema, _)) = approved_schema(plan, from)?
        {
            validate_value(&json!({"type":schema["type"]}), eq)
                .map_err(|e| format!("{id}.when: {e}"))?;
        }

        if let Some(group) = &node.foreach
            && group.members.is_none()
            && approval(&group.from)
            && let Some((schema, _)) = approved_schema(plan, &group.from)?
        {
            def.contract.inputs[&group.item]
                .accepts_dynamic_list(&schema)
                .map_err(|e| format!("{id}.foreach.from: {e}"))?;
        }

        for (port, binding) in &node.inputs {
            if let Resolved::From { from } = binding
                && approval(from)
                && let Some((schema, collected)) = approved_schema(plan, from)?
            {
                def.contract.inputs[port]
                    .accepts_output(&schema, collected)
                    .map_err(|e| format!("{id}.inputs.{port}: {e}"))?;
            }
        }
    }
    Ok(())
}

fn notifications(
    settings: Option<super::source::NotificationSettings>,
) -> Result<Notifications, String> {
    let Some(settings) = settings else {
        return Ok(Notifications::default());
    };

    let count = settings.channels.len();
    let channels: Names = settings.channels.into_iter().collect();
    if channels.len() != count || channels.iter().any(|c| !segment(c)) {
        return Err("expected unique channel names".into());
    }

    let long_running_ms = settings
        .long_running_after
        .as_deref()
        .map(|value| {
            duration_ms(value)
                .ok_or("longRunningAfter expects a positive duration, e.g. 30s, 45m or 1h")
        })
        .transpose()?;

    Ok(Notifications {
        channels,
        long_running_ms,
    })
}

pub(crate) fn duration_ms(value: &str) -> Option<u64> {
    let unit = match value.as_bytes().last()? {
        b's' => 1_000,
        b'm' => 60_000,
        b'h' => 3_600_000,
        _ => return None,
    };

    let n = &value[..value.len() - 1];
    if !matches!(n.as_bytes().first(), Some(b'1'..=b'9')) {
        return None;
    }
    n.parse::<u64>().ok()?.checked_mul(unit)
}
