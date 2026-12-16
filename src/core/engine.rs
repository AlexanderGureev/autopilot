use serde::Serialize;

use super::model::*;
use super::ports::validate_outputs;
use super::scheduler::{Readiness, candidates, dependencies};

#[derive(Default, Debug, PartialEq, Clone, Serialize)]
pub(crate) struct State {
    nodes: Map<Status>,
    result: Status,
    waits: Map<String>,
    cancelling: bool,
    version: u64,
}

impl State {
    pub fn finished(&self) -> bool {
        !matches!(self.result, Status::Waiting | Status::Active)
    }

    pub fn result(&self) -> &Status {
        &self.result
    }

    fn material(&self, plan: &Plan, reference: &str) -> Result<Material, String> {
        let (id, port) = reference.split_once('.').unwrap();

        if id == "input" {
            return Ok(Material {
                source: reference.into(),
                value: plan.inputs[port].clone(),
                attempt_id: None,
                version: 0,
            });
        }

        let status = &self.nodes[id];

        if let Status::Succeeded { outputs } = status {
            return Ok(outputs[port].clone());
        }

        Err(format!(
            "{reference} unavailable because {}",
            status.cause(id)
        ))
    }

    fn inputs(&self, plan: &Plan, id: &str) -> Result<Map<Material>, String> {
        let node = &plan.nodes[id];
        let contract = &plan.definitions[&node.uses].contract;
        let mut inputs = Map::new();

        for (port, binding) in &node.inputs {
            let material = match binding {
                Resolved::From { from } => self.material(plan, from)?,
                Resolved::Literal { value, source } => Material {
                    value: value.clone(),
                    source: source.clone(),
                    attempt_id: None,
                    version: 0,
                },
            };

            contract.inputs[port]
                .validate(&material.value)
                .map_err(|e| format!("{id}.inputs.{port} from {}: {e}", material.source))?;
            inputs.insert(port.clone(), material);
        }

        Ok(inputs)
    }

    fn close(&self, plan: &Plan, parent: Option<&str>, exports: &Map<String>) -> Status {
        let mut failure = None;

        for (id, status) in &self.nodes {
            if plan.nodes[id].parent.as_deref() != parent {
                continue;
            }

            match status {
                Status::Waiting | Status::Running { .. } | Status::Active => return Status::Active,
                Status::Skipped { .. } | Status::Succeeded { .. } => {}
                Status::Cancelled => failure = Some(Status::Cancelled),
                Status::Blocked { reason } if !matches!(failure, Some(Status::Cancelled)) => {
                    failure = Some(Status::Blocked {
                        reason: format!("{id}: {reason}"),
                    });
                }
                other if failure.is_none() => {
                    failure = Some(Status::Failed {
                        reason: other.cause(id),
                    })
                }
                _ => {}
            }
        }

        if let Some(status) = failure {
            return status;
        }

        let mut outputs = Map::new();

        for (name, reference) in exports {
            match self.material(plan, reference) {
                Ok(value) => {
                    outputs.insert(name.clone(), value);
                }
                Err(e) => {
                    return Status::Failed {
                        reason: format!("required output {name}: {e}"),
                    };
                }
            }
        }

        Status::Succeeded { outputs }
    }

    fn select(&self, plan: &Plan, id: &str) -> Result<Option<Status>, String> {
        let node = &plan.nodes[id];

        match dependencies(node, &self.nodes) {
            Readiness::Waiting(_) => return Ok(None),
            Readiness::Held(reason) => return Ok(Some(Status::Held { reason })),
            Readiness::Skipped(reason) => return Ok(Some(Status::Skipped { reason })),
            Readiness::Ready => {}
        }

        if let Some(when) = &node.when {
            let material = self.material(plan, &when.from)?;

            if !jsonschema::ext::cmp::equal(&material.value, &when.eq) {
                return Ok(Some(Status::Skipped {
                    reason: format!("{} != {}", when.from, when.eq),
                }));
            }
        }

        if matches!(
            plan.definitions[&node.uses].operation,
            Operation::Workflow { .. }
        ) {
            self.inputs(plan, id)?;
            return Ok(Some(Status::Active));
        }

        Ok(None)
    }

    fn advance(&mut self, plan: &Plan, actions: &mut Vec<Intent>) {
        loop {
            let mut changed = false;

            for (id, node) in &plan.nodes {
                let next = match &self.nodes[id] {
                    Status::Waiting => match self.select(plan, id) {
                        Ok(Some(status)) => status,
                        Err(reason) => Status::Failed { reason },
                        Ok(None) => continue,
                    },
                    Status::Active => self.close(plan, Some(id), &node.exports),
                    _ => continue,
                };

                if self.nodes[id] != next {
                    self.nodes.insert(id.clone(), next);
                    changed = true;
                }
            }

            if changed {
                continue;
            }

            let (ready, waits) = candidates(&self.nodes, plan);
            self.waits = waits;

            if ready.is_empty() {
                break;
            }

            let ids: Vec<String> = ready.into_iter().map(str::to_owned).collect();

            for id in ids {
                let inputs = match self.inputs(plan, &id) {
                    Ok(inputs) => inputs,
                    Err(reason) => {
                        self.nodes.insert(id, Status::Failed { reason });
                        // Discard provisional reservations before choosing another candidate.
                        break;
                    }
                };

                let attempt_id = format!("{}:{id}:1", plan.job_id);
                self.nodes.insert(
                    id.clone(),
                    Status::Running {
                        attempt_id: attempt_id.clone(),
                    },
                );
                actions.push(Intent::Start(Action {
                    node_id: id,
                    attempt_id,
                    inputs,
                    reason: "dependencies satisfied, selected, inputs valid, resources granted"
                        .into(),
                }));
            }
        }

        self.result = self.close(plan, None, &plan.outputs);
    }

    fn accept(&mut self, plan: &Plan, attempt: &str, outcome: &Outcome) -> Result<(), String> {
        let Some((id, status)) = self
            .nodes
            .iter_mut()
            .find(|(_, s)| matches!(s,Status::Running{attempt_id} if attempt_id==attempt))
        else {
            return Err(format!("unknown or closed attempt {attempt}"));
        };

        *status = match outcome {
            Outcome::Cancelled => Status::Cancelled,
            Outcome::Blocked { message } => Status::Blocked {
                reason: message.clone(),
            },
            Outcome::Failed { message } => Status::Failed {
                reason: message.clone(),
            },
            Outcome::Completed { outputs, .. } => {
                let schemas = &plan.definitions[&plan.nodes[id].uses].contract.outputs;

                match validate_outputs(schemas, outputs) {
                    Err(reason) => Status::Failed { reason },
                    Ok(()) => Status::Succeeded {
                        outputs: outputs
                            .iter()
                            .map(|(name, value)| {
                                (
                                    name.clone(),
                                    Material {
                                        value: value.clone(),
                                        source: format!("{id}.{name}"),
                                        attempt_id: Some(attempt.into()),
                                        version: self.version,
                                    },
                                )
                            })
                            .collect(),
                    },
                }
            }
        };

        Ok(())
    }

    fn cancel(&mut self, actions: &mut Vec<Intent>) {
        self.cancelling = true;
        self.waits.clear();

        for status in self.nodes.values_mut() {
            match status {
                Status::Running { attempt_id } => actions.push(Intent::Stop {
                    attempt_id: attempt_id.clone(),
                }),
                Status::Waiting | Status::Active => *status = Status::Cancelled,
                _ => {}
            }
        }
    }
}

pub(crate) fn decide(
    plan: &Plan,
    previous: &State,
    time: u64,
    event: Event,
) -> Result<(State, Record), String> {
    let mut state = previous.clone();
    let mut actions = Vec::new();
    state.version += 1;

    match &event {
        Event::Begin if state.result == Status::Waiting => {
            state.nodes = plan
                .nodes
                .keys()
                .map(|id| (id.clone(), Status::Waiting))
                .collect();
        }
        Event::Finished {
            attempt_id,
            outcome,
            ..
        } if state.result == Status::Active => {
            state.accept(plan, attempt_id, outcome)?;
        }
        Event::Cancel if state.result == Status::Active && !state.cancelling => {
            state.cancel(&mut actions)
        }
        _ => return Err(format!("event {event:?} not allowed in {:?}", state.result)),
    }

    if !state.cancelling {
        state.advance(plan, &mut actions);
    } else if !state
        .nodes
        .values()
        .any(|s| matches!(s, Status::Running { .. }))
    {
        state.result = Status::Cancelled;
    }

    let changes = state
        .nodes
        .iter()
        .filter(|(id, s)| previous.nodes.get(*id) != Some(s))
        .map(|(id, s)| (id.clone(), s.clone()))
        .collect();

    Ok((
        state,
        Record {
            time,
            event,
            changes,
            actions,
        },
    ))
}
