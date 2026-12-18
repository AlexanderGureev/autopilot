use serde_json::{Value, json};

use super::model::{Map, Names, Plan, Status, Step};

pub(super) enum Readiness {
    Waiting(String),
    Held(String),
    Skipped(String),
    Ready,
}

fn blockers<'a>(
    step: &'a Step,
    nodes: &'a Map<Status>,
) -> impl Iterator<Item = (&'static str, &'a str, Readiness)> {
    let parent = step.parent.iter().filter_map(|id| {
        let reason = match &nodes[id] {
            Status::Active => return None,
            Status::Skipped { reason } => Readiness::Skipped(format!("{id}: {reason}")),
            Status::Waiting => Readiness::Waiting(format!("call {id}")),
            other => Readiness::Held(other.cause(id)),
        };
        Some(("call", id.as_str(), reason))
    });

    parent.chain(step.needs.iter().filter_map(|id| {
        let reason = match &nodes[id] {
            Status::Succeeded { .. } | Status::Skipped { .. } => return None,
            Status::Waiting | Status::Running { .. } | Status::Active => {
                Readiness::Waiting(format!("dependency {id}"))
            }
            other => Readiness::Held(other.cause(id)),
        };
        Some(("dependency", id.as_str(), reason))
    }))
}

pub(super) fn dependencies(step: &Step, nodes: &Map<Status>) -> Readiness {
    blockers(step, nodes)
        .next()
        .map_or(Readiness::Ready, |(_, _, r)| r)
}

struct Capacity {
    slots: usize,
    resources: Map<usize>,
}

impl Capacity {
    fn available(nodes: &Map<Status>, plan: &Plan) -> Self {
        let mut capacity = Self {
            slots: plan.execution.max_parallel,
            resources: plan.resources.clone(),
        };
        for (id, status) in nodes {
            if matches!(status, Status::Running { .. }) {
                capacity.reserve(&plan.nodes[id]);
            }
        }
        capacity
    }

    fn reserve(&mut self, step: &Step) {
        self.slots -= 1;
        for r in &step.resources {
            *self.resources.get_mut(r).unwrap() -= 1;
        }
    }

    fn exhausted<'a>(&'a self, step: &'a Step) -> impl Iterator<Item = Option<&'a String>> {
        (self.slots == 0).then_some(None).into_iter().chain(
            step.resources
                .iter()
                .filter(|r| self.resources[*r] == 0)
                .map(Some),
        )
    }
}

pub(super) fn candidates<'a>(nodes: &'a Map<Status>, plan: &Plan) -> (Vec<&'a str>, Map<String>) {
    let mut ready = Vec::new();
    let mut waits = Map::new();
    let mut capacity = Capacity::available(nodes, plan);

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
            continue;
        }

        let limit = capacity.exhausted(step).next();
        if let Some(r) = limit {
            waits.insert(
                id.clone(),
                r.map_or_else(|| "maxParallel".into(), |r| format!("resource {r}")),
            );
        } else {
            capacity.reserve(step);
            ready.push(id.as_str());
        }
    }
    (ready, waits)
}

// Describe committed leases only. Provisional reservations in candidates
// disappear if an input fails validation before dispatch.
pub(crate) fn waits(plan: &Plan, nodes: &Map<Status>, ancestors: &Map<Names>) -> Map<Vec<Value>> {
    let mut waits = Map::new();
    let capacity = Capacity::available(nodes, plan);
    for (id, status) in nodes {
        if !matches!(status, Status::Waiting | Status::Held { .. }) {
            continue;
        }

        let step = &plan.nodes[id];
        let mut reasons = Vec::new();
        let blocked = blockers(step, nodes).collect::<Vec<_>>();
        let mut indirect = Names::new();
        for (_, other, _) in &blocked {
            indirect.extend(ancestors[*other].iter().cloned());
        }
        for (kind, other, cause) in blocked {
            if indirect.contains(other) {
                continue;
            }
            let reason = match cause {
                Readiness::Waiting(reason) => reason,
                Readiness::Held(_) | Readiness::Skipped(_) => format!("{kind} {other}"),
                Readiness::Ready => unreachable!(),
            };
            let mut wait = json!({"kind":kind, "nodeId":other, "state":json!(nodes[other])["status"], "reason":reason});
            if let Status::Running { attempt_id } = &nodes[other] {
                wait["attemptId"] = json!(attempt_id);
            }
            if plan
                .queue
                .as_ref()
                .is_some_and(|q| q.audits.contains_key(other))
            {
                wait["kind"] = json!("barrier");
            }
            reasons.push(wait);
        }

        if let Status::Held { reason } = status
            && reasons.is_empty()
        {
            reasons.push(json!({"kind":"held","reason":reason}));
        } else if reasons.is_empty() {
            for resource in capacity.exhausted(step) {
                let mut wait = match resource {
                    None => json!({"kind":"maxParallel","reason":"maxParallel"}),
                    Some(r) => json!({"kind":"resource","name":r,"reason":format!("resource {r}")}),
                };
                let leases: Vec<_> = nodes
                    .iter()
                    .filter_map(|(node, state)| match state {
                        Status::Running { attempt_id }
                            if resource.is_none_or(|r| plan.nodes[node].resources.contains(r)) =>
                        {
                            Some(attempt_id)
                        }
                        _ => None,
                    })
                    .collect();
                wait["attemptIds"] = json!(leases);
                reasons.push(wait);
            }
        }
        waits.insert(id.clone(), reasons);
    }
    waits
}
