use super::{Effect, Examples, Frontier, begin, probe, starts};
use crate::app::{
    Action, Answer, Event, Map, Material, Mode, Outcome, RequestKind, Session, Status, Turn,
};
use crate::message::Message;
use crate::simulation::{
    accepted,
    agents::{self, AUTHOR},
    site,
};
use serde_json::json;

use Effect::{Recorded, Redundant, Rejected, Stale};

pub(in crate::simulation) const NAME: &str = "model-check-review";
const CHECKS: [&str; 2] = ["facts", "review"];
const REPORT: &[&str] = &["Reject(Q1)", "Resume", "Wake", "Approve(Q2)", "Wake"];

struct Round {
    writer: Action,
    draft: Material,
    checks: [Action; 2],
    start: usize,
}

fn append(s: &Session, run: &str, event: &Event, expected: &[&str]) -> Result<Session, Message> {
    let (effect, branch) = probe(s, run, event)?;
    let issued: Vec<_> = branch
        .history
        .last()
        .into_iter()
        .flat_map(starts)
        .map(|a| a.node_id.as_str())
        .collect();
    if effect != Recorded
        || issued.len() != expected.len()
        || expected.iter().any(|id| !issued.contains(id))
    {
        return Err(format!(
            "at {} ms expected Recorded with {expected:?}, got {effect:?} with {issued:?}",
            s.history.len()
        )
        .into());
    }
    Ok(branch)
}

fn admit(s: &mut Session, run: &str, node: &str) -> Result<Action, Message> {
    let a = s
        .state
        .reservations()
        .find(|a| a.node_id == node)
        .ok_or_else(|| format!("expected {node} reservation, got none"))?
        .clone();
    let event = Event::Admit {
        attempt_id: a.attempt_id.clone(),
        site: site(&s.plan, &a),
    };
    *s = append(s, run, &event, &[])
        .map_err(|e| format!("Admit({}): {}", a.attempt_id, e.english()))?;
    if s.state.pending(&a.attempt_id) || !s.state.running().any(|id| id == &a.attempt_id) {
        return Err(format!("expected live {}, got no admission", a.attempt_id).into());
    }
    Ok(a)
}

fn completed(a: &Action, port: &str, value: &str) -> Event {
    agents::finished(
        a,
        Outcome::Completed {
            message: a.node_id.clone(),
            outputs: Map::from([(port.into(), json!(value))]),
        },
    )
}

fn submit(mut s: Session, run: &str) -> Result<(Session, Round), Message> {
    let writer = admit(&mut s, run, AUTHOR)?;
    let event = completed(&writer, "draft", "article.txt");
    s = append(&s, run, &event, &CHECKS)
        .map_err(|e| format!("Finished({}): {}", writer.attempt_id, e.english()))?;
    let draft = accepted(&s, &writer, "draft")?.clone();
    let checks = [admit(&mut s, run, "facts")?, admit(&mut s, run, "review")?];
    for a in &checks {
        if a.inputs.get("subject") != Some(&draft) || a.session.is_some() {
            return Err(format!(
                "expected fresh {} on {}, got different subject or inherited session",
                a.attempt_id, writer.attempt_id
            )
            .into());
        }
    }
    if !matches!(s.state.status("article"), Some(Status::Succeeded {outputs}) if outputs.get("draft") == Some(&draft))
        || !s.state.requests().is_empty()
        || !s.step("approve").questions.is_empty()
    {
        return Err(format!(
            "expected article output from {} before approval, got inconsistent call or early question",
            writer.attempt_id
        ).into());
    }
    let start = s.history.len();
    Ok((
        s,
        Round {
            writer,
            draft,
            checks,
            start,
        },
    ))
}

fn first(run: &str) -> Result<(Session, Round), Message> {
    let plan = agents::report().map_err(|_| "expected report plan, got fixture error")?;
    if plan.execution.max_parallel != 2 {
        return Err(format!("expected two slots, got {}", plan.execution.max_parallel).into());
    }
    submit(prepare(plan, run, &[AUTHOR])?, run)
}

fn prepare(plan: crate::app::Plan, run: &str, after: &[&str]) -> Result<Session, Message> {
    let mut s = begin(&Session::new(plan), run)?;
    let left = admit(&mut s, run, "left")?;
    let right = admit(&mut s, run, "right")?;
    s = append(&s, run, &completed(&left, "notes", "history"), &[])?;
    s = append(&s, run, &completed(&right, "notes", "usage"), after)?;
    let writer = s.state.latest(AUTHOR).ok_or("expected author, got none")?;
    for a in [&left, &right] {
        if writer.inputs.get(&a.node_id) != Some(accepted(&s, a, "notes")?) {
            return Err(format!(
                "expected accepted notes of {}, got different inputs",
                a.attempt_id
            )
            .into());
        }
    }
    Ok(s)
}

fn verdict(a: &Action, yes: bool) -> Event {
    // The prose deliberately disagrees with the typed decision.
    let text = if yes { "reject" } else { "approve" };
    agents::finished(
        a,
        Outcome::Completed {
            message: format!("{}: {text}", a.attempt_id),
            outputs: Map::from([("accepted".into(), json!(yes))]),
        },
    )
}

fn verdicts(round: &Round, old: &[Event]) -> Vec<(String, Event)> {
    let mut variants: Vec<_> = CHECKS
        .into_iter()
        .zip(old)
        .map(|(id, e)| (format!("V1({id})"), e.clone()))
        .collect();
    for a in &round.checks {
        for (sign, yes) in [("+", true), ("-", false)] {
            variants.push((format!("{}{sign}", a.node_id), verdict(a, yes)));
        }
    }
    variants.extend([
        ("Pause".into(), Event::Pause),
        ("Resume".into(), Event::Resume),
        ("Wake".into(), Event::Wake),
        ("Cancel".into(), Event::Cancel),
    ]);
    variants
}

fn answers(s: &Session) -> (usize, Vec<(String, Event)>) {
    let mut variants = vec![
        ("Resume".into(), Event::Resume),
        ("Wake".into(), Event::Wake),
        ("Pause".into(), Event::Pause),
        ("Cancel".into(), Event::Cancel),
    ];
    let questions = s.step("approve").questions;
    for (i, q) in questions.iter().enumerate() {
        for (verb, answer) in [
            ("Approve", Answer::Approve),
            ("Reject", Answer::Reject),
            ("Text", Answer::Text("yes".into())),
        ] {
            variants.push((
                format!("{verb}(Q{})", i + 1),
                Event::Answer {
                    request_id: q.id.clone(),
                    answer,
                },
            ));
        }
    }
    (4 + questions.len() * 3, variants)
}

fn rounds(second: bool) -> Examples<'static> {
    let mut required: Vec<(&[&str], Effect)> = vec![
        (&["facts+", "review+"], Recorded),
        (&["review+", "facts+"], Recorded),
        (&["facts-", "review+"], Recorded),
        (&["review+", "facts-"], Recorded),
        (&["facts+", "review-"], Recorded),
        (&["review-", "facts+"], Recorded),
        (&["facts-", "review-"], Recorded),
        (&["review-", "facts-"], Recorded),
        (&["review+", "Pause", "facts-"], Recorded),
        (&["facts+", "Pause", "review+"], Recorded),
    ];
    if second {
        required.push((&["V1(facts)"], Rejected));
        required.push((&["V1(review)"], Rejected));
    }
    Examples {
        required,
        report: &["facts+", "review+"],
        saved: None,
    }
}

fn questions() -> Examples<'static> {
    Examples {
        required: vec![
            (REPORT, Recorded),
            (&["Reject(Q1)", "Resume", "Wake", "Approve(Q1)"], Stale),
            (
                &["Pause", "Approve(Q1)", "Wake", "Resume", "Wake"],
                Recorded,
            ),
            (&["Approve(Q1)", "Wake", "Wake"], Recorded),
            (&["Cancel", "Approve(Q1)"], Stale),
            (&["Text(Q1)"], Rejected),
            (&["Approve(Q1)", "Approve(Q1)"], Redundant),
            (&["Approve(Q1)", "Reject(Q1)"], Stale),
        ],
        report: REPORT,
        saved: None,
    }
}

fn resubmit(
    v1: &Session,
    one: &Round,
    old: &[Event; 2],
    run: &str,
) -> Result<(Session, Round), Message> {
    let refused = append(v1, run, &old[0], &[]).map_err(|e| format!("facts-: {}", e.english()))?;
    let returned = append(&refused, run, &old[1], &[AUTHOR])
        .map_err(|e| format!("facts- → review+: {}", e.english()))?;
    let (v2, two) = submit(returned, run)
        .map_err(|e| format!("facts- → review+ → resubmit: {}", e.english()))?;
    if !matches!(one.writer.turn, Turn::Initial)
        || !matches!(two.writer.turn, Turn::Repair { .. })
        || two.draft.artifact.is_none()
        || one.draft.artifact.is_none()
        || two.draft.artifact == one.draft.artifact
        || two.draft.value != one.draft.value
        || two.draft.attempt_id == one.draft.attempt_id
        || two.draft.version <= one.draft.version
        || one
            .checks
            .iter()
            .zip(&two.checks)
            .any(|(a, b)| a.attempt_id == b.attempt_id)
    {
        return Err(
            "expected new attempts and artifact at same path, got inconsistent editions".into(),
        );
    }
    Ok((v2, two))
}

fn ask(v2: &Session, two: &Round, run: &str) -> Result<Session, Message> {
    let first = append(v2, run, &verdict(&two.checks[0], true), &[])
        .map_err(|e| format!("INV-024: facts+: {}", e.english()))?;
    let q1 = append(&first, run, &verdict(&two.checks[1], true), &[])
        .map_err(|e| format!("INV-024: facts+ → review+: {}", e.english()))?;
    check_round(&q1, run, two)?;
    Ok(q1)
}

enum Probes<'a> {
    Verdicts(&'a Round, usize, Vec<(String, Event)>),
    Answers(&'a Material),
}

pub(in crate::simulation) fn run(seed: u64) -> Result<Session, Message> {
    let run = &format!("{NAME}-{seed}");
    invalidation(run).map_err(|e| format!("INV-023 early consent: {}", e.english()))?;
    delayed_skip(run).map_err(|e| format!("INV-024 delayed skip: {}", e.english()))?;
    selected_history(run).map_err(|e| format!("INV-024 selected history: {}", e.english()))?;
    let (v1, one) = first(run).map_err(|e| format!("report setup V1: INV-024: {}", e.english()))?;
    let old = [
        verdict(&one.checks[0], false),
        verdict(&one.checks[1], true),
    ];
    // A defect in a short branch can also prevent a later start from
    // being built. Search all available starts before reporting setup failure.
    let next = resubmit(&v1, &one, &old, run);
    let mut cases = vec![(
        "V1, 8 requests",
        Frontier::new(v1, 3),
        rounds(false),
        Probes::Verdicts(&one, 8, verdicts(&one, &[])),
    )];
    let setup = match next {
        Err(e) => Err(format!("report setup V2: INV-024: {}", e.english())),
        Ok((v2, ref two)) => {
            let question = ask(&v2, two, run);
            cases.push((
                "V2, 10 requests",
                Frontier::new(v2, 3),
                rounds(true),
                Probes::Verdicts(two, 10, verdicts(two, &old)),
            ));
            question
                .map(|q1| {
                    cases.push((
                        "Q1, 4 requests + 3 per question",
                        Frontier::new(q1, 5),
                        questions(),
                        Probes::Answers(&two.draft),
                    ));
                })
                .map_err(|e| format!("report setup Q1: {}", e.english()))
        }
    };
    for depth in 1..=5 {
        for (label, frontier, examples, variants) in &mut cases {
            if depth > frontier.limit {
                continue;
            }
            let limit = frontier.limit;
            let id = match variants {
                Probes::Verdicts(..) => "INV-024",
                Probes::Answers(..) => "INV-023",
            };
            frontier
                .advance(
                    run,
                    1,
                    |s| match &*variants {
                        Probes::Verdicts(_, width, requests) => (*width, requests.clone()),
                        Probes::Answers(_) => answers(s),
                    },
                    |path, parent, event, effect, branch| {
                        let check = || {
                            check_effect(parent, event, effect, branch)?;
                            match &*variants {
                                Probes::Verdicts(round, ..) => check_round(branch, run, round),
                                Probes::Answers(draft) => {
                                    check_owner(parent, event, effect, branch, run, draft)
                                }
                            }
                        };
                        check()
                            .and_then(|()| examples.observe(path, effect, branch))
                            .map(|_| ())
                            .map_err(|e| e.within(id.to_string()))
                    },
                )
                .map_err(|e| {
                    format!("report, two slots, {label}, depth {limit}: {}", e.english())
                })?;
        }
    }
    let mut report = None;
    for (label, frontier, examples, probes) in cases {
        let verified = frontier
            .finish()
            .and_then(|()| examples.finish(run))
            .map_err(|e| format!("report, {label}: {}", e.english()))?;
        if matches!(probes, Probes::Answers(_)) {
            report = Some(verified);
        }
    }
    setup?;
    report.ok_or_else(|| "report: expected Q1 example, got no branch".into())
}

// Enumerate both completion orders, probing stale and duplicate replies at each prefix.
fn orders(
    root: Session,
    run: &str,
    replies: [Event; 2],
    late: &[Event],
    mut check: impl FnMut(&Session, usize, bool) -> Result<(), Message>,
) -> Result<(), Message> {
    let mut seen = [false; 2];
    super::explore(
        root,
        run,
        2,
        |_| {
            let variants = replies
                .iter()
                .chain(late)
                .enumerate()
                .map(|(i, e)| (format!("reply-{i}"), e.clone()))
                .collect();
            (2 + late.len(), variants)
        },
        |path, parent, event, effect, branch| {
            check_effect(parent, event, effect, branch)?;
            if effect == Recorded {
                let first = usize::from(path[0] == "reply-1");
                let done = path.len() == 2;
                if done {
                    seen[first] = true;
                }
                if !branch.step("approve").questions.is_empty()
                    || branch.state.latest("export").is_some()
                {
                    return Err("early approval or export".into());
                }
                check(branch, first, done)?;
                if done {
                    for old in late {
                        if probe(branch, run, old)?.0 != Rejected {
                            return Err("accepted late V1 verdict".into());
                        }
                    }
                }
            }
            Ok(())
        },
    )?;
    if !seen.into_iter().all(|b| b) {
        return Err("missing completion order".into());
    }
    Ok(())
}

fn one_return(s: &Session, writer: &Action, check: &str) -> Result<(), Message> {
    let mut issued = s.state.reservations();
    if !matches!(issued.next(),Some(a) if a.node_id==AUTHOR &&
        matches!(&a.turn, Turn::Repair{repair,..} if repair.len()==1 && repair[0].attempt_id==writer.attempt_id && repair[0].node_id==check))
        || issued.next().is_some()
        || !s.state.requests().is_empty()
    {
        return Err(format!("expected one return from {check} for {}", writer.attempt_id).into());
    }
    Ok(())
}

fn delayed_skip(run: &str) -> Result<(), Message> {
    let graph = agents::RECHECK
        .replace("id = \"review\"", "id='review'\nafter=['facts']")
        .replace(
            "rejections = [\"review\", \"facts\"]",
            "rejections=['facts']",
        )
        .replace("id = \"recheck\"", "id='recheck'\nafter=['delay']")
        .replace("after = [\"recheck\"]", "after=['review','recheck']")
        + "\n[[nodes]]\nid='delay'\nuses='project.collect@1'\ninputs.topic={value='independent'}\nafter=['right']";
    let plan = agents::recheck_plan(&graph, "", 1)?;
    let mut s = prepare(plan, run, &[AUTHOR, "delay"])?;
    let delay = admit(&mut s, run, "delay")?;
    let writer = admit(&mut s, run, AUTHOR)?;
    s = append(
        &s,
        run,
        &completed(&writer, "draft", "article.txt"),
        &["facts"],
    )?;
    let a = admit(&mut s, run, "facts")?;
    s = append(&s, run, &verdict(&a, true), &["review"])?;
    let b = admit(&mut s, run, "review")?;
    orders(
        s,
        run,
        [verdict(&b, false), completed(&delay, "notes", "done")],
        &[],
        |s, first, done| {
            if s.state.latest("recheck").is_some() {
                return Err("issued empty recheck".into());
            }
            if done {
                one_return(s, &writer, "review")?;
                let inspect = json!(s.inspect("recheck", run, true)?);
                let review = &inspect["nodes"]["recheck"]["review"];
                let c = &review["verdicts"]["recheck"];
                if review["current"] != false
                    || c["accepted"] != "skipped"
                    || c["status"]["status"] != "skipped"
                    || !c["status"]["reason"]
                        .as_str()
                        .is_some_and(|r| r.contains("issues"))
                {
                    return Err(format!("lost skip on rejected edition: {c}").into());
                }
                return Ok(());
            }
            reservations(s, &[])?;
            if matches!(s.state.status("recheck"), Some(Status::Skipped { .. })) != (first == 1) {
                return Err("expected skip only after delay".into());
            }
            Ok(())
        },
    )
}

fn selected_history(run: &str) -> Result<(), Message> {
    let graph = agents::RECHECK
        .replace(
            "rejections = [\"review\", \"facts\"]",
            "rejections=['facts']",
        )
        .replace("id = \"recheck\"", "id='recheck'\nafter=['review']")
        .replace("after = [\"recheck\"]", "after=['final']")
        + "\n[[nodes]]\nid='final'\nuses='project.review@1'\ninputs.subject={from='article.draft'}\ncheck=true\nafter=['recheck']";
    let plan = agents::recheck_plan(&graph, ",minItems=1", 2)?;
    let (v1, one) = submit(prepare(plan, run, &[AUTHOR])?, run)?;
    for selected in [false, true] {
        let old = [
            verdict(&one.checks[0], !selected),
            verdict(&one.checks[1], selected),
        ];
        let (v2, two) = resubmit(&v1, &one, &old, run)?;
        let replies = [verdict(&two.checks[0], true), verdict(&two.checks[1], true)];
        orders(v2, run, replies, &old, |s, _, done| {
            if !done {
                return reservations(s, &[]);
            }
            let mut s = s.clone();
            if selected {
                let c = admit(&mut s, run, "recheck")?;
                if c.inputs["subject"] != two.draft
                    || c.inputs["issues"].value
                        != json!([{
                            "nodeId":"facts","attemptId":one.writer.attempt_id,"output":"draft",
                            "message":format!("{}: approve",one.checks[0].attempt_id)
                        }])
                {
                    return Err("expected exactly the facts rejection on V2".into());
                }
                s = append(&s, run, &verdict(&c, true), &["final"])?;
            } else if !matches!(s.state.status("recheck"), Some(Status::Skipped { .. }))
                || s.state.latest("recheck").is_some()
            {
                return Err("unselected rejection must skip recheck".into());
            }
            let last = admit(&mut s, run, "final")?;
            if last.inputs["subject"] != two.draft {
                return Err("wrong final subject".into());
            }
            s = append(&s, run, &verdict(&last, false), &[AUTHOR])?;
            one_return(&s, &two.writer, "final")
        })?;
    }
    Ok(())
}

fn reservations(s: &Session, expected: &[&Action]) -> Result<(), Message> {
    let cancelled = s.state.mode() == Mode::Abandon;
    if s.state.reservations().ne(expected.iter().copied())
        || expected.iter().any(|a| {
            !s.state.pending(&a.attempt_id) || s.state.withdrawn(&a.attempt_id) != cancelled
        })
    {
        return Err(format!(
            "expected reservations {:?}, withdrawn={cancelled}, got {:?}",
            expected.iter().map(|a| &a.attempt_id).collect::<Vec<_>>(),
            s.state
                .reservations()
                .map(|a| (&a.attempt_id, s.state.withdrawn(&a.attempt_id)))
                .collect::<Vec<_>>()
        )
        .into());
    }
    Ok(())
}

fn check_effect(
    parent: &Session,
    event: &Event,
    effect: Effect,
    s: &Session,
) -> Result<(), Message> {
    let mode = parent.state.mode();
    let expected = match event {
        Event::Answer { request_id, answer } => {
            let q = parent
                .step("approve")
                .questions
                .into_iter()
                .find(|q| q.id == *request_id)
                .ok_or_else(|| format!("expected question {request_id}, got none"))?;
            match q.resolution(parent) {
                Some((_, Some(prior))) if prior == answer => Redundant,
                Some(_) => Stale,
                None if matches!(answer, Answer::Text(_)) => Rejected,
                None => Recorded,
            }
        }
        Event::Finished { attempt_id, .. }
            if parent.history.iter().any(
                |r| matches!(&r.event, Event::Finished { attempt_id: id, .. } if id == attempt_id),
            ) =>
        {
            Rejected
        }
        Event::Pause if mode != Mode::Normal => Redundant,
        Event::Resume | Event::Cancel if mode == Mode::Abandon => Redundant,
        Event::Wake if parent.closed() => Rejected,
        _ => Recorded,
    };
    if effect != expected {
        let id = match event {
            Event::Answer { request_id, .. } => request_id,
            Event::Finished { attempt_id, .. } => attempt_id,
            _ => "command",
        };
        return Err(format!("{id}: expected {expected:?}, got {effect:?}").into());
    }
    if effect == Recorded {
        let expected = match event {
            Event::Pause => Mode::Paused,
            Event::Resume => Mode::Normal,
            Event::Cancel => Mode::Abandon,
            _ => mode,
        };
        if s.state.mode() != expected {
            return Err(format!("expected mode {expected:?}, got {:?}", s.state.mode()).into());
        }
    }
    Ok(())
}

fn check_question(s: &Session, run: &str, draft: &Material) -> Result<(), Message> {
    let questions = s.step("approve").questions;
    let author = draft
        .attempt_id
        .as_deref()
        .ok_or("expected author attempt, got none")?;
    let subject = format!("approve {}", draft.source);
    let revision = format!("{author}:{}:{}", draft.source, draft.version);
    let mut open = 0;
    for (i, q) in questions.iter().enumerate() {
        let id = format!("Q{}-{run}", i + 1);
        let closed = s
            .history
            .iter()
            .enumerate()
            .skip(q.index + 1)
            .find_map(|(index, r)| match &r.event {
                Event::Answer { request_id, answer } if request_id == &id => {
                    Some((index, Some(answer)))
                }
                Event::Cancel => Some((index, None)),
                _ => None,
            });
        if q.id != id
            || q.attempt.is_some()
            || q.retry
            || q.opened != q.index as u64
            || !matches!(&q.approval, Some((name, v)) if name == &subject && v == &revision)
            || q.closed != closed.map(|(index, _)| index)
            || q.resolution(s) != closed.map(|(index, answer)| (index as u64, answer))
        {
            return Err(format!(
                "expected {id} about {revision}, closure {closed:?}, got {} closed at {:?}",
                q.id, q.closed
            )
            .into());
        }
        if closed.is_none() {
            open += 1;
            if !s.state.requests().get(&id).is_some_and(|request| {
                request.request_id == id
                    && request.node_id == "approve"
                    && request.job_id == "1"
                    && request.inputs.get("subject") == Some(draft)
                    && matches!(&request.kind, RequestKind::Approval { retry: false, .. })
            }) {
                return Err(format!(
                    "expected open {id} for job 1 approve on {revision}, got missing or different request"
                ).into());
            }
        }
    }
    if open > 1 || s.state.requests().len() != open {
        return Err(format!(
            "expected {open} approval requests, got {:?}",
            s.state.requests().keys()
        )
        .into());
    }
    Ok(())
}

fn check_owner(
    parent: &Session,
    event: &Event,
    effect: Effect,
    s: &Session,
    run: &str,
    draft: &Material,
) -> Result<(), Message> {
    check_question(s, run, draft)?;
    let previous = parent.step("approve").questions;
    let last = previous.last().ok_or("expected Q1, got none")?;
    let wake = effect == Recorded && *event == Event::Wake && s.state.mode() == Mode::Normal;
    let reopen = wake
        && matches!(last.resolution(parent), Some((_, Some(Answer::Reject))))
        && parent.history[last.closed.unwrap() + 1..]
            .iter()
            .any(|r| r.event == Event::Resume);
    let questions = s.step("approve").questions;
    if questions.len() != previous.len() + usize::from(reopen)
        || reopen
            && questions
                .last()
                .is_none_or(|q| q.index != parent.history.len())
        || previous
            .iter()
            .zip(&questions)
            .any(|(a, b)| a.index != b.index || a.id != b.id)
    {
        return Err(format!(
            "expected {} questions after {}, got {}",
            previous.len() + usize::from(reopen),
            last.id,
            questions.len()
        )
        .into());
    }

    let approved = questions
        .iter()
        .any(|q| matches!(q.resolution(s), Some((_, Some(Answer::Approve)))));
    match s.state.status("approve") {
        Some(Status::Succeeded { outputs })
            if approved && outputs.get("subject") == Some(draft) => {}
        Some(Status::Succeeded { .. }) => {
            return Err(
                format!("expected consent on {}, got wrong approval output", last.id).into(),
            );
        }
        _ if approved => {
            return Err(format!("expected approved material for {}, got none", last.id).into());
        }
        _ => {}
    }
    let prior = parent
        .history
        .iter()
        .flat_map(starts)
        .any(|a| a.node_id == "export");
    let issue = prior || approved && wake;
    let exports: Vec<_> = s
        .history
        .iter()
        .skip(previous[0].index)
        .flat_map(starts)
        .collect();
    if exports.len() != usize::from(issue)
        || exports.iter().any(|a| {
            a.node_id != "export" || a.job_id != "1" || a.inputs.get("document") != Some(draft)
        })
    {
        return Err(format!(
            "{}: expected {} export reservations on v{}, got {:?}",
            last.id,
            usize::from(issue),
            draft.version,
            exports
                .iter()
                .map(|a| (&a.attempt_id, a.inputs.get("document").map(|m| m.version)))
                .collect::<Vec<_>>()
        )
        .into());
    }
    reservations(s, &exports)
}

// Count only facts about this submission recorded before withdrawal.
// A paused finish contributes to the group even when it cannot issue work.
fn check_round(s: &Session, run: &str, round: &Round) -> Result<(), Message> {
    let records = &s.history[round.start..];
    let mut paused = false;
    let mut facts = Map::new();
    let mut selected = None;
    for (i, record) in records.iter().enumerate() {
        match &record.event {
            Event::Cancel => break,
            Event::Pause => paused = true,
            Event::Resume => paused = false,
            Event::Finished {
                attempt_id,
                outcome: outcome @ Outcome::Completed { outputs, message },
                diagnostics,
            } => {
                if !round.checks.iter().any(|a| a.attempt_id == *attempt_id)
                    || s.state.receipt(attempt_id) != Some((outcome, diagnostics))
                    || diagnostics.group_stopped != Some(true)
                    || diagnostics.session.is_none()
                {
                    return Err(format!(
                        "expected current stopped reviewer {attempt_id}, got stale or changed fact"
                    )
                    .into());
                }
                let yes = outputs
                    .get("accepted")
                    .and_then(|v| v.as_bool())
                    .ok_or_else(|| {
                        format!("expected boolean verdict from {attempt_id}, got none")
                    })?;
                facts.insert(attempt_id.clone(), (yes, message));
            }
            _ => {}
        }
        if !paused
            && facts.len() == 2
            && matches!(record.event, Event::Finished { .. } | Event::Wake)
        {
            selected.get_or_insert(round.start + i);
        }
    }

    let rejected: Vec<_> = round
        .checks
        .iter()
        .filter_map(|a| {
            let (yes, message) = facts.get(&a.attempt_id)?;
            (!yes).then_some((&a.node_id, *message))
        })
        .collect();
    let repair = facts.len() == 2 && !rejected.is_empty();
    let second = matches!(round.writer.turn, Turn::Repair { .. });
    let issue = repair && !second && selected.is_some();
    let issued: Vec<_> = records.iter().flat_map(starts).collect();
    if issued.len() != usize::from(issue) || issued.iter().any(|a| a.node_id != AUTHOR) {
        return Err(format!(
            "expected {} author reservations and no other work, got {:?}",
            usize::from(issue),
            issued.iter().map(|a| &a.attempt_id).collect::<Vec<_>>()
        )
        .into());
    }
    reservations(s, &issued)?;
    let expected = usize::from(second || issue);
    if s.state.author_repairs(AUTHOR) != expected
        || s.state.repairs().get(AUTHOR).copied().unwrap_or_default() != expected
    {
        return Err(format!(
            "expected {expected} charged repairs, got {:?}",
            s.state.repairs()
        )
        .into());
    }

    let approval = selected.filter(|_| !repair);
    let questions = s.step("approve").questions;
    if questions.iter().map(|q| q.index).ne(approval)
        || matches!(s.state.status("approve"), Some(Status::Succeeded { .. }))
    {
        return Err(format!(
            "expected approval opening at {approval:?} and no consent, got {:?}, status {:?}",
            questions.iter().map(|q| &q.id).collect::<Vec<_>>(),
            s.state.status("approve").map(Status::label)
        )
        .into());
    }
    if repair {
        check_repair(s, round, &rejected, issued.first().copied())?;
    } else {
        for a in &round.checks {
            if facts.contains_key(&a.attempt_id) {
                accepted(s, a, "accepted")?;
            } else if s.state.mode() != Mode::Abandon
                && !s.state.running().any(|id| id == &a.attempt_id)
            {
                return Err(format!("expected pending {}, got lost reviewer", a.attempt_id).into());
            }
        }
        if !matches!(s.state.status(AUTHOR), Some(Status::Succeeded { outputs }) if outputs.get("draft") == Some(&round.draft))
        {
            return Err(format!(
                "expected intact submission {}, got invalidation",
                round.writer.attempt_id
            )
            .into());
        }
    }
    if repair && second && records.last().is_some_and(|r| r.event == Event::Resume) {
        if !super::retry_question(s, AUTHOR, &round.writer.attempt_id) {
            return Err(format!(
                "expected retry question after limit for {}, got none",
                round.writer.attempt_id
            )
            .into());
        }
    } else {
        check_question(s, run, &round.draft)?;
    }
    Ok(())
}

fn check_repair(
    s: &Session,
    round: &Round,
    rejected: &[(&String, &String)],
    issued: Option<&Action>,
) -> Result<(), Message> {
    let author = &round.writer.attempt_id;
    let Some(
        turn @ Turn::Repair {
            previous_outputs,
            repair,
        },
    ) = s.state.turn(AUTHOR)
    else {
        return Err(format!("expected feedback about {author}, got no repair").into());
    };
    if previous_outputs.len() != 1
        || previous_outputs.get("draft") != Some(&round.draft)
        || repair.len() != rejected.len()
        || repair.iter().zip(rejected).any(|(item, (node, message))| {
            item.attempt_id != *author
                || item.output != "draft"
                || &item.node_id != *node
                || &item.message != *message
        })
    {
        return Err(format!(
            "expected previous draft of {author} and feedback from {:?}, got different repair",
            rejected.iter().map(|(n, _)| n).collect::<Vec<_>>()
        )
        .into());
    }
    if let Some(a) = issued {
        let session = s
            .state
            .receipt(author)
            .and_then(|(_, d)| d.session.as_ref());
        if session.is_none()
            || a.session.as_ref() != session
            || a.attempt_id == *author
            || a.inputs != round.writer.inputs
            || &a.turn != turn
        {
            return Err(format!(
                "expected new repair of {author} in original session, got inconsistent {}",
                a.attempt_id
            )
            .into());
        }
    } else if matches!(round.writer.turn, Turn::Repair { .. })
        && s.state.mode() != Mode::Abandon
        && !matches!(s.state.status(AUTHOR), Some(Status::Failed {reason}) if reason.english().contains("maxRepairs=1"))
        && !super::retry_question(s, AUTHOR, author)
    {
        return Err(format!(
            "expected exhausted repair limit for {author}, got no failure or retry question"
        )
        .into());
    }
    Ok(())
}

// Keep an independent approval open through the entire race, including replay.
fn invalidation(run: &str) -> Result<(), Message> {
    for plan in [
        agents::early_dynamic_list_plan()?,
        agents::early_list_plan()?,
        agents::early_plan()?,
    ] {
        early(run, plan)?;
    }
    Ok(())
}

fn early(run: &str, plan: crate::app::Plan) -> Result<(), Message> {
    let list = plan.nodes["E"].foreach.is_some();
    let dynamic = plan.nodes["E"]
        .foreach
        .as_ref()
        .is_some_and(|g| g.members.is_none());
    let reader = if list { "E/0" } else { "E" };
    let mut root = begin(&Session::new(plan), run)?;
    for (id, next) in [("A", &["Z"][..]), ("I", &[]), ("Z", &["C"])] {
        let a = admit(&mut root, run, id)?;
        let event = if dynamic && id == "A" {
            agents::finished(
                &a,
                Outcome::Completed {
                    message: "A".into(),
                    outputs: Map::from([
                        ("text".into(), json!("same")),
                        ("items".into(), json!(["one", "two"])),
                    ]),
                },
            )
        } else {
            completed(&a, "text", "same")
        };
        root = append(&root, run, &event, next)?;
    }
    let c = admit(&mut root, run, "C")?;
    root = append(&root, run, &verdict(&c, true), &["D"])?;
    let d = admit(&mut root, run, "D")?;
    let q = root.step("P").questions[0];
    let other = root.step("U").questions[0].id.clone();
    let approve = Event::Answer {
        request_id: q.id.clone(),
        answer: Answer::Approve,
    };
    let reject = Event::Answer {
        request_id: q.id.clone(),
        answer: Answer::Reject,
    };
    let refusal = verdict(&d, false);
    let approved = append(&root, run, &approve, &[])?;
    let reserved = append(&approved, run, &Event::Wake, &[reader])?;
    let old = reserved.state.reservation().ok_or("missing E")?;
    let expected_doc = if dynamic {
        reserved.state.material(&reserved.plan, "A.text")?
    } else {
        reserved.state.material(&reserved.plan, "P.subject")?
    };
    if list
        && (old.inputs["item"].value != "one"
            || old.inputs["document"] != expected_doc
            || reserved.state.status("E/1") != Some(&Status::Waiting))
    {
        return Err("expected just the first of two readers with P.subject".into());
    }
    let late = Event::Admit {
        attempt_id: old.attempt_id.clone(),
        site: site(&root.plan, old),
    };
    if list {
        let mut joined = reserved.clone();
        for (id, next) in [("E/0", "E/1"), ("E/1", "F")] {
            let member = admit(&mut joined, run, id)?;
            joined = append(&joined, run, &completed(&member, "out", id), &[next])?;
        }
        let report = joined.state.reservation().ok_or("expected report")?;
        let dispatch = Event::Admit {
            attempt_id: report.attempt_id.clone(),
            site: site(&joined.plan, report),
        };
        let (_, returned) = probe(&joined, run, &refusal)?;
        if returned.state.material(&returned.plan, "E.out").is_ok()
            || probe(&returned, run, &dispatch)?.0 != Rejected
        {
            return Err("admission based on a withdrawn collection".into());
        }
    }
    if dynamic {
        // Separate trace: admit V1 E/0, revoke via D-, change the list on repair to a
        // new two-item list at the same indices while old E/0 is still running, then
        // deliver the old outcome to index 0 and verify it cannot fill V2.
        let mut changed = append(&reserved, run, &late, &[])?;
        let old_finish = completed(old, "out", "old-one");
        changed = append(&changed, run, &refusal, &["Z"])?;
        if changed.plan.nodes["E"]
            .foreach
            .as_ref()
            .unwrap()
            .members
            .is_some()
            || changed.state.status("E/1").is_some()
        {
            return Err("expected revoked dynamic composition after D-".into());
        }
        let z2 = admit(&mut changed, run, "Z")?;
        changed = append(&changed, run, &completed(&z2, "text", "updated"), &["C"])?;
        let c2 = admit(&mut changed, run, "C")?;
        changed = append(&changed, run, &verdict(&c2, false), &["A"])?;
        let a2 = admit(&mut changed, run, "A")?;
        let new_list = agents::finished(
            &a2,
            Outcome::Completed {
                message: "A2".into(),
                outputs: Map::from([
                    ("text".into(), json!("updated")),
                    ("items".into(), json!(["alpha", "beta"])),
                ]),
            },
        );
        changed = append(&changed, run, &new_list, &["C"])?;
        let c3 = admit(&mut changed, run, "C")?;
        changed = append(&changed, run, &verdict(&c3, true), &["D"])?;
        let d2 = admit(&mut changed, run, "D")?;
        changed = append(&changed, run, &verdict(&d2, true), &[])?;
        let q2 = changed
            .step("P")
            .questions
            .last()
            .ok_or("expected Q2 for new list")?
            .id
            .clone();
        changed = append(
            &changed,
            run,
            &Event::Answer {
                request_id: q2,
                answer: Answer::Approve,
            },
            &[],
        )?;
        // While old V1 E/0 is still live, V2 cannot expand onto E/0 yet.
        changed = append(&changed, run, &Event::Wake, &[])?;
        if changed.plan.nodes["E"]
            .foreach
            .as_ref()
            .unwrap()
            .members
            .is_some()
        {
            return Err("expanded V2 while old V1 attempt at E/0 was still running".into());
        }
        // Deliver the old V1 outcome: it retires V1 without filling V2 and opens fresh V2 attempts.
        changed = append(&changed, run, &old_finish, &["E/0", "E/1"])?;
        let fresh0 = changed
            .state
            .reservations()
            .find(|a| a.node_id == "E/0")
            .ok_or("expected new E/0 reservation")?
            .clone();
        if fresh0.attempt_id == old.attempt_id || fresh0.inputs["item"].value != "alpha" {
            return Err("expected fresh attempt and new item at E/0".into());
        }
        // Delivering the old V1 outcome or old admission again to the same index must be rejected.
        if probe(&changed, run, &old_finish)?.0 != Rejected
            || probe(&changed, run, &late)?.0 != Rejected
        {
            return Err("stale V1 outcome or admission accepted for V2 index 0".into());
        }
        // History of the old attempt stays inspectable by its attemptId.
        let hist = changed.attempt(&old.attempt_id)?;
        let view = changed.inspect_attempt(&hist, run, false, changed.time());
        if view.inputs["item"].value != "one" {
            return Err("lost historical attempt inputs for revoked dynamic member".into());
        }
        for (id, val, next) in [
            ("E/0", "new-alpha", &[][..]),
            ("E/1", "new-beta", &["F"][..]),
        ] {
            let m = admit(&mut changed, run, id)?;
            changed = append(&changed, run, &completed(&m, "out", val), next)?;
        }
        let final_f = changed.state.reservation().ok_or("expected F")?;
        if final_f.inputs["records"].value != json!(["new-alpha", "new-beta"]) {
            return Err("expected only V2 results in F".into());
        }
    }
    let common = [
        ("D-", refusal.clone()),
        ("yes", approve.clone()),
        ("no", reject),
        ("pause", Event::Pause),
        ("resume", Event::Resume),
        ("wake", Event::Wake),
    ];
    let mut released = None;
    for (start, pending) in [(&root, false), (&reserved, true)] {
        let mut examples = if pending {
            Examples {
                required: vec![
                    (&["D-", "admit"], Rejected),
                    (&["admit", "D-"], Recorded),
                    (&["pause", "D-", "resume"], Recorded),
                    (&["D-", "yes"], Redundant),
                ],
                report: &["pause", "D-", "resume"],
                saved: None,
            }
        } else {
            Examples {
                required: vec![
                    (&["D-", "yes"], Stale),
                    (&["yes", "D-", "yes"], Redundant),
                    (&["yes", "D-", "no"], Stale),
                    (&["no", "D-", "no"], Redundant),
                    (&["D-", "D-"], Rejected),
                    (&["yes", "wake", "D-"], Recorded),
                    (&["pause", "D-", "resume"], Recorded),
                ],
                report: &["yes", "wake", "D-"],
                saved: None,
            }
        };
        super::explore(
            start.clone(),
            run,
            3,
            |_| {
                let mut probes: Vec<_> = common
                    .iter()
                    .map(|(k, e)| (k.to_string(), e.clone()))
                    .collect();
                if pending {
                    probes.push(("admit".into(), late.clone()));
                }
                (6 + usize::from(pending), probes)
            },
            |path, parent, event, effect, s| {
                examples.observe(path, effect, s)?;
                let returned = s.history.iter().position(|r| r.event == refusal);
                if s.closed() || s.show(&other).is_none() {
                    return Err("lost independent question or closed early".into());
                }
                if *event == late {
                    let expected = if parent.state.paused()
                        || parent
                            .history
                            .iter()
                            .any(|r| r.event == refusal || r.event == late)
                    {
                        Rejected
                    } else {
                        Recorded
                    };
                    if effect != expected {
                        return Err(format!("admission {effect:?}, expected {expected:?}").into());
                    }
                }
                if let Some(i) = returned {
                    let admitted = s.history[..i].iter().any(|r| r.event == late);
                    if s.state.material(&s.plan, "P.subject").is_ok()
                        || s.show(&q.id).is_some()
                        || s.history[i..]
                            .iter()
                            .flat_map(starts)
                            .any(|a| a.node_id == reader || a.node_id == "E/1")
                        || s.state.latest(reader).is_some()
                            && s.state.withdrawn(&old.attempt_id) == admitted
                        || s.step("P").questions.len() != 1
                        || s.state.author_repairs("A") != 0
                    {
                        return Err("stale consent, reservation or repeated article".into());
                    }
                }
                Ok(())
            },
        )?;
        let saved = examples.finish(run)?;
        if pending {
            released = Some(saved);
        }
    }

    let mut s = released.unwrap();
    let release = Event::Reconciled {
        attempt_id: old.attempt_id.clone(),
        outcome: Outcome::Unstarted {
            message: "withdrawn".into(),
            temporary: false,
        },
        diagnostics: crate::app::Diagnostics {
            program_start: Some(crate::app::ProgramStart::NotStarted),
            ..Default::default()
        },
    };
    s = append(&s, run, &release, &[])?;
    s = append(&s, run, &Event::Wake, &["Z"])?;
    let z = admit(&mut s, run, "Z")?;
    s = append(&s, run, &completed(&z, "text", "same"), &["C"])?;
    let c2 = admit(&mut s, run, "C")?;
    s = append(&s, run, &verdict(&c2, true), &["D"])?;
    let q2 = s.step("P").questions[1];
    if q2.id == q.id || q2.approval != q.approval || s.show(&q2.id).is_none() {
        return Err("expected a new question on the same edition".into());
    }
    let yes = Event::Answer {
        request_id: q2.id.clone(),
        answer: Answer::Approve,
    };
    let mut examples = Examples {
        required: vec![
            (&["yes", "wake", "wake"], Recorded),
            (&["old"], Redundant),
            (&["admit"], Rejected),
            (&["yes", "yes"], Redundant),
        ],
        report: &["yes", "wake", "wake"],
        saved: None,
    };
    let offset = s.history.len();
    super::explore(
        s.clone(),
        run,
        3,
        |_| {
            (
                4,
                vec![
                    ("yes".into(), yes.clone()),
                    ("old".into(), approve.clone()),
                    ("admit".into(), late.clone()),
                    ("wake".into(), Event::Wake),
                ],
            )
        },
        |path, _, event, effect, b| {
            examples.observe(path, effect, b)?;
            let mut allowed = false;
            let mut issued = false;
            for record in &b.history[offset..] {
                allowed |= record.event == yes;
                issued |= allowed && record.event == Event::Wake;
            }
            let work: Vec<_> = b.history[offset..].iter().flat_map(starts).collect();
            if work.len() != usize::from(issued)
                || work.iter().any(|a| {
                    a.node_id != reader || a.attempt_id == old.attempt_id || a.inputs != old.inputs
                })
                || b.show(&other).is_none()
                || *event == late && effect != Rejected
            {
                return Err("expected one fresh publication only after Q2".into());
            }
            Ok(())
        },
    )?;
    let mut issued = examples.finish(run)?;
    admit(&mut issued, run, reader)?;
    Ok(())
}
