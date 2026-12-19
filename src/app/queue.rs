use super::{Edit, Event, Journal, Names, Plan, Session, Status, specs::Inventory};
use serde_json::{Value, json};

#[derive(Default)]
pub(crate) struct Add {
    pub specs: Vec<String>,
    pub all: bool,
    pub replace: bool,
    pub with_deps: bool,
    pub after: Names,
    pub workflow: Option<String>,
    pub input: Vec<String>,
}

impl Session {
    pub fn select(&self, items: &Inventory, add: Add) -> Result<Edit, String> {
        let q = self.plan.queue.as_ref().ok_or("not a queue")?;
        if add.specs.is_empty() && !add.all {
            return Ok(Edit::Manual {
                workflow: add
                    .workflow
                    .ok_or("Для задачи без спеки укажите --workflow")?,
                input: add.input,
                after: add.after,
            });
        }
        if !add.input.is_empty() {
            return Err("source excludes --input".into());
        }

        let existing: Names = q
            .jobs
            .iter()
            .filter_map(|j| j.spec_id().map(String::from))
            .collect();

        let mut specs = Vec::new();
        let mut selected = Names::new();
        let mut pending = Vec::new();
        let keys = if add.all {
            items
                .items
                .values()
                .filter(|s| s.problem.is_none() && !existing.contains(&s.id))
                .map(|s| s.id.clone())
                .collect()
        } else {
            add.specs
        };
        for key in keys {
            if let Some(spec) = items.assigned(
                &key,
                q.jobs
                    .iter()
                    .filter(|j| {
                        matches!(self.state.status(&j.job_id), Some(Status::Succeeded { .. }))
                    })
                    .filter_map(|j| q.editions.get(&j.job_id)),
            )? {
                if selected.insert(spec.id.clone()) {
                    specs.push((spec.clone(), add.workflow.clone()));
                }
                continue;
            }
            let item = items.find(&key)?;
            if let Some(p) = &item.problem {
                return Err(format!("{}: {p}", item.id));
            }
            if selected.insert(item.id.clone()) {
                pending.push((item.id.clone(), item.id.clone()));
                specs.push((item.edition.clone(), add.workflow.clone()));
            }
        }
        if add.all && specs.is_empty() {
            return Err("no available specs".into());
        }
        let mut extra = Names::new();
        while let Some((id, path)) = pending.pop() {
            for dep in &items.items[&id].dependencies {
                if existing.contains(dep)
                    || items.accepted.contains_key(dep)
                    || !selected.insert(dep.clone())
                {
                    continue;
                }
                if !add.with_deps {
                    return Err(format!("{path} → {dep} missing, use --with-deps"));
                }
                extra.insert(dep.clone());
                pending.push((dep.clone(), format!("{path} → {dep}")));
            }
        }
        for id in extra {
            specs.push((items.items[&id].edition.clone(), None));
        }

        // References to accepted results are already pinned by the adapter.
        // The queue will substitute job IDs once the whole batch is present.
        let specs = specs
            .into_iter()
            .map(|(spec, workflow)| {
                let origin = crate::core::Origin {
                    key: spec.id.clone(),
                    revision: super::receipt::digest(spec.text.as_bytes()),
                    requires: spec
                        .dependencies
                        .iter()
                        .filter(|key| !spec.archived.contains_key(*key))
                        .cloned()
                        .collect(),
                };
                (spec, origin, workflow)
            })
            .collect();
        Ok(Edit::Import {
            specs,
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
            self.apply_checked(
                db,
                id,
                Event::Revise {
                    revision,
                    plan: Box::new(plan),
                },
                now,
                super::WriteCheck::Scope(&validate),
            )?;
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

    pub(super) fn queue_data(&self) -> Value {
        let q = self.plan.queue.as_ref().unwrap();
        let jobs: Vec<_> = q.jobs.iter().enumerate().map(|(i,j)| {
            let id = &j.job_id;
            let base = format!("{id}/@base");
            json!({
                "jobId":id, "workflow":j.workflow, "spec":j.spec_id(),
                "path":q.editions.get(id).map(|s|&s.path),
                "inputs":j.inputs, "source":j.source, "generation":j.generation,
                "priority":i+1, "dependencies":q.dependencies(j).expect("compiled dependencies"),
                "after":j.after, "state":self.state.status(id).unwrap_or(&Status::Waiting),
                "base":self.state.status(&base)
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
        json!({
            "queueWorkspace":self.plan.execution.queue_workspace, "target":q.target,
            "revision":q.revision, "jobs":jobs, "order":q.order, "audits":audits
        })
    }
}
