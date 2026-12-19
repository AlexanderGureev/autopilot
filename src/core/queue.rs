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
        records: Vec<Import>,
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

pub(crate) struct Import {
    pub path: String,
    pub origin: Origin,
    pub values: Values,
    pub workflow: String,
    pub edition: Option<Edition>,
}

impl Queue {
    pub fn label(&self) -> &str {
        self.target.as_ref().map_or("local", |g| &g.branch)
    }

    pub fn git(&self) -> &Target {
        self.target.as_ref().expect("Git operation in Git queue")
    }

    fn index(&self, key: &str) -> Result<usize, String> {
        self.jobs
            .iter()
            .position(|j| j.job_id == key)
            .ok_or_else(|| format!("Неизвестный jobId {key}, см. ap queue"))
    }

    fn edit(
        &mut self,
        catalog: &Catalog,
        state: &State,
        edit: Edit,
        values: &mut Map<Values>,
    ) -> Result<Map<String>, Rejection> {
        let mut paths = Map::new();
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
                if state.ever_issued(id)
                    && let Some(key) = self.jobs[i].source.as_ref()
                {
                    self.retired
                        .entry(key.name.clone())
                        .or_default()
                        .insert(key.key.clone());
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
                let bound = graph.bind(&id, &input).map_err(Rejection::Request)?;
                self.jobs.last_mut().unwrap().inputs = bound.keys().cloned().collect();
                values.insert(id, bound);
            }
            Edit::Import {
                records,
                after,
                replace,
            } => {
                for (index, record) in records.into_iter().enumerate() {
                    let Import {
                        path,
                        origin,
                        values: bound,
                        workflow,
                        edition,
                    } = record;
                    let replace = replace && index == 0;
                    let key = &origin.key;
                    if self
                        .retired
                        .get(&origin.name)
                        .is_some_and(|set| set.contains(key))
                    {
                        return Err(Rejection::Request(format!(
                            "{}:{key}: already issued and removed, start a new queue",
                            origin.name
                        )));
                    }

                    let previous = self.producer(&origin.name, key);
                    let id = if let Some(job) = previous {
                        let id = job.job_id.clone();
                        let old = job.source.as_ref().unwrap();
                        if replace && state.issued(&id) && self.target.is_some() {
                            return Err(Rejection::Request(format!(
                                "{id} already issued in Git, start a new queue"
                            )));
                        }
                        if old == &origin
                            && job.workflow == workflow
                            && self.editions.get(&id) == edition.as_ref()
                            && (after.is_empty() || after == job.after)
                        {
                            continue;
                        }
                        if !replace {
                            let hint = if state.issued(&id) && self.target.is_some() {
                                "восстановите назначенные материалы или закройте запуск и создайте новую очередь от исправленной базы"
                            } else {
                                "use --replace"
                            };
                            return Err(Rejection::Request(format!(
                                "{id} {}:{key} already assigned: {} {} {:?} after {:?} → {workflow} {} {:?} after {after:?}, {hint}",
                                origin.name,
                                job.workflow,
                                old.revision,
                                old.requires,
                                job.after,
                                origin.revision,
                                origin.requires
                            )));
                        }
                        if state.begun() && self.editions.contains_key(&id) != edition.is_some() {
                            return Err(Rejection::Request(format!(
                                "{id}: cannot change delivery after start"
                            )));
                        }

                        let job = self.jobs.iter_mut().find(|j| j.job_id == id).unwrap();
                        job.generation += 1;
                        job.workflow = workflow;
                        job.source = Some(origin);
                        if !after.is_empty() {
                            job.after = after.clone();
                        }
                        id
                    } else {
                        if replace {
                            return Err(Rejection::Request(format!("{key} not assigned")));
                        }
                        self.push(workflow, Some(origin), after.clone())
                    };

                    let job = self.jobs.iter_mut().find(|j| j.job_id == id).unwrap();
                    job.inputs = bound.keys().cloned().collect();
                    self.editions.remove(&id);
                    if let Some(edition) = edition {
                        self.editions.insert(id.clone(), edition);
                    }
                    paths.insert(id.clone(), path);
                    values.insert(id, bound);
                }
            }
        }
        Ok(paths)
    }

    fn push(&mut self, workflow: String, source: Option<Origin>, after: Names) -> String {
        let job_id = format!("J{}", self.next_id);
        self.next_id += 1;
        let inputs = Names::new();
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

    pub fn producer(&self, name: &str, key: &str) -> Option<&Job> {
        self.jobs.iter().find(|j| {
            j.source
                .as_ref()
                .is_some_and(|s| s.name == name && s.key == key)
        })
    }

    pub fn dependencies(&self, j: &Job) -> Result<Names, String> {
        self.dependencies_via(j, None)
    }

    fn dependencies_via(&self, j: &Job, path: Option<&str>) -> Result<Names, String> {
        let mut deps = j.after.clone();
        if let Some(origin) = &j.source {
            let path = path.unwrap_or(&origin.key);
            for (key, revision) in &origin.requires {
                let producer = self.producer(&origin.name, key).ok_or_else(|| {
                    format!("{path} → {key}: missing predecessor for {}", j.workflow)
                })?;
                let supplied = producer.source.as_ref().unwrap();
                let reason = if producer.workflow != j.workflow {
                    Some("workflow mismatch".to_owned())
                } else if &supplied.revision != revision {
                    Some(format!(
                        "expected revision {revision}, assigned {}",
                        supplied.revision
                    ))
                } else if supplied.fields != origin.fields {
                    Some("incompatible bindings".into())
                } else if self.editions.contains_key(&j.job_id)
                    != self.editions.contains_key(&producer.job_id)
                {
                    Some("incompatible result".into())
                } else {
                    None
                };
                if let Some(reason) = reason {
                    return Err(format!(
                        "{path} → {key}: {reason}, {} requires {}, {} assigned {}",
                        j.job_id, j.workflow, producer.job_id, producer.workflow
                    ));
                }
                deps.insert(producer.job_id.clone());
            }
        }
        for id in &deps {
            if !self.jobs.iter().any(|p| &p.job_id == id) {
                return Err(format!("unknown --after {id}"));
            }
        }
        Ok(deps)
    }

    // A queued result takes precedence over historical evidence. Once a
    // consumer waits for this job, removal cannot silently restore the proof.
    fn reconcile_proofs(&mut self, state: &State) -> Result<(), String> {
        for index in 0..self.jobs.len() {
            let job = &self.jobs[index];
            let Some(source) = &job.source else { continue };
            let keys: Vec<_> = source
                .proofs
                .keys()
                .filter(|key| self.producer(&source.name, key).is_some())
                .cloned()
                .collect();
            if keys.is_empty() {
                continue;
            }
            if state.issued(&job.job_id) {
                return Err(format!(
                    "{}: cannot change an issued dependency",
                    job.job_id
                ));
            }
            let job = &mut self.jobs[index];
            let source = job.source.as_mut().unwrap();
            for key in keys {
                let revision = source.proofs.remove(&key).unwrap();
                if let Some(spec) = self.editions.get_mut(&job.job_id) {
                    spec.archived.remove(&key);
                }
                source.requires.insert(key, revision);
            }
        }
        Ok(())
    }

    fn arrange(
        &mut self,
        state: &State,
        catalog: &Catalog,
        paths: &Map<String>,
    ) -> Result<(), String> {
        let mut pending = self
            .jobs
            .iter()
            .map(|j| {
                Ok((
                    j,
                    self.dependencies_via(j, paths.get(&j.job_id).map(String::as_str))?,
                ))
            })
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
                deps.is_empty()
                    && (!self.editions.contains_key(&j.job_id)
                        || next.is_none_or(|id| id == &j.job_id))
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
            if self.editions.contains_key(&job.job_id) {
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
            retired: Map::new(),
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
        let mut new_values = Map::new();
        let paths = q.edit(catalog, state, edit, &mut new_values)?;
        if q.jobs == old.jobs {
            return Ok(self.clone());
        }
        q.reconcile_proofs(state).map_err(Rejection::Request)?;
        q.revision += 1;
        q.arrange(state, catalog, &paths)
            .map_err(Rejection::Request)?;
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
            let id = &j.job_id;
            let graph = &catalog.graphs[&j.workflow];
            let values = new_values.remove(id).unwrap_or_else(|| {
                j.inputs
                    .iter()
                    .map(|name| {
                        let key = format!("{id}/{name}");
                        if let Some(hash) = self.input_artifacts.get(&key) {
                            plan.input_artifacts.insert(key.clone(), hash.clone());
                        }
                        (name.clone(), self.inputs[&key].clone())
                    })
                    .collect()
            });
            let mut inputs = graph.assign(&mut plan, id, values, &mut total)?;
            if let Some(origin) = &j.source {
                for name in &j.inputs {
                    if graph.contract.inputs[name].artifact() {
                        plan.input_artifacts
                            .insert(format!("{id}/{name}"), origin.revision.clone());
                    }
                }
                if graph.contract.inputs.contains_key("base") && !inputs.contains_key("base") {
                    inputs.insert("base".into(), reference(format!("{id}/@base.base")));
                }
            }
            plan.instance(
                catalog,
                id,
                &j.workflow,
                q.editions.contains_key(id),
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
        state.replacement(self, &plan).map_err(Rejection::Request)?;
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
            if let Resolved::From { from } = binding
                && !from.starts_with("input.")
            {
                contract.inputs[key]
                    .accepts("string")
                    .map_err(|e| format!("{workflow} input.{key}: {e}"))?;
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
