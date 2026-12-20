use super::{Effect, Examples, begin, events, explore, probe, retry_question};
use crate::app::{
    Answer, Diagnostics, Event, Intent, Outcome, ProgramStart, Session, Status, Values,
};
use crate::simulation::{Simulation, site};

pub(in crate::simulation) const NAME: &str = "model-check-retry";
const DEPTH: usize = 6;
const NODE: &str = "one";

const UNKNOWN: &str = "Unknown(T1)";
const SUCCESS: &str = "Success(T1)";
const ADMIT_2: &str = "Admit(T2)";
const UNKNOWN_2: &str = "Unknown(T2)";
const SUCCESS_2: &str = "Success(T2)";
const YES: &str = "Approve(Q1)";
const NO: &str = "Reject(Q1)";
const ISSUE: [&str; 3] = [YES, UNKNOWN, "Wake"];
const RECONSIDER: [&str; 5] = [NO, "Resume", "Approve(Q2)", UNKNOWN, "Wake"];
const REPORT: [&str; 5] = [YES, UNKNOWN, "Wake", ADMIT_2, SUCCESS_2];
const LATE: [&str; DEPTH] = [YES, UNKNOWN, "Wake", ADMIT_2, UNKNOWN_2, SUCCESS];

pub(in crate::simulation) fn mismatch(reason: String) -> String {
    format!(
        "protocol, one external step, confirmed start and stop, 4 requests + 2 per question + 3 for T2, depth {DEPTH} after Begin → Admit(T1) → Unknown(T1): {reason}"
    )
}

fn unknown(id: &str) -> Event {
    Event::Reconciled {
        attempt_id: id.into(),
        outcome: Outcome::Unknown {
            message: "result missing".into(),
        },
        diagnostics: Diagnostics {
            program_start: Some(ProgramStart::Confirmed),
            group_stopped: Some(true),
            ..Default::default()
        },
    }
}

fn requests(
    session: &Session,
    successes: &[(Outcome, Diagnostics); 2],
) -> (usize, Vec<(String, Event)>) {
    let step = session.step(NODE);
    let first = &step.attempts[0].action.attempt_id;
    let second = step.attempts.get(1);
    let width = 4 + 2 * step.questions.len() + if second.is_some() { 3 } else { 0 };
    let success = |id: &str, (outcome, diagnostics): &(Outcome, Diagnostics)| Event::Reconciled {
        attempt_id: id.into(),
        outcome: outcome.clone(),
        diagnostics: diagnostics.clone(),
    };
    let mut variants = vec![
        ("Resume".into(), Event::Resume),
        ("Wake".into(), Event::Wake),
        (UNKNOWN.into(), unknown(first)),
        (SUCCESS.into(), success(first, &successes[0])),
    ];
    // Closed questions remain addressable by their original IDs.
    for (i, q) in step.questions.iter().enumerate() {
        for (verb, answer) in [("Approve", Answer::Approve), ("Reject", Answer::Reject)] {
            variants.push((
                format!("{verb}(Q{})", i + 1),
                Event::Answer {
                    request_id: q.id.clone(),
                    answer,
                },
            ));
        }
    }
    if let Some(second) = second {
        let action = second.action;
        let id = &action.attempt_id;
        variants.push((
            ADMIT_2.into(),
            Event::Admit {
                attempt_id: id.clone(),
                site: site(&session.plan, action),
            },
        ));
        variants.push((UNKNOWN_2.into(), unknown(id)));
        variants.push((SUCCESS_2.into(), success(id, &successes[1])));
    }
    (width, variants)
}

fn prepare(
    sim: &mut Simulation,
    initial: Session,
) -> Result<(Session, [(Outcome, Diagnostics); 2]), String> {
    let started = begin(&initial, &sim.run_id)?;
    let Some(Intent::Start(first)) = started.history[0].actions.first() else {
        return Err("expected one assignment at Begin, got different actions".into());
    };
    let id = &first.attempt_id;
    if first.node_id != NODE
        || !started.state.pending(id)
        || started.state.assigned(id) != Some(first)
        || !started.state.requests().is_empty()
    {
        return Err(format!("expected a reservation for one, got invalid {id}"));
    }

    check(
        &initial,
        &started.history[0].event,
        Effect::Recorded,
        &started,
    )?;
    if started.history[0].actions.len() != 1 {
        return Err("expected only T1 at Begin, got extra actions".into());
    }

    let (admit, second) = events(sim, &started, first)?;
    sim.replies.insert(
        NODE.into(),
        crate::simulation::Reply {
            stdout: r#"{"status":"completed","message":"ok","outputs":{"text":"first"}}"#.into(),
            ..Default::default()
        },
    );
    let (_, first) = events(sim, &started, first)?;
    let success = |event| match event {
        Event::Finished {
            outcome,
            diagnostics,
            ..
        } => Ok((outcome, diagnostics)),
        _ => Err("expected successful reply for one, got different event"),
    };
    let successes = [success(first)?, success(second)?];
    if successes[0].0 == successes[1].0 {
        return Err("expected distinct success facts for T1 and T2".into());
    }

    let run = &sim.run_id;
    let (effect, admitted) = probe(&started, run, &admit)?;
    check(&started, &admit, effect, &admitted)?;
    if effect != Effect::Recorded
        || admitted.state.pending(id)
        || admitted.state.receipt(id).is_some()
        || !admitted.history[1].actions.is_empty()
        || !admitted.state.requests().is_empty()
    {
        return Err(format!(
            "expected only admission of {id} at 1 ms, got {effect:?} or unexpected state"
        ));
    }

    let missing = unknown(id);
    let (effect, root) = probe(&admitted, run, &missing)?;
    check(&admitted, &missing, effect, &root)?;
    if effect != Effect::Recorded
        || !retry_question(&root, NODE, id)
        || !root.history[2].actions.is_empty()
    {
        return Err(format!(
            "expected one retry question for {id} at 2 ms, got {effect:?} or unexpected state"
        ));
    }

    Ok((root, successes))
}

pub(in crate::simulation) fn run(mut sim: Simulation, initial: Session) -> Result<Session, String> {
    let (root, successes) = prepare(&mut sim, initial)?;
    let run = &sim.run_id;
    use Effect::{Recorded, Redundant, Rejected, Stale};
    let mut examples = Examples {
        required: vec![
            (&[UNKNOWN], Redundant),
            (&[YES, YES], Redundant),
            (&[YES, NO], Stale),
            (&[NO, "Resume"], Recorded),
            (&[NO, "Resume", YES], Stale),
            (&RECONSIDER, Recorded),
            (&[YES, "Wake"], Recorded),
            (&[YES, UNKNOWN, UNKNOWN], Redundant),
            (&[SUCCESS], Recorded),
            (&[YES, SUCCESS], Recorded),
            (&[YES, UNKNOWN, SUCCESS], Recorded),
            (&[SUCCESS, YES], Stale),
            (&[SUCCESS, SUCCESS], Rejected),
            (&ISSUE, Recorded),
            (&[YES, UNKNOWN, "Wake", "Wake"], Recorded),
            (&[YES, UNKNOWN, "Wake", ADMIT_2, UNKNOWN_2], Recorded),
            (
                &[YES, UNKNOWN, "Wake", ADMIT_2, UNKNOWN_2, "Wake"],
                Recorded,
            ),
            (&[YES, UNKNOWN, "Wake", ADMIT_2, UNKNOWN_2, YES], Redundant),
            (&LATE, Rejected),
            (&REPORT, Recorded),
        ],
        report: &REPORT,
        saved: None,
    };
    explore(
        root,
        run,
        DEPTH,
        |parent| requests(parent, &successes),
        |path, parent, event, effect, branch| {
            check(parent, event, effect, branch)?;
            if examples.observe(path, effect, branch)? {
                example(path, branch)?;
            }
            Ok(())
        },
    )?;
    examples.finish(run)
}

// This single continuation goes beyond the six probes of the bounded check.
pub(in crate::simulation) fn after_approval(
    mut sim: Simulation,
    initial: Session,
) -> Result<(), String> {
    let (mut s, successes) = prepare(&mut sim, initial)?;
    for label in [
        YES,
        UNKNOWN,
        "Wake",
        ADMIT_2,
        UNKNOWN_2,
        "Approve(Q2)",
        SUCCESS,
        "Wake",
        UNKNOWN_2,
        "Wake",
    ] {
        let (_, event) = requests(&s, &successes)
            .1
            .into_iter()
            .find(|(name, _)| name == label)
            .ok_or_else(|| format!("INV-016: missing {label}"))?;
        let (effect, next) = probe(&s, &sim.run_id, &event)?;
        check(&s, &event, effect, &next)?;
        let expected = if label == SUCCESS {
            Effect::Rejected
        } else {
            Effect::Recorded
        };
        if effect != expected {
            return Err(format!(
                "INV-016: expected {expected:?} for {label}, got {effect:?}"
            ));
        }
        if label == SUCCESS && !next.state.verifying(NODE) {
            return Err("INV-016: lost approval for T2 after late T1 success".into());
        }
        s = next;
    }
    let attempts = s.step(NODE).attempts;
    if attempts.len() != 3 || attempts[2].issued != s.history.len() - 1 {
        return Err("INV-016: expected one T3 on Wake after verifying T2".into());
    }
    Ok(())
}

fn example(path: &[String], session: &Session) -> Result<(), String> {
    let step = session.step(NODE);
    let attempts = &step.attempts;
    if (path == ISSUE || path == RECONSIDER)
        && (attempts.len() != 2 || attempts[1].issued != session.history.len() - 1)
    {
        return Err(
            "required example: expected T2 issued on Wake, got different assignments".into(),
        );
    }

    if path == [YES, "Wake"] && attempts.len() != 1
        || path == [YES, UNKNOWN, "Wake", "Wake"] && attempts.len() != 2
    {
        return Err("required example: expected no assignment on Wake, got another attempt".into());
    }
    if path == [NO, "Resume"] || path.iter().any(|p| p == UNKNOWN_2) {
        let id = &attempts.last().unwrap().action.attempt_id;
        if step.questions.len() != 2
            || step.questions[0].id == step.questions[1].id
            || !matches!(
                session.state.receipt(id),
                Some((Outcome::Unknown { .. }, _))
            )
            || !retry_question(session, NODE, id)
            || !session.state.requests().contains_key(&step.questions[1].id)
        {
            return Err(format!(
                "required example: expected a new open retry question for {id}, got different questions"
            ));
        }
    }
    if path == REPORT {
        let Event::Reconciled {
            attempt_id,
            outcome: Outcome::Completed { outputs, .. },
            ..
        } = &session.history.last().unwrap().event
        else {
            return Err("expected final reconciliation, got different event".into());
        };
        if attempts.len() != 2
            || attempt_id != &attempts[1].action.attempt_id
            || !succeeded(session, attempt_id, outputs)
        {
            return Err(format!(
                "expected closed success with material of {attempt_id}, got different result"
            ));
        }
    }
    Ok(())
}

fn success_of<'a>(event: &'a Event, id: &str) -> Option<&'a Values> {
    match event {
        Event::Reconciled {
            attempt_id,
            outcome: Outcome::Completed { outputs, .. },
            ..
        } if attempt_id == id => Some(outputs),
        _ => None,
    }
}

// Read the actual Start decisions and the question lifetimes reconstructed by
// Session. The engine's current retry permission is not evidence of consent.
fn check(parent: &Session, event: &Event, effect: Effect, branch: &Session) -> Result<(), String> {
    // Session::step joins every recorded reconciliation to its receipt.
    for record in &branch.history {
        if let Event::Reconciled { attempt_id, .. } = &record.event
            && branch.state.receipt(attempt_id).is_none()
        {
            return Err(format!(
                "expected recorded reconciliation for {attempt_id}, got no receipt"
            ));
        }
    }

    let step = branch.step(NODE);
    let first = &step.attempts[0].action.attempt_id;
    let at = parent.history.len();
    let violation = |reason: &str| {
        let attempts = step
            .attempts
            .iter()
            .map(|a| a.action.attempt_id.as_str())
            .collect::<Vec<_>>();
        let questions = step
            .questions
            .iter()
            .map(|q| q.id.as_str())
            .collect::<Vec<_>>();
        format!(
            "{reason} (attempts [{}], questions [{}])",
            attempts.join(", "),
            questions.join(", ")
        )
    };

    // In this fixture T1 can only repeat the same Unknown or supply a late
    // success. A non-recording probe preserves the entire parent state.
    if let Some(second) = step.attempts.get(1).filter(|a| a.issued < at) {
        let id = &second.action.attempt_id;
        if matches!(event, Event::Reconciled { attempt_id, .. } if attempt_id == first)
            && effect == Effect::Recorded
        {
            return Err(violation(&format!(
                "INV-016: expected no change to {id} from {first}, got a recorded fact, node {}",
                branch.state.status(NODE).map_or("missing", Status::label)
            )));
        }
        let success = branch
            .history
            .iter()
            .find_map(|record| success_of(&record.event, id));
        if success.is_some_and(|outputs| !succeeded(branch, id, outputs))
            || success.is_none()
                && matches!(branch.state.status(NODE), Some(Status::Succeeded { .. }))
        {
            return Err(violation(&format!(
                "INV-016: expected success only with the recorded material of {id}, got inconsistent result"
            )));
        }
    }

    if effect == Effect::Recorded
        && matches!(event, Event::Reconciled { .. })
        && parent.history.iter().any(|r| &r.event == event)
        && (step.attempts.iter().any(|a| a.issued == at)
            || step.questions.iter().any(|q| q.index == at))
    {
        return Err(violation(
            "INV-010: expected no new assignment or question for a repeated fact, got another",
        ));
    }

    // Include the submitted event, even if the engine rejected a late receipt.
    if step.attempts.get(1).is_none_or(|t| t.issued >= at)
        && let Some(outputs) = parent
            .history
            .iter()
            .map(|r| &r.event)
            .chain([event])
            .find_map(|e| success_of(e, first))
        && (step.attempts.len() != 1 || !succeeded(branch, first, outputs))
    {
        return Err(violation(&format!(
            "INV-009: expected closed success with T1 material and no question or retry, got {effect:?}, node {}, T1 material match {}, {} open questions",
            branch.state.status(NODE).map_or("missing", Status::label),
            material_matches(branch, first, outputs),
            branch.state.requests().len()
        )));
    }

    for (i, next) in step.attempts.iter().enumerate().skip(1) {
        if next.issued != at {
            continue;
        }
        let prior = &step.attempts[..i];
        if prior
            .iter()
            .any(|a| a.action.attempt_id == next.action.attempt_id)
        {
            return Err(violation(
                "INV-007: expected a fresh attempt ID, got a reused ID",
            ));
        }

        let previous = &step.attempts[i - 1];
        let id = &previous.action.attempt_id;
        let consent = step.questions.iter().find_map(|q| {
            let closed = q.closed?;
            (q.retry
                && q.attempt.as_ref() == Some(id)
                && q.index >= previous.issued
                && q.index < closed
                && matches!(q.resolution(branch), Some((_, Some(Answer::Approve)))))
            .then_some(closed)
        });
        let Some(approved) = consent else {
            return Err(violation(if i == 1 {
                "INV-006: expected recorded approval for the previous attempt, got assignment without consent"
            } else {
                "INV-007: expected fresh consent, got another assignment on a spent approval"
            }));
        };
        let reconciled = parent.history.iter().skip(approved + 1).any(|r| {
            matches!(&r.event, Event::Reconciled {
                attempt_id, outcome: Outcome::Unknown { .. }, ..
            } if attempt_id == id)
        });
        if !reconciled {
            return Err(violation(
                "INV-008: expected a new Unknown after approval, got assignment without reconciliation",
            ));
        }
    }
    Ok(())
}

fn succeeded(session: &Session, id: &str, facts: &Values) -> bool {
    matches!(session.state.result(), Status::Succeeded { .. })
        && session.state.requests().is_empty()
        && material_matches(session, id, facts)
}

fn material_matches(session: &Session, id: &str, facts: &Values) -> bool {
    matches!(session.state.status(NODE), Some(Status::Succeeded { outputs })
            if outputs.get("text").is_some_and(|text|
                text.attempt_id.as_deref() == Some(id) && text.source == "one.text"
                    && facts.get("text") == Some(&text.value)))
}
