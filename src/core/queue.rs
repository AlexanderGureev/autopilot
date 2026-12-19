use serde_json::json;

use super::compiler::{Catalog, approvals, reviews};
use super::development::{assignment, builtin, standalone};
use super::engine::State;
use super::model::*;

pub(crate) enum Edit {
    Add {
        specs: Vec<(Edition, Option<String>)>,
        workflow: Option<String>,
        input: Option<String>,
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
        self.spec.as_ref().map(|s| s.id.as_str())
    }
}

impl Queue {
    fn index(&self, key: &str) -> Result<usize, String> {
        self.jobs
            .iter()
            .position(|j| j.job_id == key || j.spec_id() == Some(key))
            .ok_or_else(|| format!("Неизвестная задача {key}"))
    }

    fn edit(&mut self, catalog: &Catalog, state: &State, edit: Edit) -> Result<(), Rejection> {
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
                if state.issued(id) && !state.replaced(id) && !(abandon && state.removable(id)) {
                    return Err(Rejection::Request(format!(
                        "{id}: already issued, stop and reconcile before --abandon"
                    )));
                }
                self.jobs.remove(i);
            }
            Edit::Add {
                specs,
                workflow,
                input,
                after,
                replace,
            } => {
                for d in &after {
                    if !self.jobs.iter().any(|j| j.job_id == *d) {
                        return Err(Rejection::Request(format!("unknown --after {d}")));
                    }
                }
                if specs.is_empty() {
                    let name = workflow.ok_or_else(|| {
                        Rejection::Request("Для задачи без спеки укажите --workflow".into())
                    })?;
                    let direct = catalog.plan(String::new(), &name, input.as_deref())?;
                    if !self.jobs.iter().any(|j| {
                        j.spec.is_none()
                            && j.workflow == direct.workflow
                            && j.input == input
                            && j.after == after
                    }) {
                        self.push(name, None, input, after.clone());
                    }
                }
                let replacement = replace.then(|| specs[0].0.id.clone());
                for (spec, choice) in specs {
                    let replace = replacement.as_ref() == Some(&spec.id);
                    let previous = self.jobs.iter_mut().find(|j| j.spec_id() == Some(&spec.id));
                    if let Some(job) = previous {
                        let name = choice.as_ref().unwrap_or(&job.workflow);
                        if !replace {
                            if *name != job.workflow
                                || job.spec.as_ref() != Some(&spec)
                                || (!after.is_empty() && after != job.after)
                            {
                                return Err(Rejection::Request(format!(
                                    "{} already assigned, use --replace",
                                    spec.id
                                )));
                            }
                            continue;
                        }
                        if state.issued(&job.job_id) && !state.replaced(&job.job_id) {
                            return Err(Rejection::Request(format!("{} already issued", spec.id)));
                        }
                        job.workflow = name.clone();
                        job.spec = Some(spec);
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
                        self.push(name, Some(spec), None, after.clone());
                    }
                }
            }
        }
        Ok(())
    }

    fn push(
        &mut self,
        workflow: String,
        spec: Option<Edition>,
        input: Option<String>,
        after: Names,
    ) {
        let job_id = format!("J{}", self.next_id);
        self.next_id += 1;
        self.jobs.push(Job {
            job_id,
            spec,
            workflow,
            input,
            after,
            generation: 0,
        });
    }

    pub fn dependencies(&self, j: &Job) -> Result<Names, String> {
        let mut deps = j.after.clone();
        if let Some(spec) = &j.spec {
            for id in &spec.dependencies {
                if spec.archived.contains_key(id) {
                    continue;
                }
                let job = self
                    .jobs
                    .iter()
                    .find(|j| j.spec_id() == Some(id))
                    .ok_or_else(|| format!("{} → {id} missing, use --with-deps", spec.id))?;
                deps.insert(job.job_id.clone());
            }
        }
        for id in &deps {
            self.index(id)?;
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
            .filter(|id| {
                state.issued(id)
                    && !state.replaced(id)
                    && self.jobs.iter().any(|j| &j.job_id == *id)
            })
            .cloned()
            .collect();
        self.order.clear();
        while !pending.is_empty() {
            let next = frozen.get(self.order.len());
            let Some(i) = pending.iter().position(|(j, deps)| {
                deps.is_empty() && (j.spec.is_none() || next.is_none_or(|id| id == &j.job_id))
            }) else {
                return Err(format!(
                    "cycle or issued delivery order conflict: {:?}",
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
            if job.spec.is_some() {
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
    pub fn empty(root: String, target: Target, catalog: &Catalog) -> Self {
        let cfg = &catalog.config;
        let queue = Queue {
            target,
            catalog: catalog.sources.clone(),
            revision: 0,
            next_id: 1,
            jobs: vec![],
            chains: Map::new(),
            routes: Map::new(),
            order: vec![],
            audits: Map::new(),
            auto_merge: cfg.git.as_ref().is_some_and(|g| g.auto_merge),
            implementation: cfg.implementation.clone(),
            resolve: cfg.integration.as_ref().map(|i| i.resolve.clone()),
        };
        Self {
            version: 1,
            workspace: root,
            workflow: "@queue".into(),
            job_id: "queue".into(),
            inputs: Map::new(),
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

    pub fn scope(&self) -> &str {
        self.queue
            .as_ref()
            .map_or(&self.workspace, |q| &q.target.repository)
    }

    pub fn scope_key(&self) -> &str {
        self.queue
            .as_ref()
            .map_or(&self.workflow, |q| &q.target.branch)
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
        let mut q = if old.jobs.is_empty() && !state.begun() {
            let mut fresh = plan.queue.clone().unwrap();
            fresh.revision = old.revision;
            fresh.next_id = old.next_id;
            fresh
        } else {
            old.clone()
        };
        q.edit(catalog, state, edit)?;
        if q.jobs == old.jobs {
            return Ok(self.clone());
        }
        q.revision += 1;
        q.arrange(state, catalog).map_err(Rejection::Request)?;
        q.chains.clear();
        q.routes.clear();

        plan.definitions.insert(
            "@base".into(),
            builtin(
                &[],
                &["base"],
                "Зафиксировать принятую базу, создать отдельное рабочее дерево",
            ),
        );
        for j in &q.jobs {
            let mut inputs = Map::new();
            let id = &j.job_id;
            if let Some(spec) = &j.spec {
                plan.inputs.insert(format!("{id}/spec"), json!(spec.path));
                inputs.insert("spec".into(), reference(format!("input.{id}/spec")));
                inputs.insert("base".into(), reference(format!("{id}/@base.base")));
            } else {
                let direct =
                    catalog.plan(self.workspace.clone(), &j.workflow, j.input.as_deref())?;
                for (port, v) in direct.inputs {
                    plan.inputs.insert(format!("{id}/{port}"), v);
                    inputs.insert(port.clone(), reference(format!("input.{id}/{port}")));
                }
            }
            plan.instance(
                catalog,
                id,
                &j.workflow,
                inputs,
                q.dependencies(j).map_err(Rejection::Request)?,
            )
            .map_err(Rejection::Project)?;
        }
        let before = plan.predecessors().map_err(Rejection::Project)?;
        for j in &q.jobs {
            let id = &j.job_id;
            if j.spec.is_some() {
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
        for (id, step) in &plan.nodes {
            if state.issued(plan.job(id))
                && !state.replaced(plan.job(id))
                && let Some(old) = self.nodes.get(id)
                && old.needs != step.needs
                && (id.ends_with("/@base") && !step.needs.is_subset(&old.needs)
                    || state.latest(id).is_some() && !old.needs.is_superset(&step.needs))
            {
                return Err(Rejection::Request(format!(
                    "{id}: changed issued dependency or barrier"
                )));
            }
        }
        approvals(&plan).map_err(Rejection::Project)?;
        reviews(&mut plan).map_err(Rejection::Project)?;
        plan.predecessors().map_err(Rejection::Project)?;
        super::development::routes(&plan, &mut q);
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
            contract.inputs[key]
                .accepts("string")
                .map_err(|e| format!("{workflow} input.{key}: {e}"))?;
            if let Resolved::From { from } = binding
                && let Some(name) = from.strip_prefix("input.")
            {
                contract.inputs[key]
                    .validate(&self.inputs[name])
                    .map_err(|e| format!("{workflow} input.{key}: {e}"))?;
            }
        }
        let base = format!("{id}/@base");
        let uses = format!("@workflow/{workflow}");
        let exports = catalog.expand(graph, Some(id), &inputs, &Names::new(), self);
        if !inputs.contains_key("spec") {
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
        self.nodes.insert(
            id.into(),
            Step {
                uses,
                inputs,
                needs: Names::from([base]),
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
