use super::{
    Binding, Catalog, Edit, Event, Import, Journal, Map, Names, Origin, Plan, Session, Status,
    Values, sources::Inventory,
};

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
                && job.source.as_ref().unwrap().revision == proof.revision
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
            let edition = item.edition.clone();
            for dep in &item.references {
                let chain = format!("{path} → {dep}");
                let assigned = q.producer(name, dep);
                if assigned.is_none()
                    && !selected.contains(dep)
                    && !q.retired.get(name).is_some_and(|keys| keys.contains(dep))
                    && delivery
                    && let Some(proof) = items.accepted.get(dep)
                {
                    proofs.insert(dep.clone(), proof.clone());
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
                    return Err(format!(
                        "{chain}: unavailable for {workflow}, requires a compatible assignment"
                    ));
                };
                if assigned.is_none() && selected.insert(dep.clone()) {
                    if !add.with_deps {
                        return Err(format!("{chain} missing, use --with-deps"));
                    }
                    pending.push((dep.clone(), chain));
                }
                requires.insert(dep.clone(), revision.clone());
            }

            let fields = source.fields();
            let mut values = Values::new();
            for (port, binding) in &source.inputs {
                let value = match binding {
                    Binding::From { from } => item
                        .fields
                        .get(from)
                        .ok_or_else(|| format!("{path}: missing field {from}"))?,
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
}
