use super::{Effect, begin, explore};
use crate::app::{Action, Event, Intent, Outcome, Record, Session, Status, Storage, protocol};
use crate::simulation::{Memory, Simulation, site};

pub(in crate::simulation) const NAME: &str = "model-check-admission";
const WIDTH: usize = 8;
const DEPTH: usize = 6;

const ADMIT_A: &str = "Admit(A)";
const ADMIT_B: &str = "Admit(B)";
const FINISH_A: &str = "Finished(A)";
const FINISH_B: &str = "Finished(B)";
const REPORT: [&str; DEPTH] = ["Pause", "Resume", ADMIT_A, ADMIT_B, FINISH_A, FINISH_B];

pub(in crate::simulation) fn mismatch(reason: String) -> String {
    format!("parallel-join, {WIDTH} requests, depth {DEPTH} after Begin: {reason}")
}

fn issued<'a>(record: &'a Record, node: &'a str) -> impl Iterator<Item = &'a Action> {
    record
        .actions
        .iter()
        .filter_map(move |action| match action {
            Intent::Start(a) if a.node_id == node => Some(a.as_ref()),
            _ => None,
        })
}

fn original<'a>(root: &'a Session, node: &'a str) -> Result<&'a Action, String> {
    let action = issued(&root.history[0], node)
        .next()
        .ok_or_else(|| format!("expected {node} at Begin, got no assignment"))?;
    if !root.state.pending(&action.attempt_id)
        || root.state.assigned(&action.attempt_id) != Some(action)
    {
        return Err(format!(
            "expected reservation, got invalid attempt {}",
            action.attempt_id
        ));
    }
    Ok(action)
}

fn events(sim: &mut Simulation, root: &Session, action: &Action) -> Result<(Event, Event), String> {
    let site = site(&root.plan, action);
    let external = protocol::request(&site.workspace, &sim.run_id, action).is_some();
    let attempt = &action.attempt_id;
    let reply = sim
        .replies
        .remove(&action.node_id)
        .ok_or_else(|| format!("expected reply for {attempt}, got none"))?;
    let finished = reply.event(attempt, external);
    if !matches!(&finished, Event::Finished {
        attempt_id, outcome: Outcome::Completed { outputs, .. }, diagnostics
    } if attempt_id == attempt && outputs.contains_key("text") && diagnostics.group_stopped == Some(true))
    {
        return Err(format!(
            "expected success and stopped group for {attempt}, got invalid reply"
        ));
    }
    Ok((
        Event::Admit {
            attempt_id: attempt.clone(),
            site,
        },
        finished,
    ))
}

pub(in crate::simulation) fn run(mut sim: Simulation, initial: Session) -> Result<Session, String> {
    let root = begin(&initial, &sim.run_id)?;
    if let Some(c) = issued(&root.history[0], "C").next() {
        return Err(format!(
            "INV-005: expected no C at Begin, got {}",
            c.attempt_id
        ));
    }
    let a = original(&root, "A")?;
    let b = original(&root, "B")?;
    if root.history[0].actions.len() != 2 || a.attempt_id == b.attempt_id {
        return Err(
            "expected exactly two distinct reservations at Begin, got different actions".into(),
        );
    }

    let (admit_a, finish_a) = events(&mut sim, &root, a)?;
    let (admit_b, finish_b) = events(&mut sim, &root, b)?;
    let ids = [a.attempt_id.clone(), b.attempt_id.clone()];
    let requests: [(&str, Event); WIDTH] = [
        ("Pause", Event::Pause),
        ("Resume", Event::Resume),
        ("Stop", Event::Stop),
        ("Cancel", Event::Cancel),
        (ADMIT_A, admit_a),
        (FINISH_A, finish_a),
        (ADMIT_B, admit_b),
        (FINISH_B, finish_b),
    ];

    use Effect::{Recorded, Rejected};
    let mut required: Vec<(&[&str], Effect)> = vec![
        (&[ADMIT_A, ADMIT_B, FINISH_A, FINISH_B], Recorded),
        (&[ADMIT_A, ADMIT_B, FINISH_B, FINISH_A], Recorded),
        (&[ADMIT_A, ADMIT_A], Rejected),
        (&[FINISH_A], Rejected),
        (&["Pause", ADMIT_A], Rejected),
        (&["Pause", "Resume", ADMIT_A], Recorded),
        (&["Stop", "Resume", ADMIT_A], Rejected),
        (&[ADMIT_A, "Stop", FINISH_A], Recorded),
        (&[ADMIT_A, "Cancel", FINISH_A], Recorded),
        (&[ADMIT_A, "Cancel", FINISH_A, ADMIT_B], Rejected),
        (&REPORT, Recorded),
    ];
    let mut report = None;
    explore(
        root,
        &sim.run_id,
        &requests,
        DEPTH,
        |path, effect, branch| {
            if effect == Recorded {
                check(branch, &ids)?;
            }

            if let Some(index) = required.iter().position(|(example, _)| *example == path) {
                let (_, expected) = required.remove(index);
                if expected != effect {
                    return Err(format!(
                        "required example: expected {expected:?}, got {effect:?}"
                    ));
                }
                if matches!(path, [.., FINISH_A, FINISH_B] | [.., FINISH_B, FINISH_A])
                    && issued(branch.history.last().unwrap(), "C").next().is_none()
                {
                    return Err("required example: expected C, got no assignment".into());
                }
                if path == REPORT {
                    report = Some(Memory::snapshot(branch));
                }
            }
            Ok(())
        },
    )?;

    if let Some((example, expected)) = required.first() {
        return Err(format!(
            "missing required example {}: expected {expected:?}, got no probe",
            example.join(" → ")
        ));
    }
    report
        .ok_or("expected report example, got no branch")?
        .read(&sim.run_id)
        .map_err(|_| "expected report replay, got replay error".into())
}

fn check(branch: &Session, ids: &[String; 2]) -> Result<(), String> {
    let (last, prior) = branch.history.split_last().unwrap();
    // Use committed commands as evidence even if the engine lost a withdrawal.
    let stopped = branch
        .history
        .iter()
        .position(|r| matches!(r.event, Event::Stop | Event::Cancel));
    let paused = branch
        .history
        .iter()
        .rev()
        .find(|r| matches!(r.event, Event::Pause | Event::Resume))
        .is_some_and(|r| r.event == Event::Pause);
    let admitted = |id: &str| {
        prior
            .iter()
            .any(|r| matches!(&r.event, Event::Admit { attempt_id, .. } if attempt_id == id))
    };

    if let Event::Admit { attempt_id, .. } = &last.event {
        if stopped.is_some() {
            return Err(format!(
                "INV-001: expected revoked attempt to stay revoked, got admission of {attempt_id}"
            ));
        }
        if admitted(attempt_id) {
            return Err(format!(
                "INV-002: expected one admission, got repeated admission of {attempt_id}"
            ));
        }
        if paused {
            return Err(format!(
                "INV-003: expected no admission during pause, got admission of {attempt_id}"
            ));
        }
    }

    if let Event::Finished { attempt_id, .. } = &last.event
        && !admitted(attempt_id)
    {
        return Err(format!(
            "INV-004: expected admission first, got Finished for {attempt_id}"
        ));
    }

    if let Some(stop) = stopped {
        for record in &branch.history[stop..] {
            if let Event::Finished { attempt_id, .. } = &record.event {
                let node = if attempt_id == &ids[0] { "A" } else { "B" };
                if matches!(branch.state.status(node), Some(Status::Succeeded { .. })) {
                    return Err(format!(
                        "INV-004: expected only a late fact for {attempt_id}, got {node} success"
                    ));
                }
                if let Some(c) = issued(last, "C").next() {
                    return Err(format!(
                        "INV-004: expected no C after late {attempt_id}, got {}",
                        c.attempt_id
                    ));
                }
            }
        }
    }

    for c in issued(last, "C") {
        if paused || stopped.is_some() {
            return Err(format!(
                "INV-005: expected no C during pause or after stop/cancel, got {}",
                c.attempt_id
            ));
        }
        for (node, id, port) in [("A", &ids[0], "left"), ("B", &ids[1], "right")] {
            check_input(branch, c, node, id, port)?;
        }
    }
    Ok(())
}

fn check_input(
    branch: &Session,
    c: &Action,
    node: &str,
    id: &str,
    port: &str,
) -> Result<(), String> {
    let accepted = branch.history.iter().find_map(|record| {
        if let Event::Finished {
            attempt_id,
            outcome: Outcome::Completed { outputs, .. },
            ..
        } = &record.event
            && attempt_id == id
            && let Some(status @ Status::Succeeded { outputs: materials }) =
                record.changes.get(node)
            && branch.state.status(node) == Some(status)
            && let Some(text) = materials.get("text")
            && outputs.get("text") == Some(&text.value)
            && text.source == format!("{node}.text")
            && text.attempt_id.as_deref() == Some(id)
        {
            return Some(text);
        }
        None
    });
    let Some(text) = accepted else {
        return Err(format!(
            "INV-005: expected accepted {node}.text of {id}, got premature {}",
            c.attempt_id
        ));
    };
    let Some(input) = c.inputs.get(port) else {
        return Err(format!(
            "INV-005: expected {port} from {node}.text of {id}, got no input for {}",
            c.attempt_id
        ));
    };
    if input.source != text.source || input.attempt_id != text.attempt_id {
        return Err(format!(
            "INV-005: expected {port} from {node}.text of {id}, got {} of {} for {}",
            input.source,
            input.attempt_id.as_deref().unwrap_or("unknown attempt"),
            c.attempt_id
        ));
    }
    if input.value != text.value {
        return Err(format!(
            "INV-005: expected {port} from {node}.text of {id}, got a different value for {}",
            c.attempt_id
        ));
    }
    Ok(())
}
