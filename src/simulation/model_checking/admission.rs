use super::{Effect, Examples, begin, events, explore};
use crate::app::{Action, Event, Intent, Outcome, Record, Session, Status};
use crate::simulation::Simulation;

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
    let required: Vec<(&[&str], Effect)> = vec![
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
    let mut examples = Examples {
        required,
        report: &REPORT,
        saved: None,
    };
    explore(
        root,
        &sim.run_id,
        DEPTH,
        |_| {
            (
                WIDTH,
                requests
                    .iter()
                    .map(|(label, event)| (label.to_string(), event.clone()))
                    .collect(),
            )
        },
        |path, _, _, effect, branch| {
            if effect == Recorded {
                check(branch, &ids)?;
            }
            if examples.observe(path, effect, branch)?
                && matches!(path, [.., a, b] if (a == FINISH_A && b == FINISH_B) || (a == FINISH_B && b == FINISH_A))
                && issued(branch.history.last().unwrap(), "C").next().is_none()
            {
                return Err("required example: expected C, got no assignment".into());
            }
            Ok(())
        },
    )?;
    examples.finish(&sim.run_id)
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
        {
            return Some((text, outputs));
        }
        None
    });
    let Some((text, outputs)) = accepted else {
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
    for (at, material) in [("accepted result", text), (port, input)] {
        if material.source != format!("{node}.text") {
            return Err(format!(
                "INV-005: expected source {node}.text of {id} at {at}, got {} of {} for {}",
                material.source,
                material.attempt_id.as_deref().unwrap_or("unknown attempt"),
                c.attempt_id
            ));
        }
        if material.attempt_id.as_deref() != Some(id) {
            return Err(format!(
                "INV-005: expected attempt ID {id} at {at}, got {} for {}",
                material.attempt_id.as_deref().unwrap_or("unknown attempt"),
                c.attempt_id
            ));
        }
    }
    if input.value != text.value || outputs.get("text") != Some(&text.value) {
        return Err(format!(
            "INV-005: expected {port} from {node}.text of {id}, got a different value for {}",
            c.attempt_id
        ));
    }
    if input.version != text.version {
        return Err(format!(
            "INV-005: expected {port} version {} of {id}, got version {} for {}",
            text.version, input.version, c.attempt_id
        ));
    }
    Ok(())
}
