use super::{
    Binding, Catalog, Edit, Event, Import, Journal, Map, Names, Origin, Plan, Session, Status,
    Values, sources::Inventory,
};
use serde_json::{Value, json};

#[derive(Default, Clone)]
pub(crate) struct Add {
    pub source: Option<String>,
    pub keys: Vec<String>,
    pub all: bool,
    pub replace: bool,
    pub with_deps: bool,
    pub after: Names,
    pub workflow: Option<String>,
    pub input: Vec<String>,
    pub confirmation: Option<String>,
}

impl Session {
    pub fn select(&self, catalog: &Catalog, items: &Inventory, add: Add) -> Result<Edit, String> {
        let q = self.plan.queue.as_ref().ok_or("not a queue")?;
        if add.keys.is_empty() && !add.all {
            if add.source.is_some() {
                return Err("--source requires keys or --all".into());
            }
            return Ok(Edit::Manual {
                workflow: add.workflow.ok_or("Для ручной задачи укажите --workflow")?,
                input: add.input,
                after: add.after,
            });
        }
        if !add.input.is_empty() {
            return Err("source excludes --input".into());
        }
        let (name, source) = catalog.source(add.source.as_deref())?;
        items.validate(source, q.target.as_ref())?;
        let workflow = add.workflow.as_ref().unwrap_or(&source.workflow);
        if workflow != &source.workflow {
            catalog.check_bindings(source, workflow).map_err(|e| {
                format!(
                    "{name} {:?}: {} → {workflow}: {e}",
                    add.keys, source.workflow
                )
            })?;
        }
        let delivery = catalog.requires_assignment(workflow);

        let keys = if add.all {
            items
                .items
                .keys()
                .filter(|k| items.excluded(q, name, k).is_none())
                .cloned()
                .collect()
        } else {
            add.keys
        };
        let mut pending = Vec::new();
        let mut selected = Names::new();
        for key in keys {
            // A completed result can only confirm the same saved assignment.
            if !items.items.contains_key(&key)
                && let Some(job) = q.producer(name, &key)
                && let Some(proof) = items.accepted.get(&key)
                && matches!(
                    self.state.status(&job.job_id),
                    Some(Status::Succeeded { .. })
                )
                && !add.replace
                && workflow == &job.workflow
                && (add.after.is_empty() || add.after == job.after)
                && job.source.as_ref().unwrap().revision
                    == super::receipt::digest(proof.text.as_bytes())
            {
                if !selected.insert(key.clone()) {
                    return Err(format!("{name}: duplicate key {key}"));
                }
                continue;
            }
            let id = items.find(&key)?;
            if !selected.insert(id.to_owned()) {
                return Err(format!("{name}: duplicate key {id}"));
            }
            pending.push((id.to_owned(), id.to_owned()));
        }

        let mut records = Vec::new();
        let mut index = 0;
        while index < pending.len() {
            let (key, path) = pending[index].clone();
            index += 1;
            let item = &items.items[&key];
            if let Some(problem) = &item.problem {
                return Err(format!("{name}:{path}: {problem}"));
            }

            let mut requires = Map::new();
            let mut proofs = Map::new();
            let mut edition = item.edition.clone().filter(|_| delivery);
            for dep in &item.references {
                let chain = format!("{path} → {dep}");
                let assigned = q.producer(name, dep);
                if assigned.is_none()
                    && !selected.contains(dep)
                    && !q.retired.get(name).is_some_and(|keys| keys.contains(dep))
                    && let Some(proof) = items.accepted.get(dep)
                {
                    proofs.insert(dep.clone(), super::receipt::digest(proof.text.as_bytes()));
                    if let Some(spec) = &mut edition {
                        spec.archived.insert(dep.clone(), proof.clone());
                    }
                    continue;
                }

                let revision = if let Some(record) = items.items.get(dep) {
                    if let Some(problem) = &record.problem {
                        return Err(format!("{chain}: {problem}"));
                    }
                    &record.revision
                } else if let Some(job) = assigned {
                    &job.source.as_ref().unwrap().revision
                } else {
                    return Err(format!("{chain}: unavailable"));
                };
                if assigned.is_none() && selected.insert(dep.clone()) {
                    if !add.with_deps {
                        return Err(format!("{chain} missing, use --with-deps"));
                    }
                    pending.push((dep.clone(), chain));
                }
                requires.insert(dep.clone(), revision.clone());
            }

            let mut fields = Map::new();
            let mut values = Values::new();
            for (port, binding) in &source.inputs {
                let value = match binding {
                    Binding::From { from } => {
                        fields.insert(port.clone(), from.clone());
                        item.fields
                            .get(from)
                            .ok_or_else(|| format!("{path}: missing field {from}"))?
                    }
                    Binding::Literal { value } => value,
                };
                let schema = &catalog.graphs[workflow].contract.inputs[port];
                if schema.artifact() && item.document.as_ref().is_none_or(|d| value != &d.path) {
                    return Err(format!("{path}: input.{port} requires verified bytes"));
                }
                if matches!(binding, Binding::From { .. }) {
                    schema.validate(value).map_err(|e| {
                        format!("{path}: {} → {workflow} input.{port}: {e}", source.workflow)
                    })?;
                }
                values.insert(port.clone(), value.clone());
            }

            records.push(Import {
                path,
                origin: Origin {
                    name: name.into(),
                    key,
                    revision: item.revision.clone(),
                    fields,
                    requires,
                    proofs,
                    provenance: items.provenance.clone(),
                    document: item.document.clone(),
                },
                values,
                workflow: workflow.clone(),
                edition,
            });
        }

        Ok(Edit::Import {
            records,
            after: add.after,
            replace: add.replace,
        })
    }

    pub fn revise(
        &mut self,
        db: &mut Journal,
        id: &str,
        plan: Plan,
        now: u64,
        validate: impl Fn() -> Result<(), super::WriteError>,
    ) -> Result<(), super::Error> {
        let revision = self.history.len();
        if plan != self.plan {
            let event = if let Some(review) = self
                .state
                .replacement(&self.plan, &plan)
                .map_err(super::Error::Request)?
            {
                if self
                    .state
                    .requests()
                    .values()
                    .any(|q| q.replacement.as_ref() == Some(&review))
                {
                    return Ok(());
                }
                Event::ReviewReplacement { revision, review }
            } else {
                Event::Revise {
                    revision,
                    plan: Box::new(plan),
                }
            };
            self.apply_checked(db, id, event, now, super::WriteCheck::Scope(&validate))?;
        }
        Ok(())
    }

    pub fn queue_view(&self) -> Value {
        let mut queue = self.queue_data();
        let waits = self.wait_reasons();
        for job in queue["jobs"].as_array_mut().unwrap() {
            let id = job["jobId"].as_str().unwrap();
            job["waitingFor"] = json!(waits.get(&format!("{id}/@base")).or_else(|| waits.get(id)));
        }
        queue
    }

    pub(super) fn delivery(&self, job: &str) -> Option<Value> {
        let q = self.plan.queue.as_ref()?;
        let chain = q.chains.get(job)?;
        let a = self.state.latest(&chain.candidate)?;
        if !matches!(
            self.state.status(&chain.candidate),
            Some(
                Status::Succeeded { .. }
                    | Status::Running { .. }
                    | Status::Blocked { .. }
                    | Status::Failed { .. }
            )
        ) {
            return None;
        }
        self.comparison(a, false)
    }

    pub(super) fn comparison(&self, action: &super::Action, series: bool) -> Option<Value> {
        let q = self.plan.queue.as_ref()?;
        let w = action.work.as_ref()?;
        if q.chains.get(&action.job_id)?.candidate != action.node_id {
            return None;
        }
        let outcome = self.state.receipt(&action.attempt_id).map(|r| r.0);
        let base = if series { &q.git().base } else { &w.target };
        let mut data = json!({"repository":self.plan.workspace,"sourceBranch":q.git().branch,"baseSha":base,
            "filesChanged":null,"additions":null,"deletions":null,"binaryFiles":null});
        if !series {
            let paths = match outcome {
                Some(super::Outcome::Fact {
                    fact: super::Fact::MergeConflict { paths, .. },
                }) => paths,
                _ => &w.conflicts,
            };
            let resolution = if paths.is_empty() {
                "none"
            } else if w.candidate.is_empty() {
                "pending"
            } else if q.resolver().is_some() {
                "agent"
            } else {
                "manual"
            };
            data["conflictPaths"] = json!(paths);
            data["conflictedFiles"] = json!(paths.len());
            data["resolution"] = json!(resolution);
        }
        if w.candidate.is_empty() {
            return Some(data);
        }
        let sha = &w.candidate;
        data[if series { "resultSha" } else { "candidateSha" }] = json!(sha);
        data["diff"] = json!(format!(
            "git --no-replace-objects --attr-source={sha} diff --no-renames --no-ext-diff --no-textconv {base} {sha} --"
        ));
        if let Some(super::Outcome::Fact {
            fact: super::Fact::Verified { job, series: total },
        }) = outcome
        {
            match if series { total } else { job } {
                Ok(counts) => data
                    .as_object_mut()
                    .unwrap()
                    .append(json!(counts).as_object_mut().unwrap()),
                Err(reason) => {
                    data["unavailable"] = json!(reason);
                    data["diff"] = Value::Null;
                }
            }
        }
        Some(data)
    }

    fn accepted(&self, id: &str) -> Option<Value> {
        let chain = self.plan.queue.as_ref()?.chains.get(id)?;
        let Status::Succeeded { .. } = self.state.status(&chain.deliver)? else {
            return None;
        };
        let mut data = self.delivery(id)?;
        let input = &self.state.latest(&chain.deliver)?.inputs["candidate"];
        data["attemptId"] = json!(input.attempt_id);
        data["revision"] = json!(input.version);
        Some(data)
    }

    pub(super) fn git_result(&self) -> Option<Value> {
        let q = self.plan.queue.as_ref()?;
        if q.chains.is_empty() {
            return None;
        }
        let target = q.git();
        let mut result = json!({"repository":self.plan.workspace,"sourceBranch":target.branch,"baseSha":target.base,"resultSha":null,"filesChanged":null,"additions":null,"deletions":null,"binaryFiles":null});
        if let Some(id) = q.order.iter().rev().find(|id| {
            matches!(
                self.state.status(&q.chains[*id].deliver),
                Some(Status::Succeeded { .. })
            )
        }) {
            let action = self.state.latest(&q.chains[id].candidate)?;
            result = self.comparison(action, true)?;
            let sha = action.work.as_ref()?.candidate.as_str();
            result["save"] = json!(format!("git branch ИМЯ {sha}"));
            result["view"] = json!(format!("git switch --detach {sha}"));
            result["apply"] = json!(format!("git merge --ff-only {sha}"));
        }
        result["complete"] = json!(matches!(self.state.result(), Status::Succeeded { .. }));
        Some(result)
    }

    pub(super) fn queue_data(&self) -> Value {
        let q = self.plan.queue.as_ref().unwrap();
        let jobs: Vec<_> = q.jobs.iter().enumerate().map(|(i,j)| {
            let id = &j.job_id;
            let base = format!("{id}/@base");
            json!({
                "jobId":id, "workflow":j.workflow, "spec":q.editions.get(id).map(|s|&s.id),
                "path":q.editions.get(id).map(|s|&s.path),
                "inputs":j.inputs, "source":j.source, "generation":j.generation,
                "priority":i+1, "dependencies":q.dependencies(j).expect("compiled dependencies"),
                "after":j.after, "state":self.state.status(id).unwrap_or(&Status::Waiting),
                "accepted":self.accepted(id), "base":self.state.status(&base)
            })
        }).collect();

        let audits: Vec<_> = q
            .audits
            .iter()
            .map(|(id, a)| {
                json!({
                    "jobId":id, "workflow":a.workflow, "group":a.group,
                    "state":self.state.status(id), "inputs":self.plan.nodes[id].inputs,
                    "base":self.state.status(&format!("{id}/@base"))
                })
            })
            .collect();
        let mut result = json!({
            "queueWorkspace":self.plan.execution.queue_workspace, "target":q.target,
            "revision":q.revision, "jobs":jobs, "order":q.order, "audits":audits
        });
        if let Some(info) = self.git_result() {
            result["gitResult"] = info;
        }
        result
    }
}
