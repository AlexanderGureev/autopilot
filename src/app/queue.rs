use super::{Catalog, Edit, Event, Journal, Names, Plan, Session, Status, specs::Inventory};
use serde_json::{Value, json};

#[derive(Default)]
pub(crate) struct Add {
    pub specs: Vec<String>,
    pub all: bool,
    pub replace: bool,
    pub with_deps: bool,
    pub after: Names,
    pub workflow: Option<String>,
    pub input: Option<String>,
}

impl Session {
    pub fn select(&self, items: &Inventory, add: Add) -> Result<Edit, String> {
        let q = self.plan.queue.as_ref().ok_or("not a queue")?;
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
                    .filter_map(|j| j.spec.as_ref()),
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
        Ok(Edit::Add {
            specs,
            workflow: add.workflow,
            input: add.input,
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
    ) -> Result<(), super::Error> {
        let revision = self.history.len();
        if plan != self.plan {
            self.apply(
                db,
                id,
                Event::Revise {
                    revision,
                    plan: Box::new(plan),
                },
                now,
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
        let jobs:Vec<_>=q.jobs.iter().enumerate().map(|(i,j)|{
            let id=&j.job_id;
            let base=format!("{id}/@base");
            json!({"jobId":id,"workflow":j.workflow,"spec":j.spec_id(),"path":j.spec.as_ref().map(|s|&s.path),"input":j.input,
                "priority":i+1,"dependencies":q.dependencies(j).expect("compiled dependencies"),"after":j.after,
                "state":self.state.status(id).unwrap_or(&Status::Waiting),"base":self.state.status(&base)})
        }).collect();
        let audits:Vec<_>=q.audits.iter().map(|(id,a)|json!({"jobId":id,"workflow":a.workflow,"group":a.group,
            "state":self.state.status(id),"inputs":self.plan.nodes[id].inputs,"base":self.state.status(&format!("{id}/@base"))})).collect();
        json!({"target":q.target,"revision":q.revision,"jobs":jobs,"order":q.order,"audits":audits})
    }
}

impl Session {
    pub fn queue_catalog(
        &self,
        check_pending: bool,
        load: impl FnOnce() -> Result<Catalog, super::Error>,
    ) -> Result<Catalog, super::Error> {
        let queue = self
            .plan
            .queue
            .as_ref()
            .ok_or_else(|| super::Error::Storage("not a queue".into()))?;
        let frozen = &queue.catalog;
        if self.closed() || self.state.begun() || !check_pending && !queue.jobs.is_empty() {
            return Catalog::read(&frozen.project, &frozen.workflows)
                .map_err(super::Error::Storage);
        }

        let fresh = load()?;
        if !queue.jobs.is_empty() && &fresh.sources != frozen {
            let changed = fresh
                .sources
                .workflows
                .keys()
                .chain(frozen.workflows.keys())
                .filter(|name| fresh.sources.workflows.get(*name) != frozen.workflows.get(*name))
                .collect::<std::collections::BTreeSet<_>>();
            return Err(super::Error::Conflict(format!(
                "queued definitions changed (autopilot.toml={}, workflows={changed:?}), remove and add again",
                fresh.sources.project != frozen.project
            )));
        }

        Ok(fresh)
    }
}
