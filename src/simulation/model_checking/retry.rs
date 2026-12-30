use super::protocol::{
    ADMIT_2, NODE, REPORT, SUCCESS, SUCCESS_2, UNKNOWN, UNKNOWN_2, YES, approval, material_matches,
    protocol_events, succeeded, success, unknown,
};
use super::{Effect, Examples, begin, explore, probe, retry_question};
use crate::app::{
    Answer, Diagnostics, Event, Intent, Outcome, Session, SessionMode, Status, Values,
    control::RetryProposal,
};
use crate::message::Message;
use crate::simulation::{Simulation, site};

pub(in crate::simulation) const NAME: &str = "model-check-retry";
const DEPTH: usize = 6;

const NO: &str = "Reject(Q1)";
const ISSUE: [&str; 3] = [YES, UNKNOWN, "Wake"];
const RECONSIDER: [&str; 5] = [NO, "Resume", "Approve(Q2)", UNKNOWN, "Wake"];
const LATE: [&str; DEPTH] = [YES, UNKNOWN, "Wake", ADMIT_2, UNKNOWN_2, SUCCESS];

pub(in crate::simulation) fn mismatch(reason: Message) -> Message {
    format!(
        "protocol, one external step, confirmed start and stop, 4 requests + 2 per question + 3 for T2, depth {DEPTH} after Begin → Admit(T1) → Unknown(T1): {}",
        reason.english()
    ).into()
}

fn requests(
    session: &Session,
    successes: &[(Outcome, Diagnostics); 2],
) -> (usize, Vec<(String, Event)>) {
    let step = session.step(NODE);
    let first = &step.attempts[0].action.attempt_id;
    let second = step.attempts.get(1);
    let width = 4 + 2 * step.questions.len() + if second.is_some() { 3 } else { 0 };
    let mut variants = vec![
        ("Resume".into(), Event::Resume),
        ("Wake".into(), Event::Wake),
        (UNKNOWN.into(), unknown(first, true)),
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
        variants.push((UNKNOWN_2.into(), unknown(id, true)));
        variants.push((SUCCESS_2.into(), success(id, &successes[1])));
    }
    (width, variants)
}

fn prepare(
    sim: &mut Simulation,
    initial: Session,
) -> Result<(Session, [(Outcome, Diagnostics); 2]), Message> {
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
        return Err(format!("expected a reservation for one, got invalid {id}").into());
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

    let (admit, successes) = protocol_events(sim, &started, first)?;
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
        )
        .into());
    }

    let missing = unknown(id, true);
    let (effect, root) = probe(&admitted, run, &missing)?;
    check(&admitted, &missing, effect, &root)?;
    if effect != Effect::Recorded
        || !retry_question(&root, NODE, id)
        || !root.history[2].actions.is_empty()
    {
        return Err(format!(
            "expected one retry question for {id} at 2 ms, got {effect:?} or unexpected state"
        )
        .into());
    }

    Ok((root, successes))
}

pub(in crate::simulation) fn run(
    mut sim: Simulation,
    initial: Session,
) -> Result<Session, Message> {
    known_failure(&sim.run_id)?;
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

// Keep both confirmations of the original version addressable after every write.
fn known_failure(run: &str) -> Result<(), Message> {
    let started = begin(&Session::new(super::agent_plan()?), run)?;
    let first = super::original(&started, "one")?;
    let site = site(&started.plan, first);
    let (_, admitted) = probe(
        &started,
        run,
        &Event::Admit {
            attempt_id: first.attempt_id.clone(),
            site: site.clone(),
        },
    )?;
    delayed(&admitted, run, site.clone())?;
    let (_, root) = probe(
        &admitted,
        run,
        &Event::Finished {
            attempt_id: first.attempt_id.clone(),
            outcome: crate::simulation::queue::failed(),
            diagnostics: Diagnostics {
                session: Some("session".into()),
                ..crate::simulation::answers::diagnostics(0, 1, String::new())
            },
        },
    )?;
    let proposal = root.retry_proposal(run, "one")?;
    if proposal.session_choices.len() != 2 {
        return Err("INV-007: missing choice after provider refusal".into());
    }
    let retry = proposal.event(0);
    let new = proposal.event(1);
    reissue(&root, run, Some(&proposal), &site)?;
    let mut reached = [false; 5];
    explore(
        root,
        run,
        4,
        |s| {
            let mut events = vec![
                ("Retry".into(), retry.clone()),
                ("New".into(), new.clone()),
                ("Pause".into(), Event::Pause),
                ("Resume".into(), Event::Resume),
                ("Stop".into(), Event::Stop),
                ("Cancel".into(), Event::Cancel),
                ("Wake".into(), Event::Wake),
                (
                    "Admit".into(),
                    Event::Admit {
                        attempt_id: "1:one:2".into(),
                        site: site.clone(),
                    },
                ),
            ];
            let fresh = s
                .retry_proposal(run, "one")
                .ok()
                .map(|p| p.event(0))
                .filter(|e| e != &retry);
            let width = 8 + usize::from(fresh.is_some());
            if let Some(event) = fresh {
                events.push(("Fresh".into(), event));
            }
            (width, events)
        },
        |path, _, _, effect, branch| {
            let mut paused = false;
            let mut cancelled = false;
            let mut approvals = 0;
            let mut choice = None;
            let mut admitted = false;
            let mut issues = 0;
            for r in branch.history.iter().skip(3) {
                match &r.event {
                    Event::Stop | Event::Pause => paused = true,
                    Event::Cancel => cancelled = true,
                    Event::Resume => paused = false,
                    Event::Retry {
                        resume,
                        attempt_id,
                        session_mode,
                        ..
                    } => {
                        if *resume != paused || *attempt_id != first.attempt_id || cancelled {
                            return Err("INV-021: consent for wrong mode or attempt".into());
                        }
                        paused = false;
                        approvals += 1;
                        choice = Some(*session_mode);
                    }
                    Event::Admit { attempt_id, .. }
                        if paused
                            || cancelled
                            || issues != 1
                            || admitted
                            || attempt_id != "1:one:2" =>
                    {
                        return Err("INV-003/014: admission without live reservation".into());
                    }
                    Event::Admit { .. } => admitted = true,
                    _ => {}
                }
                for a in super::starts(r) {
                    issues += 1;
                    if paused
                        || cancelled
                        || approvals != 1
                        || issues != 1
                        || a.retry.is_none()
                        || a.session_mode != choice
                        || a.session.as_deref()
                            != (choice == Some(SessionMode::Continue)).then_some("session")
                    {
                        return Err("INV-021: invalid dispatch on consent".into());
                    }
                }
            }
            if approvals > 1 {
                return Err("INV-021: duplicate consent".into());
            }
            reached[0] |= path == ["Retry", "Wake", "Admit"] && effect == Effect::Recorded;
            reached[1] |= path == ["Retry", "Retry"] && effect == Effect::Conflict;
            reached[2] |= path == ["Stop", "Fresh", "Wake", "Admit"] && effect == Effect::Recorded;
            reached[3] |=
                path == ["New", "Wake", "Admit"] && admitted && choice == Some(SessionMode::New);
            reached[4] |= path == ["Retry", "New"] && effect == Effect::Conflict;
            Ok(())
        },
    )?;
    if reached != [true; 5] {
        return Err(format!("INV-021: missing witness {reached:?}").into());
    }
    Ok(())
}

fn delayed(admitted: &Session, run: &str, site: crate::app::Site) -> Result<(), Message> {
    let first = "1:one:1";
    let (_, root) = super::probe_from(
        admitted,
        run,
        &Event::Finished {
            attempt_id: first.into(),
            outcome: crate::simulation::queue::failed(),
            diagnostics: Diagnostics {
                agent_fact: Some(crate::app::AgentFact::InvalidResponse),
                session: Some("session".into()),
                ..crate::simulation::answers::diagnostics(0, 0, String::new())
            },
        },
        2000,
    )?;
    let mut reached = [false; 3];
    let (_, due) = super::probe_at(&root, run, &Event::Wake, 4000)?;
    reissue(&due, run, None, &site)?;
    let mut frontier = super::Frontier::new(root, 4);
    for _ in 0..4 {
        frontier.advance(
            run,
            1000,
            |s| {
                (
                    7,
                    vec![
                        ("Wake".into(), Event::Wake),
                        (
                            "Retry".into(),
                            Event::Retry {
                                node_id: "one".into(),
                                attempt_id: first.into(),
                                session_mode: crate::app::SessionMode::New,
                                cursor: s.history.len(),
                                resume: s.state.paused(),
                            },
                        ),
                        ("Pause".into(), Event::Pause),
                        ("Resume".into(), Event::Resume),
                        ("Stop".into(), Event::Stop),
                        ("Cancel".into(), Event::Cancel),
                        (
                            "Admit".into(),
                            Event::Admit {
                                attempt_id: "1:one:2".into(),
                                site: site.clone(),
                            },
                        ),
                    ],
                )
            },
            |path, _, _, effect, branch| {
                let mut stopped = false;
                let mut cancelled = false;
                let mut issued = false;
                for record in &branch.history[3..] {
                    match &record.event {
                        Event::Retry { .. } => {
                            return Err("INV-021: manual retry while waiting".into());
                        }
                        Event::Stop | Event::Pause => stopped = true,
                        Event::Resume => stopped = false,
                        Event::Cancel => cancelled = true,
                        Event::Admit { .. } if stopped || cancelled || !issued => {
                            return Err("INV-003: forbidden admission".into());
                        }
                        Event::Admit { .. } => reached[2] = true,
                        _ => {}
                    }
                    for a in super::starts(record) {
                        let retry = serde_json::json!(a.retry);
                        if stopped
                            || cancelled
                            || issued
                            || record.time < 4000
                            || retry["kind"] != "automatic"
                            || retry["attemptId"] != first
                            || retry["number"] != 1
                            || retry["dueAt"] != 4000
                        {
                            return Err(
                                "INV-014/021: early, duplicate or unauthorized automatic retry"
                                    .into(),
                            );
                        }
                        issued = true;
                        reached[0] |= record.time == 4000;
                    }
                }
                reached[1] |= path == ["Retry"] && effect == Effect::Rejected;
                Ok(())
            },
        )?;
    }
    frontier.finish()?;
    if reached != [true; 3] {
        return Err(format!("INV-021: missing delay witness {reached:?}").into());
    }
    Ok(())
}

// This single continuation goes beyond the six probes of the bounded check.
pub(in crate::simulation) fn after_approval(
    mut sim: Simulation,
    initial: Session,
) -> Result<(), Message> {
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
            return Err(
                format!("INV-016: expected {expected:?} for {label}, got {effect:?}").into(),
            );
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

fn example(path: &[String], session: &Session) -> Result<(), Message> {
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
            ).into());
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
            )
            .into());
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
fn check(parent: &Session, event: &Event, effect: Effect, branch: &Session) -> Result<(), Message> {
    // Session::step joins every recorded reconciliation to its receipt.
    for record in &branch.history {
        if let Event::Reconciled { attempt_id, .. } = &record.event
            && branch.state.receipt(attempt_id).is_none()
        {
            return Err(format!(
                "expected recorded reconciliation for {attempt_id}, got no receipt"
            )
            .into());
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
        Message::from(format!(
            "{reason} (attempts [{}], questions [{}])",
            attempts.join(", "),
            questions.join(", ")
        ))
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
        let consent = step
            .questions
            .iter()
            .find_map(|q| approval(branch, q, id, previous.issued));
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

// The automatic branch starts at the due dispatch. The manual one starts
// before consent. The first reservation stays addressable even after T3.
fn reissue(
    root: &Session,
    run: &str,
    retry: Option<&RetryProposal>,
    site: &crate::app::Site,
) -> Result<(), Message> {
    let manual = retry.is_some();
    let depth = if manual { 5 } else { 3 };
    let mut reached = [false; 2];
    let mut revoked = false;
    let mut frontier = super::Frontier::new(root.clone(), depth);
    for _ in 0..depth {
        frontier.advance(
            run,
            if manual { 1 } else { 1000 },
            |s| {
                let mut events = vec![
                    (
                        "switch".into(),
                        crate::simulation::switch_to(s, "one", "claude"),
                    ),
                    ("wake".into(), Event::Wake),
                    ("pause".into(), Event::Pause),
                    ("stop".into(), Event::Stop),
                    ("resume".into(), Event::Resume),
                ];
                if let Some(p) = retry {
                    events.push(("retry".into(), p.event(1)));
                    events.push(("continue".into(), p.event(0)));
                }
                for n in 2..=3 {
                    events.push((
                        format!("admit{n}"),
                        Event::Admit {
                            attempt_id: format!("1:one:{n}"),
                            site: site.clone(),
                        },
                    ));
                }
                (7 + 2 * usize::from(manual), events)
            },
            |path, _, _, effect, s| {
                let mut executor = "codex";
                let mut admitted = 0;
                let mut marks = 0;
                let mut issues = 0;
                let mut choice = None;
                let mut withdrawn = false;
                for r in &s.history[3..] {
                    match &r.event {
                        Event::Retry { session_mode, .. } => choice = Some(*session_mode),
                        Event::Switch { .. } => {
                            executor = "claude";
                            withdrawn |= choice == Some(SessionMode::Continue) && admitted == 0;
                        }
                        Event::Admit { attempt_id, .. } => {
                            admitted += 1;
                            let a = s
                                .history
                                .iter()
                                .flat_map(super::starts)
                                .find(|a| a.attempt_id == *attempt_id)
                                .ok_or("missing retry")?;
                            if withdrawn
                                || a.assignment.provider() != Some(executor)
                                || admitted > 1
                                || marks != 1
                            {
                                return Err("INV-021: stale or duplicated retry admission".into());
                            }
                        }
                        _ => {}
                    }
                    for a in super::starts(r) {
                        issues += 1;
                        marks += usize::from(a.retry.is_some());
                        if withdrawn
                            || manual
                                && (choice.is_none()
                                    || a.session_mode != choice
                                    || a.session.as_deref()
                                        != (choice == Some(SessionMode::Continue))
                                            .then_some("session"))
                        {
                            return Err(
                                "INV-007: changed session or dispatch after revocation".into()
                            );
                        }
                        if marks != 1 || issues > 2 || a.assignment.provider() != Some(executor) {
                            return Err("INV-021: wrong reservation or duplicate retry mark".into());
                        }
                    }
                }
                if path == ["continue", "wake", "switch", "wake", "admit2"] {
                    let p = s.retry_proposal(run, "one")?;
                    revoked = effect == Effect::Rejected
                        && issues == 1
                        && admitted == 0
                        && p.attempt_id == "1:one:1"
                        && p.cursor == s.history.len()
                        && p.session_choices.len() == 1
                        && p.session_choices[0].mode == SessionMode::New
                        && matches!(
                            s.state.receipt("1:one:2"),
                            Some((Outcome::Unstarted { .. }, _))
                        );
                }
                let prefix = if manual {
                    &["retry", "wake", "switch", "wake"][..]
                } else {
                    &["switch", "wake"][..]
                };
                if path.len() == prefix.len() + 1 && path[..prefix.len()] == *prefix {
                    reached[0] |= path.last().unwrap() == "admit3"
                        && effect == Effect::Recorded
                        && admitted == 1
                        && issues == 2;
                    reached[1] |= path.last().unwrap() == "admit2" && effect == Effect::Rejected;
                }
                Ok(())
            },
        )?;
    }
    frontier.finish()?;
    if reached != [true; 2] || manual && !revoked {
        return Err(format!(
            "missing reissue witness manual={manual} {reached:?} revoked={revoked}"
        )
        .into());
    }
    Ok(())
}
