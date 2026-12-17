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
        if add.replace && add.specs.len() != 1
            || add.input.is_some() && (!add.specs.is_empty() || add.all)
            || add.with_deps && add.specs.is_empty() && !add.all
        {
            return Err(
                "expected add <spec> [--replace] or standalone --workflow [--input]".into(),
            );
        }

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
                        matches!(
                            self.state.nodes.get(&j.job_id),
                            Some(Status::Succeeded { .. })
                        )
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
    ) -> Result<(), String> {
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
        let q = self.plan.queue.as_ref().unwrap();
        let jobs:Vec<_>=q.jobs.iter().enumerate().map(|(i,j)|{
            let id=&j.job_id;
            let base=format!("{id}/@base");
            let reason=self.state.waits.get(&base).or_else(||self.state.waits.get(id));
            json!({"jobId":id,"workflow":j.workflow,"spec":j.spec_id(),"path":j.spec.as_ref().map(|s|&s.path),"input":j.input,
                "priority":i+1,"dependencies":q.dependencies(j).expect("compiled dependencies"),"after":j.after,
                "state":self.state.nodes.get(id).unwrap_or(&Status::Waiting),"waitingFor":reason,"base":self.state.nodes.get(&base)})
        }).collect();
        let audits:Vec<_>=q.audits.iter().map(|(id,a)|json!({"jobId":id,"workflow":a.workflow,"group":a.group,
            "state":self.state.nodes.get(id),"inputs":self.plan.nodes[id].inputs,"base":self.state.nodes.get(&format!("{id}/@base"))})).collect();
        json!({"target":q.target,"revision":q.revision,"jobs":jobs,"order":q.order,"audits":audits})
    }
}

impl Session {
    pub fn queue_catalog(
        &self,
        check_pending: bool,
        load: impl FnOnce() -> Result<Catalog, String>,
    ) -> Result<Catalog, String> {
        let queue = self.plan.queue.as_ref().ok_or("not a queue")?;
        let frozen = &queue.catalog;
        if self.closed() || self.state.begun() || !check_pending && !queue.jobs.is_empty() {
            return Catalog::read(&frozen.project, &frozen.workflows);
        }

        let fresh = load().map_err(|error| format!("invalid queued definitions: {error}"))?;
        if !queue.jobs.is_empty() && &fresh.sources != frozen {
            let changed = fresh
                .sources
                .workflows
                .keys()
                .chain(frozen.workflows.keys())
                .filter(|name| fresh.sources.workflows.get(*name) != frozen.workflows.get(*name))
                .collect::<std::collections::BTreeSet<_>>();
            return Err(format!(
                "queued definitions changed (autopilot.toml={}, workflows={changed:?}), remove and add again",
                fresh.sources.project != frozen.project
            ));
        }

        Ok(fresh)
    }
}

pub(crate) fn check_revision(
    current: Option<&(String, Session)>,
    watched: Option<(&str, usize)>,
) -> Result<(), String> {
    if let Some((expected, revision)) = watched
        && !current.is_some_and(|(id, s)| {
            id == expected
                && s.plan
                    .queue
                    .as_ref()
                    .is_some_and(|q| q.revision == revision)
        })
    {
        return Err("version conflict: queue changed, check current jobs".into());
    }
    Ok(())
}
