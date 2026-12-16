use super::model::{Map, Plan, Status, Step};

pub(super) enum Readiness {
    Waiting(String),
    Held(String),
    Skipped(String),
    Ready,
}

pub(super) fn dependencies(step: &Step, nodes: &Map<Status>) -> Readiness {
    if let Some(parent) = &step.parent {
        match &nodes[parent] {
            Status::Active => {}
            Status::Skipped { reason } => return Readiness::Skipped(format!("{parent}: {reason}")),
            Status::Waiting => return Readiness::Waiting(format!("call {parent}")),
            other => return Readiness::Held(other.cause(parent)),
        }
    }

    for id in &step.needs {
        match &nodes[id] {
            Status::Succeeded { .. } | Status::Skipped { .. } => {}
            Status::Waiting | Status::Running { .. } | Status::Active => {
                return Readiness::Waiting(format!("dependency {id}"));
            }
            other => return Readiness::Held(other.cause(id)),
        }
    }

    Readiness::Ready
}

pub(super) fn candidates<'a>(nodes: &'a Map<Status>, plan: &Plan) -> (Vec<&'a str>, Map<String>) {
    let mut ready = Vec::new();
    let mut waits = Map::new();
    let mut capacity = plan.resources.clone();
    let mut slots = plan.execution.max_parallel;

    // Running attempts are the only authoritative resource leases.
    for (id, status) in nodes {
        if matches!(status, Status::Running { .. }) {
            slots -= 1;

            for r in &plan.nodes[id].resources {
                *capacity.get_mut(r).unwrap() -= 1;
            }
        }
    }

    // Stable sort retains the full path order within a job.
    let mut ordered: Vec<_> = nodes.iter().collect();
    if let Some(q) = &plan.queue {
        ordered.sort_by_key(|(id, _)| q.jobs.iter().position(|j| j.job_id == plan.job(id)));
    }
    for (id, status) in ordered {
        if *status != Status::Waiting {
            continue;
        }

        let step = &plan.nodes[id];

        if let Readiness::Waiting(reason) = dependencies(step, nodes) {
            waits.insert(id.clone(), reason);
        } else if slots == 0 {
            waits.insert(id.clone(), "maxParallel".into());
        } else if let Some(r) = step.resources.iter().find(|r| capacity[*r] == 0) {
            waits.insert(id.clone(), format!("resource {r}"));
        } else {
            slots -= 1;
            for r in &step.resources {
                *capacity.get_mut(r).unwrap() -= 1;
            }
            ready.push(id.as_str());
        }
    }

    (ready, waits)
}
