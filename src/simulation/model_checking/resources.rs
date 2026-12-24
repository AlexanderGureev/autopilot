use super::{Effect, Examples, begin, explore, original, probe, retry_question, starts};
use crate::app::{Action, Diagnostics, Event, Mode, Outcome, ProgramStart, Session, Status};
use crate::message::Message;
use crate::simulation::{Reply, site};

use Effect::{Recorded, Redundant, Rejected};

pub(in crate::simulation) const NAME: &str = "model-check-resources";
const WIDTH: usize = 9;
const DEPTH: usize = 4;

const UNKNOWN: &str = "Unknown(A)";
const BUSY: &str = "Busy(A)";
const RELEASED: &str = "Released(A)";
const DONE_A: &str = "Done(A)";
const DONE_E: &str = "Done(E)";
const REPORT: [&str; DEPTH] = [BUSY, DONE_E, RELEASED, "Wake"];

// Each example fixes both the last decision and all owners after that probe.
const EXAMPLES: &[(&[&str], Effect, &[&str])] = &[
    (&[UNKNOWN, "Wake"], Recorded, &["A", "E"]),
    (&[BUSY, "Wake"], Recorded, &["A", "E"]),
    (&[BUSY, DONE_E], Recorded, &["A", "F"]),
    (&[DONE_A], Recorded, &["B", "E"]),
    (&[BUSY, RELEASED], Recorded, &["E"]),
    (&[BUSY, RELEASED, "Wake"], Recorded, &["B", "E"]),
    (&[DONE_A, DONE_E], Recorded, &["B", "F"]),
    (&[DONE_E, DONE_A], Recorded, &["B", "F"]),
    (&[RELEASED], Recorded, &["E"]),
    (&[RELEASED, DONE_E], Recorded, &["B", "F"]),
    (&["Stop", "Resume", "Wake"], Recorded, &["A", "E"]),
    (&["Stop", RELEASED, "Wake"], Recorded, &["E"]),
    (&["Stop", "Resume", RELEASED], Recorded, &["E"]),
    (&["Stop", "Resume", RELEASED, "Wake"], Recorded, &["B", "E"]),
    (&["Cancel", RELEASED, DONE_E], Recorded, &[]),
    (&["Cancel", RELEASED, DONE_E, "Resume"], Redundant, &[]),
    (&[RELEASED, RELEASED], Redundant, &["E"]),
    (&[RELEASED, BUSY], Rejected, &["E"]),
    (&[BUSY, DONE_E, RELEASED], Recorded, &["F"]),
    (&REPORT, Recorded, &["B", "F"]),
];

pub(in crate::simulation) fn mismatch(reason: Message) -> Message {
    format!(
        "resources, maxParallel 2, gpu 1, {WIDTH} requests, depth {DEPTH} after Begin → Admit(A) → Admit(E): {}",
        reason.english()
    ).into()
}

fn admit(parent: &Session, run: &str, action: &Action) -> Result<Session, Message> {
    let id = &action.attempt_id;
    let admit = Event::Admit {
        attempt_id: id.clone(),
        site: site(&parent.plan, action),
    };
    let (effect, branch) = probe(parent, run, &admit)?;
    if effect == Recorded {
        check(&branch)
            .map_err(|reason| format!("Admit({}): {}", action.node_id, reason.english()))?;
    }
    if effect != Recorded
        || branch.state.pending(id)
        || branch.state.receipt(id).is_some()
        || !branch.history.last().unwrap().actions.is_empty()
    {
        return Err(
            format!("expected only admission of {id}, got {effect:?} or unexpected state").into(),
        );
    }
    Ok(branch)
}

fn requests(a: &str, e: &str) -> Vec<(String, Event)> {
    let diagnostics = |group_stopped| Diagnostics {
        program_start: Some(ProgramStart::Confirmed),
        group_stopped,
        ..Default::default()
    };
    let unknown = || Outcome::Unknown {
        message: "result missing".into(),
    };
    let finished = |stopped| Event::Finished {
        attempt_id: a.into(),
        outcome: unknown(),
        diagnostics: diagnostics(stopped),
    };
    let released = Event::Reconciled {
        attempt_id: a.into(),
        outcome: unknown(),
        diagnostics: diagnostics(Some(true)),
    };
    vec![
        ("Stop".into(), Event::Stop),
        ("Cancel".into(), Event::Cancel),
        ("Resume".into(), Event::Resume),
        ("Wake".into(), Event::Wake),
        (UNKNOWN.into(), finished(None)),
        (BUSY.into(), finished(Some(false))),
        (RELEASED.into(), released),
        (DONE_A.into(), Reply::default().event(a, false)),
        (DONE_E.into(), Reply::default().event(e, false)),
    ]
}

pub(in crate::simulation) fn run(run: &str, initial: Session) -> Result<Session, Message> {
    let plan = &initial.plan;
    if plan.execution.max_parallel != 2 || plan.resources.get("gpu") != Some(&1) {
        return Err("expected maxParallel 2 and one gpu, got different plan limits".into());
    }

    let started = begin(&initial, run)?;
    check(&started).map_err(|reason| format!("Begin: {}", reason.english()))?;
    let a = original(&started, "A")?;
    let e = original(&started, "E")?;
    if started.history[0].actions.len() != 2 || a.attempt_id == e.attempt_id {
        return Err(
            "expected exactly two distinct reservations A and E at Begin, got different actions"
                .into(),
        );
    }

    let admitted = admit(&started, run, a)?;
    let root = admit(&admitted, run, e)?;
    let variants = requests(&a.attempt_id, &e.attempt_id);
    let mut examples = Examples {
        required: EXAMPLES
            .iter()
            .map(|&(path, effect, _)| (path, effect))
            .collect(),
        report: &REPORT,
        saved: None,
    };
    explore(
        root,
        run,
        DEPTH,
        |_| (WIDTH, variants.clone()),
        |path, parent, _, effect, branch| {
            let owners = check(branch)?;
            if examples.observe(path, effect, branch)? {
                example(path, parent, branch, &owners, &a.attempt_id)?;
            }
            Ok(())
        },
    )?;
    examples.finish(run)
}

fn example(
    path: &[String],
    parent: &Session,
    branch: &Session,
    owners: &[(&str, &str)],
    a: &str,
) -> Result<(), Message> {
    let (_, _, expected) = EXAMPLES.iter().find(|(p, _, _)| *p == path).unwrap();
    if !owners.iter().map(|(node, _)| node).eq(expected.iter()) {
        return Err(
            format!("required example: expected owners {expected:?}, got {owners:?}").into(),
        );
    }
    for &(node, id) in owners {
        if matches!(node, "B" | "F") && !branch.state.pending(id) {
            return Err(format!(
                "required example: expected reservation for {id}, got no pending attempt"
            )
            .into());
        }
    }
    if path == ["Cancel", RELEASED, DONE_E] && !matches!(branch.state.result(), Status::Cancelled) {
        return Err(format!(
            "required example: expected cancelled run, got {}",
            branch.state.result().label()
        )
        .into());
    }
    if *path == REPORT[..3]
        && (!parent.state.requests().is_empty() || !retry_question(branch, "A", a))
    {
        return Err(format!(
            "required example: expected a new retry question for {a} on release, got different questions"
        ).into());
    }
    if path == REPORT
        && (branch.state.requests() != parent.state.requests()
            || branch
                .history
                .iter()
                .skip(1)
                .flat_map(starts)
                .any(|action| action.node_id == "A"))
    {
        return Err(format!(
            "required example: expected the same open question and no retry of {a}, got a changed question or assignment"
        ).into());
    }
    Ok(())
}

// A reservation is live from Start. Only committed evidence for that same
// attempt releases it, before any new assignments in the decision.
fn check(branch: &Session) -> Result<Vec<(&str, &str)>, Message> {
    let mut owners = Vec::<(&str, &str)>::new();
    let mut mode = Mode::Normal;
    for record in &branch.history {
        match &record.event {
            Event::Cancel => mode = Mode::Abandon,
            Event::Stop if mode != Mode::Abandon => mode = Mode::Stopped,
            Event::Resume if mode != Mode::Abandon => mode = Mode::Normal,
            Event::Finished {
                attempt_id,
                diagnostics,
                ..
            }
            | Event::Reconciled {
                attempt_id,
                diagnostics,
                ..
            } if diagnostics.group_stopped == Some(true) => {
                owners.retain(|(_, id)| *id != attempt_id);
            }
            _ => {}
        }
        for action in starts(record) {
            if mode != Mode::Normal {
                return Err(format!(
                    "INV-014: expected no assignment while {}, got {} (maxParallel slot, resources {:?})",
                    mode.label(),
                    action.attempt_id,
                    branch.plan.nodes[&action.node_id].resources
                ).into());
            }
            owners.push((&action.node_id, &action.attempt_id));
        }
    }

    owners.sort_unstable();
    let held: Vec<_> = branch
        .state
        .nodes()
        .filter_map(|(node, status)| match status {
            Status::Running { attempt_id } => Some((node.as_str(), attempt_id.as_str())),
            _ => None,
        })
        .collect();
    if owners != held {
        return Err(format!(
            "INV-013: expected slot and gpu reservations from journal {owners:?}, got {held:?}"
        )
        .into());
    }

    let limit = branch.plan.execution.max_parallel;
    if owners.len() > limit {
        return Err(format!(
            "INV-011: expected at most maxParallel {limit} slots, got {} owners {owners:?}",
            owners.len()
        )
        .into());
    }

    let gpu: Vec<_> = owners
        .iter()
        .filter(|(node, _)| branch.plan.nodes[*node].resources.contains("gpu"))
        .map(|(_, id)| *id)
        .collect();
    if gpu.len() > 1 {
        return Err(format!("INV-012: expected at most one gpu owner, got {gpu:?}").into());
    }

    let last = branch.history.last().unwrap();
    if mode == Mode::Normal
        && matches!(last.event, Event::Finished { .. } | Event::Wake)
        && (owners.len() != limit || gpu.len() != 1)
    {
        let attempts: Vec<_> = branch
            .history
            .iter()
            .flat_map(starts)
            .map(|a| &a.attempt_id)
            .collect();
        return Err(format!(
            "INV-015: expected {limit} occupied slots and one gpu owner, got {} slots {owners:?}, gpu {gpu:?} (assignments {attempts:?})",
            owners.len()
        ).into());
    }
    Ok(owners)
}
