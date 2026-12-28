use super::{Effect, Examples, begin, events, explore, original, probe, starts};
use crate::app::{Action, Diagnostics, Event, Map, Outcome, ProgramStart, Session, Status};
use crate::message::Message;
use crate::simulation::Simulation;

pub(in crate::simulation) const NAME: &str = "model-check-admission";
const WIDTH: usize = 8;
const DEPTH: usize = 6;

const ADMIT_A: &str = "Admit(A)";
const ADMIT_B: &str = "Admit(B)";
const FINISH_A: &str = "Finished(A)";
const FINISH_B: &str = "Finished(B)";
const REPORT: [&str; DEPTH] = ["Pause", "Resume", ADMIT_A, ADMIT_B, FINISH_A, FINISH_B];

pub(in crate::simulation) fn mismatch(reason: Message) -> Message {
    format!(
        "admission, {WIDTH} requests after Begin, depth {DEPTH} for parallel-join and dynamic foreach, 4 for transfer: {}",
        reason.english()
    )
    .into()
}

pub(in crate::simulation) fn run(
    mut sim: Simulation,
    initial: Session,
) -> Result<Session, Message> {
    switch_admission(&sim.run_id)?;
    transfer(&sim.run_id)?;
    dynamic(&sim.run_id)?;
    let list = Session::new(crate::simulation::agents::list_plan("parallel-join", 2)?);
    let mut second = Simulation {
        run_id: sim.run_id.clone(),
        ..Default::default()
    };
    for (node, member) in [("A", "read/0"), ("B", "read/1")] {
        second.replies.insert(
            member.into(),
            sim.replies.get(node).ok_or("missing reply")?.clone(),
        );
    }
    search(&mut second, list, ["read/0", "read/1"])?;
    search(&mut sim, initial, ["A", "B"])
}

fn search(sim: &mut Simulation, initial: Session, nodes: [&str; 2]) -> Result<Session, Message> {
    let root = begin(&initial, &sim.run_id)?;
    if let Some(c) = starts(&root.history[0]).find(|a| a.node_id == "C") {
        return Err(format!("INV-005: expected no C at Begin, got {}", c.attempt_id).into());
    }
    let a = original(&root, nodes[0])?;
    let b = original(&root, nodes[1])?;
    if root.history[0].actions.len() != 2 || a.attempt_id == b.attempt_id {
        return Err(
            "expected exactly two distinct reservations at Begin, got different actions".into(),
        );
    }

    let (admit_a, finish_a) = events(sim, &root, a)?;
    let (admit_b, finish_b) = events(sim, &root, b)?;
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
        (&["Resume", ADMIT_A, ADMIT_B, FINISH_A, FINISH_B], Recorded),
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
                check(branch, &ids, nodes)?;
            }
            if examples.observe(path, effect, branch)?
                && matches!(path, [.., a, b] if (a == FINISH_A && b == FINISH_B) || (a == FINISH_B && b == FINISH_A))
                && !starts(branch.history.last().unwrap()).any(|a| a.node_id == "C")
            {
                return Err("required example: expected C, got no assignment".into());
            }
            Ok(())
        },
    )?;
    examples.finish(&sim.run_id)
}

fn check(branch: &Session, ids: &[String; 2], nodes: [&str; 2]) -> Result<(), Message> {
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
            )
            .into());
        }
        if admitted(attempt_id) {
            return Err(format!(
                "INV-002: expected one admission, got repeated admission of {attempt_id}"
            )
            .into());
        }
        if paused {
            return Err(format!(
                "INV-003: expected no admission during pause, got admission of {attempt_id}"
            )
            .into());
        }
    }

    if let Event::Finished { attempt_id, .. } = &last.event
        && !admitted(attempt_id)
    {
        return Err(
            format!("INV-004: expected admission first, got Finished for {attempt_id}").into(),
        );
    }

    if let Some(stop) = stopped {
        for record in &branch.history[stop..] {
            if let Event::Finished { attempt_id, .. } = &record.event {
                let node = nodes[usize::from(attempt_id != &ids[0])];
                if matches!(branch.state.status(node), Some(Status::Succeeded { .. })) {
                    return Err(format!(
                        "INV-004: expected only a late fact for {attempt_id}, got {node} success"
                    )
                    .into());
                }
                if let Some(c) = starts(last).find(|a| a.node_id == "C") {
                    return Err(format!(
                        "INV-004: expected no C after late {attempt_id}, got {}",
                        c.attempt_id
                    )
                    .into());
                }
            }
        }
    }

    for c in starts(last).filter(|a| a.node_id == "C") {
        if paused || stopped.is_some() {
            return Err(format!(
                "INV-005: expected no C during pause or after stop/cancel, got {}",
                c.attempt_id
            )
            .into());
        }
        if nodes[0] == "read/0" {
            let input = c.inputs.get("records").ok_or("INV-005: missing records")?;
            let members = &input
                .collection
                .as_ref()
                .ok_or("INV-005: missing composition")?
                .members;
            if members.len() != 2 || input.value.as_array().is_none_or(|v| v.len() != 2) {
                return Err("INV-005: incomplete collection".into());
            }
            for (index, member) in members.iter().enumerate() {
                let action = branch
                    .state
                    .assigned(&ids[index])
                    .ok_or("missing producer")?;
                let fact = crate::simulation::accepted(branch, action, "text")?;
                if member.source != fact.source
                    || member.attempt_id != fact.attempt_id
                    || member.version != fact.version
                    || input.value[index] != fact.value
                {
                    return Err("INV-005: out of order or stale member".into());
                }
            }
            continue;
        }
        let (a, left) = check_input(branch, c, "A", &ids[0], "left")?;
        let (b, right) = check_input(branch, c, "B", &ids[1], "right")?;
        if a != b && a.cmp(&b) != left.cmp(&right) {
            return Err(format!(
                "INV-005: expected versions in acceptance order ({} at {a}, {} at {b}), got {left} and {right} for {}",
                ids[0], ids[1], c.attempt_id
            ).into());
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
) -> Result<(usize, u64), Message> {
    let accepted = branch
        .history
        .iter()
        .enumerate()
        .find_map(|(index, record)| {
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
                return Some((index, text, outputs));
            }
            None
        });
    let Some((index, text, outputs)) = accepted else {
        return Err(format!(
            "INV-005: expected accepted {node}.text of {id}, got premature {}",
            c.attempt_id
        )
        .into());
    };
    let Some(input) = c.inputs.get(port) else {
        return Err(format!(
            "INV-005: expected {port} from {node}.text of {id}, got no input for {}",
            c.attempt_id
        )
        .into());
    };
    for (at, material) in [("accepted result", text), (port, input)] {
        if material.source != format!("{node}.text") {
            return Err(format!(
                "INV-005: expected source {node}.text of {id} at {at}, got {} of {} for {}",
                material.source,
                material.attempt_id.as_deref().unwrap_or("unknown attempt"),
                c.attempt_id
            )
            .into());
        }
        if material.attempt_id.as_deref() != Some(id) {
            return Err(format!(
                "INV-005: expected attempt ID {id} at {at}, got {} for {}",
                material.attempt_id.as_deref().unwrap_or("unknown attempt"),
                c.attempt_id
            )
            .into());
        }
    }
    if input.value != text.value || outputs.get("text") != Some(&text.value) {
        return Err(format!(
            "INV-005: expected {port} from {node}.text of {id}, got a different value for {}",
            c.attempt_id
        )
        .into());
    }
    if input.version != text.version {
        return Err(format!(
            "INV-005: expected {port} version {} of {id}, got version {} for {}",
            text.version, input.version, c.attempt_id
        )
        .into());
    }
    Ok((index + 1, text.version))
}

fn transfer(run: &str) -> Result<(), Message> {
    use crate::app::{Diagnostics, Map, ProgramStart, Reuse, ReuseDecision, ReuseReason};
    use Effect::{Recorded, Rejected};

    let root = begin(&Session::new(crate::simulation::agents::reuse_plan()?), run)?;
    let a = original(&root, "read/0/extract")?;
    let attempt = a.attempt_id.clone();
    let admit = Event::Admit {
        attempt_id: attempt.clone(),
        site: crate::simulation::site(&root.plan, a),
    };
    let finish = |decision, reason, start: Option<ProgramStart>| Event::Finished {
        attempt_id: attempt.clone(),
        outcome: Outcome::Completed {
            message: "ready".into(),
            outputs: Map::from([("text".into(), serde_json::json!("copy"))]),
        },
        diagnostics: Diagnostics {
            reuse: Some(Reuse {
                reason,
                decision: Some(decision),
            }),
            program_start: start,
            group_stopped: start.map(|_| true),
            ..Default::default()
        },
    };
    let requests = [
        ("Pause", Event::Pause),
        ("Resume", Event::Resume),
        ("Stop", Event::Stop),
        ("Cancel", Event::Cancel),
        (
            "Copy",
            finish(
                ReuseDecision::Reused {
                    run_id: "previous".into(),
                    attempt_id: "1:read/2/extract:1".into(),
                },
                ReuseReason::Matched,
                None,
            ),
        ),
        ("Admit", admit),
        (
            "Reconcile",
            Event::Reconciled {
                attempt_id: attempt.clone(),
                outcome: Outcome::Unknown {
                    message: "late start evidence".into(),
                },
                diagnostics: Diagnostics {
                    reuse: Some(Reuse {
                        reason: ReuseReason::NoMatch,
                        decision: Some(ReuseDecision::Executed),
                    }),
                    program_start: Some(ProgramStart::Confirmed),
                    group_stopped: Some(true),
                    ..Default::default()
                },
            },
        ),
        (
            "Finish",
            finish(
                ReuseDecision::Executed,
                ReuseReason::NoMatch,
                Some(ProgramStart::Confirmed),
            ),
        ),
    ];
    let mut examples = Examples {
        required: vec![
            (&["Copy"], Recorded),
            (&["Admit", "Finish"], Recorded),
            (&["Pause", "Copy"], Rejected),
            (&["Pause", "Resume", "Copy"], Recorded),
            (&["Stop", "Resume", "Copy"], Rejected),
            (&["Cancel", "Copy"], Rejected),
            (&["Copy", "Copy"], Rejected),
            (&["Copy", "Admit"], Rejected),
            (&["Copy", "Reconcile"], Rejected),
            (&["Admit", "Copy"], Rejected),
            (&["Admit", "Finish", "Copy"], Rejected),
        ],
        report: &["Copy"],
        saved: None,
    };
    explore(
        root,
        run,
        4,
        |_| {
            (
                requests.len(),
                requests
                    .iter()
                    .map(|(label, e)| (label.to_string(), e.clone()))
                    .collect(),
            )
        },
        |path, _, _, effect, branch| {
            examples.observe(path, effect, branch)?;
            if effect != Recorded {
                return Ok(());
            }
            let mut copies = 0;
            let mut admissions = 0;
            let mut starts_seen = 0;
            let mut deliveries = 0;
            for r in &branch.history {
                match &r.event {
                    Event::Admit { .. } => admissions += 1,
                    Event::Finished { diagnostics, .. } if diagnostics.transferred() => copies += 1,
                    Event::Finished { diagnostics, .. } | Event::Reconciled { diagnostics, .. }
                        if diagnostics.program_start == Some(ProgramStart::Confirmed) =>
                    {
                        starts_seen = 1
                    }
                    _ => (),
                }
                deliveries += starts(r).filter(|a| a.node_id == "read/0/verify").count();
            }
            let a = branch.attempt(&attempt)?;
            let decision = a.reuse().and_then(|r| r.decision.as_ref());
            if copies + admissions > 1
                || starts_seen > admissions
                || a.result
                    .is_some_and(|r| r.diagnostics.program_start == Some(ProgramStart::Confirmed))
                    != (starts_seen == 1)
                || deliveries > 1
                || matches!(decision, Some(ReuseDecision::Executed)) != (starts_seen == 1)
                || matches!(decision, Some(ReuseDecision::Reused { .. })) != (copies == 1)
                || (path == ["Copy"] || path == ["Admit", "Finish"]) && deliveries != 1
            {
                return Err("INV-029: inconsistent transfer, start or delivery".into());
            }
            Ok(())
        },
    )?;
    examples.finish(run).map(|_| ())
}

fn dynamic(run: &str) -> Result<(), Message> {
    use Effect::{Recorded, Rejected};
    let initial = Session::new(crate::simulation::agents::dynamic_list_plan(2)?);
    let root = begin(&initial, run)?;
    let search = original(&root, "search")?.clone();
    if root.history[0].actions.len() != 1
        || root.plan.nodes["read"]
            .foreach
            .as_ref()
            .unwrap()
            .members
            .is_some()
    {
        return Err("dynamic foreach: expected only search before list arrives".into());
    }
    let admit_search = Event::Admit {
        attempt_id: search.attempt_id.clone(),
        site: crate::simulation::site(&root.plan, &search),
    };
    let (effect, root) = probe(&root, run, &admit_search)?;
    if effect != Recorded {
        return Err("dynamic foreach: expected Admit(search)".into());
    }
    let search_done = Event::Finished {
        attempt_id: search.attempt_id.clone(),
        outcome: Outcome::Completed {
            message: "found".into(),
            outputs: Map::from([("documents".into(), serde_json::json!([10, 20]))]),
        },
        diagnostics: Diagnostics {
            program_start: Some(ProgramStart::Confirmed),
            group_stopped: Some(true),
            exit_code: Some(0),
            ..Default::default()
        },
    };
    let mut examples = Examples {
        required: vec![
            (
                &["Finished(search)", "Admit(read/0)", "Admit(read/1)"],
                Recorded,
            ),
            (
                &["Finished(search)", "Admit(read/1)", "Admit(read/0)"],
                Recorded,
            ),
            (&["Finished(search)", "Finished(search)"], Rejected),
            (&["Finished(search)", "Cancel", "Admit(read/0)"], Rejected),
            (&["Cancel", "Finished(search)"], Recorded),
            (&["Stop", "Finished(search)"], Recorded),
            (
                &["Finished(search)", "Stop", "Resume", "Admit(read/0)"],
                Rejected,
            ),
            (&["Finished(search)", "Pause", "Admit(read/0)"], Rejected),
            (
                &[
                    "Finished(search)",
                    "Pause",
                    "Resume",
                    "Admit(read/0)",
                    "Admit(read/1)",
                ],
                Recorded,
            ),
            (
                &[
                    "Pause",
                    "Finished(search)",
                    "Resume",
                    "Wake",
                    "Admit(read/0)",
                    "Admit(read/1)",
                ],
                Recorded,
            ),
        ],
        report: &["Finished(search)", "Admit(read/0)", "Admit(read/1)"],
        saved: None,
    };
    explore(
        root,
        run,
        DEPTH,
        |s| {
            let mut probes = vec![
                ("Pause".into(), Event::Pause),
                ("Resume".into(), Event::Resume),
                ("Stop".into(), Event::Stop),
                ("Cancel".into(), Event::Cancel),
                ("Wake".into(), Event::Wake),
                ("Finished(search)".into(), search_done.clone()),
            ];
            for node in ["read/0", "read/1"] {
                if let Some(a) = s
                    .history
                    .iter()
                    .flat_map(starts)
                    .find(|a| a.node_id == node)
                {
                    probes.push((
                        format!("Admit({node})"),
                        Event::Admit {
                            attempt_id: a.attempt_id.clone(),
                            site: crate::simulation::site(&s.plan, a),
                        },
                    ));
                }
            }
            (probes.len(), probes)
        },
        |path, _, _, effect, branch| {
            examples.observe(path, effect, branch)?;
            if effect != Recorded {
                return Ok(());
            }
            let (last, prior) = branch.history.split_last().unwrap();
            let cancelled = branch.history.iter().position(|r| r.event == Event::Cancel);
            let stopped_mode = branch
                .history
                .iter()
                .rev()
                .find(|r| {
                    matches!(
                        r.event,
                        Event::Pause | Event::Stop | Event::Resume | Event::Cancel
                    )
                })
                .is_some_and(|r| !matches!(r.event, Event::Resume));
            if let Event::Admit { attempt_id, .. } = &last.event {
                let reserved = prior
                    .iter()
                    .position(|r| starts(r).any(|a| &a.attempt_id == attempt_id));
                let revoked = reserved.is_none_or(|at| {
                    prior[at + 1..]
                        .iter()
                        .any(|r| matches!(r.event, Event::Stop | Event::Cancel))
                });
                let already = prior.iter().any(
                    |r| matches!(&r.event, Event::Admit { attempt_id: id, .. } if id == attempt_id),
                );
                if cancelled.is_some() || stopped_mode || revoked || already {
                    return Err(
                        format!("dynamic foreach: forbidden admission of {attempt_id}").into(),
                    );
                }
            }
            let mut count0 = 0usize;
            let mut count1 = 0usize;
            let mut search_accepted = false;
            let search_revoked = branch
                .history
                .iter()
                .position(|r| matches!(r.event, Event::Stop | Event::Cancel));
            for (index, record) in branch.history.iter().enumerate() {
                if record.event == search_done && search_revoked.is_none_or(|stop| index < stop) {
                    search_accepted = true;
                }
                let r0 = starts(record).filter(|a| a.node_id == "read/0").count();
                let r1 = starts(record).filter(|a| a.node_id == "read/1").count();
                if r0 != r1 || (r0 > 0 && !search_accepted) {
                    return Err("dynamic foreach: partial or premature composition".into());
                }
                if starts(record).any(|a| a.node_id == "C") {
                    return Err("dynamic foreach: premature C".into());
                }
                count0 += r0;
                count1 += r1;
            }
            if count0 > 1 || count1 > 1 {
                return Err("dynamic foreach: repeated composition".into());
            }
            let expected = if count0 == 1 {
                Some(vec!["read/0".into(), "read/1".into()])
            } else {
                None
            };
            if branch.plan.nodes["read"].foreach.as_ref().unwrap().members != expected {
                return Err("dynamic foreach: inconsistent group members".into());
            }
            Ok(())
        },
    )?;
    examples.finish(run).map(|_| ())
}

fn switch_admission(run: &str) -> Result<(), Message> {
    use crate::simulation::{site, stopped, switch_to};
    let plan = super::agent_plan()?;
    let root = begin(&Session::new(plan), run)?;
    let place = site(&root.plan, original(&root, "one")?);
    let mut seen = [false; 4];
    explore(
        root,
        run,
        4,
        |s| {
            let mut events = vec![
                ("switch".into(), switch_to(s, "one", "claude")),
                ("pause".into(), Event::Pause),
                ("stop".into(), Event::Stop),
                ("resume".into(), Event::Resume),
                ("wake".into(), Event::Wake),
            ];
            for n in 1..=2 {
                let attempt_id = format!("1:one:{n}");
                events.push((
                    format!("admit{n}"),
                    Event::Admit {
                        attempt_id: attempt_id.clone(),
                        site: place.clone(),
                    },
                ));
                events.push((
                    format!("finish{n}"),
                    Event::Finished {
                        attempt_id,
                        outcome: crate::simulation::queue::ok(),
                        diagnostics: stopped(),
                    },
                ));
            }
            (9, events)
        },
        |path, _, _, effect, s| {
            let mut current = "codex";
            let mut admitted = None;
            let mut accepted = false;
            let mut stopped = false;
            for r in &s.history {
                match &r.event {
                    Event::Switch { .. } => current = "claude",
                    Event::Stop => stopped = true,
                    Event::Admit { attempt_id, .. } => {
                        let a = s
                            .history
                            .iter()
                            .flat_map(starts)
                            .find(|a| &a.attempt_id == attempt_id)
                            .ok_or("missing dispatch")?;
                        if a.assignment.provider() != Some(current)
                            || admitted.replace(attempt_id).is_some()
                            || stopped
                        {
                            return Err("INV-003: admission for a superseded assignment".into());
                        }
                    }
                    _ => {}
                }
                if matches!(r.changes.get("one"), Some(Status::Succeeded { .. })) {
                    if accepted
                        || stopped
                        || !matches!(&r.event,Event::Finished {attempt_id,..} if Some(attempt_id)==admitted)
                    {
                        return Err("INV-005: duplicate or unadmitted success".into());
                    }
                    accepted = true;
                }
            }
            seen[0] |= path == ["admit1", "switch", "finish1"] && accepted;
            seen[1] |= path == ["switch", "wake", "admit2", "finish2"] && accepted;
            seen[2] |= path == ["switch", "admit1"] && effect == Effect::Rejected;
            seen[3] |= path == ["admit1", "switch", "stop", "finish1"]
                && effect == Effect::Recorded
                && !accepted;
            Ok(())
        },
    )?;
    if seen != [true; 4] {
        return Err(format!("missing switched admission witness {seen:?}").into());
    }
    Ok(())
}
