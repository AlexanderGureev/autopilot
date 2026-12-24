use super::protocol::{
    ADMIT_2, NODE, REPORT, SUCCESS, SUCCESS_2, UNKNOWN, UNKNOWN_2, YES, approval, protocol_events,
    succeeded, success, unknown,
};
use super::{Effect, Examples, Frontier, begin, original, probe_at, retry_question, starts};
use crate::app::{
    Action, Answer, Diagnostics, Event, Intent, Mode, Outcome, ProgramStart, Session, Status,
};
use crate::message::Message;
use crate::simulation::{Simulation, site};

use Effect::{Recorded, Redundant, Rejected};

pub(in crate::simulation) const NAME: &str = "model-check-timeout";
const TICK: u64 = 1_000;

const TIMEOUT: &str = "AttemptTimeout(T1)";
const BUSY: &str = "Finished(X,busy)";
const WEAK: &str = "Weak(T1)";
const DONE: &str = "Finished(X)";
const OTHER: &str = "Reconciled(Y)";
const UNSTARTED: &str = "Unstarted(T1)";
const PARTIAL: &str = "Partial(T1,S1)";
const FOREIGN: &str = "Partial(T1,S2)";

fn timer(s: &Session, id: &str) -> Event {
    Event::AttemptTimeout {
        attempt_id: id.into(),
        elapsed_ms: s.history.len() as u64 * TICK - s.history[1].time,
    }
}

fn race_requests(
    s: &Session,
    id: &str,
    successes: &[(Outcome, Diagnostics); 2],
) -> (usize, Vec<(String, Event)>) {
    let finished = |stopped| Event::Finished {
        attempt_id: id.into(),
        outcome: successes[0].0.clone(),
        diagnostics: Diagnostics {
            group_stopped: Some(stopped),
            irreversible_effect: !stopped,
            ..successes[0].1.clone()
        },
    };
    let weak = Event::Reconciled {
        attempt_id: id.into(),
        outcome: Outcome::Unknown {
            message: "result missing".into(),
        },
        diagnostics: Diagnostics {
            program_start: Some(ProgramStart::Unknown),
            group_stopped: Some(true),
            ..Default::default()
        },
    };
    let unstarted = Event::Reconciled {
        attempt_id: id.into(),
        outcome: Outcome::Unstarted {
            message: "not started".into(),
            temporary: false,
        },
        diagnostics: Diagnostics {
            program_start: Some(ProgramStart::NotStarted),
            group_stopped: Some(true),
            ..Default::default()
        },
    };
    // The outcome is lost but the output has already named a session.
    let partial = |session: &str| Event::Finished {
        attempt_id: id.into(),
        outcome: Outcome::Unknown {
            message: "interrupted".into(),
        },
        diagnostics: Diagnostics {
            group_stopped: Some(false),
            session: Some(session.into()),
            exit_code: Some(1),
            directory: Some("/attempt".into()),
            stderr: "last words".into(),
            ..Default::default()
        },
    };
    (
        10,
        vec![
            (TIMEOUT.into(), timer(s, id)),
            ("Stop".into(), Event::Stop),
            ("Cancel".into(), Event::Cancel),
            (BUSY.into(), finished(false)),
            (WEAK.into(), weak),
            (DONE.into(), finished(true)),
            (OTHER.into(), success(id, &successes[1])),
            (UNSTARTED.into(), unstarted),
            (PARTIAL.into(), partial("S1")),
            (FOREIGN.into(), partial("S2")),
        ],
    )
}

fn race_examples() -> Examples<'static> {
    Examples {
        required: vec![
            (&[DONE, TIMEOUT], Redundant),
            (&[TIMEOUT, DONE], Recorded),
            (&[BUSY, WEAK], Recorded),
            (&[BUSY, TIMEOUT, WEAK], Recorded),
            (&[BUSY, OTHER], Rejected),
            (&[BUSY, UNSTARTED], Rejected),
            (&[TIMEOUT, "Stop", WEAK], Recorded),
            (&["Stop", TIMEOUT], Redundant),
            (&["Cancel", DONE], Recorded),
            (&[WEAK, OTHER], Recorded),
            (&[PARTIAL, WEAK], Recorded),
            (&[PARTIAL, FOREIGN], Rejected),
            (&[PARTIAL, UNSTARTED], Recorded),
        ],
        report: &[BUSY, WEAK],
        saved: None,
    }
}

fn retry_examples() -> Examples<'static> {
    Examples {
        required: vec![
            (&[YES, "Wake"], Recorded),
            (&[YES, SUCCESS], Recorded),
            (&[YES, UNKNOWN, "Wake"], Recorded),
            (&[YES, SUCCESS, "Wake"], Recorded),
            (&[YES, UNKNOWN, "Wake", ADMIT_2, TIMEOUT], Redundant),
            (&[YES, UNKNOWN, "Wake", ADMIT_2, UNKNOWN_2], Recorded),
            (&REPORT, Recorded),
        ],
        report: &REPORT,
        saved: None,
    }
}

fn retry_requests(
    s: &Session,
    id: &str,
    successes: &[(Outcome, Diagnostics); 2],
) -> (usize, Vec<(String, Event)>) {
    let step = s.step(NODE);
    let approve = Event::Answer {
        request_id: step.questions[0].id.clone(),
        answer: Answer::Approve,
    };
    let mut variants = vec![
        (YES.into(), approve),
        (UNKNOWN.into(), unknown(id, true)),
        (SUCCESS.into(), success(id, &successes[0])),
        ("Wake".into(), Event::Wake),
        ("Cancel".into(), Event::Cancel),
        ("Stop".into(), Event::Stop),
        (TIMEOUT.into(), timer(s, id)),
        ("Pause".into(), Event::Pause),
        ("Resume".into(), Event::Resume),
    ];
    let second = step.attempts.get(1);
    if let Some(attempt) = second {
        let action = attempt.action;
        let id = &action.attempt_id;
        variants.push((
            ADMIT_2.into(),
            Event::Admit {
                attempt_id: id.clone(),
                site: site(&s.plan, action),
            },
        ));
        variants.push((SUCCESS_2.into(), success(id, &successes[1])));
        variants.push((UNKNOWN_2.into(), unknown(id, true)));
    }
    (if second.is_some() { 12 } else { 9 }, variants)
}

const ADMITTED: &str = "Begin → Admit(T1)";
const RACE_DEPTH: usize = 3;
const RETRY_DEPTH: usize = 5;

type Requests = fn(&Session, &str, &[(Outcome, Diagnostics); 2]) -> (usize, Vec<(String, Event)>);

fn released(
    root: &Session,
    run: &str,
    id: &str,
    withdraw: Event,
) -> Result<(String, Session), Message> {
    let command = if withdraw == Event::Stop {
        "Stop"
    } else {
        TIMEOUT
    };
    let mut prefix = ADMITTED.to_owned();
    let mut append = |parent: &Session, label: &str, event: &Event| {
        prefix.push_str(" → ");
        prefix.push_str(label);
        record(parent, run, event)
            .map_err(|e| format!("protocol, {prefix} ({id}): {}", e.english()))
    };
    let stopped = append(root, command, &withdraw)?;
    let held = append(&stopped, "Busy(T1)", &unknown(id, false))?;
    let resumed = append(&held, "Resume", &Event::Resume)?;
    let released = append(&resumed, UNKNOWN, &unknown(id, true))?;
    if !retry_question(&released, NODE, id) || released.step(NODE).questions.len() != 1 {
        return Err(format!(
            "protocol, {prefix} ({id}): INV-019: expected Q1 about {id} only after release, got different questions"
        ).into());
    }
    Ok((
        format!("protocol, 9 requests + 3 for T2, depth {RETRY_DEPTH} after {prefix} ({id})"),
        released,
    ))
}

pub(in crate::simulation) fn run(
    mut sim: Simulation,
    initial: Session,
) -> Result<Session, Message> {
    let run = &sim.run_id;
    let started = begin(&initial, run)?;
    let first = original(&started, NODE)?;
    let id = &first.attempt_id;
    if started.plan.nodes.len() != 1
        || started.plan.execution.retry.is_some()
        || first.timeout_ms != Some(TICK)
        || started.history[0].actions.len() != 1
    {
        return Err(format!(
            "expected one assignment with 1 s timeout and no retries, got different limits for {id}"
        )
        .into());
    }

    check(&initial, &started.history[0].event, Recorded, &started)
        .map_err(|e| format!("Begin ({id}): {}", e.english()))?;
    let (admit, successes) = protocol_events(&mut sim, &started, first)?;
    let run = &sim.run_id;
    let root =
        record(&started, run, &admit).map_err(|e| format!("{ADMITTED} ({id}): {}", e.english()))?;
    let admitted = format!("protocol, 10 requests, depth {RACE_DEPTH} after {ADMITTED} ({id})");
    let (timeout, expired) = released(&root, run, id, timer(&root, id))?;
    let (stop, stopped) = released(&root, run, id, Event::Stop)?;
    let mut cases = [
        (
            admitted,
            Frontier::new(root, RACE_DEPTH),
            race_examples(),
            race_requests as Requests,
        ),
        (
            timeout,
            Frontier::new(expired, RETRY_DEPTH),
            retry_examples(),
            retry_requests,
        ),
        (
            stop,
            Frontier::new(stopped, RETRY_DEPTH),
            retry_examples(),
            retry_requests,
        ),
    ];
    for depth in 1..=RACE_DEPTH.max(RETRY_DEPTH) {
        for (start, frontier, examples, requests) in &mut cases {
            if depth > frontier.limit {
                continue;
            }
            frontier
                .advance(
                    run,
                    TICK,
                    |s| requests(s, id, &successes),
                    |path, parent, event, effect, branch| {
                        check(parent, event, effect, branch)?;
                        examples.observe(path, effect, branch).map_err(|e| {
                            let invariant = if fact(event).is_some() {
                                "INV-020"
                            } else {
                                "INV-019"
                            };
                            format!("{invariant}: {}", e.english())
                        })?;
                        Ok(())
                    },
                )
                .map_err(|e| format!("{start}: {}", e.english()))?;
        }
    }

    let [admitted, timed_out, stopped] = cases.map(|(start, frontier, examples, _)| {
        frontier
            .finish()
            .and_then(|()| examples.finish(run))
            .map_err(|e| format!("{start}: {}", e.english()))
    });
    admitted?;
    let report = timed_out?;
    stopped?;
    Ok(report)
}

fn record(parent: &Session, run: &str, event: &Event) -> Result<Session, Message> {
    let (effect, branch) = probe_at(parent, run, event, parent.history.len() as u64 * TICK)?;
    check(parent, event, effect, &branch)?;
    if effect != Recorded {
        return Err(format!("INV-019: expected a recorded event, got {effect:?}").into());
    }
    Ok(branch)
}

fn fact(event: &Event) -> Option<(&str, &Outcome, &Diagnostics)> {
    match event {
        Event::Finished {
            attempt_id,
            outcome,
            diagnostics,
        }
        | Event::Reconciled {
            attempt_id,
            outcome,
            diagnostics,
        } => Some((attempt_id, outcome, diagnostics)),
        _ => None,
    }
}

// In this model the only definite outcomes are two different successes and
// proof of non-execution. A weaker observation cannot contradict either.
fn conflict(parent: &Session, event: &Event) -> bool {
    let Some((id, outcome, diagnostics)) = fact(event) else {
        return false;
    };
    let Some((prior, evidence)) = parent.state.receipt(id) else {
        return false;
    };
    evidence.group_stopped == Some(true) && diagnostics.group_stopped == Some(false)
        || matches!(
            (evidence.program_start, diagnostics.program_start),
            (
                Some(ProgramStart::Confirmed),
                Some(ProgramStart::NotStarted)
            ) | (
                Some(ProgramStart::NotStarted),
                Some(ProgramStart::Confirmed)
            )
        )
        || !matches!(prior, Outcome::Unknown { .. })
            && !matches!(outcome, Outcome::Unknown { .. })
            && prior != outcome
        || matches!(prior, Outcome::Unknown { .. })
            && evidence.session.is_some()
            && diagnostics.session.is_some()
            && evidence.session != diagnostics.session
}

fn check(parent: &Session, event: &Event, effect: Effect, branch: &Session) -> Result<(), Message> {
    if conflict(parent, event) {
        // probe_at also checks the entire parent state and journal on rejection.
        return if effect == Rejected {
            Ok(())
        } else {
            Err(format!("INV-020: expected conflicting evidence rejected, got {effect:?}").into())
        };
    }

    // Reconstruct the owner and the first withdrawal from committed facts,
    // including while a result is known but the group is still running.
    let mut mode = Mode::Normal;
    let mut owner = None;
    let mut admitted = false;
    let mut withdrawal = None;
    let mut assignments: Vec<&Action> = Vec::new();
    for (index, record) in branch.history.iter().enumerate() {
        let mut stop = None;
        match &record.event {
            Event::Pause if mode == Mode::Normal => mode = Mode::Paused,
            Event::Resume if mode != Mode::Abandon => mode = Mode::Normal,
            Event::Stop | Event::Cancel | Event::AttemptTimeout { .. } => {
                if let Event::AttemptTimeout { attempt_id, .. } = &record.event {
                    if owner != Some(attempt_id) || !admitted || withdrawal.is_some() {
                        return Err(format!(
                            "INV-019: expected a live admitted attempt, got timer for {attempt_id}"
                        )
                        .into());
                    }
                } else if mode != Mode::Abandon {
                    mode = if record.event == Event::Cancel {
                        Mode::Abandon
                    } else {
                        Mode::Stopped
                    };
                }
                if owner.is_some() && withdrawal.is_none() {
                    if admitted {
                        stop = owner;
                    }
                    withdrawal = Some(&record.event);
                }
            }
            Event::Admit { attempt_id, .. } => {
                if owner != Some(attempt_id)
                    || admitted
                    || withdrawal.is_some()
                    || mode != Mode::Normal
                {
                    return Err(format!(
                        "INV-019: expected one eligible reservation, got admission of {attempt_id}"
                    )
                    .into());
                }
                admitted = true;
            }
            _ => {}
        }

        if let Some((id, _, evidence)) = fact(&record.event) {
            if !admitted || assignments.last().is_none_or(|a| a.attempt_id != id) {
                return Err(format!(
                    "INV-019: expected evidence after admission of its owner, got {id}"
                )
                .into());
            }
            if evidence.group_stopped == Some(true) {
                owner = None;
            }
        }

        let stops = record
            .actions
            .iter()
            .filter_map(|intent| match intent {
                Intent::Stop { attempt_id } => Some(attempt_id),
                Intent::Start(_) => None,
            })
            .collect::<Vec<_>>();
        if !stops.iter().copied().eq(stop) {
            return Err(format!(
                "INV-019: expected Stop for {stop:?} at record {index}, got {stops:?}"
            )
            .into());
        }
        for action in starts(record) {
            let id = &action.attempt_id;
            if mode != Mode::Normal || owner.is_some() || action.node_id != NODE {
                return Err(format!(
                    "INV-019: expected free slot and normal dispatch, got {id} with owner {owner:?}, mode {mode:?}"
                ).into());
            }
            assignments.push(action);
            owner = Some(id);
            admitted = false;
            withdrawal = None;
        }
    }

    let Some(last) = assignments.last() else {
        return Err("INV-019: expected T1 at Begin, got no assignment".into());
    };
    let id = &last.attempt_id;
    let state = &branch.state;
    let expired = matches!(withdrawal, Some(Event::AttemptTimeout { .. }));
    if state.mode() != mode
        || !state.running().eq(owner)
        || state.pending(id) == admitted
        || state.withdrawn(id) != withdrawal.is_some()
        || state.expired(id) != expired
        || owner.is_some() && !state.requests().is_empty()
    {
        return Err(format!(
            "INV-019: expected {mode:?}, owner {owner:?}, admitted {admitted}, withdrawal {withdrawal:?}, got {:?}, owners {:?}, pending {}, withdrawn {}, expired {}, {} questions",
            state.mode(),
            state.running().collect::<Vec<_>>(),
            state.pending(id),
            state.withdrawn(id),
            state.expired(id),
            state.requests().len()
        ).into());
    }

    for action in &assignments {
        check_receipt(branch, &action.attempt_id)?;
    }
    check_acceptance(branch, id, withdrawal.is_some())?;
    if assignments.len() > 2 {
        return Err(format!(
            "INV-019: expected at most one replacement, got {} assignments",
            assignments.len()
        )
        .into());
    }
    check_repeat(branch, event, mode)?;
    if effect != Recorded {
        if mode == Mode::Normal
            && !admitted
            && withdrawal.is_none()
            && matches!(event, Event::Admit {attempt_id, ..} if attempt_id == id)
        {
            return Err(format!(
                "INV-019: expected admission of live reservation {id}, got {effect:?}"
            )
            .into());
        }
        check_omission(
            branch,
            event,
            effect,
            id,
            owner.is_some() && admitted,
            withdrawal.is_some(),
        )?;
    }
    Ok(())
}

// A lost live fact or mandatory verification cannot pass by leaving the
// history unchanged. Conflicting facts have already been checked separately.
fn check_omission(
    branch: &Session,
    event: &Event,
    effect: Effect,
    id: &str,
    active: bool,
    revoked: bool,
) -> Result<(), Message> {
    let targeted = match event {
        Event::AttemptTimeout { attempt_id, .. } => {
            if effect != Redundant {
                return Err(format!(
                    "INV-019: expected old timer of {attempt_id} redundant, got {effect:?}"
                )
                .into());
            }
            attempt_id == id
        }
        Event::Stop | Event::Cancel => true,
        _ => false,
    };
    if targeted && active && !revoked {
        return Err(
            format!("INV-019: expected first live withdrawal of {id}, got {effect:?}").into(),
        );
    }

    let Some((key, outcome, _)) = fact(event) else {
        return Ok(());
    };
    if key != id || branch.closed() {
        return Ok(());
    }
    if active {
        return Err(
            format!("INV-020: expected compatible fact for live {id}, got {effect:?}").into(),
        );
    }
    if matches!(event, Event::Reconciled { .. }) {
        if !revoked
            && matches!(outcome, Outcome::Completed { .. })
            && matches!(branch.state.receipt(id), Some((Outcome::Unknown { .. }, _)))
        {
            return Err(format!("INV-009: expected late success of {id}, got {effect:?}").into());
        }
        if let Some(at) = branch
            .step(NODE)
            .questions
            .first()
            .and_then(|q| approval(branch, q, id, 0))
            && !reconciled(&branch.history[at + 1..], id)
        {
            return Err(format!(
                "INV-020: expected verification of {id} after consent, got {effect:?}"
            )
            .into());
        }
    }
    Ok(())
}

fn reconciled(records: &[crate::app::Record], id: &str) -> bool {
    records
        .iter()
        .any(|r| matches!(&r.event, Event::Reconciled {attempt_id, ..} if attempt_id == id))
}

// The model has no pre-admission release. One approval can therefore
// justify exactly one further reservation, even if T2 is never admitted.
fn check_repeat(branch: &Session, event: &Event, mode: Mode) -> Result<(), Message> {
    let step = branch.step(NODE);
    let first = step.attempts[0].action;
    let id = &first.attempt_id;
    let approved = step
        .questions
        .first()
        .and_then(|q| approval(branch, q, id, 0));
    let second = step.attempts.get(1);
    let before = second.map_or(branch.history.len(), |a| a.issued);
    let verified =
        approved.is_some_and(|at| at < before && reconciled(&branch.history[at + 1..before], id));

    let Some(second) = second else {
        if verified && mode == Mode::Normal && *event == Event::Wake {
            return Err(format!(
                "INV-019: expected T2 on Wake after consent and verification of {id}, got no assignment"
            ).into());
        }
        return Ok(());
    };

    let next = &second.action.attempt_id;
    if !verified
        || branch.history[second.issued].event != Event::Wake
        || id == next
        || first.turn != second.action.turn
        || first.inputs != second.action.inputs
    {
        return Err(format!(
            "INV-019: expected Q1 approval, later reconciliation of {id} and fresh retry on Wake, got {next} at record {} (approval {approved:?})",
            second.issued
        ).into());
    }

    if matches!(
        branch.state.receipt(next),
        Some((Outcome::Unknown { .. }, _))
    ) && (step.questions.len() != 2
        || step.questions[0].id == step.questions[1].id
        || !branch.state.requests().contains_key(&step.questions[1].id)
        || !retry_question(branch, NODE, next))
    {
        return Err(format!(
            "INV-019: expected a new retry question for {next}, got different questions"
        )
        .into());
    }
    Ok(())
}

fn check_receipt(branch: &Session, id: &str) -> Result<(), Message> {
    let mut known = None;
    let mut start = None;
    let mut stopped = None;
    let mut irreversible = false;
    let (mut session, mut exit, mut stderr) = (None, None, "");
    for r in &branch.history {
        if let Some((key, outcome, evidence)) = fact(&r.event)
            && key == id
        {
            // Until a result is final, a sparser look keeps what was seen.
            if known.is_none() {
                session = evidence.session.as_ref().or(session);
                exit = evidence.exit_code.or(exit);
                if !evidence.stderr.is_empty() {
                    stderr = &evidence.stderr;
                }
            }
            if !matches!(outcome, Outcome::Unknown { .. }) {
                known = Some(outcome);
            }
            if evidence.program_start.is_some()
                && (start.is_none() || evidence.program_start != Some(ProgramStart::Unknown))
            {
                start = evidence.program_start;
            }
            stopped = evidence.group_stopped;
            irreversible |= evidence.irreversible_effect;
        }
    }

    let receipt = branch.state.receipt(id);
    if let Some((outcome, evidence)) = receipt {
        if stopped.is_none()
            || known.map_or(!matches!(outcome, Outcome::Unknown { .. }), |o| {
                o != outcome
            })
            || evidence.program_start != start
            || evidence.group_stopped != stopped
            || evidence.irreversible_effect != irreversible
            || evidence.session.as_ref() != session
            || evidence.exit_code != exit
            || evidence.stderr != stderr
        {
            return Err(format!(
                "INV-020: expected {id} result {known:?}, start {start:?}, stopped {stopped:?}, effect {irreversible}, session {session:?}, exit {exit:?}, got {receipt:?}"
            ).into());
        }
    } else if stopped.is_some() {
        return Err(format!("INV-020: expected receipt for {id}, got none").into());
    }

    Ok(())
}

fn check_acceptance(branch: &Session, id: &str, revoked: bool) -> Result<(), Message> {
    let accepted = branch
        .history
        .iter()
        .filter(|r| matches!(r.changes.get(NODE), Some(Status::Succeeded { .. })))
        .count();
    if let Some((Outcome::Completed { outputs, .. }, evidence)) = branch.state.receipt(id)
        && evidence.group_stopped == Some(true)
        && !revoked
    {
        if accepted != 1 || !succeeded(branch, id, outputs) {
            return Err(format!(
                "INV-020: expected one acceptance of released {id} with {outputs:?}, got {accepted} and {:?}",
                branch.state.status(NODE)
            ).into());
        }
    } else if accepted != 0
        || matches!(branch.state.status(NODE), Some(Status::Succeeded { .. }))
        || matches!(branch.state.result(), Status::Succeeded { .. })
    {
        return Err(format!(
            "INV-019: expected no acceptance of {id} (revoked {revoked}), got {accepted}"
        )
        .into());
    }
    Ok(())
}
