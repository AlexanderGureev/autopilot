use serde_json::{Value, json};

use super::{Memory, Storage};
use crate::app::{
    Catalog, Edit, Event, Map, Names, Plan, Session, Target, queue::Add, sources::Inventory,
};

const PROJECT: &str = include_str!("../../examples/development/autopilot.toml");
const HEAVY: &str = include_str!("../../examples/development/workflows/implement-heavy.toml");

fn workflows() -> Map<String> {
    Map::from([
        ("implement-heavy".into(), HEAVY.into()),
        (
            "audit".into(),
            include_str!("../../examples/development/workflows/audit.toml").into(),
        ),
        (
            "report".into(),
            include_str!("../../examples/development/workflows/report.toml").into(),
        ),
    ])
}

fn inventory() -> Inventory {
    let mut files = Map::new();
    for (id, name) in [
        ("009a", "equipment"),
        ("010", "inventory"),
        ("012", "report-log"),
        ("abcd0001", "first"),
        ("abcd0002", "last"),
        ("031", "manual"),
        ("032", "draft"),
        ("033", "blocked"),
        ("034", "dup"),
        ("035", "dirty"),
    ] {
        let mut text = format!("# {id}. {name}\n");
        match id {
            "012" => text.push_str("## Зависимости\n- 009a: A\n- 010: B"),
            "033" => text.push_str("## Открытые вопросы\n"),
            _ => {}
        }
        files.insert(format!("spec/actual/{id}-{name}.md"), text);
    }
    files.insert(
        "spec/actual/031-manual-log.md".into(),
        "# 031. manual: лог\nСостояние — в работе".into(),
    );
    files.insert("spec/actual/034-other.md".into(), "# 034. other".into());
    files.insert("spec/actual/032-draft.md".into(), "draft".into());
    files.insert(
        "spec/actual/036-one-log.md".into(),
        "# 036. one: лог\nСостояние — в работе".into(),
    );
    for (id, state) in [
        ("001", "выполнена"),
        ("002", "отложена"),
        ("003", "отклонена"),
    ] {
        files.insert(format!("spec/archive/{id}-x.md"), format!("# {id}. x"));
        files.insert(
            format!("spec/archive/{id}-x-log.md"),
            format!("# {id}. x: лог\nСостояние — {state}"),
        );
    }
    specs::Inventory::read(
        "spec/actual",
        &files,
        &Names::from(["spec/actual/035-dirty.md".into()]),
    )
    .records("initial")
}

pub(super) fn ensure(cond: bool, message: &str) -> Result<(), String> {
    if !cond {
        return Err(message.into());
    }
    Ok(())
}

fn empty(c: &Catalog) -> Session {
    Session::new(Plan::empty(
        "/virtual".into(),
        Some(Target {
            base: "initial".into(),
            repository: "repo".into(),
            repository_id: "virtual".into(),
            branch: "refs/heads/main".into(),
        }),
        c,
    ))
}

fn add(keys: &[&str]) -> Add {
    Add {
        keys: keys.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    }
}

pub(super) fn change(s: &mut Session, c: &Catalog, edit: Edit) -> Result<(), String> {
    let next = s.plan.propose(&s.state, c, edit)?;
    s.revise(
        &mut Memory::snapshot(s).journal(),
        "run",
        next,
        0,
        || Ok(()),
    )
    .map_err(String::from)
}

pub(super) fn select(s: &mut Session, c: &Catalog, a: Add) -> Result<(), String> {
    change(s, c, s.select(c, &inventory(), a)?)
}

fn composition(c: &Catalog) -> Result<Session, String> {
    let mut s = empty(c);
    let items = inventory();
    for (key, id) in [
        ("010", "010"),
        ("009", "009a"),
        ("report-log", "012"),
        ("spec/actual/010-inventory.md", "010"),
    ] {
        ensure(items.find(key)? == id, "selection")?;
    }
    ensure(
        items.find("abcd").is_err() && items.accepted.len() == 1,
        "ambiguous or archive",
    )?;
    select(
        &mut s,
        c,
        Add {
            all: true,
            ..Default::default()
        },
    )?;
    ensure(
        s.plan
            .queue
            .as_ref()
            .unwrap()
            .jobs
            .iter()
            .filter_map(|j| j.source.as_ref().map(|s| s.key.as_str()))
            .eq(["009a", "010", "012", "abcd0001", "abcd0002"]),
        "--all inventory",
    )?;

    let mut s = empty(c);
    select(
        &mut s,
        c,
        Add {
            workflow: Some("implement-heavy".into()),
            ..add(&["010"])
        },
    )?;
    let view = s.summary("run", false, 0);
    let order = view["waitOrder"].as_array().unwrap();
    let position = |id: &str| order.iter().position(|n| n == id).unwrap();
    let needs = view["waits"]["J1/verify"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["nodeId"].as_str())
        .collect::<Vec<_>>();
    ensure(
        view["counts"]["jobs"] == 1
            && view["counts"]["nodes"].as_u64().unwrap() > 1
            && position("J1/@base") < position("J1/impl")
            && position("J1/impl") < position("J1/architecture")
            && position("J1/performance") < position("J1/verify")
            && position("J1/deliver") < position("@cleanup/J1")
            && needs == ["J1/architecture", "J1/performance"],
        &format!("queue waits {order:?}, {needs:?}"),
    )?;

    let before = s.history.clone();
    ensure(
        select(&mut s, c, add(&["012"])).is_err()
            && select(&mut s, c, add(&["009a", "031"])).is_err()
            && s.history == before,
        "atomic refusal",
    )?;
    let closure = || Add {
        with_deps: true,
        ..add(&["012"])
    };
    ensure(
        select(&mut s, c, closure()).is_err() && s.history == before,
        "implicit switch of predecessor",
    )?;
    select(
        &mut s,
        c,
        Add {
            workflow: Some("implement-heavy".into()),
            ..closure()
        },
    )?;
    select(
        &mut s,
        c,
        Add {
            workflow: Some("implement-heavy".into()),
            ..add(&["012"])
        },
    )?;
    let q = s.plan.queue.as_ref().unwrap();
    ensure(
        q.jobs.len() == 3
            && q.jobs[0].workflow == "implement-heavy"
            && q.order == ["J1", "J3", "J2"],
        "dependency order",
    )?;
    for abandon in [false, true] {
        ensure(
            change(
                &mut s,
                c,
                Edit::Remove {
                    key: "J1".into(),
                    abandon,
                },
            )
            .is_err(),
            "dependency removed",
        )?;
    }
    change(
        &mut s,
        c,
        Edit::Move {
            key: "J3".into(),
            before: None,
        },
    )?;
    ensure(s.plan.queue.as_ref().unwrap().order[0] == "J3", "move")?;
    ensure(
        select(
            &mut s,
            c,
            Add {
                replace: true,
                after: Names::from(["J2".into()]),
                ..add(&["010"])
            },
        )
        .is_err(),
        "cycle",
    )?;
    ensure(
        select(
            &mut s,
            c,
            Add {
                workflow: Some("implement".into()),
                ..add(&["010"])
            },
        )
        .is_err(),
        "implicit change",
    )?;
    let before = s.plan.clone();
    ensure(
        select(
            &mut s,
            c,
            Add {
                replace: true,
                workflow: Some("implement".into()),
                ..add(&["010"])
            },
        )
        .is_err()
            && s.plan == before,
        "incompatible replacement reached consumer",
    )?;
    let report = || Add {
        workflow: Some("report".into()),
        input: vec!["topic=architecture".into()],
        ..Default::default()
    };
    ensure(
        select(
            &mut s,
            c,
            Add {
                input: vec![],
                ..report()
            },
        )
        .is_err()
            && select(
                &mut s,
                c,
                Add {
                    after: Names::from(["J999".into()]),
                    ..report()
                },
            )
            .is_err(),
        "bad standalone job",
    )?;
    select(&mut s, c, report())?;
    select(&mut s, c, report())?;
    select(
        &mut s,
        c,
        Add {
            after: Names::from(["J1".into(), "J3".into()]),
            ..report()
        },
    )?;
    ensure(
        s.plan.nodes["J4/@base"].needs.is_empty()
            && s.plan.nodes["J5/@base"].needs.is_empty()
            && s.plan.nodes["J6/@base"].needs
                == Names::from(
                    [
                        "J1",
                        "J3",
                        "J1/architecture",
                        "J3/architecture",
                        "J1/performance",
                        "J3/performance",
                    ]
                    .map(String::from),
                )
            && s.plan.inputs["J4/topic"] == s.plan.inputs["J5/topic"],
        "report waits",
    )?;
    s.replay()?;
    Ok(s)
}

pub(super) fn run(name: &str, seed: u64) -> Result<Value, String> {
    let c = Catalog::read(PROJECT, &workflows())?;
    if name != "queue" {
        let s = match name {
            "queue-notifications" => notifications(seed)?,
            "queue-control" => control(&c, seed)?,
            "queue-editions" => nested_editions(seed)?,
            "queue-review" => reviews(seed)?,
            "queue-audit" => barriers(seed)?,
            _ => candidates(seed)?,
        };
        let mut report = s.report();
        report["scenario"] = json!(name);
        report["seed"] = json!(seed);
        return Ok(report);
    }
    for name in ["base", "cleanup"] {
        let mut files = workflows();
        files.insert(name.into(), files["report"].clone());
        let catalog = Catalog::read(PROJECT, &files)?;
        let mut job = begin(
            &catalog,
            Add {
                workflow: Some(name.into()),
                input: vec!["topic=topic".into()],
                ..Default::default()
            },
        )?;
        settle(&mut job, seed)?;
        ensure(job.exit_code() == 0, "reserved job")?;
    }
    artifact()?;
    invalid_graphs()?;
    acceptance(&c)?;
    direct_delivery(seed)?;
    project_check(seed)?;
    owner_criteria(&c, seed)?;
    edits(&c)?;
    editions(&c)?;
    questions(&c, seed)?;
    let mut s = composition(&c)?;
    s.apply(
        &mut Memory::snapshot(&s).journal(),
        "run",
        Event::Begin {
            run_id: "run".into(),
        },
        seed,
    )?;
    ensure(s.state.running().count() == 2, "parallel checkout")?;
    s.replay()?;
    let mut report = s.report();
    report["scenario"] = json!(name);
    report["seed"] = json!(seed);
    Ok(report)
}

use crate::app::{Action, Answer, Diagnostics, Fact, Intent, Outcome, Phase, Status, Turn, specs};
use Phase::*;

pub(super) fn ok() -> Outcome {
    Outcome::Completed {
        message: "ok".into(),
        outputs: Map::new(),
    }
}
pub(super) fn out(port: &str, value: Value) -> Outcome {
    Outcome::Completed {
        message: format!("result {port}"),
        outputs: Map::from([(port.into(), value)]),
    }
}
fn fact(fact: Fact) -> Outcome {
    Outcome::Fact { fact }
}
pub(super) fn failed() -> Outcome {
    Outcome::Failed {
        message: "exit 1".into(),
    }
}

fn begin(c: &Catalog, a: Add) -> Result<Session, String> {
    let mut s = empty(c);
    select(&mut s, c, a)?;
    send(
        &mut s,
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    Ok(s)
}

pub(super) fn send(s: &mut Session, event: Event) -> Result<(), String> {
    at(s, 1, event)
}

fn at(s: &mut Session, time: u64, event: Event) -> Result<(), String> {
    let mut db = Memory::snapshot(s);
    s.apply(&mut db.journal(), "run", event, time)?;
    while !s.state.paused()
        && let Some(a) = s.state.reservation()
    {
        let attempt_id = a.attempt_id.clone();
        let site = super::site(&s.plan, a);
        s.apply(
            &mut db.journal(),
            "run",
            Event::Admit { attempt_id, site },
            time,
        )?;
    }
    Ok(())
}

fn answer(s: &mut Session, reply: Answer) -> Result<(), String> {
    let request_id = s
        .state
        .requests()
        .keys()
        .next()
        .ok_or("missing question")?
        .clone();
    send(
        s,
        Event::Answer {
            request_id,
            answer: reply,
        },
    )?;
    send(s, Event::Wake)
}

fn restart(s: &mut Session) -> Result<(), String> {
    *s = Session::restore(s.plan.clone(), s.history.clone())?;
    send(s, Event::Resume)?;
    send(s, Event::Wake)
}

fn actions(s: &Session, p: Phase) -> Vec<&Action> {
    s.history
        .iter()
        .flat_map(|r| &r.actions)
        .filter_map(|i| match i {
            Intent::Start(a) if a.work.as_ref().is_some_and(|w| w.phase == p) => Some(a.as_ref()),
            _ => None,
        })
        .collect()
}

fn automatic(s: &Session, a: &Action) -> Outcome {
    let w = a.work.as_ref().unwrap();
    let job = s.plan.job(&a.node_id);
    let deliveries = actions(s, FastForward);
    let base = deliveries
        .last()
        .map_or("initial", |a| &a.work.as_ref().unwrap().candidate);
    match w.phase {
        Checkout => out(
            "base",
            json!(if w.base.is_empty() { base } else { &w.base }),
        ),
        Capture => out(
            "tree",
            json!(format!("T{job}-{}", actions(s, Capture).len())),
        ),
        Commit => out(
            "commit",
            json!(format!("S{job}-{}", actions(s, Commit).len())),
        ),
        Compare => fact(Fact::Comparison {
            target: base.into(),
            integrated: false,
            reusable: false,
        }),
        Integrate if w.base == w.target => out("commit", json!(w.source)),
        Integrate => fact(Fact::ReadyToSeal),
        Seal => out("commit", json!(format!("C{}", actions(s, Seal).len()))),
        Execute if s.plan.nodes[&a.node_id].check => out("accepted", json!(true)),
        _ => ok(),
    }
}

fn finish(s: &mut Session, a: &Action, outcome: Outcome) -> Result<(), String> {
    let phase = a.work.as_ref().unwrap().phase;
    if phase == Integrate
        && let Outcome::Completed { outputs, .. } = &outcome
    {
        ensure(
            outputs.keys().eq(a.assignment.outputs.keys()),
            "Integrate response violates its contract",
        )?;
    }
    let mut diagnostics = Diagnostics {
        workspace: Some(format!("/virtual/{}", a.work.as_ref().unwrap().slot)),
        ..super::stopped()
    };
    if matches!(phase, Author | Resolve | Execute) {
        diagnostics.session = Some(
            a.session
                .clone()
                .unwrap_or_else(|| format!("session-{}", a.attempt_id)),
        );
    }
    if let Outcome::Completed { outputs, .. } = &outcome
        && outputs.contains_key("attachment")
    {
        diagnostics
            .artifacts
            .insert("attachment".into(), "digest".into());
    }
    if matches!(outcome, Outcome::Failed { .. }) {
        diagnostics.exit_code = Some(1);
        diagnostics.stdout = "stdout diagnostic".into();
        diagnostics.stderr = "stderr diagnostic".into();
    }
    send(
        s,
        Event::Finished {
            attempt_id: a.attempt_id.clone(),
            outcome,
            diagnostics,
        },
    )
}

fn drive(
    s: &mut Session,
    seed: u64,
    mut respond: impl FnMut(&Session, &Action, Phase) -> Option<Outcome>,
) -> Result<(), String> {
    for i in 0..240 {
        let mut live = s
            .state
            .nodes()
            .filter_map(|(id, status)| matches!(status, Status::Running { .. }).then_some(id))
            .collect::<Vec<_>>();
        if live.is_empty() {
            return Ok(());
        }
        ensure(
            live.len() <= s.plan.execution.max_parallel,
            "shared capacity",
        )?;
        if (seed + i) % 2 == 1 {
            live.reverse()
        }
        let a = s.state.latest(live[0]).unwrap().clone();
        let phase = a.work.as_ref().unwrap().phase;
        let Some(outcome) = respond(s, &a, phase) else {
            return Ok(());
        };
        finish(s, &a, outcome)?;
    }
    Err("queue failed to settle".into())
}

fn settle(s: &mut Session, seed: u64) -> Result<(), String> {
    drive(s, seed, |s, a, _| Some(automatic(s, a)))
}

fn direct_delivery(seed: u64) -> Result<(), String> {
    let project = include_str!("../../examples/implement/autopilot.toml")
        .replace("autoMerge = false", "autoMerge = true");
    let catalog = Catalog::read(&project, &Map::new())?;
    let mut s = begin(&catalog, add(&["010"]))?;
    settle(&mut s, seed)?;
    s.replay()?;

    let issued = s
        .history
        .iter()
        .flat_map(|r| &r.actions)
        .filter(|action| matches!(action, Intent::Start(_)))
        .count();
    let counts = &s.summary("run", false, s.time())["counts"];
    ensure(
        s.exit_code() == 0
            && counts["jobs"] == 1
            && counts["nodes"] == 7
            && issued == 13
            && counts["attempts"] == issued
            && counts["repairs"] == json!({})
            && counts["retries"] == json!({})
            && actions(&s, Author).len() == 1
            && actions(&s, Capture).len() == 1,
        &format!("direct delivery counts {counts}"),
    )?;

    let author = &actions(&s, Author)[0].attempt_id;
    let capture = &actions(&s, Capture)[0].attempt_id;
    let detail = s.inspect("J1", "run", false)?;
    let step = &detail["nodes"]["J1/impl"];
    let first = s.inspect_attempt(&s.attempt(author)?, "run", false, s.time());
    let next = s.inspect_attempt(&s.attempt(capture)?, "run", false, s.time());

    ensure(
        step["attemptIds"] == json!([author, capture])
            && step["executor"]["kind"] == "git"
            && first["executor"]["kind"] == "agent"
            && first["phase"] == "author"
            && first["nextAttemptId"] == *capture
            && next["previousAttemptId"] == *author
            && next["phase"] == "capture"
            && next["executor"]["kind"] == "git"
            && next["reason"]
                .as_str()
                .unwrap()
                .contains("переход к следующей фазе")
            && next["outcome"]["outputs"]["tree"] == "TJ1-1",
        &format!("author and Git: {first}, {next}"),
    )
}

fn heavy() -> Add {
    Add {
        workflow: Some("implement-heavy".into()),
        ..add(&["010"])
    }
}

fn reviews(seed: u64) -> Result<Session, String> {
    let mut files = workflows();
    files.insert(
        "implement-heavy".into(),
        HEAVY
            .replace("maxRepairs = 1", "maxRepairs = 2")
            .replace("[[nodes]]", "[[nodes]]\ntimeout='10m'")
            .replace("timeout='10m'\nid = \"deliver\"", "id = \"deliver\""),
    );
    let c = Catalog::read(
        &PROJECT.replace("autoMerge = true", "autoMerge = false"),
        &files,
    )?;
    let mut invalid = begin(&c, heavy())?;
    drive(&mut invalid, seed, |s, a, p| {
        Some(if p == Author {
            out("tree", json!("invented"))
        } else {
            automatic(s, a)
        })
    })?;
    ensure(
        invalid.exit_code() == 1
            && actions(&invalid, Capture).is_empty()
            && actions(&invalid, Verify).is_empty(),
        "author supplied a Git tree",
    )?;

    let mut s = begin(&c, heavy())?;
    drive(&mut s, seed, |s, a, p| {
        Some(match p {
            Execute if s.plan.nodes[&a.node_id].check && actions(s, Capture).len() == 1 => {
                out("accepted", json!(false))
            }
            Verify if actions(s, Verify).len() == 1 => failed(),
            _ => automatic(s, a),
        })
    })?;
    s.replay()?;
    for attempt in s.attempts() {
        let a = attempt.action;
        let detail = s.inspect_attempt(&attempt, "run", false, s.time());
        let phase = a.work.as_ref().unwrap().phase;
        let expected = match phase {
            Prepare | Verify | Recheck => "command",
            Author | Execute => "agent",
            _ => "git",
        };
        ensure(
            detail["executor"]["kind"] == expected
                && if expected == "git" {
                    a.timeout_ms.is_none()
                } else {
                    a.timeout_ms == Some(600_000)
                        && detail["timeoutMs"] == 600_000
                        && s.plan.nodes[&a.node_id].timed_phases.contains(&phase)
                }
                && detail["requestedOutputs"] == json!(a.assignment.outputs)
                && detail["site"]["workspace"]
                    == json!(attempt.result.unwrap().diagnostics.workspace)
                && (expected == "agent" || a.session.is_none() && a.recovery.is_empty())
                && match phase {
                    Author | Verify | Prepare | AcceptCopy => a.assignment.outputs.is_empty(),
                    Capture => a.assignment.outputs.contains_key("tree"),
                    Execute if s.plan.nodes[&a.node_id].check => {
                        a.assignment.outputs.contains_key("accepted")
                    }
                    _ => true,
                },
            &format!(
                "{} {phase:?}: inspect and issued action disagree",
                a.attempt_id
            ),
        )?;
    }
    let authors = actions(&s, Author);
    let crate::app::Operation::Agent {
        task: crate::app::AgentTask::Instruction(task),
        ..
    } = &s.plan.definitions[&s.plan.nodes[&authors[0].node_id].uses].operation
    else {
        return Err("missing author instruction".into());
    };
    ensure(
        [
            "request.inputs.spec",
            "request.inputs.base",
            "request.workspace",
            "request.repair",
            "request.previousOutputs",
        ]
        .iter()
        .all(|part| task.contains(part))
            && !task.contains('$')
            && !task.contains("подагент")
            && !task.contains("Ревью")
            && authors[0].inputs["spec"].value == "spec/actual/010-inventory.md"
            && authors[0].inputs["base"].value == "initial",
        "author assignment",
    )?;
    ensure(
        authors.len() == 3
            && authors[1].session.is_some()
            && authors[1].session == authors[2].session,
        "repair session",
    )?;
    for (node, phase) in [("J1/impl", Author), ("J1/verify", Verify)] {
        let step = s.step(node);
        let selected = &step.attempts[step.preferred().ok_or("missing process")?];
        ensure(
            selected.action.attempt_id == actions(&s, phase).last().unwrap().attempt_id
                && matches!(
                    step.attempts.last().unwrap().source,
                    crate::app::steps::Source::Git
                ),
            "follow last process across Git phases",
        )?;
    }
    ensure(
        matches!(&authors[1].turn,Turn::Repair{repair,..} if repair.len()==2)
            && matches!(&authors[2].turn,Turn::Repair{repair,..} if repair[0].message.contains("stderr diagnostic")),
        "combined feedback and command diagnostics",
    )?;
    let reviewers: Vec<_> = actions(&s, Execute)
        .into_iter()
        .filter(|a| s.plan.nodes[&a.node_id].check)
        .collect();
    let commands = actions(&s, Verify);
    ensure(
        reviewers.len() == 6
            && commands.len() == 2
            && actions(&s, Commit).len() == 1
            && s.state.repairs()["J1/impl"] == 2,
        "versioned checks",
    )?;
    for (i, pair) in reviewers.as_chunks::<2>().0.iter().enumerate() {
        ensure(
            pair[0].inputs["subject"] == pair[1].inputs["subject"]
                && (i == 0 || pair[0].inputs["subject"] == commands[i - 1].inputs["subject"]),
            "one material",
        )?;
    }
    ensure(
        actions(&s, FastForward).is_empty() && s.state.requests().len() == 1,
        "missing approval",
    )?;
    answer(&mut s, Answer::Reject)?;
    ensure(actions(&s, FastForward).is_empty(), "reject")?;
    restart(&mut s)?;
    settle(&mut s, seed)?;
    answer(&mut s, Answer::Approve)?;
    drive(&mut s, seed, |s, a, p| match p {
        FastForward if actions(s, FastForward).len() == 1 => {
            Some(fact(Fact::Moved("new-target".into())))
        }
        Compare => Some(fact(Fact::Comparison {
            target: "new-target".into(),
            integrated: false,
            reusable: false,
        })),
        _ => Some(automatic(s, a)),
    })?;
    ensure(
        actions(&s, Execute)
            .iter()
            .filter(|a| a.node_id == "J1/audit")
            .count()
            == 2
            && s.state.requests().len() == 1,
        "new audit and approval",
    )?;
    answer(&mut s, Answer::Approve)?;
    send(&mut s, Event::Pause)?;
    settle(&mut s, seed)?;
    ensure(
        matches!(
            s.state.status("J1/deliver").unwrap(),
            Status::Succeeded { .. }
        ),
        "pause lost delivery",
    )?;
    ensure(
        change(
            &mut s,
            &c,
            Edit::Remove {
                key: "J1".into(),
                abandon: true,
            },
        )
        .is_err(),
        "removed accepted delivery while paused",
    )?;
    restart(&mut s)?;
    settle(&mut s, seed)?;
    ensure(s.closed() && s.exit_code() == 0, "heavy delivery")?;
    s.replay()?;
    Ok(s)
}

fn fixed_order(seed: u64) -> Result<(), String> {
    let project = PROJECT.replace("every = 4", "every = 2");
    let c = Catalog::read(&project, &workflows())?;
    let remove = |key: &str| Edit::Remove {
        key: key.into(),
        abandon: true,
    };
    for issued in [false, true] {
        let mut s = begin(&c, report("same"))?;
        drive(&mut s, seed, |s, a, p| {
            Some(if p == Execute {
                Outcome::Blocked {
                    message: "Hold".into(),
                }
            } else {
                automatic(s, a)
            })
        })?;
        ensure(s.state.requests().len() == 1, "expected blocked J1")?;
        select(
            &mut s,
            &c,
            Add {
                after: Names::from(["J1".into()]),
                ..add(&["010"])
            },
        )?;
        ensure(
            s.plan.queue.as_ref().unwrap().audits.is_empty(),
            "audit of partial group",
        )?;

        select(&mut s, &c, add(&["009a"]))?;
        if issued {
            send(&mut s, Event::Wake)?;
        }
        ensure(
            s.state.issued("J3") == issued && !s.state.issued("J2"),
            "unexpected checkout",
        )?;
        select(
            &mut s,
            &c,
            Add {
                after: Names::from(["J1".into()]),
                ..report("same")
            },
        )?;
        select(&mut s, &c, add(&["abcd0001", "abcd0002"]))?;
        let first = || Edit::Move {
            key: "J6".into(),
            before: None,
        };
        let preview = s.plan.propose(&s.state, &c, first())?;
        change(&mut s, &c, first())?;
        let q = s.plan.queue.as_ref().unwrap();
        ensure(
            s.plan == preview
                && q.jobs[0].job_id == "J6"
                && q.order == ["J2", "J3", "J5", "J6"]
                && q.audits["M1-1"].group == ["J2", "J3"],
            "priority moved delivery",
        )?;

        let invalid = || Add {
            replace: true,
            after: Names::from(["J5".into()]),
            ..add(&["010"])
        };
        let edit = s.select(&c, &inventory(), invalid())?;
        let cursor = s.history.len();
        ensure(
            s.plan.propose(&s.state, &c, edit).is_err()
                && select(&mut s, &c, invalid()).is_err()
                && s.history.len() == cursor,
            "inserted dependency before barrier",
        )?;
        select(
            &mut s,
            &c,
            Add {
                replace: true,
                ..add(&["010"])
            },
        )?;
        ensure(
            s.plan.queue.as_ref().unwrap().order == ["J2", "J3", "J5", "J6"],
            "replacement reordered group",
        )?;

        restart(&mut s)?;
        settle(&mut s, seed)?;
        ensure(
            !s.state.issued("J2")
                && s.state.latest("J3/impl").is_some()
                && actions(&s, FastForward).is_empty()
                && !s.state.issued("J6"),
            "preparation reordered integration",
        )?;
        answer(&mut s, Answer::Text("continue".into()))?;
        drive(&mut s, seed, |s, a, p| {
            Some(if p == Execute && a.job_id == "M1-1" {
                Outcome::Blocked {
                    message: "Audit".into(),
                }
            } else {
                automatic(s, a)
            })
        })?;
        let audit = s.state.latest("M1-1/audit").ok_or("missing first group")?;
        let head = &s
            .state
            .latest("J3/deliver")
            .unwrap()
            .work
            .as_ref()
            .unwrap()
            .candidate;
        ensure(
            audit.inputs["base"].value == "initial"
                && audit.inputs["commit"].value == *head
                && !s.state.issued("J5")
                && !s.state.issued("J6")
                && actions(&s, FastForward)
                    .iter()
                    .map(|a| a.job_id.as_str())
                    .eq(["J2", "J3"]),
            "wrong audit range or missing barrier",
        )?;
        ensure(
            change(&mut s, &c, remove("J2")).is_err(),
            "removed accepted delivery",
        )?;
        restart(&mut s)?;
        answer(&mut s, Answer::Text("approved".into()))?;
        settle(&mut s, seed)?;
        ensure(
            s.closed()
                && actions(&s, FastForward)
                    .iter()
                    .map(|a| a.job_id.as_str())
                    .eq(["J2", "J3", "J5", "J6"]),
            "recovery reordered deliveries",
        )?;
        s.replay()?;
    }

    let mut s = empty(&c);
    select(&mut s, &c, add(&["010"]))?;
    change(&mut s, &c, remove("J1"))?;
    select(&mut s, &c, add(&["010", "009a"]))?;
    send(
        &mut s,
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    drive(&mut s, seed, |s, a, p| {
        Some(if a.job_id == "J2" && p == Checkout {
            failed()
        } else {
            automatic(s, a)
        })
    })?;
    ensure(
        select(
            &mut s,
            &c,
            Add {
                replace: true,
                ..add(&["010"])
            },
        )
        .is_err(),
        "replaced failed checkout",
    )?;
    change(&mut s, &c, remove("J2"))?;
    let mut s = Session::restore(s.plan.clone(), s.history.clone())?;
    ensure(
        !s.closed()
            && select(&mut s, &c, add(&["010"])).is_err()
            && actions(&s, Checkout).iter().any(|a| a.job_id == "J2"),
        "removed key reimported or history lost",
    )
}

fn barriers(seed: u64) -> Result<Session, String> {
    fixed_order(seed)?;
    let c = Catalog::read(PROJECT, &workflows())?;
    for extra in [true, false] {
        let mut s = begin(&c, add(&["009a", "010", "012", "abcd0001"]))?;
        ensure(
            select(
                &mut s,
                &c,
                Add {
                    replace: true,
                    ..add(&["010"])
                },
            )
            .is_err(),
            "replaced in flight",
        )?;
        if extra {
            select(&mut s, &c, add(&["abcd0002"]))?;
            send(&mut s, Event::Wake)?;
        }
        drive(&mut s, seed, |s, a, p| {
            Some(if p == Execute && a.node_id.starts_with("M1-1/") {
                if extra {
                    Outcome::Blocked {
                        message: "critical".into(),
                    }
                } else {
                    failed()
                }
            } else {
                automatic(s, a)
            })
        })?;
        ensure(
            actions(&s, FastForward)
                .iter()
                .map(|a| s.plan.job(&a.node_id))
                .eq(["J1", "J2", "J3", "J4"]),
            "delivery order",
        )?;
        let events = actions(&s, Execute);
        let audit = events.first().ok_or("missing audit")?;
        ensure(
            events.len() == 1
                && audit.inputs["base"].value == "initial"
                && audit.inputs["commit"].value
                    == s.state
                        .latest("J4/deliver")
                        .unwrap()
                        .work
                        .as_ref()
                        .unwrap()
                        .candidate
                && !s.closed(),
            "audit head and terminal barrier",
        )?;
        if extra {
            let mut updated = inventory();
            updated.items.remove("010");
            updated.accepted.insert(
                "010".into(),
                crate::app::Archive {
                    text: "# 010. inventory\n".into(),
                    log: "proof".into(),
                },
            );
            let again = s.select(&c, &updated, add(&["010"]))?;
            ensure(
                s.plan.propose(&s.state, &c, again)? == s.plan,
                "duplicate after delivery during audit",
            )?;
            ensure(!s.state.issued("J5"), "early next group")?;
            let waits = s.summary("run", true, s.time());
            ensure(
                waits["waits"]["J5/@base"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|w| w["kind"] == "barrier"),
                "missing audit barrier",
            )?;
            change(
                &mut s,
                &c,
                Edit::Move {
                    key: "J5".into(),
                    before: None,
                },
            )?;
            send(&mut s, Event::Wake)?;
            ensure(!s.state.issued("J5"), "barrier bypass")?;
            answer(&mut s, Answer::Text("address it".into()))?;
            settle(&mut s, seed)?;
            ensure(
                s.closed() && actions(&s, FastForward).len() == 5,
                "post audit",
            )?;
        } else {
            send(&mut s, Event::Cancel)?;
            ensure(
                s.wait("run", false, false, 0, None).unwrap().0 == 4
                    && matches!(s.state.status("M1-1/audit").unwrap(), Status::Failed { .. }),
                "abandon lost audit",
            )?;
            s.replay()?;
            return Ok(s);
        }
    }
    unreachable!()
}

fn candidates(seed: u64) -> Result<Session, String> {
    let mut last = None;
    for mode in [
        "known",
        "already",
        "reject",
        "conflict",
        "manual",
        "exhaust",
        "defect",
        "install",
        "prepare",
        "question",
        "drift",
        "changed-author",
        "retry-command",
        "stopped",
    ] {
        let mut project = PROJECT.to_owned();
        if mode == "manual" {
            project = project.replace("[integration]\nresolve = \"project.resolve@1\"", "");
        }
        let c = Catalog::read(&project, &workflows())?;
        let mut s = begin(&c, add(&["010"]))?;
        drive(&mut s, seed, |s, a, p| {
            Some(match p {
                Compare if mode == "already" || mode == "known" => fact(Fact::Comparison {
                    target: if mode == "already" {
                        "accepted"
                    } else {
                        "initial"
                    }
                    .into(),
                    integrated: mode == "already",
                    reusable: mode == "known",
                }),
                Recheck if mode == "reject" && actions(s, Recheck).len() == 1 => failed(),
                Recheck
                    if mode == "exhaust"
                        || mode == "conflict" && actions(s, Recheck).len() == 1 =>
                {
                    failed()
                }
                Integrate
                    if matches!(
                        mode,
                        "conflict" | "manual" | "exhaust" | "question" | "retry-command"
                    ) =>
                {
                    fact(Fact::Conflict("file in integration workspace".into()))
                }
                Recheck if mode == "retry-command" => Outcome::Unknown {
                    message: "interrupted".into(),
                },
                Resolve if mode == "question" => Outcome::Blocked {
                    message: "resolve?".into(),
                },
                Capture if mode == "defect" && actions(s, Capture).len() == 1 => {
                    fact(Fact::Defect("missing evidence".into()))
                }
                Checkout if mode == "drift" => fact(Fact::Changed("spec changed".into())),
                Capture if mode == "changed-author" => fact(Fact::Changed("spec changed".into())),
                Author if mode == "changed-author" => Outcome::Completed {
                    message: "previous workflow diagnostic\nsecond line".into(),
                    outputs: Map::new(),
                },
                Prepare
                    if mode == "prepare"
                        || mode == "install" && a.node_id.ends_with("/candidate") =>
                {
                    failed()
                }
                FastForward if mode == "stopped" => return None,
                _ => automatic(s, a),
            })
        })?;
        if mode == "conflict" {
            ensure(
                actions(&s, Prepare)
                    .iter()
                    .filter(|a| a.node_id == "J1/candidate")
                    .count()
                    == 2
                    && actions(&s, PrepareResolve).len() == 1,
                "prepare before resolve",
            )?;
        }
        match mode {
            "known" | "already" => ensure(
                actions(&s, Recheck).is_empty() && s.exit_code() == 0,
                "reused or integrated",
            )?,
            "reject" | "defect" => ensure(
                actions(&s, Author).len() == 2
                    && actions(&s, Author)[1].session.is_some()
                    && s.exit_code() == 0,
                "return to author",
            )?,
            "manual" => {
                ensure(
                    actions(&s, Resolve).is_empty() && actions(&s, Seal).is_empty(),
                    "manual conflict bypass",
                )?;
                ensure(
                    s.state
                        .requests()
                        .values()
                        .next()
                        .unwrap()
                        .workspace
                        .contains("integration-"),
                    "wrong workspace",
                )?;
                answer(&mut s, Answer::Reject)?;
                restart(&mut s)?;
                ensure(s.state.requests().len() == 1, "manual recheck not renewed")?;
                answer(&mut s, Answer::Approve)?;
                drive(&mut s, seed, |_, _, _| {
                    Some(fact(Fact::Conflict("still conflicts".into())))
                })?;
                answer(&mut s, Answer::Approve)?;
                settle(&mut s, seed)?;
                ensure(
                    actions(&s, Recheck).len() == 1 && s.exit_code() == 0,
                    "manual recheck",
                )?;
            }
            "conflict" => ensure(
                actions(&s, Resolve).len() == 2
                    && actions(&s, Resolve)[1].session.is_some()
                    && actions(&s, Recheck)[0].work.as_ref().unwrap().candidate
                        != actions(&s, Recheck)[1].work.as_ref().unwrap().candidate
                    && s.exit_code() == 0,
                "C0 to C1",
            )?,
            "exhaust" => {
                restart(&mut s)?;
                ensure(
                    s.state.repairs()["J1/impl"] == 2
                        && s.state.requests().len() == 1
                        && actions(&s, FastForward).is_empty(),
                    "shared repair limit",
                )?;
            }
            "retry-command" => {
                let q = s.state.requests().values().next().ok_or("missing retry")?;
                ensure(
                    q.session.is_none()
                        && q.operation == "implementation.verify"
                        && q.message.contains("implementation.verify"),
                    "retry inherited resolver identity",
                )?;
            }
            "question" => {
                let key = actions(&s, Resolve)[0].attempt_id.clone();
                let a = s.inspect_attempt(&s.attempt(&key)?, "run", false, s.time());
                ensure(
                    a["phase"] == "resolve"
                        && a["operation"] == "project.resolve@1"
                        && a["executor"]["kind"] == "agent",
                    "wrong conflict executor",
                )?;
                answer(&mut s, Answer::Text("only integration".into()))?;
                settle(&mut s, seed)?;
                ensure(
                    actions(&s, Resolve)[1].session.is_some() && actions(&s, Author).len() == 1,
                    "resolve answer",
                )?;
            }
            "drift" | "changed-author" => {
                let prior = s.history.len();
                let replace = || Add {
                    replace: true,
                    ..add(&["010"])
                };
                ensure(
                    s.state.requests().is_empty()
                        && actions(&s, FastForward).is_empty()
                        && select(&mut s, &c, replace()).is_err()
                        && s.history.len() == prior,
                    "drift opened a replacement request",
                )?;
                if mode == "changed-author" {
                    let key = &actions(&s, Author)[0].attempt_id;
                    ensure(
                        s.logs("J1", 100, super::missing_output())?.iter().any(|l| {
                            l["attemptId"] == *key
                                && l["line"] == "previous workflow diagnostic\nsecond line"
                        }),
                        "lost author logs",
                    )?;
                }
                s = Session::restore(s.plan.clone(), s.history.clone())?;
                restart(&mut s)?;
                settle(&mut s, seed)?;
                ensure(
                    s.exit_code() == 0
                        && actions(&s, Author).len() == 1
                        && s.plan.queue.as_ref().unwrap().jobs[0].generation == 0,
                    "resume lost issued assignment",
                )?;
            }
            "stopped" => {
                send(&mut s, Event::Stop)?;
                settle(&mut s, seed)?;
                ensure(
                    matches!(
                        s.state.status("J1/deliver").unwrap(),
                        Status::Succeeded { .. }
                    ),
                    "stopped after grant",
                )?;
            }
            _ => ensure(
                s.state.repairs().is_empty()
                    && actions(&s, FastForward).is_empty()
                    && s.exit_code() == 1,
                "failed prepare",
            )?,
        }
        s.replay()?;
        last = Some(s)
    }
    Ok(last.unwrap())
}

fn invalid_graphs() -> Result<(), String> {
    let config = format!(
        "{PROJECT}\n[operations.'validate@1']\nkind='external'\nargv=['check']\ninputs.path={{type='string',maxLength=1}}"
    );
    let mut files = workflows();
    files.insert("implement-heavy".into(),HEAVY.replace("id = \"impl\"", "id='validate'\nuses='validate@1'\ninputs.path={from='input.spec'}\n[[nodes]]\nid='impl'\nafter=['validate']"));
    let checked = Catalog::read(&config, &files)?;
    let mut s = empty(&checked);
    let error = select(&mut s, &checked, heavy()).unwrap_err();
    ensure(
        error.contains("input.spec") && error.contains("maxLength") && s.history.is_empty(),
        "source value bypassed schema",
    )?;

    let mut variants=vec![
        HEAVY.replace("after = [\"audit\"]","after=['audit','side']").replace("[outputs]","[[nodes]]\nid='side'\nuses='project.report@1'\ninputs.topic={from='impl.tree'}\nafter=['architecture','performance']\n[outputs]"),
        HEAVY.replace("maxRepairs = 1", "maxRepairs = 3"),
        HEAVY.replace(
            "uses = \"verification@1\"",
            "uses = \"verification@1\"\nmaxRepairs=0",
        ),
        HEAVY.replace(
            "after = [\"architecture\", \"performance\"]",
            "after=['performance']",
        ),
        HEAVY.replace("after = [\"audit\"]", ""),
        HEAVY.replace(
            "inputs.spec = { from = \"input.spec\" }",
            "inputs.spec={value='literal'}",
        ),
        HEAVY.replace(
            "inputs.subject = { from = \"impl.tree\" }",
            "inputs.payload={from='impl.tree'}",
        ),
        HEAVY.replace(
            "inputs.subject = { from = \"impl.tree\" }",
            "inputs.subject={value='sha'}",
        ),
        HEAVY.replace(
            "inputs.source = { from = \"verify.commit\" }",
            "inputs.source={value='sha'}\nafter=['verify']",
        ),
        HEAVY.replace(
            "inputs.candidate = { from = \"candidate.commit\" }",
            "inputs.candidate={from='verify.commit'}",
        ),
        HEAVY.replace(
            "commit = { from = \"deliver.commit\" }",
            "commit={from='verify.commit'}",
        ),
        HEAVY.replace(
            "id = \"audit\"",
            "id='audit'\nwhen={from='candidate.commit',eq='fake'}",
        ),
        format!(
            "{HEAVY}\n[[nodes]]\nid='other'\nuses='git.deliver@1'\ninputs.candidate={{from='candidate.commit'}}"
        ),
        format!(
            "{HEAVY}\n[[nodes]]\nid='other'\nuses='implementation@1'\ninputs.spec={{from='input.spec'}}\ninputs.base={{from='input.base'}}"
        ),
    ];
    for graph in &mut variants {
        *graph = graph
            .replace("id = \"impl\"", "id='writer'")
            .replace("impl.tree", "writer.tree");
        let mut files = workflows();
        files.insert("implement-heavy".into(), graph.clone());
        if let Ok(c) = Catalog::read(PROJECT, &files) {
            ensure(
                select(&mut empty(&c), &c, heavy()).is_err(),
                &format!("invalid graph accepted {graph}"),
            )?;
        }
    }
    let mut files = workflows();
    let config = format!("{PROJECT}\n[operations.'sub@1']\nkind='workflow'\nworkflow='sub'");
    files.insert("sub".into(),"version=1\n[[nodes]]\nid='hidden'\nuses='implementation@1'\ninputs.spec={value='x'}\ninputs.base={value='abc'}".into());
    let hidden = "[[nodes]]\nid='nested'\nuses='sub@1'";
    files.insert("report".into(), format!("version=1\n{hidden}"));
    files.insert(
        "audit".into(),
        format!("{}\n{hidden}", workflows()["audit"]),
    );
    let c = Catalog::read(&config, &files)?;
    ensure(
        c.plan("/".into(), "report", &[]).is_err()
            && select(
                &mut empty(&c),
                &c,
                Add {
                    workflow: Some("report".into()),
                    ..Default::default()
                },
            )
            .is_err()
            && select(
                &mut empty(&c),
                &c,
                Add {
                    all: true,
                    ..Default::default()
                },
            )
            .is_err(),
        "nested authority",
    )?;
    for max in ["", "maxRepairs = 0", "maxRepairs = 2"] {
        let mut files = workflows();
        files.insert(
            "implement-heavy".into(),
            HEAVY.replace("maxRepairs = 1", max),
        );
        let c = Catalog::read(PROJECT, &files)?;
        let mut s = begin(&c, heavy())?;
        drive(&mut s, 42, |s, a, p| {
            Some(if p == Execute {
                out("accepted", json!(false))
            } else {
                automatic(s, a)
            })
        })?;
        ensure(
            actions(&s, Author).len() == if max.ends_with('2') { 3 } else { 1 }
                && actions(&s, Commit).is_empty()
                && s.exit_code() == 1,
            "review exhaustion",
        )?;
    }
    Ok(())
}

fn owner_criteria(c: &Catalog, seed: u64) -> Result<(), String> {
    let mut session = empty(c);
    let path = "spec/actual/010-task.md";
    let text = "# 010. task\n## Критерии готовности ##\n1. Проверить результат [ВлАДЕЛец] в окне";
    let source = Map::from([(path.into(), text.into())]);
    let items = specs::Inventory::read("spec/actual", &source, &Names::new());
    let edit = session.select(c, &items.records("initial"), add(&["010"]))?;
    change(&mut session, c, edit)?;
    send(
        &mut session,
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    settle(&mut session, seed)?;

    let (key, _) = session
        .state
        .requests()
        .first_key_value()
        .ok_or("owner decision missing")?;
    let first = session.show(key).unwrap();
    ensure(
        first["subject"] == "accept-criteria"
            && first["message"]
                .as_str()
                .unwrap()
                .contains("Проверить результат")
            && actions(&session, FastForward).is_empty(),
        "implicit owner acceptance",
    )?;
    answer(&mut session, Answer::Reject)?;
    restart(&mut session)?;
    ensure(
        actions(&session, FastForward).is_empty(),
        "rejection bypass",
    )?;
    settle(&mut session, seed)?;
    answer(&mut session, Answer::Approve)?;

    drive(&mut session, seed, |s, a, phase| {
        Some(match phase {
            CheckTarget if actions(s, CheckTarget).len() == 1 => {
                fact(Fact::Moved("advanced".into()))
            }
            Compare => fact(Fact::Comparison {
                target: "advanced".into(),
                integrated: false,
                reusable: false,
            }),
            _ => automatic(s, a),
        })
    })?;

    let key = session
        .state
        .requests()
        .keys()
        .next()
        .ok_or("missing renewed decision")?;
    ensure(
        session.show(key).unwrap()["revision"] != first["revision"]
            && actions(&session, FastForward).is_empty(),
        "stale owner approval",
    )?;
    restart(&mut session)?;
    answer(&mut session, Answer::Approve)?;
    settle(&mut session, seed)?;
    ensure(
        session.exit_code() == 0 && actions(&session, FastForward).len() == 1,
        "approved candidate not delivered",
    )
}

fn project_check(seed: u64) -> Result<(), String> {
    let files = Map::from([(
        "page".into(),
        include_str!("../../examples/page/workflows/page.toml").into(),
    )]);
    let c = Catalog::read(include_str!("../../examples/page/autopilot.toml"), &files)?;
    let start = || {
        let mut s = begin(&c, add(&["010"]))?;
        drive(&mut s, seed, |s, a, p| {
            (p != Execute).then(|| automatic(s, a))
        })?;
        ensure(
            actions(&s, Execute).len() == 1 && actions(&s, Verify).is_empty(),
            "check bypass",
        )?;
        Ok::<_, String>(s)
    };
    let reply = |s: &mut Session, code, raw: &str| {
        let action = actions(s, Execute).last().unwrap().attempt_id.clone();
        let event = crate::app::protocol::finished(
            action,
            true,
            Diagnostics {
                exit_code: Some(code),
                stdout: raw.into(),
                ..super::stopped()
            },
            None,
        );
        send(s, event)?;
        drive(s, seed, |s, a, p| (p != Execute).then(|| automatic(s, a)))
    };
    let yes = r#"{"status":"completed","message":"exit 1","outputs":{"accepted":true}}"#;
    let no = r#"{"status":"completed","message":"Отлично","outputs":{"accepted":false}}"#;
    for (code, raw) in [
        (1, yes),
        (
            0,
            r#"{"status":"completed","message":"OK","outputs":{"accepted":"true"}}"#,
        ),
        (0, r#"{"status":"completed","message":"OK"}"#),
        (0, r#"{"status":"approval","message":"OK"}"#),
        (0, "{}{}"),
    ] {
        let mut s = start()?;
        reply(&mut s, code, raw)?;
        ensure(
            s.exit_code() == 1
                && actions(&s, Author).len() == 1
                && actions(&s, Verify).is_empty()
                && actions(&s, FastForward).is_empty(),
            "invalid script result",
        )?;
    }

    let mut s = start()?;
    reply(&mut s, 0, r#"{"status":"blocked","message":"OK?"}"#)?;
    ensure(
        s.exit_code() == 3 && actions(&s, Verify).is_empty(),
        "script question",
    )?;
    answer(&mut s, Answer::Text("approve".into()))?;
    restart(&mut s)?;
    ensure(
        matches!(&actions(&s, Execute).last().unwrap().turn,Turn::Answer{answer,..} if answer=="approve"),
        "script continuation",
    )?;
    reply(&mut s, 0, no)?;
    let checks = actions(&s, Execute);
    let initial = &checks[0].inputs["subject"];
    let revised = &checks.last().unwrap().inputs["subject"];
    ensure(
        initial != revised
            && actions(&s, Verify).is_empty()
            && checks.last().unwrap().session.is_none()
            && matches!(&actions(&s,Author)[1].turn,Turn::Repair { previous_outputs, repair } if previous_outputs["tree"]==*initial && repair[0].message=="Отлично"),
        "rejected tree or lost feedback",
    )?;
    let copy = &actions(&s, Copy)
        .last()
        .ok_or("missing revised copy")?
        .attempt_id;
    let detail = s.inspect_attempt(&s.attempt(copy)?, "run", false, s.time());
    ensure(
        detail["reason"]
            .as_str()
            .unwrap()
            .contains("новая редакция входа"),
        "revision shown as phase",
    )?;

    let revision = revised.clone();
    let mut exhausted = Session::restore(s.plan.clone(), s.history.clone())?;
    reply(&mut s, 0, yes)?;
    ensure(
        actions(&s, Verify)[0].inputs["subject"] == revision
            && actions(&s, Recheck).len() == 1
            && actions(&s, FastForward).is_empty(),
        "unverified delivery",
    )?;
    answer(&mut s, Answer::Approve)?;
    settle(&mut s, seed)?;
    ensure(
        s.exit_code() == 0 && actions(&s, FastForward).len() == 1,
        "script approval",
    )?;

    let mut pending = start()?;
    let key = actions(&pending, Execute)[0].attempt_id.clone();
    let event = crate::app::protocol::finished(
        key.clone(),
        true,
        Diagnostics {
            stdout: no.into(),
            exit_code: Some(0),
            ..super::stopped()
        },
        None,
    );
    send(&mut pending, event)?;

    let read = |s: &Session| -> Result<_, String> {
        let a = s.attempt(&key)?;
        ensure(a.output_done(true), "subscription continued on Git")?;
        let mut output = crate::app::activity::Output::new(
            "run",
            &a,
            crate::app::activity::Range::Tail(0),
            super::missing_output().open,
        );
        Ok(output.tail(&a, true, 0))
    };
    ensure(
        !read(&pending)?.iter().any(|v| v["status"] == "rejected"),
        "premature verdict",
    )?;
    let git = actions(&pending, AcceptCopy)
        .last()
        .ok_or("no validation")?
        .to_owned()
        .clone();
    let result = automatic(&pending, &git);
    finish(&mut pending, &git, result)?;
    ensure(
        read(&pending)?.iter().any(|v| {
            v["attemptId"] == key
                && v["status"] == "rejected"
                && v["line"].as_str().unwrap().contains("exit 0")
                && v["line"].as_str().unwrap().contains("Отлично")
        }),
        "missing confirmed verdict",
    )?;

    let mut invalid = start()?;
    reply(
        &mut invalid,
        0,
        r#"{"status":"completed","message":"bad","outputs":{"accepted":false,"extra":1}}"#,
    )?;
    let rows = invalid.logs("J1/language", 1, super::missing_output())?;
    ensure(
        invalid.exit_code() == 1
            && rows
                .iter()
                .any(|v| v["line"].as_str().unwrap().contains("expected outputs"))
            && !rows
                .iter()
                .any(|v| v["line"].as_str().unwrap().contains("accepted=false")),
        "verdict before validation",
    )?;

    let rows = s.logs("J1", 1, super::missing_output())?;
    let git = rows
        .iter()
        .filter(|v| v["source"] == "git")
        .collect::<Vec<_>>();
    ensure(
        git.len() == 1
            && git[0]["attemptIds"]
                .as_array()
                .is_some_and(|ids| ids.len() > 3)
            && rows.iter().any(|v| {
                v["historical"] == true && v["line"].as_str().unwrap().contains("accepted=false")
            }),
        "Git notices or missing historical verdict",
    )?;

    reply(&mut exhausted, 0, no)?;
    let summary = exhausted.summary("run", false, exhausted.time());
    let reason = summary["reason"].as_str().unwrap_or_default();
    let check = actions(&exhausted, Execute)
        .last()
        .unwrap()
        .attempt_id
        .clone();
    let detail = exhausted.inspect("J1/language", "run", false)?;
    let logs = exhausted.logs("J1/language", 1, super::missing_output())?;
    ensure(
        logs.iter().any(|v| {
            v["attemptId"] == check && v["status"] == "rejected" && v["historical"] != true
        }),
        "current check in history",
    )?;
    ensure(
        reason.contains(&check) && detail["nodes"]["J1/language"]["problem"]["attemptId"] == check,
        &format!("expected check {check}, got {reason}"),
    )?;
    ensure(
        exhausted.exit_code() == 1
            && actions(&exhausted, Verify).is_empty()
            && actions(&exhausted, Author).len() == 2
            && reason.contains("maxRepairs=1")
            && reason.contains("Отлично")
            && reason.contains("J1/language"),
        &format!("missing rejection cause: {reason}"),
    )
}

fn acceptance(c: &Catalog) -> Result<(), String> {
    let mut s = begin(c, add(&["010"]))?;
    let q = s.plan.queue.as_ref().unwrap();
    let query = |files: &Map<String>| {
        specs::validate(
            q,
            "J1",
            files,
            &Names::new(),
            true,
            &Map::new(),
            &Map::new(),
        )
    };
    let item = &q.editions["J1"];
    let file = specs::archived(&item.path);
    let log = specs::log(&file);
    let proof = "# 010. inventory: лог\nСостояние — выполнена\n## Готовность\n| 1. Код | OK | smoke |\n| Общая проверка проекта | OK | verify |\n";
    let mut files = Map::from([(file.clone(), item.text.clone())]);
    ensure(query(&files).is_err(), "missing archive log")?;

    for evidence in [
        "Действия из примера не выполнялись",
        "Проверка не выполнена",
        "без запуска команд",
        "error",
        "exit 1",
        "«владелец одобрил»",
        "NOT OK &#124; SKIPPED",
    ] {
        let scenario = proof.replace("smoke", evidence).replace("verify", evidence);
        for review in [
            "",
            "## Ревью\nNo review\n",
            "## Ревью\nНе проведено\n## Ревью\nБез проверки\n",
        ] {
            files.insert(log.clone(), format!("{scenario}{review}"));
            query(&files)?;
        }
    }

    files.insert(
        log.clone(),
        format!("{proof}| 9. Дополнение | OK | result |\n"),
    );
    query(&files)?;
    for invalid in [
        proof.replace("выполнена", "отложена"),
        proof.replace("1. Код", "Код"),
        proof.replace("Общая проверка проекта", "Другое"),
        proof.replace("OK | verify", "OK |"),
        proof.replace("OK | smoke", "FAIL | smoke"),
        proof.replace("OK | smoke", "OWNER | smoke"),
        proof.replace("OK | verify", "OWNER | verify"),
        proof.replace("1. Код", "1. Проверить ввод | обработчик"),
        proof.replace("smoke", "  "),
        proof.replace("verify", " - "),
        format!("{proof}| 1. Дубль | OK | result |"),
        format!("{proof}| 2. Другой | OWNER | result |"),
        format!("{proof}| Общая проверка проекта | OK | result |"),
        format!("{proof}## Готовность\n"),
        format!("{proof}## Открытые вопросы\n"),
        format!("{proof}## Не сделано, риски, вопросы владельцу\n- нужно решение"),
    ] {
        files.insert(log.clone(), invalid);
        let reason = query(&files).expect_err("invalid readiness table");
        ensure(reason.contains(&log), &reason)?;
    }

    for (marker, rejected) in [
        ("«[ВЛАДЕЛЕЦ]»", true),
        ("владелец", false),
        ("[владелец проекта]", false),
    ] {
        let source = Map::from([(item.path.clone(), format!("{}\n{marker}", item.text))]);
        let inventory = specs::Inventory::read("spec/actual", &source, &Names::new());
        ensure(
            inventory.items["010"].problem.is_some() == rejected
                && inventory.items["010"].edition.owner_criteria.is_empty(),
            "owner marker scope",
        )?;
    }

    let pending = "## Не сделано, риски, вопросы владельцу";
    files.insert(
        log.clone(),
        format!("{proof}{pending}\n{pending}\n- вопрос"),
    );
    let missed_question = query(&files).is_ok();

    let mut split = q.clone();
    let source = format!("{}## Критерии готовности\n1. Код\n2. Сдача\n", item.text);
    split.editions.get_mut("J1").unwrap().text = source.clone();
    files.insert(
        file.clone(),
        source.replace(
            "2. Сдача",
            "## Решения\n- **да** (владелец, 2026-12-18) — формат\n2. Сдача",
        ),
    );
    files.insert(log.clone(), proof.into());
    let missed_criterion = specs::validate(
        &split,
        "J1",
        &files,
        &Names::new(),
        true,
        &Map::from([("Q1".into(), "да".into())]),
        &Map::new(),
    )
    .is_ok();
    ensure(
        !missed_question && !missed_criterion,
        &format!("missed question={missed_question}, criterion={missed_criterion}"),
    )?;
    files.insert(file.clone(), item.text.clone());

    let mut bypass: Vec<String> = vec![];
    files.insert(log.clone(), proof.into());
    let mut owner = q.clone();
    let edited = owner.editions.get_mut("J1").unwrap();
    edited
        .text
        .push_str("## Решения\n## Критерии готовности\n1. [владелец] Принять код\n");
    files.insert(file.clone(), edited.text.clone());
    if specs::validate(
        &owner,
        "J1",
        &files,
        &Names::new(),
        true,
        &Map::new(),
        &Map::new(),
    )
    .is_ok()
    {
        bypass.push("owner acceptance".into())
    }
    for claim in [
        "2026-12-16 владелец не одобрил",
        "2026-12-16 владелец одобрил",
    ] {
        files.insert(log.clone(), proof.replace("OK | smoke", claim));
        if specs::validate(
            &owner,
            "J1",
            &files,
            &Names::new(),
            true,
            &Map::new(),
            &Map::new(),
        )
        .is_ok()
        {
            bypass.push(claim.into());
        }
    }

    files.insert(
        log.clone(),
        proof.replace("OK | smoke", "OWNER | Проверить код"),
    );
    specs::validate(
        &owner,
        "J1",
        &files,
        &Names::new(),
        true,
        &Map::new(),
        &Map::new(),
    )?;
    files.insert(log.clone(), proof.replace("1. Код", "2. Код"));
    let missing = specs::validate(
        &owner,
        "J1",
        &files,
        &Names::new(),
        true,
        &Map::new(),
        &Map::new(),
    )
    .expect_err("missing owner criterion");
    ensure(
        missing.contains("1.") && missing.contains("OWNER") && missing.contains(&log),
        &missing,
    )?;
    files.insert(log, proof.into());
    edited_text(&mut owner, &mut files, &file);
    if specs::validate(
        &owner,
        "J1",
        &files,
        &Names::new(),
        true,
        &Map::from([("Q1".into(), "other".into())]),
        &Map::new(),
    )
    .is_ok()
    {
        bypass.push("fake decision".into())
    }
    files.insert(file.clone(), item.text.clone());
    ensure(bypass.is_empty(), &format!("formal acceptance: {bypass:?}"))?;
    query(&files)?;

    let answers = Map::from([("Q1".into(), " В1 да\nВ2  нет ".into())]);
    let decision = "- **В1 да В2 нет** (владелец, 2026-12-17) — выбор формата";
    let updated = format!("{}## Решения\n{decision}\n", item.text);
    files.insert(file.clone(), updated.clone());
    specs::validate(q, "J1", &files, &Names::new(), true, &answers, &Map::new())?;

    files.insert(file.clone(), format!("{updated}{decision}\n"));
    ensure(
        specs::validate(q, "J1", &files, &Names::new(), true, &answers, &Map::new()).is_err(),
        "duplicate decision on resume",
    )?;
    files.insert(file.clone(), item.text.clone());

    let sibling = "spec/actual/020-other.md";
    let original = Map::from([
        (item.path.clone(), item.text.clone()),
        (sibling.into(), format!("# 020. See {}", item.path)),
        ("spec/archive/001-other.md".into(), "# 001. Done".into()),
    ]);
    let mut submitted = files.clone();
    submitted.insert("spec/archive/001-other.md".into(), "# 001. Done".into());
    ensure(
        specs::validate_changes(item, &original, &submitted).is_err(),
        "deleted sibling",
    )?;
    submitted.insert(sibling.into(), "# 020. Replaced".into());
    ensure(
        specs::validate_changes(item, &original, &submitted).is_err(),
        "changed sibling",
    )?;
    submitted.insert(sibling.into(), format!("# 020. See {file}"));
    specs::validate_changes(item, &original, &submitted)?;
    let mut repeated = original.clone();
    repeated.insert(
        sibling.into(),
        format!("# 020. See {} {}.bak", item.path, item.path),
    );
    submitted.insert(
        sibling.into(),
        format!("# 020. See {file} {}.bak", item.path),
    );
    specs::validate_changes(item, &repeated, &submitted)?;
    submitted.insert(sibling.into(), format!("# 020. See {file} {file}.bak"));
    ensure(
        specs::validate_changes(item, &repeated, &submitted).is_err(),
        "changed link prefix",
    )?;
    submitted.insert(sibling.into(), format!("# 020. See {file}"));
    submitted.remove("spec/archive/001-other.md");
    ensure(
        specs::validate_changes(item, &original, &submitted).is_err(),
        "removed archive",
    )?;

    files.insert(file.clone(), format!("{}\n## Открытые вопросы", item.text));
    ensure(query(&files).is_err(), "open questions")?;
    files.insert(file, item.text.clone());
    files.insert(item.path.clone(), item.text.clone());
    let why = query(&files).expect_err("active duplicate");
    drive(&mut s, 0, |s, a, p| {
        Some(if p == Capture && actions(s, Capture).len() == 1 {
            fact(Fact::Defect(why.clone()))
        } else {
            automatic(s, a)
        })
    })?;
    ensure(
        actions(&s, Author).len() == 2 && s.closed(),
        "incomplete submission bypass",
    )?;
    Ok(())
}

fn edits(c: &Catalog) -> Result<(), String> {
    let mut pending = empty(c);
    select(&mut pending, c, report("first"))?;
    select(&mut pending, c, report("second"))?;
    super::clients::edits(&pending)?;
    let mut renamed = begin(c, heavy())?;
    drive(&mut renamed, 42, |s, a, phase| {
        Some(if phase == CheckTarget {
            fact(Fact::Changed("changed assignment".into()))
        } else {
            automatic(s, a)
        })
    })?;
    ensure(
        renamed.state.requests().is_empty(),
        "unexpected drift question",
    )?;
    let edit = renamed.select(
        c,
        &inventory(),
        Add {
            workflow: Some("implement".into()),
            replace: true,
            ..add(&["010"])
        },
    )?;
    ensure(
        change(&mut renamed, c, edit).is_err(),
        "issued assignment changed",
    )?;
    ensure(
        renamed
            .logs("J1", 100, super::missing_output())?
            .iter()
            .any(|row| {
                row["attemptId"]
                    .as_str()
                    .unwrap()
                    .contains("J1/architecture")
            }),
        "job logs lost prior workflow",
    )?;

    let mut changed = empty(c);
    select(&mut changed, c, add(&["010"]))?;
    let mut fresh = inventory();
    let new = fresh.items.get_mut("010").unwrap();
    new.references.insert("009a".into());
    new.edition.as_mut().unwrap().dependencies = new.references.clone();
    let edit = changed.select(
        c,
        &fresh,
        Add {
            replace: true,
            with_deps: true,
            ..add(&["010"])
        },
    )?;
    change(&mut changed, c, edit)?;
    ensure(
        changed.plan.queue.as_ref().unwrap().order == ["J2", "J1"],
        "new dependency before start",
    )?;
    let mut s = begin(c, add(&["009a", "010"]))?;
    let mut db = Memory::snapshot(&s);
    let mut stale = Session::restore(s.plan.clone(), s.history.clone())?;
    let before = s
        .attempts()
        .iter()
        .map(|a| a.action.clone())
        .collect::<Vec<_>>();
    let edit = s.select(c, &inventory(), add(&["abcd0001"]))?;
    let next = s.plan.propose(&s.state, c, edit)?;
    s.revise(&mut db.journal(), "run", next.clone(), 0, || Ok(()))?;
    ensure(
        matches!(
            stale.revise(&mut db.journal(), "run", next, 0, || Ok(())),
            Err(crate::app::Error::Conflict(_))
        ) && s
            .attempts()
            .iter()
            .map(|a| a.action.clone())
            .collect::<Vec<_>>()
            == before,
        "two clients and pinned attempts",
    )?;
    drive(&mut s, 1, |s, a, p| {
        Some(if p == Author && a.node_id == "J1/impl" {
            failed()
        } else {
            automatic(s, a)
        })
    })?;
    ensure(actions(&s, FastForward).is_empty(), "bypass delivery order")?;
    let removed = s.state.latest("J1/impl").unwrap().clone();
    change(
        &mut s,
        c,
        Edit::Remove {
            key: "J1".into(),
            abandon: true,
        },
    )?;
    send(&mut s, Event::Wake)?;
    settle(&mut s, 1)?;
    ensure(
        s.closed()
            && actions(&s, FastForward).len() == 2
            && select(&mut s, c, add(&["009a"])).is_err(),
        "abandon failed or reopened closed run",
    )?;
    s.replay()?;
    let restored = Session::restore(s.plan.clone(), s.history.clone())?;
    for scope in ["J1", "J1/impl", "queue"] {
        let old = restored.logs(scope, 20, super::missing_output())?;
        ensure(
            old.iter()
                .any(|r| r["attemptId"] == removed.attempt_id && r["kind"] == "notice"),
            "lost removed assignment in logs",
        )?;
    }
    let past = restored.inspect_attempt(
        &restored.attempt(&removed.attempt_id)?,
        "run",
        false,
        s.time(),
    );
    let mut issued = false;
    restored.events(Some(&removed.attempt_id), 0, None, |v| {
        issued |= v["actions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["attemptId"] == removed.attempt_id);
        true
    });
    ensure(
        issued
            && past["inputs"] == json!(removed.inputs)
            && past["decision"]["status"] == "failed"
            && restored.inspect("J1", "run", false).is_err(),
        "lost removed job",
    )?;

    let mut s = begin(c, add(&["010"]))?;
    select(
        &mut s,
        c,
        Add {
            workflow: Some("report".into()),
            input: vec!["topic=topic".into()],
            after: Names::from(["J1".into()]),
            ..Default::default()
        },
    )?;
    drive(&mut s, 1, |s, a, p| {
        Some(if p == Author {
            failed()
        } else {
            automatic(s, a)
        })
    })?;
    ensure(
        change(
            &mut s,
            c,
            Edit::Remove {
                key: "J1".into(),
                abandon: true,
            },
        )
        .is_err(),
        "explicit consumer",
    )?;
    Ok(())
}

fn edited_text(q: &mut crate::app::Queue, files: &mut Map<String>, path: &str) {
    let spec = q.editions.get_mut("J1").unwrap();
    spec.text = "# 010. inventory\n## Решения\n".into();
    files.insert(
        path.into(),
        format!("{}- **arbitrary** (владелец, X) — changed\n", spec.text),
    );
}

fn artifact() -> Result<(), String> {
    let config = PROJECT.replace(
        "inputs.topic =",
        "outputs.attachment={type='string',format='artifact'}\ninputs.topic =",
    );
    let graph=HEAVY.replace("after = [\"audit\"]","after=['audit','extra']").replace("[outputs]","[[nodes]]\nid='extra'\nuses='project.report@1'\ninputs.topic={from='candidate.commit'}\n[outputs]\nattachment={from='extra.attachment'}");
    let mut files = workflows();
    files.insert("implement-heavy".into(), graph);
    let c = Catalog::read(&config, &files)?;
    let mut s = begin(&c, heavy())?;
    drive(&mut s, 42, |s, a, p| {
        Some(if p == Execute && a.node_id == "J1/extra" {
            out("attachment", json!("data"))
        } else {
            automatic(s, a)
        })
    })?;
    ensure(s.exit_code() == 0, "lost attachment")
}

fn editions(c: &Catalog) -> Result<(), String> {
    let s = begin(c, add(&["010"]))?;
    let mut q = s.plan.queue.unwrap();
    let spec = q.editions.get_mut("J1").unwrap();
    spec.path = "tasks/active/010-inventory.md".into();
    spec.text = "# 010. inventory\n## Решения\nсм. tasks/active/012-report-log.md".into();
    let changed = spec.text.replace("tasks/active/", "tasks/archive/");
    let path = spec.path.clone();
    let mut files = Map::from([
        (path.clone(), changed.clone()),
        (
            "tasks/archive/012-report-log.md".into(),
            "# 012. report-log".into(),
        ),
        (
            "tasks/archive/012-report-log-log.md".into(),
            "# 012. report-log: лог\nСостояние — выполнена".into(),
        ),
    ]);
    let check = |files: &Map<String>| {
        specs::validate(
            &q,
            "J1",
            files,
            &Names::new(),
            false,
            &Map::new(),
            &Map::new(),
        )
    };
    check(&files)?;
    files.insert(path.clone(), format!("{changed}\nchanged"));
    ensure(
        check(&files).is_err(),
        "substitution mistaken for link change",
    )?;
    files.insert(path.clone(), changed);
    files.remove("tasks/archive/012-report-log-log.md");
    ensure(check(&files).is_err(), "link without accepted pair")?;
    Ok(())
}

fn questions(c: &Catalog, seed: u64) -> Result<(), String> {
    for dependent in [false, true] {
        let mut s = begin(c, heavy())?;
        select(
            &mut s,
            c,
            Add {
                workflow: Some("report".into()),
                input: vec!["topic=topic".into()],
                ..Default::default()
            },
        )?;
        send(&mut s, Event::Wake)?;
        let question = if dependent { "J1/audit" } else { "J2/report" };
        drive(&mut s, seed, |s, a, p| {
            Some(if p == Execute && a.node_id == question {
                Outcome::Blocked {
                    message: "decision".into(),
                }
            } else {
                automatic(s, a)
            })
        })?;
        ensure(
            actions(&s, FastForward).is_empty() == dependent,
            "unrelated question or delivery bypass",
        )?;
        answer(&mut s, Answer::Text("approved".into()))?;
        settle(&mut s, seed)?;
        ensure(
            s.exit_code() == 0 && actions(&s, FastForward).len() == 1,
            "answer did not resume",
        )?;
    }
    for obstruction in ["staged index", "checkout changed", "local edit"] {
        let mut s = begin(c, add(&["010"]))?;
        drive(&mut s, seed, |s, a, p| {
            Some(if p == CheckTarget {
                fact(Fact::Obstacle(obstruction.into()))
            } else {
                automatic(s, a)
            })
        })?;
        ensure(
            actions(&s, FastForward).is_empty()
                && s.inspect("J1", "simulation", true)?
                    .to_string()
                    .contains(obstruction),
            "unsafe checkout",
        )?;
        restart(&mut s)?;
        settle(&mut s, seed)?;
        ensure(
            actions(&s, Commit).len() == 1 && s.exit_code() == 0,
            "resume recomputed submission",
        )?;
    }
    Ok(())
}

fn report(input: &str) -> Add {
    Add {
        workflow: Some("report".into()),
        input: vec![format!("topic={input}")],
        ..Default::default()
    }
}

fn check_mode(s: &Session, mode: &str) -> Result<(), String> {
    let restored = Session::restore(s.plan.clone(), s.history.clone())?;
    let full = restored.report();

    ensure(
        full == s.report()
            && full["state"]["mode"] == mode
            && restored.summary("run", false, s.time())["mode"] == mode
            && restored.inspect("J1", "run", false)?["mode"] == mode
            && restored.inspect("J1/report", "run", false)?["mode"] == mode,
        &format!("expected mode {mode} after replay"),
    )
}

fn control(c: &Catalog, seed: u64) -> Result<Session, String> {
    // The second author finishes first. Its candidate is waiting for the
    // first delivery, even though its cleanup is also waiting for the call.
    let mut delivery = begin(c, add(&["010", "009a"]))?;
    let next = |s: &Session| {
        s.state
            .nodes()
            .find(|(id, status)| s.plan.job(id) == "J2" && matches!(status, Status::Running { .. }))
            .map(|(node, _)| s.state.latest(node).unwrap().clone())
    };

    while let Some(action) = next(&delivery) {
        let outcome = automatic(&delivery, &action);

        finish(&mut delivery, &action, outcome)?;
    }

    let waiting = delivery.summary("run", true, delivery.time());
    let progress = &waiting["jobs"][1]["progress"];
    ensure(
        progress["nodeId"] == "J2/candidate" && progress["reason"] == "dependency J1/deliver",
        &format!("delivery wait hidden by a local dependency: {progress}"),
    )?;

    let mut retired = empty(c);
    ensure(
        retired.summary("unused", false, 0)["runId"].is_null(),
        "unsaved run id",
    )?;
    select(&mut retired, c, report("unused"))?;
    change(
        &mut retired,
        c,
        Edit::Remove {
            key: "J1".into(),
            abandon: false,
        },
    )?;
    let snapshot = retired.summary("run", false, 0);
    ensure(
        snapshot["state"] == "queued"
            && snapshot["runId"] == "run"
            && snapshot["nextRead"] == json!(["get", "add", "--json"])
            && snapshot["nextStep"].is_null(),
        "removed last job",
    )?;

    for refill in [false, true] {
        let mut pending = Session::restore(retired.plan.clone(), retired.history.clone())?;
        if refill {
            select(&mut pending, c, report("again"))?;
            ensure(
                pending.queue_view()["jobs"][0]["jobId"] == "J2",
                "lost queue",
            )?;
        }

        send(&mut pending, Event::Cancel)?;
        pending.replay()?;
        let cursor = pending.history.len();
        send(&mut pending, Event::Cancel)?;
        send(&mut pending, Event::Resume)?;
        let begin = Event::Begin {
            run_id: "run".into(),
        };
        ensure(
            send(&mut pending, begin).is_err(),
            "started after cancellation",
        )?;
        let view = pending.summary("run", false, pending.time());
        ensure(
            pending.closed()
                && pending.exit_code() == 4
                && view["state"] == "cancelled"
                && view["startedAt"]["status"] == "notApplicable"
                && view["nextStep"].is_null()
                && view["nextRead"].is_null()
                && cursor == pending.history.len()
                && pending.history.iter().all(|r| r.actions.is_empty())
                && pending.state.attempts().is_empty(),
            "cancel before start",
        )?;
    }

    select(&mut retired, c, report("again"))?;
    send(
        &mut retired,
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    let issued = retired
        .state
        .nodes()
        .filter_map(|(id, _)| retired.state.latest(id))
        .next()
        .ok_or("no issuance after refill")?
        .clone();
    send(&mut retired, Event::Cancel)?;
    ensure(!retired.closed(), "must reconcile started work")?;
    finish(&mut retired, &issued, Outcome::Cancelled)?;
    retired.replay()?;
    ensure(
        retired.closed() && retired.exit_code() == 4,
        "cancel after start",
    )?;

    let mut s = empty(c);
    ensure(
        s.summary("run", false, 0)["resolution"]
            .as_str()
            .unwrap()
            .contains("add --workflow"),
        "empty queue",
    )?;
    select(&mut s, c, report("A"))?;
    select(&mut s, c, report("B"))?;
    select(
        &mut s,
        c,
        Add {
            after: Names::from(["J1".into()]),
            ..report("C")
        },
    )?;
    check_mode(&s, "normal")?;
    let queued = s.summary("run", false, s.time());
    ensure(
        queued["state"] == "queued" && queued["progress"]["kind"] == "waiting",
        "queued",
    )?;
    send(
        &mut s,
        Event::Begin {
            run_id: "run".into(),
        },
    )?;

    check_mode(&s, "normal")?;
    let running = s.summary("run", true, s.time() + 7000);
    ensure(
        running["state"] == "running"
            && running["progress"]["kind"] == "running"
            && s.inspect("J1", "run", true)?["nodes"]["J1/@base"]["state"]["status"] == "running"
            && running["counts"]["active"] == 2
            && running["progress"]["durationMs"] == 7000
            && running["jobs"][2]["progress"]["reason"] == "dependency J1",
        &format!("running or dependency {running}"),
    )?;

    send(&mut s, Event::Pause)?;
    ensure(
        s.step("J1/@base").attempts.len() == 1 && s.step("J3/report").preferred().is_none(),
        "pause changed visible attempts",
    )?;
    check_mode(&s, "paused")?;
    let paused = s.summary("run", true, 5000);
    ensure(
        paused["jobs"][2]["waitingFor"].is_null()
            && paused["waits"]["J3/@base"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["kind"] == "pause"),
        "stale job hint while paused",
    )?;
    ensure(
        paused["progress"]["kind"] == "paused" && paused["running"] == running["running"],
        "pause lost issued attempt",
    )?;
    let mut stopping = Memory::snapshot(&s).read("run")?;
    send(&mut stopping, Event::Stop)?;
    check_mode(&stopping, "stopped")?;
    send(&mut stopping, Event::Cancel)?;
    check_mode(&stopping, "abandon")?;

    restart(&mut s)?;
    check_mode(&s, "normal")?;
    prepare_reports(&mut s)?;
    let first = s.state.latest("J1/report").unwrap().clone();
    let before = s.report();
    for node in ["J1/report", "J2/report"] {
        let step = s.step(node);
        ensure(
            step.attempts[step.preferred().ok_or("missing report")?]
                .action
                .attempt_id
                == s.state.latest(node).unwrap().attempt_id
                && step.attempts.iter().all(|a| a.action.node_id == node),
            "mixed report steps",
        )?;
    }
    ensure(before == s.report(), "view changed execution")?;
    let mut failed_run = Memory::snapshot(&s).read("run")?;
    finish(&mut failed_run, &first, failed())?;
    let failure = failed_run
        .wait("run", true, true, 0, None)
        .ok_or("missing failure")?;
    ensure(
        failure.0 == 1
            && failure.1["progress"]["kind"] == "failed"
            && failure.1["jobs"][1]["progress"]["kind"] == "running"
            && failure.1["nodeId"] == "J1/report",
        "failure priority",
    )?;

    finish(
        &mut s,
        &first,
        Outcome::Blocked {
            message: "first\nrunning".into(),
        },
    )?;
    let cursor = s.history.len();
    check_mode(&s, "normal")?;
    let question = s.summary("run", true, s.time() + 5000);
    ensure(
        s.wait("run", true, true, s.time() + 5000, None)
            .ok_or("expected attention")?
            .1
            == question
            && question["executors"][0]["durationMs"] == 5000,
        "stale live time",
    )?;
    let request = question["attention"][0]["requestId"]
        .as_str()
        .ok_or("missing request")?;
    let detail = s.inspect("J1/report", "simulation", true)?;
    ensure(
        question["progress"]["kind"] == "needsAttention"
            && question["jobs"][0]["progress"]["requestId"] == request
            && question["jobs"][1]["progress"]["kind"] == "running"
            && question["nextRead"][1] == request
            && detail["nodes"]["J1/report"]["state"]["status"] == "blocked"
            && detail["nodes"]["J1/report"]["lastAttempt"]["attemptId"] == first.attempt_id
            && s.show(request).ok_or("show")?["message"] == "first\nrunning"
            && s.history.len() == cursor,
        "inconsistent reads",
    )?;

    answer(&mut s, Answer::Text("  owner  ".into()))?;
    settle(&mut s, seed)?;
    check_mode(&s, "normal")?;
    let done = s.summary("run", false, s.time());
    ensure(
        done["active"] == false
            && s.report()["state"]["result"]["status"] == "succeeded"
            && done["progress"]["kind"] == "completed"
            && done["state"] == "succeeded"
            && done["attention"] == json!([])
            && s.show(request).is_none(),
        "stale decision",
    )?;
    s.replay()?;
    Ok(s)
}

fn prepare_reports(s: &mut Session) -> Result<(), String> {
    for node in ["J1/@base", "J2/@base"] {
        while matches!(s.state.status(node).unwrap(), Status::Running { .. }) {
            let base = s.state.latest(node).unwrap().clone();
            let result = automatic(s, &base);
            finish(s, &base, result)?;
        }
    }
    Ok(())
}

fn notifications(seed: u64) -> Result<Session, String> {
    const MINUTE: u64 = 60_000;
    let at = |s: &mut Session, minutes, event| at(s, 1 + minutes * MINUTE, event);
    let result = |s: &Session, node: &str, outcome| Event::Finished {
        attempt_id: s.state.latest(node).unwrap().attempt_id.clone(),
        outcome,
        diagnostics: Diagnostics {
            stdout: "SECRET".into(),
            ..super::stopped()
        },
    };
    let project = PROJECT.replace("maxRetries = 0", "maxRetries = 1")
        + "\n[notifications]\nchannels=['terminal','desktop']\n";
    let disabled = Catalog::read(&project, &workflows())?;
    let mut quiet = begin(&disabled, report("SECRET"))?;
    at(&mut quiet, 90, Event::Activity)?;
    settle(&mut quiet, seed)?;
    ensure(
        quiet.summary("run", false, quiet.time())["notifications"]
            .as_array()
            .unwrap()
            .len()
            == 2,
        "signal without threshold",
    )?;

    let c = Catalog::read(&(project + "longRunningAfter='45m'"), &workflows())?;
    recovered_activity(&c)?;
    let mut changed = begin(&c, add(&["010"]))?;
    drive(&mut changed, seed, |s, a, p| {
        Some(if p == Capture {
            fact(Fact::Changed("assignment changed".into()))
        } else {
            automatic(s, a)
        })
    })?;
    ensure(
        changed.state.requests().is_empty(),
        "unexpected replacement request",
    )?;
    let notices = changed.summary("run", false, changed.time());
    ensure(
        notices["notifications"].as_array().unwrap().len() == 2
            && notices["notifications"][0]["notice"]["kind"] == "obstacle",
        "duplicate replacement obstacle",
    )?;

    let mut s = empty(&c);
    select(&mut s, &c, report("SECRET"))?;
    select(&mut s, &c, report("B"))?;
    send(
        &mut s,
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    prepare_reports(&mut s)?;
    let ask = result(
        &s,
        "J1/report",
        Outcome::Blocked {
            message: "SECRET question".into(),
        },
    );
    at(&mut s, 10, ask)?;
    let question = s
        .wait("run", true, true, 0, None)
        .ok_or("wait for question")?;
    let key = question.1["attention"][0]["requestId"]
        .as_str()
        .ok_or("request")?;
    ensure(
        question.0 == 3 && question.1["notifications"][0]["notice"]["requestId"] == key,
        "request notification",
    )?;
    at(&mut s, 15, Event::Pause)?;
    at(&mut s, 75, Event::Resume)?;
    at(
        &mut s,
        90,
        Event::Answer {
            request_id: key.into(),
            answer: Answer::Text("SECRET".into()),
        },
    )?;
    send(&mut s, Event::Wake)?;

    let mut failure = Memory::snapshot(&s).read("run")?;
    let refusal = result(
        &failure,
        "J1/report",
        Outcome::Failed {
            message: "SECRET".into(),
        },
    );
    at(&mut failure, 95, refusal)?;
    let refusal = failure
        .wait("run", true, true, 0, None)
        .ok_or("wait for failure")?;
    ensure(
        refusal.0 == 1 && refusal.1["notifications"][2]["notice"]["kind"] == "failed",
        "failure notice",
    )?;
    send(&mut failure, Event::Resume)?;
    ensure(
        failure.summary("run", true, failure.time())["notifications"][4]["notice"]["kind"]
            == "decision",
        "retry decision",
    )?;
    send(&mut failure, Event::Cancel)?;
    let stopped = result(&failure, "J2/report", Outcome::Cancelled);
    send(&mut failure, stopped)?;
    let cancelled = failure
        .wait("run", false, false, 0, None)
        .ok_or("wait for terminal cancellation")?;
    ensure(
        cancelled.0 == 4 && cancelled.1["notifications"][6]["notice"]["kind"] == "cancelled",
        "abandoned notice",
    )?;

    let retry = result(
        &s,
        "J1/report",
        Outcome::Unstarted {
            message: "SECRET".into(),
            temporary: true,
        },
    );
    at(&mut s, 100, retry)?;
    let before = s.history.len();
    at(&mut s, 104, Event::Activity)?;
    ensure(
        s.history.len() == before && s.state.retries()["J1/report"] == 1,
        "early notification",
    )?;

    let mut denied = Memory::snapshot(&s);
    denied.reject = true;
    ensure(
        s.apply(
            &mut denied.journal(),
            "run",
            Event::Activity,
            105 * MINUTE + 1,
        )
        .is_err()
            && denied.receipts.len() == 2
            && s.history.len() == before,
        "sent without commit",
    )?;
    at(&mut s, 105, Event::Activity)?;
    let mut crash = Memory::snapshot(&s);
    // The send completed but the OS stopped the driver before its receipt.
    crash
        .receipts
        .remove(&format!("{}:0:terminal", s.history.len()));
    s = crash.read("run")?;
    select(
        &mut s,
        &c,
        Add {
            after: Names::from(["J1".into()]),
            ..report("C")
        },
    )?;
    send(&mut s, Event::Wake)?;
    at(&mut s, 124, Event::Activity)?;
    ensure(s.receipts.len() == 3, "included owner wait or pause")?;
    at(&mut s, 125, Event::Activity)?;
    at(&mut s, 190, Event::Activity)?;
    ensure(
        s.state.running().count() == 2 && s.state.attempts()["J1/report"] == 3,
        "signal changed attempts",
    )?;
    settle(&mut s, seed)?;
    s.replay()?;
    let done = Memory::snapshot(&s)
        .read("run")?
        .wait("run", false, true, 0, None)
        .ok_or("wait for success")?;
    let notices = done.1["notifications"]
        .as_array()
        .ok_or("missing notifications")?;
    ensure(
        done.0 == 0
            && notices.len() == 8
            && notices[6]["notice"]["kind"] == "completed"
            && !json!(notices).to_string().contains("SECRET"),
        "completion or duplicate",
    )?;

    for (i, node) in [(2, "J2/report"), (4, "J1/report")] {
        let notice = &notices[i]["notice"];
        ensure(
            notice["kind"] == "longRunning"
                && notice["durationMs"] == 45 * MINUTE
                && notice["nodeId"] == node
                && notice["jobId"] == s.plan.job(node),
            "active time or identity",
        )?;
    }
    for item in notices {
        let receipt = &item["delivery"];
        ensure(
            if item["channel"] == "terminal" {
                receipt["status"]
                    == if item["notice"]["nodeId"] == "J2/report" {
                        "unknown"
                    } else {
                        "delivered"
                    }
            } else {
                receipt["status"] == "failed"
                    && receipt["message"] == "simulated desktop unavailable"
            },
            "unsafe send, missing diagnostics or blind retry",
        )?;
    }
    Ok(s)
}

// A persisted result can outlive its driver. Count its confirmed interval
// just once, even if another attempt finished earlier in the same run.
fn recovered_activity(c: &Catalog) -> Result<(), String> {
    let mut s = empty(c);
    select(&mut s, c, report("first"))?;
    select(&mut s, c, report("second"))?;
    send(
        &mut s,
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    prepare_reports(&mut s)?;
    let mut db = Memory::snapshot(&s);
    let mut runtime = super::Simulation {
        now: 9_000_000,
        ..Default::default()
    };
    for (node, duration_ms) in [("J1/report", 2_800_000), ("J2/report", 300_000)] {
        let attempt = &s.state.latest(node).unwrap().attempt_id;
        runtime.receipts.insert(
            attempt.clone(),
            Event::Reconciled {
                attempt_id: attempt.clone(),
                outcome: ok(),
                diagnostics: Diagnostics {
                    duration_ms,
                    ..super::stopped()
                },
            },
        );
    }
    s.execute(&mut runtime, &mut db.journal(), "run", Event::Pause)?;
    ensure(
        s.state.paused() && s.state.finished(),
        "pause issued work during reconciliation",
    )?;
    s.execute(&mut runtime, &mut db.journal(), "run", Event::Resume)?;
    let status = s.summary("run", true, s.time());
    ensure(
        status["notifications"].as_array().unwrap().len() == 2
            && status["notifications"][0]["notice"]["nodeId"] == "J1/report"
            && status["notifications"][0]["notice"]["durationMs"] == 2_800_000,
        "lost or overstated recovered activity",
    )?;
    s.replay()
}

fn nested_editions(seed: u64) -> Result<Session, String> {
    let project = format!(
        r#"{PROJECT}
[operations."group@1"]
kind="workflow"
workflow="group"
"#
    );
    let mut files = workflows();
    files.insert(
        "group".into(),
        r#"version=1
inputs=["commit"]
[[nodes]]
id="audit"
uses="project.audit@1"
inputs.commit={from="input.commit"}
[[nodes]]
id="independent"
uses="project.report@1"
inputs.topic={value="fixed"}
after=["audit"]
"#
        .into(),
    );
    files.insert(
        "implement-heavy".into(),
        HEAVY.replace("project.audit@1", "group@1"),
    );
    let c = Catalog::read(
        &project.replace("autoMerge = true", "autoMerge = false"),
        &files,
    )?;
    assignment_order(&c, seed)?;
    batch_withdrawal(&c)?;
    shared_budget(&c, seed)?;
    protected_stop(seed)?;
    sibling_withdrawal(seed)?;

    let mut s = begin(&c, heavy())?;
    settle(&mut s, seed)?;
    let old = s
        .state
        .requests()
        .keys()
        .next()
        .ok_or("missing approval")?
        .clone();
    let approval = Event::Answer {
        request_id: old.clone(),
        answer: Answer::Approve,
    };
    send(&mut s, approval.clone())?;
    restart(&mut s)?;
    drive(&mut s, seed, |s, a, p| {
        Some(if p == FastForward && actions(s, p).len() == 1 {
            fact(Fact::Moved("new target".into()))
        } else if p == Compare {
            fact(Fact::Comparison {
                target: "advanced".into(),
                integrated: false,
                reusable: false,
            })
        } else {
            automatic(s, a)
        })
    })?;
    let current = s
        .state
        .requests()
        .keys()
        .next()
        .ok_or("no renewed approval")?
        .clone();
    let cursor = s.history.len();
    send(&mut s, approval)?;
    ensure(
        old != current
            && s.show(&current).is_some()
            && s.history.len() == cursor
            && send(
                &mut s,
                Event::Answer {
                    request_id: old,
                    answer: Answer::Reject,
                },
            )
            .is_err()
            && actions(&s, FastForward).len() == 1,
        "late answer changed candidate",
    )?;
    restart(&mut s)?;
    answer(&mut s, Answer::Approve)?;
    settle(&mut s, seed)?;
    let count = |id: &str| {
        actions(&s, Execute)
            .iter()
            .filter(|a| a.node_id == id)
            .count()
    };
    ensure(
        s.closed() && count("J1/audit/audit") == 2 && count("J1/audit/independent") == 1,
        "repeated independent nested step",
    )?;
    s.replay()?;
    Ok(s)
}

fn assignment_order(c: &Catalog, seed: u64) -> Result<(), String> {
    let mut s = empty(c);
    select(&mut s, c, report("first"))?;
    select(&mut s, c, report("second"))?;
    send(
        &mut s,
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    prepare_reports(&mut s)?;
    let one = s.state.latest("J1/report").unwrap().clone();
    let two = s.state.latest("J2/report").unwrap().clone();
    let remove = || Edit::Remove {
        key: "J1".into(),
        abandon: true,
    };

    if seed.is_multiple_of(2) {
        finish(&mut s, &two, ok())?;
    }
    finish(
        &mut s,
        &one,
        Outcome::Blocked {
            message: "question".into(),
        },
    )?;
    let key = s.state.requests().keys().next().unwrap().clone();
    let reply = Event::Answer {
        request_id: key.clone(),
        answer: Answer::Text("one".into()),
    };
    if seed.is_multiple_of(3) {
        send(&mut s, reply.clone())?;
    }

    if seed.is_multiple_of(2) || seed.is_multiple_of(3) {
        send(&mut s, Event::Stop)?;
    }
    change(&mut s, c, remove())?;
    send(&mut s, Event::Stop)?;
    if !seed.is_multiple_of(2) {
        finish(&mut s, &two, ok())?;
        ensure(
            s.state.unknown().get("J2/report") == Some(&two.attempt_id),
            "stopped result accepted",
        )?;
        ensure(
            change(
                &mut s,
                c,
                Edit::Remove {
                    key: "J2".into(),
                    abandon: true,
                },
            )
            .is_err(),
            "removed uncertain assignment",
        )?;
    }
    s.replay()?;

    let before = s.history.len();
    ensure(
        send(&mut s, reply).is_ok() == seed.is_multiple_of(3)
            && before == s.history.len()
            && s.show(&key).is_none()
            && s.attempt(&one.attempt_id)?.action == &one,
        "late answer reopened removed assignment",
    )?;
    let mut withdrawn = false;
    s.events(None, 0, Some(super::missing_output()), |event| {
        withdrawn |= event["questions"].as_array().is_some_and(|qs| {
            qs.iter()
                .any(|q| q["requestId"] == key && q["status"] == "withdrawn")
        });
        true
    });
    ensure(
        withdrawn != seed.is_multiple_of(3),
        "wrong question history",
    )
}

fn batch_withdrawal(c: &Catalog) -> Result<(), String> {
    let mut waiting = empty(c);
    for topic in ["first", "second", "third"] {
        select(&mut waiting, c, report(topic))?;
    }
    ensure(
        waiting.queue_view()["jobs"][2]["waitingFor"].is_null()
            && waiting.report()["state"]["waits"]["J3/@base"].is_null(),
        "provisional slot in queue",
    )?;

    let mut s = empty(c);
    select(&mut s, c, add(&["010", "009a"]))?;
    let mut db = Memory::snapshot(&s);
    s.apply(
        &mut db.journal(),
        "run",
        Event::Begin {
            run_id: "run".into(),
        },
        0,
    )?;
    let reserved: Vec<_> = s
        .state
        .reservations()
        .map(|a| a.attempt_id.clone())
        .collect();
    ensure(
        reserved.len() == 2 && s.state.issued("J1") && s.state.issued("J2"),
        "batch not issued",
    )?;
    s.apply(&mut db.journal(), "run", Event::Pause, 1)?;
    let mut restored = db.read("run")?;
    let replace = || Add {
        replace: true,
        ..add(&["010"])
    };
    ensure(
        select(&mut restored, c, replace()).is_err(),
        "paused reservation replaced",
    )?;

    let mut driver = super::Simulation::default();
    restored.execute(&mut driver, &mut db.journal(), "run", Event::Stop)?;
    ensure(
        driver.submitted.is_empty()
            && restored.state.finished()
            && select(&mut restored, c, replace()).is_err(),
        "revoked batch bypass",
    )?;
    restored = db.read("run")?;
    restart(&mut restored)?;
    ensure(
        reserved.iter().all(|id| {
            restored.attempt(id).is_ok() && !restored.state.running().any(|current| current == id)
        }) && restored.state.running().count() == 2
            && actions(&restored, Checkout).len() == 4,
        "reused attempt number",
    )?;
    restored.replay()
}

fn shared_budget(c: &Catalog, seed: u64) -> Result<(), String> {
    let mut s = begin(c, heavy())?;
    drive(&mut s, seed, |s, a, p| {
        Some(match p {
            Execute if s.plan.nodes[&a.node_id].check && actions(s, Capture).len() == 1 => {
                out("accepted", json!(false))
            }
            Integrate => fact(Fact::Conflict("conflict".into())),
            Recheck => failed(),
            _ => automatic(s, a),
        })
    })?;
    restart(&mut s)?;
    let summary = s.summary("run", false, s.time());
    let detail = s.inspect("J1/impl", "run", false)?;
    ensure(
        actions(&s, Author).len() == 2
            && actions(&s, Resolve).len() == 1
            && actions(&s, FastForward).is_empty()
            && summary["counts"]["repairs"]["J1/impl"] == 2
            && detail["nodes"]["J1/impl"]["review"]["used"] == 1
            && s.state
                .requests()
                .values()
                .any(|q| q.message.contains("maxRepairs=2 exhausted")),
        "author limit and shared budget conflated",
    )?;
    s.replay()
}

fn protected_stop(seed: u64) -> Result<(), String> {
    let c = Catalog::read(PROJECT, &workflows())?;
    let mut s = begin(&c, add(&["010"]))?;
    drive(&mut s, seed, |s, a, p| {
        (p != FastForward).then(|| automatic(s, a))
    })?;
    let key = actions(&s, FastForward)[0].attempt_id.clone();
    send(&mut s, Event::Stop)?;
    send(
        &mut s,
        Event::Reconciled {
            attempt_id: key.clone(),
            outcome: Outcome::Unknown {
                message: "delivery interrupted".into(),
            },
            diagnostics: Diagnostics::default(),
        },
    )?;
    let request_id = s
        .state
        .requests()
        .keys()
        .next()
        .ok_or("missing retry")?
        .clone();
    if seed.is_multiple_of(2) {
        answer(&mut s, Answer::Approve)?;
    }
    s.replay()?;
    send(
        &mut s,
        Event::Reconciled {
            attempt_id: key,
            outcome: ok(),
            diagnostics: Diagnostics::default(),
        },
    )?;
    restart(&mut s)?;
    settle(&mut s, seed)?;
    ensure(
        s.closed() && s.show(&request_id).is_none() && actions(&s, FastForward).len() == 1,
        "protected delivery repeated after success",
    )?;
    s.replay()
}

fn sibling_withdrawal(seed: u64) -> Result<(), String> {
    let mut files = workflows();
    let graph = HEAVY.replace(
        "after = [\"audit\"]",
        r#"after = ["audit","notes"]
[[nodes]]
id="notes"
uses="project.report@1"
inputs.topic={value="before"}
"#,
    );
    files.insert("implement-heavy".into(), graph);
    let c = Catalog::read(PROJECT, &files)?;
    let mut s = begin(&c, heavy())?;
    drive(&mut s, seed, |s, a, p| {
        Some(match p {
            Capture => fact(Fact::Changed("assignment changed".into())),
            Execute => {
                if seed.is_multiple_of(2) {
                    Outcome::Blocked {
                        message: "other question".into(),
                    }
                } else {
                    Outcome::Unknown {
                        message: "uncertain".into(),
                    }
                }
            }
            _ => automatic(s, a),
        })
    })?;
    let request = |node: &str| {
        s.state
            .requests()
            .values()
            .find(|q| q.node_id == node)
            .map(|q| q.request_id.clone())
            .ok_or("missing concurrent request")
    };
    let sibling = request("J1/notes")?;
    ensure(
        request("J1/impl").is_err()
            && s.show(&sibling).is_some()
            && select(
                &mut s,
                &c,
                Add {
                    replace: true,
                    ..heavy()
                },
            )
            .is_err()
            && s.show(&sibling).is_some(),
        "replacement affected sibling",
    )?;
    if seed.is_multiple_of(2) {
        send(
            &mut s,
            Event::Answer {
                request_id: sibling,
                answer: Answer::Text("reply".into()),
            },
        )?;
        send(&mut s, Event::Wake)?;
        settle(&mut s, seed)?;
        ensure(
            actions(&s, Execute).len() == 2 && actions(&s, FastForward).is_empty(),
            "sibling reply changed blocked assignment",
        )?;
    }
    s.replay()
}
