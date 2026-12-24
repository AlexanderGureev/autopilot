use super::{Effect, Examples, Frontier, probe, retry_question, starts};
use crate::app::{
    Answer, Event, Mode, ProgramStart, Record, Session, Status,
    events::{Entry, QuestionEvent},
};
use crate::message::Message;
use crate::simulation::{
    documents, missing_output,
    queue::{ensure, failed},
};

use Effect::{Conflict, Recorded, Redundant, Rejected, Stale};

pub(in crate::simulation) const NAME: &str = "model-check-replacement";
const DEPTH: usize = 3;
const NODE: &str = "J1/step";
const FIRST: &str = "J1:J1/step:1";
const SECOND: &str = "J1:J1/step:2";
const REVIEW: &str = "Review";
const EDIT: &str = "Revise";
const LATE: &str = "Effect(T1)";
const RETRY: &str = "Approve(Q1)";
const APPROVE: &str = "Approve(Q2)";
const REPLACE: &[&str] = &[REVIEW, APPROVE, EDIT];
const REPORT: &[&str] = &[EDIT, "Resume", "Wake"];

fn examples() -> [Examples<'static>; 2] {
    [
        Examples {
            required: vec![
                (&[EDIT], Rejected),
                (&[REVIEW, EDIT], Rejected),
                (&[RETRY, REVIEW], Rejected),
                (&[RETRY, "Resume", "Wake"], Recorded),
                (&[REVIEW, RETRY], Stale),
                (&[REVIEW, "Reject(Q2)", EDIT], Rejected),
                (REPLACE, Recorded),
                (&[REVIEW, LATE, APPROVE], Stale),
                (&[REVIEW, LATE, EDIT], Rejected),
                (&[RETRY, "Review(old)"], Conflict),
                (&[REVIEW, APPROVE, "Revise(old)"], Conflict),
            ],
            report: REPLACE,
            saved: None,
        },
        Examples {
            required: vec![
                (&["Resume", "Stop", EDIT], Rejected),
                (&["Resume", "Approve(Q3)", "Wake"], Recorded),
                (&[LATE, EDIT], Rejected),
                (&[LATE, REVIEW], Rejected),
                (&[EDIT, RETRY], Stale),
                (&[EDIT, APPROVE], Redundant),
                (&[EDIT, "Reject(Q2)"], Stale),
                (REPORT, Recorded),
            ],
            report: REPORT,
            saved: None,
        },
    ]
}

// Step only shows the current generation. The timeline also retains questions
// withdrawn without an answer, in opening order across J1 and J1/step.
fn questions(s: &Session) -> Vec<QuestionEvent> {
    let mut opened = Vec::new();
    s.events(None, 0, Some(missing_output()), |entry| {
        if let Entry::Record(row) = entry
            && let Some(events) = row.questions
        {
            opened.extend(events.into_iter().filter(|q| q.status == "opened"));
        }
        true
    });
    opened
}

fn requests(
    s: &Session,
    cursor: usize,
    proposal: &impl Fn(usize) -> [Event; 2],
) -> (usize, Vec<(String, Event)>) {
    let changed = s.history[cursor..]
        .iter()
        .any(|r| matches!(r.event, Event::Revise { .. }));
    let mut variants = Vec::new();
    let current = s.history.len();
    if !changed {
        let [review, edit] = proposal(current);
        variants.extend([(REVIEW.into(), review), (EDIT.into(), edit)]);
        if current != cursor {
            let [review, edit] = proposal(cursor);
            variants.extend([("Review(old)".into(), review), ("Revise(old)".into(), edit)]);
        }
    }
    variants.extend([
        (LATE.into(), documents::late(true)),
        ("Resume".into(), Event::Resume),
        ("Stop".into(), Event::Stop),
        ("Wake".into(), Event::Wake),
    ]);
    let opened = questions(s);
    for (i, q) in opened.iter().enumerate() {
        for (verb, answer) in [("Approve", Answer::Approve), ("Reject", Answer::Reject)] {
            variants.push((
                format!("{verb}(Q{})", i + 1),
                Event::Answer {
                    request_id: q.request_id.clone(),
                    answer,
                },
            ));
        }
    }
    let edits = if changed {
        0
    } else if current == cursor {
        2
    } else {
        4
    };
    (edits + 4 + 2 * opened.len(), variants)
}

fn approved(s: &Session, run: &str, review: &Event) -> Result<Session, Message> {
    let (effect, branch) = probe(s, run, review)?;
    let Some(q) = branch
        .state
        .requests()
        .values()
        .find(|q| q.replacement.is_some())
    else {
        return Err(
            format!("Review: expected withdrawal question, got {effect:?} without one").into(),
        );
    };
    let event = Event::Answer {
        request_id: q.request_id.clone(),
        answer: Answer::Approve,
    };
    let (effect, branch) = probe(&branch, run, &event)?;
    ensure(
        effect == Recorded,
        "Review → Approve(Q2): expected recorded consent",
    )?;
    Ok(branch)
}

pub(in crate::simulation) fn run(seed: u64) -> Result<Session, Message> {
    verify(&format!("{NAME}-{seed}")).map_err(|e| {
        format!(
        "INV-026: local first/A, Review and Revise with current and original cursor, Effect(T1), Resume, Stop, Wake, two answers per question, depth {DEPTH}: {}", e.english()
        )
        .into()
    })
}

fn verify(run: &str) -> Result<Session, Message> {
    let (root, proposal) = documents::replacement(run)?;
    let cursor = root.history.len();
    let [review, _] = proposal(cursor);
    ensure(
        root.state.mode() == Mode::Stopped
            && retry_question(&root, NODE, FIRST)
            && root.state.receipt(FIRST).is_some_and(|(o, d)| {
                *o == failed()
                    && d.program_start == Some(ProgramStart::Confirmed)
                    && d.group_stopped == Some(true)
                    && !d.irreversible_effect
            })
            && root.history.iter().any(
                |r| matches!(&r.event, Event::Admit { attempt_id, .. } if attempt_id == FIRST),
            )
            && root.state.finished()
            && root.attempts().len() == 2
            && matches!(root.state.status("J2"), Some(Status::Succeeded { .. }))
            && !root.state.issued("J3"),
        "expected stopped J1 generation 0, failed T1 with retry Q1, completed J2 and waiting J3",
    )?;

    let [retry, consent] = examples();
    let mut cases = vec![(
        "Stop → Resume → Stop (Q1)",
        Frontier::new(root.clone(), DEPTH),
        retry,
    )];
    let setup = approved(&root, run, &review).map(|second| {
        cases.push((
            "Review → Approve(Q2)",
            Frontier::new(second, DEPTH),
            consent,
        ));
    });
    for _ in 0..DEPTH {
        for (label, frontier, examples) in &mut cases {
            frontier
                .advance(
                    run,
                    1,
                    |s| requests(s, cursor, &proposal),
                    |path, parent, event, effect, branch| {
                        check(&root, parent, event, effect, branch)?;
                        examples.observe(path, effect, branch)?;
                        Ok(())
                    },
                )
                .map_err(|e| format!("after {label}: {}", e.english()))?;
        }
    }
    let mut report = None;
    for (label, frontier, examples) in cases {
        let selected = examples.report == REPORT;
        let verified = frontier
            .finish()
            .and_then(|()| examples.finish(run))
            .map_err(|e| format!("after {label}: {}", e.english()))?;
        if selected {
            report = Some(verified);
        }
    }
    setup?;
    report.ok_or_else(|| "expected replacement report, got no branch".into())
}

fn approval<'a>(records: &'a [Record], opened: &[QuestionEvent], node: &str) -> Option<&'a String> {
    for r in records.iter().rev() {
        match &r.event {
            Event::Revise { .. } | Event::Reconciled { .. } => break,
            Event::Resume if node == "J1" => break,
            Event::Answer {
                request_id,
                answer: Answer::Approve,
            } if opened
                .iter()
                .any(|q| q.node_id == node && q.request_id == *request_id) =>
            {
                return Some(request_id);
            }
            _ => {}
        }
    }
    None
}

fn check(
    root: &Session,
    parent: &Session,
    event: &Event,
    effect: Effect,
    s: &Session,
) -> Result<(), Message> {
    if effect == Conflict {
        return Ok(());
    }

    let opened = questions(s);
    let before = &parent.history[root.history.len()..];
    let consent = approval(before, &opened, "J1");
    let retry = approval(before, &opened, NODE).is_some();
    let replaced = before
        .iter()
        .any(|r| matches!(r.event, Event::Revise { .. }));
    let late = before
        .iter()
        .any(|r| matches!(r.event, Event::Reconciled { .. }));
    let expected = match event {
        Event::Revise { .. } if consent.is_none() => Rejected,
        Event::ReviewReplacement { .. }
            if parent.state.mode() != Mode::Stopped
                || retry
                || late
                || consent.is_some()
                || parent
                    .state
                    .requests()
                    .values()
                    .any(|q| q.replacement.is_some()) =>
        {
            Rejected
        }
        Event::Reconciled { .. } if replaced => Rejected,
        Event::Stop if parent.state.mode() == Mode::Stopped => Redundant,
        Event::Answer { request_id, answer } => {
            match parent.history.iter().find_map(|r| match &r.event {
                Event::Answer {
                    request_id: id,
                    answer,
                } if id == request_id => Some(answer),
                _ => None,
            }) {
                Some(prior) if prior == answer => Redundant,
                Some(_) => Stale,
                None if parent.state.requests().contains_key(request_id) => Recorded,
                None => Stale,
            }
        }
        _ => Recorded,
    };
    if effect != expected {
        return Err(format!("expected {expected:?}, got {effect:?}").into());
    }

    if effect != Recorded {
        return Ok(());
    }

    let issue = *event == Event::Wake && parent.state.mode() == Mode::Normal && (replaced || retry);
    let record = s.history.last().unwrap();
    if record.actions.len() != usize::from(issue) || starts(record).count() != usize::from(issue) {
        return Err(format!(
            "expected J1 issue={issue}, got {} actions",
            record.actions.len()
        )
        .into());
    }
    if let Event::ReviewReplacement { review, .. } = event {
        ensure(
            s.state.requests().len() == 1
                && s.state
                    .requests()
                    .values()
                    .any(|q| q.replacement.as_ref() == Some(review)),
            "expected only withdrawal request for T1",
        )?;
    }
    let records = &s.history[root.history.len()..];
    let consent = approval(records, &opened, "J1");
    let actual = s.state.withdrawals();
    let subject = records.iter().find_map(|r| match &r.event {
        Event::ReviewReplacement { review, .. } => Some(review),
        _ => None,
    });
    if actual.keys().ne(consent)
        || actual.values().ne(consent.and(subject))
        || (consent.is_some() && approval(records, &opened, NODE).is_some())
    {
        return Err(format!(
            "expected withdrawal {consent:?} exclusive of retry, got {:?}",
            actual.keys().collect::<Vec<_>>()
        )
        .into());
    }

    let replaced = replaced || matches!(event, Event::Revise { .. });
    let late = late || matches!(event, Event::Reconciled { .. });
    ensure(
        s.state
            .receipt(FIRST)
            .is_some_and(|(o, d)| *o == failed() && d.irreversible_effect == late)
            && (!late || s.state.requests().values().all(|q| q.replacement.is_none()))
            && (!replaced || !late && s.state.requests().is_empty()),
        "expected T1 evidence and no obsolete withdrawal or retry",
    )?;
    assignments(root, s, records, replaced)
}

fn assignments(
    root: &Session,
    s: &Session,
    records: &[Record],
    replaced: bool,
) -> Result<(), Message> {
    let second = records.iter().flat_map(starts).next();
    let expected = second.or_else(|| {
        if replaced {
            None
        } else {
            root.state.latest(NODE)
        }
    });
    let waiting = match s.state.status("J3") {
        Some(Status::Waiting) => true,
        Some(Status::Held { .. }) => second.is_none() && !replaced,
        _ => false,
    };
    if s.state.latest(NODE) != expected
        || s.state.assigned(FIRST) != root.state.latest(NODE)
        || s.state.reservations().ne(second)
        || s.state.running().ne(second.map(|a| &a.attempt_id))
        || second.is_some_and(|a| {
            a.attempt_id != SECOND
                || a.node_id != NODE
                || a.inputs
                    .get("prompt")
                    .is_none_or(|input| input.value != s.plan.inputs["J1/prompt"])
                || !s.state.pending(SECOND)
                || s.state.withdrawn(SECOND)
        })
        || s.state.latest("J2/step") != root.state.latest("J2/step")
        || s.state.status("J2") != root.state.status("J2")
        || s.state.issued("J3")
        || !waiting
        || s.attempts().len() != 2 + usize::from(second.is_some())
        || !s.state.retries().is_empty()
        || !s.state.repairs().is_empty()
    {
        return Err("expected isolated J1 assignments and budgets, successful J2 and waiting J3, got inconsistent history or reservations".into());
    }
    Ok(())
}
