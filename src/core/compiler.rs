use serde_json::{Value, json};

use super::model::*;
use super::ports::{segment, validate_schema, validate_value};
use super::source::{Binding, Condition, Declaration, Execution, Project, Workflow, parse};

pub(crate) struct Catalog {
    execution: Execution,
    resources: Map<usize>,
    pub definitions: Map<Definition>,
    pub graphs: Map<Graph>,
}

pub(crate) struct Graph {
    pub source: Workflow,
    pub contract: Contract,
    order: Vec<usize>,
}

impl Graph {
    pub fn direct(&self) -> Result<Option<&str>, String> {
        match self.source.inputs.as_slice() {
            [] => Ok(None),
            [name] => {
                self.contract.inputs[name].accepts("string")?;
                Ok(Some(name))
            }
            names => Err(format!("expected 0 or 1 string input, got {names:?}")),
        }
    }
}

impl Catalog {
    pub fn read(project: &str, files: &Map<String>) -> Result<Self, String> {
        let project: Project = parse("autopilot.toml", project)?;

        if project.version != 1 || project.execution.max_parallel == 0 {
            return Err(format!(
                "autopilot.toml: expected version 1 and positive maxParallel, got {} and {}",
                project.version, project.execution.max_parallel
            ));
        }

        for (name, count) in &project.resources {
            if !segment(name) || *count == 0 {
                return Err(format!(
                    "autopilot.toml resources.{name}: expected positive capacity, got {count}"
                ));
            }
        }

        let mut catalog = Self {
            execution: project.execution,
            resources: project.resources,
            definitions: Map::new(),
            graphs: Map::new(),
        };

        for (uses, decl) in project.operations {
            let Some((name, version)) = uses.split_once('@') else {
                return Err(format!("autopilot.toml: expected name@version, got {uses}"));
            };

            if !name.split('.').all(segment) || !version.split('.').all(segment) {
                return Err(format!("autopilot.toml: expected name@version, got {uses}"));
            }

            let def =
                definition(decl).map_err(|e| format!("autopilot.toml operations.{uses}: {e}"))?;

            if let Operation::Workflow { workflow } = &def.operation
                && !files.contains_key(workflow)
            {
                return Err(format!(
                    "autopilot.toml {uses}: missing workflows/{workflow}.toml"
                ));
            }

            catalog.definitions.insert(uses, def);
        }

        let mut pending = Map::new();

        for (name, text) in files {
            let file = format!("workflows/{name}.toml");
            let source: Workflow = parse(&file, text)?;

            if !segment(name) || source.version != 1 {
                return Err(format!(
                    "{file}: expected workflow name and version 1, got {name}@{}",
                    source.version
                ));
            }

            pending.insert(name.clone(), source);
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
                .find(|(_, g)| g.nodes.iter().all(|n| !unresolved(&n.uses)));

            let Some((name, _)) = ready else {
                let (name, g) = pending.first_key_value().unwrap();
                let node = g.nodes.iter().find(|n| unresolved(&n.uses)).unwrap();

                return Err(format!(
                    "workflows/{name}.toml {}: expected acyclic calls, recursion via {} among {:?}",
                    node.id,
                    node.uses,
                    pending.keys()
                ));
            };

            let name = name.clone();
            let graph = catalog
                .check(pending.remove(&name).unwrap())
                .map_err(|e| format!("workflows/{name}.toml {e}"))?;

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

    fn check(&self, source: Workflow) -> Result<Graph, String> {
        let mut contract = Contract::default();
        for name in &source.inputs {
            if !segment(name)
                || contract
                    .inputs
                    .insert(name.clone(), InputSchema::Single(json!({})))
                    .is_some()
            {
                return Err(format!("inputs: expected unique port name, got {name:?}"));
            }
        }

        let mut nodes = Map::new();

        for (index, node) in source.nodes.iter().enumerate() {
            let id = &node.id;

            if !segment(id) || id == "input" || nodes.insert(id.clone(), index).is_some() {
                return Err(format!("expected unique non-reserved node id, got {id:?}"));
            }

            if !self.definitions.contains_key(&node.uses) {
                return Err(format!(
                    "{id}: expected available operation {:?}, got {}. See autopilot get operations",
                    self.definitions.keys(),
                    node.uses
                ));
            }

            for r in &node.resources {
                if !self.resources.contains_key(r) {
                    return Err(format!(
                        "{id}: expected resource with capacity >= 1, got undeclared {r}"
                    ));
                }
            }
        }

        let output = |reference: &str| -> Result<&Value, String> {
            let schema = reference.split_once('.').and_then(|(id, port)| {
                let producer = &source.nodes[*nodes.get(id)?];
                self.definitions[&producer.uses].contract.outputs.get(port)
            });

            schema.ok_or_else(|| format!("expected local node.output, got {reference:?}"))
        };

        let mut incoming = Map::new();

        for node in &source.nodes {
            let id = &node.id;
            let expected = &self.definitions[&node.uses].contract.inputs;

            if node.inputs.keys().ne(expected.keys()) {
                return Err(format!(
                    "{id}.inputs: expected {:?}, got {:?}",
                    expected.keys(),
                    node.inputs.keys()
                ));
            }

            let mut deps = Names::new();

            for name in &node.after {
                if !nodes.contains_key(name) {
                    return Err(format!("{id}.after: expected local node, got {name:?}"));
                }

                deps.insert(name.clone());
            }

            if let Some(when) = &node.when {
                let schema = output(&when.from).map_err(|e| format!("{id}.when: {e}"))?;

                validate_value(&json!({"type":schema["type"]}), &when.eq)
                    .map_err(|e| format!("{id}.when: {e}"))?;
                deps.insert(owner(&when.from).into());
            }

            for (port, binding) in &node.inputs {
                let schema = &expected[port];
                let location = format!("{id}.inputs.{port}");

                match binding {
                    Binding::Literal { value } => schema.validate(value),
                    Binding::From { from } => {
                        if let Some(name) = from.strip_prefix("input.") {
                            let current = contract.inputs.get_mut(name).ok_or_else(|| {
                                format!("{location}: expected declared input, got {from}")
                            })?;
                            current.require(schema)
                        } else {
                            let actual = output(from).map_err(|e| format!("{location}: {e}"))?;
                            deps.insert(owner(from).into());
                            schema.accepts(actual["type"].as_str().unwrap())
                        }
                    }
                }
                .map_err(|e| format!("{location}: {e}"))?;
            }

            incoming.insert(id.clone(), deps);
        }

        for (name, reference) in &source.outputs {
            if !segment(name) {
                return Err(format!("outputs: expected port name, got {name:?}"));
            }

            let schema = output(&reference.from).map_err(|e| format!("outputs.{name}: {e}"))?;
            contract.outputs.insert(name.clone(), schema.clone());
        }

        let mut order = Vec::new();

        while !incoming.is_empty() {
            let Some((id, _)) = incoming.iter().find(|(_, deps)| deps.is_empty()) else {
                return Err(format!(
                    "expected acyclic links, cycle among {:?}",
                    incoming.keys()
                ));
            };

            let id = id.clone();
            order.push(nodes[&id]);
            incoming.remove(&id);

            for deps in incoming.values_mut() {
                deps.remove(&id);
            }
        }

        Ok(Graph {
            source,
            contract,
            order,
        })
    }

    pub fn plan(&self, workspace: String, name: &str, input: Option<&str>) -> Result<Plan, String> {
        let graph = self
            .graphs
            .get(name)
            .ok_or_else(|| format!("unknown workflow {name:?}. See autopilot get workflows"))?;
        let file = format!("workflows/{name}.toml");
        let direct = graph.direct().map_err(|e| format!("{file}: {e}"))?;

        let mut inputs = Values::new();
        let mut bindings = Map::new();

        match (direct, input) {
            (Some(port), Some(value)) => {
                let value = json!(value);
                graph.contract.inputs[port]
                    .validate(&value)
                    .map_err(|e| format!("{file} input.{port}: {e}"))?;
                inputs.insert(port.into(), value);
                bindings.insert(
                    port.into(),
                    Resolved::From {
                        from: format!("input.{port}"),
                    },
                );
            }
            (None, None) => {}
            _ => {
                return Err(format!(
                    "{file}: expected inputs {:?}, got {} --input",
                    graph.source.inputs,
                    usize::from(input.is_some())
                ));
            }
        }

        let mut plan = Plan {
            version: 1,
            workspace,
            workflow: name.into(),
            job_id: "1".into(),
            inputs,
            outputs: Map::new(),
            execution: self.execution.clone(),
            resources: self.resources.clone(),
            definitions: Map::new(),
            nodes: Map::new(),
        };

        plan.outputs = self.expand(graph, None, &bindings, &Names::new(), &mut plan);
        Ok(plan)
    }

    fn expand(
        &self,
        graph: &Graph,
        parent: Option<&str>,
        inputs: &Map<Resolved>,
        inherited: &Names,
        plan: &mut Plan,
    ) -> Map<String> {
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
            let after: Names = node.after.iter().map(|s| path(s)).collect();
            let mut needs = after.clone();
            let mut bound = Map::new();

            for (port, binding) in &node.inputs {
                let actual = match binding {
                    Binding::From { from } => {
                        if let Some(name) = from.strip_prefix("input.") {
                            inputs[name].clone()
                        } else {
                            needs.insert(path(owner(from)));
                            Resolved::From {
                                from: trace(from, &plan.nodes),
                            }
                        }
                    }
                    Binding::Literal { value } => Resolved::Literal {
                        value: value.clone(),
                        source: format!("{id}.inputs.{port}"),
                    },
                };

                bound.insert(port.clone(), actual);
            }

            let when = node.when.as_ref().map(|w| {
                needs.insert(path(owner(&w.from)));
                Condition {
                    from: trace(&w.from, &plan.nodes),
                    eq: w.eq.clone(),
                }
            });

            let resources = inherited.iter().chain(&node.resources).cloned().collect();
            let def = &self.definitions[&node.uses];
            plan.definitions
                .entry(node.uses.clone())
                .or_insert_with(|| def.clone());

            let exports = match &def.operation {
                Operation::Workflow { workflow } => {
                    self.expand(&self.graphs[workflow], Some(&id), &bound, &resources, plan)
                }
                _ => Map::new(),
            };

            plan.nodes.insert(
                id,
                Step {
                    parent: parent.map(String::from),
                    uses: node.uses.clone(),
                    inputs: bound,
                    after,
                    when,
                    resources,
                    needs,
                    exports,
                },
            );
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

fn definition(decl: Declaration) -> Result<Definition, String> {
    let (description, operation, contract) = match decl {
        Declaration::Command { description, argv } => (
            description,
            Operation::Command { argv },
            Contract::default(),
        ),
        Declaration::External {
            description,
            argv,
            inputs,
            outputs,
        } => {
            for (name, schema) in inputs.iter().chain(&outputs) {
                validate_schema(name, schema)?;
            }

            (
                description,
                Operation::External { argv },
                Contract {
                    inputs: inputs
                        .into_iter()
                        .map(|(key, schema)| (key, InputSchema::Single(schema)))
                        .collect(),
                    outputs,
                },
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

    if let Some(argv) = operation.argv()
        && (argv.first().is_none_or(String::is_empty) || argv.iter().any(|arg| arg.contains('\0')))
    {
        return Err(format!("expected nonempty argv without NUL, got {argv:?}"));
    }

    Ok(Definition {
        description,
        operation,
        contract,
    })
}
