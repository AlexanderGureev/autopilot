use super::compiler::{Catalog, approvals, reviews};

use super::engine::State;
use super::model::*;
use crate::message::{Message, msg};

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

// Preview and commit use the same checked plan and withdrawal decision.
// Engine validates the event against its own state again during replay.
#[derive(Clone)]
pub(crate) struct Proposal {
    pub plan: Plan,
    pub review: Option<Replacement>,
}

pub(crate) struct Import {
    pub path: String,
    pub origin: Origin,
    pub values: Values,
    pub workflow: String,
    pub edition: Option<Edition>,
}

// An accepted integration keeps the provenance of its acceptance.
pub(crate) struct Accepted<'a> {
    pub job: &'a String,
    pub deliver: &'a String,
    base: &'a Material,
    commit: &'a Material,
}

impl<'a> Accepted<'a> {
    pub fn sha(&self) -> &'a str {
        self.commit.value.as_str().expect("checked delivery output")
    }
}

impl Queue {
    pub fn resolver(&self) -> Option<&str> {
        self.settings.as_ref()?.resolve.as_deref()
    }

    // The common series. An independent delivery has no place in it. One
    // decision accepts at most one job, so the journal version of the outputs
    // gives the order of acceptance, including during replay.
    pub fn accepted<'a>(
        &'a self,
        status: impl Fn(&str) -> Option<&'a Status>,
    ) -> Vec<Accepted<'a>> {
        let mut accepted: Vec<_> = self
            .chains
            .iter()
            .filter(|(_, chain)| chain.candidate.is_some())
            .filter_map(|(job, chain)| {
                let Status::Succeeded { outputs } = status(&chain.deliver)? else {
                    return None;
                };
                Some(Accepted {
                    job,
                    deliver: &chain.deliver,
                    base: &outputs["base"],
                    commit: &outputs["commit"],
                })
            })
            .collect();
        accepted.sort_by_key(|a| a.commit.version);
        accepted
    }

    // The commit which the work of a job starts from and its acceptance has
    // to continue. The series moves it, any other job stays on the base of the
    // queue.
    pub fn base<'a>(&'a self, job: &str, status: impl Fn(&str) -> Option<&'a Status>) -> &'a str {
        let chain = self.chains.get(job);
        chain
            .filter(|chain| chain.candidate.is_some())
            .and_then(|_| self.accepted(status).pop())
            .map_or(&self.git().base, |last| last.sha())
    }

    // The outputs of the step that opens an audit worktree. They pass on the
    // materials of the first and the last acceptance in the group.
    pub fn bounds<'a>(
        &'a self,
        node: &str,
        status: impl Fn(&str) -> Option<&'a Status>,
    ) -> Option<Map<Material>> {
        let group = &self.audits.get(node.strip_suffix("/@base")?)?.group;
        let mut members = self.accepted(status);
        members.retain(|a| group.contains(a.job));
        Some(Map::from([
            ("base".into(), members.first()?.base.clone()),
            ("head".into(), members.last()?.commit.clone()),
        ]))
    }

    pub fn label(&self) -> &str {
        self.target.as_ref().map_or("local", |g| &g.branch)
    }

    pub fn git(&self) -> &Target {
        self.target.as_ref().expect("Git operation in Git queue")
    }

    fn index(&self, key: &str) -> Result<usize, Message> {
        self.jobs
            .iter()
            .position(|j| j.job_id == key)
            .ok_or_else(|| msg!("Unknown jobId {key}, see ap queue", key))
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
                    return Err(Rejection::Request(format!("{key} already issued").into()));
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
                    return Err(Rejection::Request(format!("{id} already delivered").into()));
                }
                if state.issued(id) && !(abandon && state.removable(id)) {
                    return Err(Rejection::Request(
                        format!("{id}: already issued, stop and reconcile before --abandon").into(),
                    ));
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
                let bound = graph
                    .bind(&id, &input)
                    .map_err(|e| Rejection::Request(e.into()))?;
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
                        return Err(Rejection::Request(
                            format!(
                                "{}:{key}: already issued and removed, start a new queue",
                                origin.name
                            )
                            .into(),
                        ));
                    }

                    let previous = self.producer(&origin.name, key);
                    let id = if let Some(job) = previous {
                        let id = job.job_id.clone();
                        let old = job.source.as_ref().unwrap();
                        if replace && state.issued(&id) && self.target.is_some() {
                            return Err(Rejection::Request(
                                format!("{id} already issued in Git, start a new queue").into(),
                            ));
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
                                msg!(
                                    "restore the assigned materials, or close the run and create a new queue from the corrected base"
                                )
                            } else {
                                "use --replace".into()
                            };
                            let material =
                                self.material_change(job, &origin.revision, edition.as_ref());
                            let difference = material.unwrap_or_else(|| {
                                format!(
                                    "{} {:?} after {:?} → {workflow} {:?} after {after:?}",
                                    job.workflow, old.requires, job.after, origin.requires
                                )
                            });
                            let assigned = format!(
                                "{id} {}:{key} already assigned: {difference}",
                                origin.name
                            );
                            return Err(Rejection::Request(Message::joined(
                                ", ",
                                [assigned.into(), hint],
                            )));
                        }
                        let delivery = |name: &str| {
                            (catalog.requires_assignment(name), catalog.integrates(name))
                        };
                        if state.begun() && delivery(&job.workflow) != delivery(&workflow) {
                            return Err(Rejection::Request(
                                format!("{id}: cannot change delivery after start").into(),
                            ));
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
                            return Err(Rejection::Request(format!("{key} not assigned").into()));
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

    pub fn dependencies(&self, j: &Job) -> Result<Names, Message> {
        self.dependencies_via(j, None, &self.editions)
    }

    // A byte digest alone does not identify the assigned file.
    pub fn material_change(
        &self,
        job: &Job,
        revision: &str,
        current: Option<&Edition>,
    ) -> Option<String> {
        let assigned = &job.source.as_ref()?.revision;
        if assigned != revision {
            return Some(format!("expected revision {revision}, assigned {assigned}"));
        }
        self.editions.get(&job.job_id)?.file_change(current?)
    }

    pub fn incompatibility(
        &self,
        producer: &Job,
        workflow: &str,
        fields: &Map<String>,
        managed: bool,
    ) -> Option<String> {
        let supplied = producer.source.as_ref().unwrap();
        if producer.workflow != workflow {
            Some("workflow mismatch".to_owned())
        } else if supplied.fields != *fields {
            Some("incompatible bindings".into())
        } else if managed != self.editions.contains_key(&producer.job_id) {
            Some("incompatible result".into())
        } else {
            None
        }
    }

    fn dependencies_via(
        &self,
        j: &Job,
        path: Option<&str>,
        assigned: &Map<Edition>,
    ) -> Result<Names, Message> {
        let mut deps = j.after.clone();
        if let Some(origin) = &j.source {
            let path = path.unwrap_or(&origin.key);
            for (key, revision) in &origin.requires {
                let producer = self.producer(&origin.name, key).ok_or_else(|| {
                    format!("{path} → {key}: missing predecessor for {}", j.workflow)
                })?;
                let reason = self
                    .incompatibility(
                        producer,
                        &j.workflow,
                        &origin.fields,
                        self.editions.contains_key(&j.job_id),
                    )
                    .or_else(|| {
                        self.material_change(producer, revision, assigned.get(&producer.job_id))
                    });
                if let Some(reason) = reason {
                    return Err(format!(
                        "{path} → {key}: {reason}, {} requires {}, {} assigned {}",
                        j.job_id, j.workflow, producer.job_id, producer.workflow
                    )
                    .into());
                }
                deps.insert(producer.job_id.clone());
            }
        }
        for id in &deps {
            if !self.jobs.iter().any(|p| &p.job_id == id) {
                return Err(format!("unknown --after {id}").into());
            }
        }
        Ok(deps)
    }

    // --after only waits. A dependency of the source needs the code itself.
    fn check_series(&self, catalog: &Catalog, j: &Job, path: Option<&str>) -> Result<(), Message> {
        let Some(origin) = &j.source else {
            return Ok(());
        };
        for key in origin.requires.keys() {
            let producer = self.producer(&origin.name, key);
            let workflows = std::iter::once(j)
                .chain(producer)
                .map(|j| j.workflow.as_str());
            if let Some(why) = catalog.separate(workflows) {
                return Err(format!("{} → {key}: {why}", path.unwrap_or(&origin.key)).into());
            }
        }
        Ok(())
    }

    // A queued result takes precedence over historical evidence. Once a
    // consumer waits for this job, removal cannot silently restore the proof.
    fn reconcile_proofs(&mut self, state: &State) -> Result<(), Message> {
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
                return Err(format!("{}: cannot change an issued dependency", job.job_id).into());
            }
            let job = &mut self.jobs[index];
            let source = job.source.as_mut().unwrap();
            for key in keys {
                let revision = source.proofs.remove(&key).unwrap().revision;
                source.requires.insert(key, revision);
            }
        }
        Ok(())
    }

    // Divide the series into groups and return the sequence that forms them.
    // Accepted jobs come first in the order of acceptance, then the issued
    // ones. The rest follows the priority, each job after its dependencies.
    fn arrange(
        &mut self,
        state: &State,
        catalog: &Catalog,
        paths: &Map<String>,
        assigned: &Map<Edition>,
    ) -> Result<Vec<String>, Message> {
        let mut pending = self
            .jobs
            .iter()
            .map(|j| {
                let path = paths.get(&j.job_id).map(String::as_str);
                self.check_series(catalog, j, path)?;
                Ok((j, self.dependencies_via(j, path, assigned)?))
            })
            .collect::<Result<Vec<_>, Message>>()?;
        let mut workflows = self.jobs.iter().map(|j| j.workflow.as_str());
        if self.target.is_none() && workflows.any(|name| catalog.requires_assignment(name)) {
            return Err("delivery requires execution.queueWorkspace = git".into());
        }
        let series: Names = self
            .jobs
            .iter()
            .filter(|j| catalog.integrates(&j.workflow))
            .map(|j| j.job_id.clone())
            .collect();
        let accepted = self.accepted(|id| state.status(id));
        pending.sort_by_key(|(job, _)| {
            let id = &job.job_id;
            match accepted.iter().position(|a| a.job == id) {
                Some(position) => (0, position),
                None if series.contains(id) && state.issued(id) => (1, 0),
                None => (2, 0),
            }
        });
        for (job, deps) in &mut pending {
            // The predecessors of an issued delivery have already succeeded.
            if series.contains(&job.job_id) && state.issued(&job.job_id) {
                deps.clear();
            }
        }

        let mut sequence = Vec::new();
        while !pending.is_empty() {
            let Some(i) = pending.iter().position(|(_, deps)| deps.is_empty()) else {
                return Err(format!(
                    "dependency cycle: {:?}",
                    pending
                        .iter()
                        .map(|(j, d)| (&j.job_id, d))
                        .collect::<Vec<_>>()
                )
                .into());
            };
            let (job, _) = pending.remove(i);
            for (_, deps) in &mut pending {
                deps.remove(&job.job_id);
            }
            if series.contains(&job.job_id) {
                sequence.push(job.job_id.clone());
            }
        }
        self.audits.clear();
        for (index, m) in catalog.config.milestones.iter().enumerate() {
            for (group, ids) in sequence.chunks_exact(m.every).enumerate() {
                self.audits.insert(
                    format!("M{}-{}", index + 1, group + 1),
                    Audit {
                        workflow: m.workflow.clone(),
                        group: ids.iter().cloned().collect(),
                    },
                );
            }
        }
        Ok(sequence)
    }
}

impl Plan {
    pub fn empty(root: String, target: Option<Target>, catalog: &Catalog) -> Self {
        let cfg = &catalog.config;
        let queue = Queue {
            editions: Map::new(),
            protected: catalog.protected.clone(),
            retired: Map::new(),
            catalog: catalog.sources.clone(),
            revision: 0,
            next_id: 1,
            jobs: vec![],
            chains: Map::new(),
            routes: Map::new(),
            audits: Map::new(),
            settings: None,
            target,
        };
        Self {
            version: PLAN_VERSION,
            workspace: root,
            workflow: "@queue".into(),
            job_id: "queue".into(),
            inputs: Map::new(),
            input_artifacts: Map::new(),
            outputs: Map::new(),
            execution: catalog.execution.clone(),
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

    pub fn propose(
        &self,
        state: &State,
        catalog: &Catalog,
        edit: Edit,
    ) -> Result<Proposal, Rejection> {
        state.check_edit()?;
        let old = self
            .queue
            .as_ref()
            .ok_or_else(|| Rejection::Request("expected queue".into()))?;
        let mut plan = Plan::empty(self.workspace.clone(), old.target.clone(), catalog);
        let mut q = old.clone();
        let mut new_values = Map::new();
        let paths = q.edit(catalog, state, edit, &mut new_values)?;
        if q.jobs == old.jobs {
            return Ok(Proposal {
                plan: self.clone(),
                review: None,
            });
        }
        q.reconcile_proofs(state).map_err(Rejection::Request)?;
        q.revision += 1;
        // Existing source references pin the original file as well as its
        // byte revision. Recheck both before publishing a replacement.
        let sequence = q
            .arrange(state, catalog, &paths, &old.editions)
            .map_err(Rejection::Request)?;
        q.chains.clear();
        q.routes.clear();

        if q.target.is_some() {
            plan.definitions.insert(
                "@base".into(),
                Definition::local(
                    &[],
                    &["base"],
                    msg!("Pin the accepted base, create a separate worktree"),
                    None,
                ),
            );
        }
        if !q.audits.is_empty() {
            plan.definitions.insert(
                "@group".into(),
                Definition::local(
                    &[],
                    &["base", "head"],
                    msg!(
                        "Take the bounds of the accepted group, create a worktree at its last commit"
                    ),
                    None,
                ),
            );
        }
        let mut total = 0;
        // The saved inputs fit together. A refusal has to name a new one.
        let (new, saved): (Vec<_>, Vec<_>) = q
            .jobs
            .iter()
            .partition(|j| new_values.contains_key(&j.job_id));
        for j in saved.into_iter().chain(new) {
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
            let inputs = graph.assign(&mut plan, id, j.source.as_ref(), values, &mut total)?;
            if let Some(origin) = &j.source {
                for name in &j.inputs {
                    if graph.contract.inputs[name].artifact() {
                        plan.input_artifacts
                            .insert(format!("{id}/{name}"), origin.revision.clone());
                    }
                }
            }
            plan.instance(
                catalog,
                id,
                &j.workflow,
                inputs,
                "@base",
                q.dependencies(j).map_err(Rejection::Request)?,
            )
            .map_err(Rejection::Project)?;
        }
        (catalog.configure)(catalog, &mut plan, &mut q)
            .map_err(|e| Rejection::Project(e.into()))?;
        for (id, audit) in &q.audits {
            catalog
                .workflow(&audit.workflow)
                .map_err(Rejection::Project)?;
            if catalog.requires_assignment(&audit.workflow) {
                return Err(Rejection::Project(
                    format!("{id}: audit cannot deliver").into(),
                ));
            }
            // Any member can turn out to be the first or the last one accepted.
            let bound = |port: &str| (port.into(), reference(format!("{id}/@base.{port}")));
            let accepted = |job| q.chains[job].deliver.clone();
            plan.instance(
                catalog,
                id,
                &audit.workflow,
                Map::from([bound("base"), bound("head")]),
                "@group",
                audit.group.iter().map(accepted).collect(),
            )
            .map_err(Rejection::Project)?;
            let end = sequence
                .iter()
                .rposition(|job| audit.group.contains(job))
                .unwrap();
            for j in &sequence[end + 1..] {
                plan.nodes
                    .get_mut(&format!("{j}/@base"))
                    .unwrap()
                    .needs
                    .insert(id.clone());
            }
        }
        for (id, audit) in &old.audits {
            if state.issued(id) && q.audits.get(id) != Some(audit) {
                return Err(Rejection::Request(
                    format!("{id}: audit already started").into(),
                ));
            }
        }

        plan.queue = Some(q);
        approvals(&plan).map_err(|e| Rejection::Project(e.into()))?;
        reviews(&mut plan).map_err(|e| Rejection::Project(e.into()))?;

        for (id, step) in &plan.nodes {
            if state.issued(plan.job(id))
                && let Some(old) = self.nodes.get(id)
                && old.needs != step.needs
                && (id.ends_with("/@base") || state.latest(id).is_some())
            {
                return Err(Rejection::Request(
                    format!("{id}: changed issued dependency or barrier").into(),
                ));
            }
        }
        if plan.queue.as_ref().unwrap().target.is_some() {
            (catalog.routes)(&mut plan);
        }
        let review = state.replacement(self, &plan).map_err(Rejection::Request)?;
        Ok(Proposal { plan, review })
    }

    fn instance(
        &mut self,
        catalog: &Catalog,
        id: &str,
        workflow: &str,
        inputs: Map<Resolved>,
        checkout: &str,
        deps: Names,
    ) -> Result<(), Message> {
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
            )
            .into());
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
        self.definitions.insert(
            uses.clone(),
            Definition {
                role: None,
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
                    uses: checkout.into(),
                    internal_to: Some(id.into()),
                    needs: deps,
                    ..Default::default()
                },
            );
            self.definitions.insert(
                "@cleanup".into(),
                Definition::local(
                    &[],
                    &[],
                    msg!("Release own clean worktrees after acceptance"),
                    None,
                ),
            );
            self.nodes.insert(
                format!("@cleanup/{id}"),
                Step {
                    uses: "@cleanup".into(),
                    internal_to: Some(id.into()),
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
