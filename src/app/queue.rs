use super::{
    Binding, Catalog, Edit, Event, Import, Journal, Map, Names, Origin, Session, Source, Status,
    Values, sources::Inventory,
};
use crate::message::{Message, msg};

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

impl Add {
    pub fn manual(&self) -> bool {
        self.keys.is_empty() && !self.all
    }
}

pub(crate) struct Selected {
    pub edit: Edit,
    pub assigned: Vec<String>,
}

impl Catalog {
    // The source and the workflow of an addition. Everything that does not
    // depend on the records is refused here, before anything is read.
    pub fn selection<'a>(
        &'a self,
        add: &'a Add,
    ) -> Result<(&'a str, &'a Source, &'a str), Message> {
        if !add.input.is_empty() {
            return Err("source excludes --input".into());
        }
        let (name, source) = self.source(add.source.as_deref())?;
        let workflow = add.workflow.as_deref().unwrap_or(&source.workflow);
        if workflow != source.workflow {
            self.check_bindings(source, workflow)
                .map_err(|e| e.within(format!("{name}: {} → {workflow}", source.workflow)))?;
        }
        Ok((name, source, workflow))
    }
}

impl Session {
    pub fn select(
        &self,
        catalog: &Catalog,
        items: &mut Inventory,
        add: Add,
    ) -> Result<Selected, Message> {
        let q = self.plan.queue.as_ref().ok_or("not a queue")?;
        let mut assigned = Vec::new();
        if add.manual() {
            if add.source.is_some() {
                return Err("--source requires keys or --all".into());
            }
            return Ok(Selected {
                assigned,
                edit: Edit::Manual {
                    workflow: add
                        .workflow
                        .ok_or(msg!("Give --workflow for a manual job"))?,
                    input: add.input,
                    after: add.after,
                },
            });
        }
        let (name, source, workflow) = catalog.selection(&add)?;
        items
            .diagnose(q, name, catalog, workflow)
            .map_err(|e| e.within(format!("{name} {:?}", add.keys)))?;
        let delivery = catalog.requires_assignment(workflow);

        let keys = if add.all {
            items
                .listed(name, q)
                .into_iter()
                .map(|(key, _)| key)
                .filter(|k| items.excluded(q, name, k).is_none())
                .cloned()
                .collect()
        } else {
            add.keys.clone()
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
                && workflow == job.workflow
                && (add.after.is_empty() || add.after == job.after)
                && job.source.as_ref().unwrap().revision == proof.revision
            {
                if !selected.insert(key.clone()) {
                    return Err(format!("{name}: duplicate key {key}").into());
                }
                assigned.push(job.job_id.clone());
                continue;
            }
            let id = items.find(&key)?;
            if !selected.insert(id.to_owned()) {
                return Err(format!("{name}: duplicate key {id}").into());
            }
            if !add.all
                && let Some(job) = q.producer(name, id)
            {
                assigned.push(job.job_id.clone());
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
                return Err(format!("{name}:{path}: {problem}").into());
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

                let revision = if let Some(job) = assigned {
                    &job.source.as_ref().unwrap().revision
                } else if let Some(record) = items.items.get(dep) {
                    &record.revision
                } else {
                    return Err(format!(
                        "{chain}: unavailable for {workflow}, requires a compatible assignment"
                    )
                    .into());
                };
                if assigned.is_none() && selected.insert(dep.clone()) {
                    if !add.with_deps {
                        return Err(format!("{chain} missing, use --with-deps").into());
                    }
                    pending.push((dep.clone(), chain));
                }
                requires.insert(dep.clone(), revision.clone());
            }

            let fields = source.fields();
            let mut values = Values::new();
            for (port, binding) in &source.inputs {
                let value = match binding {
                    Binding::From { from } => &item.fields[from],
                    Binding::Literal { value } => value,
                };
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
                workflow: workflow.into(),
                edition,
            });
        }

        Ok(Selected {
            assigned,
            edit: Edit::Import {
                records,
                after: add.after.clone(),
                replace: add.replace,
            },
        })
    }

    pub fn revise(
        &mut self,
        db: &mut Journal,
        id: &str,
        proposal: crate::core::Proposal,
        now: u64,
        validate: impl Fn() -> Result<(), super::WriteError>,
    ) -> Result<(), super::Error> {
        let revision = self.history.len();
        let crate::core::Proposal { plan, review } = proposal;
        if plan != self.pinned {
            let event = if let Some(review) = review {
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
            self.apply_checked(
                db,
                id,
                event,
                now,
                super::WriteCheck::Scope(&validate),
                None,
            )?;
        }
        Ok(())
    }
}
