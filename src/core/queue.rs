use serde_json::json;

use super::compiler::{Catalog, approvals, reviews};
use super::development::{assignment, builtin, standalone};
use super::engine::State;
use super::model::*;

pub(crate) enum Edit {
    Manual {
        workflow: String,
        input: Vec<String>,
        after: Names,
    },
    Import {
        specs: Vec<(Edition, Origin, Option<String>)>,
        after: Names,
        replace: bool,
    },
    Remove {
        key: String,
        abandon: bool,
    },
    Move {
        key: String,
        before: Option<String>,
    },
}

impl Job {
    pub fn spec_id(&self) -> Option<&str> {
        self.source.as_ref().map(|s| s.key.as_str())
    }
}

impl Queue {
    pub fn label(&self) -> &str {
        self.target.as_ref().map_or("local", |g| &g.branch)
    }

    pub fn git(&self) -> &Target {
        self.target.as_ref().expect("Git operation in Git queue")
    }

    fn index(&self, key: &str) -> Result<usize, String> {
        let mut found = self
            .jobs
            .iter()
            .enumerate()
            .filter(|(_, j)| j.job_id == key || j.spec_id() == Some(key));
        let (index, _) = found
            .next()
            .ok_or_else(|| format!("Неизвестная задача {key}"))?;
        if found.next().is_some() {
            return Err(format!("Неоднозначная задача {key}"));
        }
        Ok(index)
    }

    fn edit(
        &mut self,
        catalog: &Catalog,
        state: &State,
        edit: Edit,
        values: &mut Values,
    ) -> Result<(), Rejection> {
        match edit {
            Edit::Move { key, before } => {
                let i = self.index(&key).map_err(Rejection::Request)?;
                if state.issued(&self.jobs[i].job_id) {
                    return Err(Rejection::Request(format!("{key} already issued")));
                }
                let job = self.jobs.remove(i);
                let at = before
                    .map_or(Ok(0), |b| self.index(&b))
                    .map_err(Rejection::Request)?;
                self.jobs.insert(at, job);
            }
            Edit::Remove { key, abandon } => {
                let i = self.index(&key).map_err(Rejection::Request)?;
                let id = &self.jobs[i].job_id;
                if self.chains.get(id).is_some_and(|c| {
                    matches!(state.status(&c.deliver), Some(Status::Succeeded { .. }))
                }) {
                    return Err(Rejection::Request(format!("{id} already delivered")));
                }
                if state.issued(id) && !(abandon && state.removable(id)) {
                    return Err(Rejection::Request(format!(
                        "{id}: already issued, stop and reconcile before --abandon"
                    )));
                }
                if state.issued(id)
                    && let Some(key) = self.jobs[i].spec_id()
                {
                    self.retired.insert(key.into());
                }
                self.editions.remove(id);
                self.jobs.remove(i);
            }
            Edit::Manual {
                workflow,
                input,
                after,
            } => {
                let graph = catalog.workflow(&workflow).map_err(Rejection::Request)?;
                let id = self.push(workflow, None, after);
                *values = graph.bind(&id, &input).map_err(Rejection::Request)?;
                self.jobs.last_mut().unwrap().inputs = values.keys().cloned().collect();
            }
            Edit::Import {
                specs,
                after,
                replace,
            } => {
                if self.target.is_none() {
                    return Err(Rejection::Request(
                        "specs require execution.queueWorkspace = git".into(),
                    ));
                }
                let replacement = replace.then(|| specs[0].0.id.clone());
                for (spec, origin, choice) in specs {
                    if self.retired.contains(&origin.key) {
                        return Err(Rejection::Request(format!(
                            "{}: already issued and removed, start a new queue",
                            spec.id
                        )));
                    }
                    let replace = replacement.as_ref() == Some(&spec.id);
                    let previous = self.jobs.iter_mut().find(|j| j.spec_id() == Some(&spec.id));
                    if let Some(job) = previous {
                        let name = choice.as_ref().unwrap_or(&job.workflow);
                        if !replace {
                            if *name != job.workflow
                                || self.editions.get(&job.job_id) != Some(&spec)
                                || job.source.as_ref() != Some(&origin)
                                || (!after.is_empty() && after != job.after)
                            {
                                let hint = if state.issued(&job.job_id) {
                                    "восстановите назначенные материалы или закройте запуск и создайте новую очередь от исправленной базы"
                                } else {
                                    "use --replace"
                                };
                                return Err(Rejection::Request(format!(
                                    "{} already assigned, {hint}",
                                    spec.id
                                )));
                            }
                            continue;
                        }
                        if state.issued(&job.job_id) {
                            return Err(Rejection::Request(format!("{} already issued", spec.id)));
                        }
                        job.workflow = name.clone();
                        job.source = Some(origin);
                        self.editions.insert(job.job_id.clone(), spec);
                        job.generation += 1;
                        if !after.is_empty() {
                            job.after = after.clone()
                        }
                    } else {
                        if replace {
                            return Err(Rejection::Request(format!("{} not assigned", spec.id)));
                        }
                        let name = choice
                            .or_else(|| catalog.config.execution.workflow.clone())
                            .ok_or_else(|| {
                                Rejection::Project(
                                    "expected execution.workflow or --workflow".into(),
                                )
                            })?;
                        let id = self.push(name, Some(origin), after.clone());
                        self.editions.insert(id, spec);
                    }
                }
            }
        }
        Ok(())
    }

    fn push(&mut self, workflow: String, source: Option<Origin>, after: Names) -> String {
        let job_id = format!("J{}", self.next_id);
        self.next_id += 1;
        let inputs = if source.is_some() {
            Names::from(["spec".into(), "base".into()])
        } else {
            Names::new()
        };
        self.jobs.push(Job {
            job_id: job_id.clone(),
            source,
            workflow,
            inputs,
            after,
            generation: 0,
        });
        job_id
    }

    pub(super) fn producer(&self, key: &str) -> Option<&str> {
        self.jobs
            .iter()
            .find(|j| j.spec_id() == Some(key))
            .map(|j| j.job_id.as_str())
    }

    pub fn dependencies(&self, j: &Job) -> Result<Names, String> {
        let mut deps = j.after.clone();
        if let Some(origin) = &j.source {
            for key in &origin.requires {
                let producer = self
                    .producer(key)
                    .ok_or_else(|| format!("{} requires delivery of {key}", j.job_id))?;
                deps.insert(producer.into());
            }
        }
        for id in &deps {
            if !self.jobs.iter().any(|p| &p.job_id == id) {
                return Err(format!("unknown --after {id}"));
            }
        }
        Ok(deps)
    }

    fn arrange(&mut self, state: &State, catalog: &Catalog) -> Result<(), String> {
        let mut pending = self
            .jobs
            .iter()
            .map(|j| Ok((j, self.dependencies(j)?)))
            .collect::<Result<Vec<_>, String>>()?;
        let frozen: Vec<_> = self
            .order
            .iter()
            .filter(|id| state.begun() && self.editions.contains_key(*id))
            .cloned()
            .collect();
        self.order.clear();
        while !pending.is_empty() {
            let next = frozen.get(self.order.len());
            let Some(i) = pending.iter().position(|(j, deps)| {
                deps.is_empty() && (j.source.is_none() || next.is_none_or(|id| id == &j.job_id))
            }) else {
                return Err(format!(
                    "cycle or fixed delivery order conflict: {:?}",
                    pending
                        .iter()
                        .map(|(j, d)| (&j.job_id, d))
                        .collect::<Vec<_>>()
                ));
            };
            let (job, _) = pending.remove(i);
            for (_, deps) in &mut pending {
                deps.remove(&job.job_id);
            }
            if job.source.is_some() {
                self.order.push(job.job_id.clone());
            }
        }
        self.audits.clear();
        for (index, m) in catalog.config.milestones.iter().enumerate() {
            for (group, ids) in self.order.chunks_exact(m.every).enumerate() {
                self.audits.insert(
                    format!("M{}-{}", index + 1, group + 1),
                    Audit {
                        workflow: m.workflow.clone(),
                        group: ids.to_vec(),
                    },
                );
            }
        }
        Ok(())
    }
}

impl Plan {
    pub fn empty(root: String, target: Option<Target>, catalog: &Catalog) -> Self {
        let cfg = &catalog.config;
        let queue = Queue {
            editions: Map::new(),
            retired: Names::new(),
            catalog: catalog.sources.clone(),
            revision: 0,
            next_id: 1,
            jobs: vec![],
            chains: Map::new(),
            routes: Map::new(),
            order: vec![],
            audits: Map::new(),
            auto_merge: target.is_some() && cfg.git.as_ref().is_some_and(|g| g.auto_merge),
            implementation: target.as_ref().and(cfg.implementation.clone()),
            resolve: target
                .as_ref()
                .and(cfg.integration.as_ref())
                .map(|i| i.resolve.clone()),
            target,
        };
        Self {
            version: 2,
            workspace: root,
            workflow: "@queue".into(),
            job_id: "queue".into(),
            inputs: Map::new(),
            input_artifacts: Map::new(),
            outputs: Map::new(),
            execution: cfg.execution.clone(),
            notifications: catalog.notifications.clone(),
            resources: cfg.resources.clone(),
            definitions: Map::new(),
            nodes: Map::new(),
            reviews: Map::new(),
            queue: Some(queue),
        }
    }

    pub fn job<'a>(&'a self, id: &'a str) -> &'a str {
        if self.queue.is_some() {
            id.strip_prefix("@cleanup/")
                .unwrap_or_else(|| id.split('/').next().unwrap())
        } else {
            &self.job_id
        }
    }

    pub fn propose(&self, state: &State, catalog: &Catalog, edit: Edit) -> Result<Plan, Rejection> {
        let old = self
            .queue
            .as_ref()
            .ok_or_else(|| Rejection::Request("expected queue".into()))?;
        let mut plan = Plan::empty(self.workspace.clone(), old.target.clone(), catalog);
        let mut q = old.clone();
        let mut new_values = Values::new();
        q.edit(catalog, state, edit, &mut new_values)?;
        if q.jobs == old.jobs {
            return Ok(self.clone());
        }
        q.revision += 1;
        q.arrange(state, catalog).map_err(Rejection::Request)?;
        q.chains.clear();
        q.routes.clear();

        if q.target.is_some() {
            plan.definitions.insert(
                "@base".into(),
                builtin(
                    &[],
                    &["base"],
                    "Зафиксировать принятую базу, создать отдельное рабочее дерево",
                ),
            );
        }
        let mut total = 0;
        for j in &q.jobs {
            let mut inputs = Map::new();
            let id = &j.job_id;
            if let Some(spec) = q.editions.get(id) {
                plan.inputs.insert(format!("{id}/spec"), json!(spec.path));
                inputs.insert("spec".into(), reference(format!("input.{id}/spec")));
                inputs.insert("base".into(), reference(format!("{id}/@base.base")));
            } else {
                let values = j
                    .inputs
                    .iter()
                    .map(|k| {
                        let key = format!("{id}/{k}");
                        let value = self
                            .inputs
                            .get(&key)
                            .cloned()
                            .unwrap_or_else(|| new_values.remove(k).unwrap());
                        if let Some(hash) = self.input_artifacts.get(&key) {
                            plan.input_artifacts.insert(key, hash.clone());
                        }
                        (k.clone(), value)
                    })
                    .collect();
                inputs = catalog.graphs[&j.workflow].assign(&mut plan, id, values, &mut total)?;
            }
            plan.instance(
                catalog,
                id,
                &j.workflow,
                j.source.is_some(),
                inputs,
                q.dependencies(j).map_err(Rejection::Request)?,
            )
            .map_err(Rejection::Project)?;
        }
        let before = plan.predecessors().map_err(Rejection::Project)?;
        for j in &q.jobs {
            let id = &j.job_id;
            if q.editions.contains_key(id) {
                let chain =
                    assignment(&catalog.config, &plan, id, &before).map_err(Rejection::Project)?;
                // Cleanup also uses the candidate workspace without a port.
                plan.nodes
                    .get_mut(&format!("@cleanup/{id}"))
                    .unwrap()
                    .revoke_with
                    .insert(chain.candidate.clone());
                q.chains.insert(id.clone(), chain);
            }
        }
        if !q.chains.is_empty()
            && let Some(resolve) = &q.resolve
        {
            plan.definitions
                .insert(resolve.clone(), catalog.definitions[resolve].clone());
        }
        for pair in q.order.windows(2) {
            let prev = &q.chains[&pair[0]].deliver;
            let next = &q.chains[&pair[1]].candidate;
            plan.nodes.get_mut(next).unwrap().needs.insert(prev.clone());
        }

        for (id, audit) in &q.audits {
            let first = &q.chains[&audit.group[0]].deliver;
            let last = audit.group.last().unwrap();
            let head = &q.chains[last].deliver;
            let inputs = Map::from([
                ("base".into(), reference(format!("{first}.base"))),
                ("head".into(), reference(format!("{head}.commit"))),
            ]);
            plan.instance(
                catalog,
                id,
                &audit.workflow,
                false,
                inputs,
                Names::from([last.clone()]),
            )
            .map_err(Rejection::Project)?;
            let index = q.order.iter().position(|j| j == last).unwrap();
            for j in &q.order[index + 1..] {
                plan.nodes
                    .get_mut(&format!("{j}/@base"))
                    .unwrap()
                    .needs
                    .insert(id.clone());
            }
        }
        for (id, audit) in &old.audits {
            if state.issued(id) && q.audits.get(id) != Some(audit) {
                return Err(Rejection::Request(format!("{id}: audit already started")));
            }
        }

        for (id, step) in &plan.nodes {
            if state.issued(plan.job(id))
                && let Some(old) = self.nodes.get(id)
                && old.needs != step.needs
                && (id.ends_with("/@base") || state.latest(id).is_some())
            {
                return Err(Rejection::Request(format!(
                    "{id}: changed issued dependency or barrier"
                )));
            }
        }
        approvals(&plan).map_err(Rejection::Project)?;
        reviews(&mut plan).map_err(Rejection::Project)?;
        plan.predecessors().map_err(Rejection::Project)?;
        if q.target.is_some() {
            super::development::routes(&plan, &mut q);
        }
        plan.queue = Some(q);
        for (id, phases) in &plan.queue.as_ref().unwrap().routes {
            if plan.nodes[id].timeout_ms.is_some() {
                let timed = phases
                    .iter()
                    .copied()
                    .filter(|p| !plan.assignment(id, Some(*p)).git())
                    .collect();
                plan.nodes.get_mut(id).unwrap().timed_phases = timed;
            }
        }
        Ok(plan)
    }

    fn instance(
        &mut self,
        catalog: &Catalog,
        id: &str,
        workflow: &str,
        assigned: bool,
        inputs: Map<Resolved>,
        deps: Names,
    ) -> Result<(), String> {
        let graph = catalog
            .graphs
            .get(workflow)
            .ok_or_else(|| format!("unknown frozen workflow {workflow}"))?;
        let contract = &graph.contract;
        if inputs.keys().ne(contract.inputs.keys()) {
            return Err(format!(
                "{workflow} expects {:?}, assignment has {:?}",
                contract.inputs.keys(),
                inputs.keys()
            ));
        }
        for (key, binding) in &inputs {
            if let Resolved::From { from } = binding {
                let schema = &contract.inputs[key];
                let check = match from.strip_prefix("input.") {
                    Some(name) if assigned => schema
                        .accepts("string")
                        .and_then(|()| schema.validate(&self.inputs[name])),
                    Some(_) => continue,
                    None => schema.accepts("string"),
                };
                check.map_err(|e| format!("{workflow} input.{key}: {e}"))?;
            }
        }
        let base = format!("{id}/@base");
        let uses = format!("@workflow/{workflow}");
        let exports = catalog.expand(graph, Some(id), &inputs, &Names::new(), self);
        if !assigned {
            standalone(self, Some(id))?;
        }
        self.definitions.insert(
            uses.clone(),
            Definition {
                description: graph.source.description.clone(),
                operation: Operation::Workflow {
                    workflow: workflow.into(),
                },
                contract: contract.clone(),
            },
        );
        let needs = if self.queue.as_ref().unwrap().target.is_some() {
            self.nodes.insert(
                base.clone(),
                Step {
                    uses: "@base".into(),
                    needs: deps,
                    ..Default::default()
                },
            );
            self.definitions.insert(
                "@cleanup".into(),
                builtin(
                    &[],
                    &[],
                    "Освободить собственные чистые деревья после приёмки",
                ),
            );
            self.nodes.insert(
                format!("@cleanup/{id}"),
                Step {
                    uses: "@cleanup".into(),
                    needs: Names::from([id.into()]),
                    ..Default::default()
                },
            );
            Names::from([base])
        } else {
            deps
        };
        self.nodes.insert(
            id.into(),
            Step {
                uses,
                inputs,
                needs,
                exports,
                ..Default::default()
            },
        );
        Ok(())
    }
}

fn reference(from: String) -> Resolved {
    Resolved::From { from }
}
