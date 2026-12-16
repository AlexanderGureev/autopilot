use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::{Diagnostics, Event, Intent, Map, Outcome, Plan, Runtime, Session, protocol};

pub(crate) mod scenarios;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Reply {
    delay: u64,
    stdout: String,
    exit: i32,
    error: Option<String>,
    cancelled: bool,
    foreign: bool,
}

#[derive(Default)]
struct Simulation {
    now: u64,
    replies: Map<Reply>,
    pending: BTreeMap<(u64, String), Event>,
    missing: Option<Value>,
    run_id: String,
}

impl Runtime for Simulation {
    fn submit(&mut self, plan: &Plan, intent: &Intent) -> Result<(), String> {
        let action = match intent {
            Intent::Start(action) => action,
            Intent::Stop { attempt_id } => {
                self.pending.retain(|(_, id), _| id != attempt_id);
                self.pending
                    .insert((self.now, attempt_id.clone()), cancelled(attempt_id));

                return Ok(());
            }
        };

        let request = protocol::request(plan, &self.run_id, action);
        let Some(reply) = self.replies.remove(&action.node_id) else {
            self.missing.get_or_insert_with(||json!({"action":action,
                "expected": if request.is_some(){"external response and exit code"}else{"exit code, stdout and stderr"},
                "outputs":plan.definitions[&plan.nodes[&action.node_id].uses].contract.outputs}));

            return Ok(());
        };

        let attempt = &action.attempt_id;
        let event = if reply.cancelled {
            cancelled(attempt)
        } else {
            let diagnostics = Diagnostics {
                duration_ms: reply.delay,
                exit_code: Some(reply.exit),
                stdout: reply.stdout,
                ..Default::default()
            };
            let id = if reply.foreign {
                "foreign".into()
            } else {
                attempt.clone()
            };

            protocol::finished(id, request.is_some(), diagnostics, reply.error)
        };

        let time = self
            .now
            .checked_add(reply.delay)
            .ok_or("virtual clock overflow")?;
        self.pending.insert((time, attempt.clone()), event);
        Ok(())
    }

    fn next(&mut self) -> Result<Option<(u64, Event)>, String> {
        if self.missing.is_some() {
            return Ok(None);
        }

        let ((time, _), event) = self
            .pending
            .pop_first()
            .ok_or("expected an event, got deadlock")?;

        if time > 60_000 {
            return Err(format!("expected result by virtual 60000 ms, got {time}"));
        }

        self.now = time;
        Ok(Some((time, event)))
    }
}

fn cancelled(attempt: &str) -> Event {
    Event::Finished {
        attempt_id: attempt.into(),
        outcome: Outcome::Cancelled,
        diagnostics: Diagnostics::default(),
    }
}

pub(crate) fn preview(plan: Plan, run_id: String) -> Result<(u8, Value), String> {
    let mut simulation = Simulation {
        run_id,
        ..Default::default()
    };
    let mut session = Session::new(plan);
    session.drive(&mut simulation)?;

    let mut report = session.report();
    report["waitingFor"] = json!(simulation.missing);

    Ok((session.exit_code(), report))
}
