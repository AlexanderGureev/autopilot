use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::model::{Map, Names, Plan, Status, Step};
use crate::message::{Message, msg};

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub(crate) enum WaitKind {
    Call,
    Dependency,
    Barrier,
    Held,
    MaxParallel,
    Resource,
    Queued,
    Pause,
    NoDriver,
    Dispatch,
    RetryDelay,
}

pub(super) enum Readiness {
    Waiting(Message),
    Held(Message),
    Skipped(Message),
    Ready,
}

fn blockers<'a, 's>(
    step: &'a Step,
    status: impl Fn(&str) -> &'s Status + Copy,
) -> impl Iterator<Item = (WaitKind, &'a str, Readiness)> {
    let parent = step.parent.iter().filter_map(move |id| {
        let reason = match status(id) {
            Status::Active => return None,
            Status::Skipped { reason } => {
                Readiness::Skipped(Message::joined(": ", [id.as_str().into(), reason.clone()]))
            }
            Status::Waiting => Readiness::Waiting(format!("call {id}").into()),
            other => Readiness::Held(other.cause(id)),
        };
        Some((WaitKind::Call, id.as_str(), reason))
    });

    parent.chain(step.needs.iter().filter_map(move |id| {
        let reason = match status(id) {
            Status::Succeeded { .. } | Status::Skipped { .. } => return None,
            Status::Waiting | Status::Running { .. } | Status::Active => {
                Readiness::Waiting(format!("dependency {id}").into())
            }
            other => Readiness::Held(other.cause(id)),
        };
        Some((WaitKind::Dependency, id.as_str(), reason))
    }))
}

// Only one candidate is integrated at a time. The holder is named by its
// acceptance step. Preparation of the other jobs and independent deliveries
// do not depend on it.
fn integration<'a, 's>(
    plan: &'a Plan,
    id: &str,
    holder: Option<&'a str>,
    status: impl Fn(&str) -> &'s Status,
) -> Option<(WaitKind, &'a str, Readiness)> {
    let deliver = holder?;
    let job = plan.job(id);
    let candidate = plan.queue.as_ref()?.chains.get(job)?.candidate.as_deref()?;
    let owner = plan.job(deliver);
    if candidate != id || owner == job {
        return None;
    }
    let reason = match status(deliver) {
        Status::Waiting | Status::Running { .. } | Status::Active => {
            Readiness::Waiting(msg!("the integration of {job} is in progress", job = owner))
        }
        other => Readiness::Held(other.cause(deliver)),
    };
    Some((WaitKind::Barrier, deliver, reason))
}

pub(super) fn dependencies<'a>(
    plan: &Plan,
    id: &str,
    holder: Option<&str>,
    status: impl Fn(&str) -> &'a Status + Copy,
) -> Readiness {
    blockers(&plan.nodes[id], status)
        .next()
        .or_else(|| integration(plan, id, holder, status))
        .map_or(Readiness::Ready, |(_, _, r)| r)
}

struct Capacity {
    slots: usize,
    resources: Map<usize>,
}

impl Capacity {
    fn available(nodes: &Map<&Status>, plan: &Plan) -> Self {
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

pub(super) fn candidates<'a>(
    nodes: &Map<&Status>,
    plan: &'a Plan,
    mut holder: Option<&'a str>,
    delayed: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut ready = Vec::new();
    let mut capacity = Capacity::available(nodes, plan);

    // Stable sort retains the full path order within a job.
    let mut ordered: Vec<_> = nodes.iter().collect();
    if let Some(q) = &plan.queue {
        ordered.sort_by_key(|(id, _)| q.jobs.iter().position(|j| j.job_id == plan.job(id)));
    }
    for (id, status) in ordered {
        if **status != Status::Waiting || plan.is_call(id) || delayed(id) {
            continue;
        }

        let step = &plan.nodes[id];
        if matches!(
            dependencies(plan, id, holder, |id| nodes[id]),
            Readiness::Ready
        ) && capacity.exhausted(step).next().is_none()
        {
            capacity.reserve(step);
            ready.push(id.clone());
            if let Some(q) = &plan.queue
                && let Some(chain) = q.chains.get(plan.job(id))
                && chain.candidate.as_ref() == Some(id)
            {
                holder = Some(&chain.deliver);
            }
        }
    }

    ready
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WaitReason {
    pub kind: WaitKind,
    pub reason: Message,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt_ids: Option<Vec<String>>,
    #[serde(flatten)]
    pub retry: Option<super::model::Automatic>,
}

impl WaitReason {
    pub fn new(kind: WaitKind, reason: impl Into<Message>) -> Self {
        Self {
            kind,
            reason: reason.into(),
            node_id: None,
            state: None,
            name: None,
            attempt_id: None,
            attempt_ids: None,
            retry: None,
        }
    }
}

// Describe committed leases only. Provisional reservations in candidates
// disappear if an input fails validation before dispatch.
pub(crate) fn waits<'a>(
    plan: &Plan,
    nodes: &Map<&Status>,
    holder: Option<&str>,
    delay: impl Fn(&str, u64) -> Option<(&'a str, super::model::Automatic)>,
    now: u64,
    ancestors: &Map<Names>,
) -> Map<Vec<WaitReason>> {
    let mut waits = Map::new();
    let capacity = Capacity::available(nodes, plan);
    for (id, status) in nodes {
        if !matches!(status, Status::Waiting | Status::Held { .. }) {
            continue;
        }

        let step = &plan.nodes[id];
        let mut reasons = Vec::new();
        let mut blocked = blockers(step, |id| nodes[id]).collect::<Vec<_>>();
        // A held candidate also holds the calls around it. Once they have been
        // entered, only the integration explains the wait.
        let mut path = std::iter::successors(Some(step), |s| Some(&plan.nodes[s.parent.as_ref()?]));
        if let Some(barrier) = integration(plan, id, holder, |id| nodes[id])
            && path.all(|s| blockers(s, |id| nodes[id]).all(|(kind, ..)| kind == WaitKind::Call))
        {
            blocked = vec![barrier];
        }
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
                Readiness::Held(_) if kind == WaitKind::Barrier => {
                    msg!(
                        "the integration of {job} has stopped",
                        job = plan.job(other)
                    )
                }
                Readiness::Held(_) | Readiness::Skipped(_) => format!(
                    "{} {other}",
                    if kind == WaitKind::Call {
                        "call"
                    } else {
                        "dependency"
                    }
                )
                .into(),
                Readiness::Ready => unreachable!(),
            };
            let mut wait = WaitReason::new(kind, reason);
            wait.node_id = Some(other.to_owned());
            wait.state = Some(nodes[other].label().into());
            if let Status::Running { attempt_id } = &nodes[other] {
                wait.attempt_id = Some(attempt_id.clone());
            }
            // The steps of an audit wait for its call, the next group for its success.
            if let Some(q) = &plan.queue
                && q.audits.contains_key(other)
                && plan.job(id) != other
            {
                wait.kind = WaitKind::Barrier;
                wait.reason = msg!("audit {id} has to succeed first", id = other);
            }
            reasons.push(wait);
        }

        if let Some((attempt, retry)) = delay(id, now) {
            let seconds = (retry.due_at - now).div_ceil(1000);
            let reason = msg!(
                "Retry {number}/{limit} in {seconds} s",
                number = retry.number,
                limit = retry.limit,
                seconds
            );
            reasons.push(WaitReason {
                attempt_id: Some(attempt.into()),
                retry: Some(retry),
                ..WaitReason::new(WaitKind::RetryDelay, reason)
            });
        } else if matches!(status, Status::Held { .. }) && reasons.is_empty() {
            reasons.push(WaitReason::new(
                WaitKind::Held,
                msg!("Step {id} is held. See inspect for details", id),
            ));
        } else if reasons.is_empty() && !plan.is_call(id) {
            for resource in capacity.exhausted(step) {
                let mut wait = match resource {
                    None => WaitReason::new(WaitKind::MaxParallel, "maxParallel"),
                    Some(r) => WaitReason {
                        name: Some(r.clone()),
                        ..WaitReason::new(WaitKind::Resource, format!("resource {r}"))
                    },
                };
                let leases: Vec<_> = nodes
                    .iter()
                    .filter_map(|(node, state)| match state {
                        Status::Running { attempt_id }
                            if resource.is_none_or(|r| plan.nodes[node].resources.contains(r)) =>
                        {
                            Some(attempt_id.clone())
                        }
                        _ => None,
                    })
                    .collect();
                wait.attempt_ids = Some(leases);
                reasons.push(wait);
            }
        }
        waits.insert(id.clone(), reasons);
    }
    waits
}
