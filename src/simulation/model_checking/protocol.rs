use super::events;
use crate::app::{
    Action, Answer, Diagnostics, Event, Outcome, ProgramStart, Question, Session, Status, Values,
};
use crate::message::Message;
use crate::simulation::{Reply, Simulation};

pub(super) const NODE: &str = "one";

pub(super) const YES: &str = "Approve(Q1)";
pub(super) const UNKNOWN: &str = "Unknown(T1)";
pub(super) const SUCCESS: &str = "Success(T1)";
pub(super) const ADMIT_2: &str = "Admit(T2)";
pub(super) const SUCCESS_2: &str = "Success(T2)";
pub(super) const UNKNOWN_2: &str = "Unknown(T2)";
pub(super) const REPORT: [&str; 5] = [YES, UNKNOWN, "Wake", ADMIT_2, SUCCESS_2];

pub(super) fn protocol_events(
    sim: &mut Simulation,
    started: &Session,
    first: &Action,
) -> Result<(Event, [(Outcome, Diagnostics); 2]), Message> {
    let (admit, second) = events(sim, started, first)?;
    sim.replies.insert(
        NODE.into(),
        Reply {
            stdout: r#"{"status":"completed","message":"ok","outputs":{"text":"first"}}"#.into(),
            ..Default::default()
        },
    );
    let (_, first) = events(sim, started, first)?;
    let success = |event| match event {
        Event::Finished {
            outcome,
            diagnostics,
            ..
        } => Ok((outcome, diagnostics)),
        _ => Err("expected successful reply for one, got different event"),
    };
    let successes = [success(first)?, success(second)?];
    let [
        (Outcome::Completed { outputs: x, .. }, _),
        (Outcome::Completed { outputs: y, .. }, _),
    ] = &successes
    else {
        return Err("expected two completed responses for one".into());
    };
    if x["text"] == y["text"] {
        return Err("expected distinct text for T1 and T2".into());
    }

    Ok((admit, successes))
}

pub(super) fn success(id: &str, (outcome, diagnostics): &(Outcome, Diagnostics)) -> Event {
    Event::Reconciled {
        attempt_id: id.into(),
        outcome: outcome.clone(),
        diagnostics: diagnostics.clone(),
    }
}

pub(super) fn unknown(id: &str, stopped: bool) -> Event {
    Event::Reconciled {
        attempt_id: id.into(),
        outcome: Outcome::Unknown {
            message: "result missing".into(),
        },
        diagnostics: Diagnostics {
            program_start: Some(ProgramStart::Confirmed),
            group_stopped: Some(stopped),
            ..Default::default()
        },
    }
}

pub(super) fn approval(session: &Session, q: &Question, id: &str, issued: usize) -> Option<usize> {
    let closed = q.closed?;
    (q.retry
        && q.attempt.as_deref() == Some(id)
        && q.index >= issued
        && q.index < closed
        && matches!(q.resolution(session), Some((_, Some(Answer::Approve)))))
    .then_some(closed)
}

pub(super) fn succeeded(session: &Session, id: &str, facts: &Values) -> bool {
    matches!(session.state.result(), Status::Succeeded { .. })
        && session.state.requests().is_empty()
        && material_matches(session, id, facts)
}

pub(super) fn material_matches(session: &Session, id: &str, facts: &Values) -> bool {
    matches!(session.state.status(NODE), Some(Status::Succeeded { outputs })
            if outputs.get("text").is_some_and(|text|
                text.attempt_id.as_deref() == Some(id) && text.source == "one.text"
                    && facts.get("text") == Some(&text.value)))
}
