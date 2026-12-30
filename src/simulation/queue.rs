pub(super) mod delivery;
pub(super) mod format;
pub(super) mod independent;
use crate::app::sources::Documents;
use crate::locale::Locale;
use crate::message::Message;
use serde_json::{Value, json};

use super::{Memory, Storage, clients};
use crate::app::control::Change;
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

// The same graph without its integration. Whoever reads the candidate gets
// the commit of the author.
fn apart(graph: &str) -> String {
    let start = graph.find("[[nodes]]\nid = \"candidate\"").unwrap();
    let size = graph[start + 1..].find("[[nodes]]").unwrap() + 1;
    let rest = &graph[start + size..];
    format!("{}{rest}", &graph[..start]).replace("candidate.commit", "verify.commit")
}

fn task(depends: &str, criteria: &str, body: &str) -> String {
    format!("+++\nformat=1\ndepends=[{depends}]\nownerCriteria=[{criteria}]\n+++\n{body}")
}
fn log(state: &str) -> String {
    format!("+++\nformat=1\nstate='{state}'\n+++\n")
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
        let depends = match id {
            "012" => "'009a','010'",
            "033" => "'999'",
            _ => "",
        };
        let text = task(depends, "", &format!("# {id}. {name}\n"));
        files.insert(format!("spec/actual/{id}-{name}.md"), text);
    }
    files.insert("spec/actual/031-manual-log.md".into(), log("working"));
    files.insert("spec/actual/034-other.md".into(), task("", "", ""));
    files.insert("spec/actual/032-draft.md".into(), "draft".into());
    files.insert("spec/actual/036-one-log.md".into(), log("working"));
    for (id, state) in [
        ("001", "completed"),
        ("002", "deferred"),
        ("003", "rejected"),
    ] {
        files.insert(format!("spec/archive/{id}-x.md"), task("", "", ""));
        files.insert(format!("spec/archive/{id}-x-log.md"), log(state));
    }
    specs::read(
        "spec/actual",
        &Documents {
            files,
            ..Default::default()
        },
        &Names::from(["spec/actual/035-dirty.md".into()]),
        Some("initial"),
    )
}

pub(super) fn ensure(cond: bool, message: &str) -> Result<(), Message> {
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

pub(super) fn change(s: &mut Session, c: &Catalog, edit: Edit) -> Result<(), Message> {
    let next = s.plan.propose(&s.state, c, edit)?;
    s.revise(
        &mut Memory::snapshot(s).journal(),
        "run",
        next,
        0,
        || Ok(()),
    )
    .map_err(Message::from)
}

pub(super) fn select(s: &mut Session, c: &Catalog, a: Add) -> Result<(), Message> {
    change(s, c, s.select(c, &mut inventory(), a)?.edit)
}

fn composition(c: &Catalog) -> Result<Session, Message> {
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
    let view = serde_json::json!(s.summary("run", false, 0));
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
    let own = |id: &String| {
        let needs = &s.plan.nodes[q.chains[id].version()].needs;
        needs.iter().all(|other| s.plan.job(other) == id)
    };
    ensure(
        q.jobs.len() == 3
            && q.jobs[0].workflow == "implement-heavy"
            && ["J1", "J3"]
                .iter()
                .all(|job| s.plan.nodes["J2/@base"].needs.contains(*job))
            && own(&"J1".into())
            && own(&"J3".into())
            && json!(s.summary("run", false, 0))["order"] == json!([]),
        "explicit dependency lost or neighbours linked before a start",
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
    ensure(
        s.plan.queue.as_ref().unwrap().jobs[0].job_id == "J3",
        "move",
    )?;
    let order = json!(s.summary("run", false, 0))["waitOrder"].clone();
    let place = |id: &str| order.as_array().unwrap().iter().position(|n| n == id);
    ensure(
        place("J3/@base") < place("J1/@base") && place("J3/deliver") < place("J1/impl"),
        &format!("independent jobs are not shown by priority: {order}"),
    )?;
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
    let plan = super::public("plan", &s.plan)?;
    let needs = |id: &str| &plan["nodes"][id]["needs"];
    ensure(
        needs("J4/@base") == &json!([])
            && needs("J5/@base") == &json!([])
            && needs("J6/@base")
                == &json!([
                    "J1",
                    "J1/architecture",
                    "J1/performance",
                    "J3",
                    "J3/architecture",
                    "J3/performance"
                ])
            && plan["inputs"]["J4/topic"] == "architecture"
            && plan["inputs"]["J4/topic"] == plan["inputs"]["J5/topic"],
        "report waits",
    )?;
    Ok(s)
}

pub(super) fn catalog() -> Result<Catalog, Message> {
    Catalog::read(PROJECT, &workflows()).map_err(Message::from)
}

pub(super) fn reserved(name: &str, seed: u64) -> Result<Session, Message> {
    let mut files = workflows();
    files.insert(name.into(), files["report"].clone());
    let catalog = Catalog::read(PROJECT, &files)?;
    let mut job = begin(
        &catalog,
        Add {
            workflow: Some(name.into()),
            ..report("topic")
        },
    )?;
    settle(&mut job, seed)?;
    ensure(job.exit_code() == 0, "reserved job")?;
    Ok(job)
}

// J2 overtakes J1, which is still being prepared. While J2 is integrated, J3
// becomes ready before J1, but the priority belongs to J1.
fn readiness(c: &Catalog) -> Result<(), Message> {
    let mut s = begin(c, add(&["009a", "010", "abcd0001", "012", "abcd0002"]))?;
    let reason = |s: &Session, node: &str| {
        let wait = wait(s, node);
        let kind = wait[0]["kind"].as_str().unwrap_or_default().to_owned();
        let on = wait[0]["nodeId"].as_str().unwrap_or_default().to_owned();
        (kind, on)
    };
    let expect = |s: &Session, node: &str, kind: &str, on: &str| {
        let actual = reason(s, node);
        ensure(
            actual == (kind.to_owned(), on.to_owned()),
            &format!("expected {node} to wait for {kind} {on}, got {actual:?}"),
        )
    };
    expect(&s, "J3/@base", "maxParallel", "")?;
    expect(&s, "J4/@base", "dependency", "J1")?;
    expect(&s, "J5/@base", "barrier", "M1-1")?;

    prepare(&mut s, "J2", Some(Integrate))?;
    ensure(
        integrations(&s)? == ["J2"] && s.state.latest("J1/verify").is_none(),
        "INV-028: a ready job waited for the preparation of J1",
    )?;
    // Only a ready candidate waits for the integration.
    expect(&s, "J1/candidate", "dependency", "J1/verify")?;
    expect(&s, "M1-1/audit", "call", "M1-1")?;
    // One slot belongs to the integration. J1 releases the other one on a question.
    let action = s.state.latest("J1/@base").unwrap().clone();
    let outcome = automatic(&s, &action);
    finish(&mut s, &action, outcome)?;
    prepare(&mut s, "J1", Some(Author))?;
    let author = s.state.latest("J1/impl").unwrap().clone();
    finish(&mut s, &author, blocked("which one?"))?;
    prepare(&mut s, "J3", None)?;
    expect(&s, "J3/candidate", "barrier", "J2/deliver")?;
    reply(&mut s, "J1", Answer::Text("this one".into()))?;
    prepare(&mut s, "J1", None)?;
    expect(&s, "J1/candidate", "barrier", "J2/deliver")?;
    let status = json!(s.summary("run", true, s.time()));
    ensure(
        integrations(&s)? == ["J2"]
            && status["order"] == json!([])
            && status["nodes"].is_null()
            && ["J1/candidate", "J3/candidate"]
                .iter()
                .all(|id| s.state.status(id) == Some(&Status::Waiting)),
        "INV-028: a second integration started or a progressing one held the queue",
    )?;

    prepare(&mut s, "J2", None)?;
    deliveries(&s, &["J2"])?;
    ensure(
        integrations(&s)? == ["J2", "J1"],
        "INV-028: readiness order displaced the priority",
    )?;
    expect(&s, "J3/candidate", "barrier", "J1/deliver")?;
    settle(&mut s, 0)?;
    let order = integrations(&s)?;
    ensure(
        s.closed() && order == ["J2", "J1", "J3", "J4", "J5"],
        &format!("INV-028: unexpected order {order:?}"),
    )?;
    deliveries(&s, &["J2", "J1", "J3", "J4", "J5"])?;
    s.replay()
}

pub(super) fn parallel(seed: u64) -> Result<Session, Message> {
    readiness(&catalog()?)?;
    let mut s = composition(&catalog()?)?;
    s.replay()?;
    s.apply(
        &mut Memory::snapshot(&s).journal(),
        "run",
        Event::Begin {
            run_id: "run".into(),
        },
        seed,
    )?;
    ensure(s.state.running().count() == 2, "parallel checkout")?;
    Ok(s)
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

fn begin(c: &Catalog, a: Add) -> Result<Session, Message> {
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

pub(super) fn send(s: &mut Session, event: Event) -> Result<(), Message> {
    at(s, 1, event)
}

fn at(s: &mut Session, time: u64, event: Event) -> Result<(), Message> {
    let mut db = Memory::snapshot(s);
    s.apply(&mut db.journal(), "run", event, time)?;
    loop {
        let Some((attempt_id, site)) = s
            .state
            .reservations()
            .find(|a| s.state.can_admit(a))
            .map(|a| (a.attempt_id.clone(), super::site(&s.plan, a)))
        else {
            break;
        };
        s.apply(
            &mut db.journal(),
            "run",
            Event::Admit { attempt_id, site },
            time,
        )?;
    }
    Ok(())
}

fn answer(s: &mut Session, reply: Answer) -> Result<(), Message> {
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

fn restart(s: &mut Session) -> Result<(), Message> {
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

// Follow the integration through the journal without asking the scheduler.
// Acceptance or removal of the job gives it back. An integrated job never
// returns to its author.
pub(super) fn integrations(s: &Session) -> Result<Vec<String>, Message> {
    let mut selected = Vec::<String>::new();
    let mut holder = None::<String>;
    let mut head = s.plan.queue.as_ref().unwrap().git().base.clone();
    for (index, record) in s.history.iter().enumerate() {
        if let Some(job) = &holder {
            let revoked = match &record.event {
                Event::Revise { plan, .. } => !plan.nodes.contains_key(job),
                _ => false,
            };
            let changes = |role: &str| {
                record
                    .changes
                    .iter()
                    .filter(|(id, _)| s.plan.job(id) == job)
                    .find(|(id, _)| id.ends_with(role))
                    .map(|(_, status)| status)
            };
            let accepted = match changes("/deliver") {
                Some(Status::Succeeded { outputs }) => outputs.get("commit"),
                _ => None,
            };
            if let Some(commit) = accepted {
                head = commit.value.as_str().unwrap().into();
            }
            if changes("/verify").is_some() {
                return Err(
                    format!("INV-028: record {index} took {job} back to its author").into(),
                );
            }
            if revoked || accepted.is_some() {
                holder = None;
            }
        }
        for a in record.actions.iter().filter_map(|i| match i {
            Intent::Start(a) if a.node_id.ends_with("/candidate") => Some(a),
            _ => None,
        }) {
            let target = &a.work.as_ref().unwrap().target;
            if holder.as_ref().is_some_and(|job| job != &a.job_id) || *target != head {
                return Err(format!(
                    "INV-028: record {index} dispatched {} to {target}, expected the only integration on {head}, holder {holder:?}",
                    a.attempt_id
                )
                .into());
            }
            if holder.is_none() {
                holder = Some(a.job_id.clone());
                selected.push(a.job_id.clone());
            }
        }
    }
    Ok(selected)
}

// The last confirmed outcome of an attempt and the record that brought it.
fn result<'a>(s: &'a Session, id: &str) -> Option<(usize, &'a Outcome)> {
    s.history
        .iter()
        .enumerate()
        .rev()
        .find_map(|(index, r)| match &r.event {
            Event::Finished {
                attempt_id,
                outcome,
                ..
            }
            | Event::Reconciled {
                attempt_id,
                outcome,
                ..
            } if attempt_id == id && !matches!(outcome, Outcome::Unknown { .. }) => {
                Some((index, outcome))
            }
            _ => None,
        })
}

// The successful project checks of one commit. Each ran in a worktree opened
// for this very commit, never in the worktree of the author.
pub(super) fn project_checks<'a>(s: &'a Session, job: &str, commit: &str) -> Vec<&'a Action> {
    let made = |a: &Action| match (a.work.as_ref().unwrap().phase, result(s, &a.attempt_id)) {
        (Copy, Some((_, Outcome::Completed { .. }))) => a.work.as_ref().unwrap().base == commit,
        (
            Integrate | Seal,
            Some((
                _,
                Outcome::Fact {
                    fact: Fact::Candidate { commit: sha, .. },
                },
            )),
        ) => sha == commit,
        _ => false,
    };
    let opened: Vec<_> = [Copy, Integrate, Seal]
        .into_iter()
        .flat_map(|p| actions(s, p))
        .filter(|a| a.job_id == job && made(a))
        .collect();
    [Verify, Recheck]
        .into_iter()
        .flat_map(|p| actions(s, p))
        .filter(|a| {
            let w = a.work.as_ref().unwrap();
            let at = result(s, &a.attempt_id);
            a.job_id == job
                && a.assignment.uses == "git.verify"
                && w.candidate == commit
                && matches!(at, Some((_, Outcome::Completed { .. })))
                && opened.iter().any(|o| {
                    o.node_id == a.node_id
                        && o.work.as_ref().unwrap().slot == w.slot
                        && result(s, &o.attempt_id).map(|r| r.0) < at.map(|r| r.0)
                })
        })
        .collect()
}

pub(super) struct Acceptance<'a> {
    pub job: &'a str,
    pub base: &'a str,
    pub commit: &'a str,
    pub series: bool,
}

// Read acceptance records in journal order, independently of the result
// projection. A delivery and the next assignment may share one decision. Only
// the series moves its base.
pub(super) fn acceptances(s: &Session) -> Result<Vec<Acceptance<'_>>, Message> {
    integrations(s)?;
    let q = s.plan.queue.as_ref().unwrap();
    let mut head = q.git().base.as_str();
    let mut accepted = Vec::new();
    for (index, record) in s.history.iter().enumerate() {
        for (job, chain) in &q.chains {
            let Some(Status::Succeeded { outputs }) = record.changes.get(&chain.deliver) else {
                continue;
            };
            let id = match &record.event {
                Event::Finished {
                    attempt_id,
                    outcome: Outcome::Completed { .. },
                    ..
                }
                | Event::Reconciled {
                    attempt_id,
                    outcome: Outcome::Completed { .. },
                    ..
                } => attempt_id,
                _ => {
                    return Err(
                        format!("INV-027: {job} accepted without successful CheckTarget").into(),
                    );
                }
            };
            let a = s
                .state
                .assigned(id)
                .ok_or("INV-027: missing acceptance assignment")?;
            let work = a.work.as_ref().unwrap();
            let series = chain.candidate.is_some();
            let base = if series { head } else { &q.git().base };
            let port = |key: &str, value: &str| {
                outputs.get(key).is_some_and(|m| {
                    m.source == format!("{}.{key}", chain.deliver)
                        && m.attempt_id.as_ref() == Some(id)
                        && m.version == index as u64 + 1
                        && m.value == value
                })
            };
            if work.phase != CheckTarget
                || a.node_id != chain.deliver
                || &a.job_id != job
                || work.target != base
                || outputs.len() != 2
                || !port("base", base)
                || !port("commit", &work.candidate)
                || s.state.status(&chain.deliver) != record.changes.get(&chain.deliver)
            {
                return Err(format!(
                    "INV-027: {id} expected atomic {base} → {}, got inconsistent outputs",
                    work.candidate
                )
                .into());
            }
            let commit = work.candidate.as_str();
            let checks = project_checks(s, job, commit);
            if !checks
                .iter()
                .any(|a| result(s, &a.attempt_id).is_some_and(|r| r.0 < index))
            {
                return Err(format!(
                    "INV-027: {job} accepted {commit} without a check of a clean copy"
                )
                .into());
            }
            if accepted.iter().any(|a: &Acceptance| a.job == job) {
                return Err(format!("INV-027: {job} was accepted twice").into());
            }
            if series {
                head = commit;
            }
            accepted.push(Acceptance {
                job,
                base,
                commit,
                series,
            });
        }
    }
    Ok(accepted)
}

// The series in the order of acceptance. The result of the run and its order
// describe nothing else, while every accepted job keeps its own pair.
pub(super) fn deliveries(s: &Session, expected: &[&str]) -> Result<(), Message> {
    let accepted = acceptances(s)?;
    let series: Vec<_> = accepted.iter().filter(|a| a.series).collect();
    let summary = s.summary("run", false, s.time());
    let mut chains = s.plan.queue.as_ref().unwrap().chains.values();
    let integrated = chains.any(|c| c.candidate.is_some());
    let head = series.last().map(|a| a.commit);
    let view = summary.git_result.as_ref();
    if !series.iter().map(|a| a.job).eq(expected.iter().copied())
        || summary.order != expected
        || view.is_some() != integrated
        || view.and_then(|r| r.result_sha.as_deref()) != head
    {
        return Err(format!(
            "INV-028: expected {expected:?} with head {head:?}, got {:?} and {:?}",
            summary.order,
            view.map(|r| &r.result_sha)
        )
        .into());
    }
    for row in summary.jobs.iter().chain(&summary.audits) {
        let pair = accepted.iter().find(|a| a.job == row.job_id);
        let shown = row.accepted.as_ref();
        ensure(
            shown.map(|v| (v.comparison.base_sha.as_str(), v.candidate_sha.as_deref()))
                == pair.map(|a| (a.base, Some(a.commit)))
                && shown.is_none_or(|v| v.stage == crate::app::delivery::Stage::Included),
            &format!("INV-028: {} shows another accepted pair", row.job_id),
        )?;
    }
    Ok(())
}

// The accepted jobs outside the series.
pub(super) fn separately(s: &Session, expected: &[&str]) -> Result<(), Message> {
    let accepted = acceptances(s)?;
    let jobs: Vec<_> = accepted
        .iter()
        .filter(|a| !a.series)
        .map(|a| a.job)
        .collect();
    ensure(
        jobs == expected,
        &format!("INV-028: expected independent {expected:?}, got {jobs:?}"),
    )
}

fn prepared(commit: String) -> Outcome {
    let job = crate::app::Counts {
        files_changed: 2,
        additions: 3,
        deletions: 1,
        binary_files: 1,
    };
    fact(Fact::Candidate {
        commit,
        job: Ok(job.clone()),
        series: Ok(job),
    })
}

fn automatic(s: &Session, a: &Action) -> Outcome {
    let w = a.work.as_ref().unwrap();
    let job = s.plan.job(&a.node_id);
    match w.phase {
        Checkout | GroupCheckout => out("base", json!(w.base)),
        CheckCriteria => Outcome::Completed {
            message: s.plan.queue.as_ref().unwrap().editions[job].review(&w.candidate),
            outputs: Map::new(),
        },
        Capture => out(
            "tree",
            json!(format!("T{job}-{}", actions(s, Capture).len())),
        ),
        Commit => prepared(format!("S{job}-{}", actions(s, Commit).len())),
        Integrate if w.base == w.target => prepared(w.source.clone()),
        Integrate => fact(Fact::ReadyToSeal),
        Seal => prepared(format!("C{}", actions(s, Seal).len())),
        Execute if s.plan.nodes[&a.node_id].check => out("accepted", json!(true)),
        _ => ok(),
    }
}

fn finish(s: &mut Session, a: &Action, outcome: Outcome) -> Result<(), Message> {
    let phase = a.work.as_ref().unwrap().phase;
    if let Outcome::Fact {
        fact: Fact::Candidate { commit, .. },
    } = &outcome
    {
        ensure(
            matches!(phase, Commit | Integrate | Seal) && !commit.is_empty(),
            "candidate evidence violates its contract",
        )?;
    }
    send(s, finished(a, outcome))
}

pub(super) fn success(s: &Session, a: &Action) -> Event {
    finished(a, automatic(s, a))
}

fn finished(a: &Action, outcome: Outcome) -> Event {
    let phase = a.work.as_ref().unwrap().phase;
    let mut diagnostics = Diagnostics {
        workspace: Some(format!("/virtual/{}", a.work.as_ref().unwrap().slot)),
        ..super::stopped()
    };
    if phase == Resolve && !a.work.as_ref().unwrap().conflicts.is_empty() {
        let (before, after) = match (&a.turn, &outcome) {
            (Turn::Answer { .. }, _) => ("owner", "owner"),
            (_, Outcome::Blocked { .. }) => ("conflict", "conflict"),
            _ => ("conflict", "agent"),
        };
        diagnostics.conflict_versions = Some(Ok([before.into(), after.into()]));
    }
    if matches!(phase, Author | Resolve | Execute | GroupExecute) {
        if matches!(outcome, Outcome::Completed { .. }) && a.assignment.provider().is_some() {
            diagnostics.agent_fact = Some(crate::app::AgentFact::Response);
            diagnostics.program_start = Some(crate::app::ProgramStart::Confirmed);
            diagnostics.exit_code = Some(0);
        }
        diagnostics.session = Some(
            a.session
                .clone()
                .unwrap_or_else(|| format!("session-{}", a.attempt_id)),
        );
    }
    if let Outcome::Completed { outputs, .. } = &outcome {
        for port in a.artifact_ports() {
            if outputs.contains_key(port) {
                diagnostics.artifacts.insert(
                    port.clone(),
                    format!("digest-{}", a.attempt_id.replace(':', "-")),
                );
            }
        }
        if outputs.contains_key("attachment") {
            diagnostics
                .artifacts
                .entry("attachment".into())
                .or_insert_with(|| "digest".into());
        }
    }
    if matches!(outcome, Outcome::Failed { .. }) {
        if a.assignment.provider().is_some() {
            diagnostics.program_start = Some(crate::app::ProgramStart::Confirmed);
        }
        diagnostics.exit_code = Some(1);
        diagnostics.stdout = "stdout diagnostic".into();
        diagnostics.stderr = "stderr diagnostic".into();
    }
    Event::Finished {
        attempt_id: a.attempt_id.clone(),
        outcome,
        diagnostics,
    }
}

fn drive(
    s: &mut Session,
    seed: u64,
    mut respond: impl FnMut(&Session, &Action, Phase) -> Option<Outcome>,
) -> Result<(), Message> {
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
        if (seed ^ i) % 2 == 1 {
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

fn settle(s: &mut Session, seed: u64) -> Result<(), Message> {
    drive(s, seed, |s, a, _| Some(automatic(s, a)))
}

// Finish the actions of one job until it reaches a phase or has to wait.
fn prepare(s: &mut Session, job: &str, until: Option<Phase>) -> Result<(), Message> {
    loop {
        let running = s
            .state
            .nodes()
            .find(|(id, status)| s.plan.job(id) == job && matches!(status, Status::Running { .. }));
        let Some((node, _)) = running else {
            return ensure(until.is_none(), &format!("{job} did not reach {until:?}"));
        };
        let action = s.state.latest(node).unwrap().clone();
        if until == Some(action.work.as_ref().unwrap().phase) {
            return Ok(());
        }
        let outcome = automatic(s, &action);
        finish(s, &action, outcome)?;
    }
}

pub(super) fn direct_delivery(seed: u64) -> Result<Session, Message> {
    let project = include_str!("../../examples/implement/autopilot.toml");
    let catalog = Catalog::read(project, &Map::new())?;
    let mut s = begin(&catalog, add(&["010"]))?;
    settle(&mut s, seed)?;

    let issued = s
        .history
        .iter()
        .flat_map(|r| &r.actions)
        .filter(|action| matches!(action, Intent::Start(_)))
        .count();
    let counts = &serde_json::json!(s.summary("run", false, s.time()))["counts"];
    ensure(
        s.exit_code() == 0
            && counts["jobs"] == 1
            && counts["nodes"] == 8
            && issued == 12
            && counts["attempts"] == issued
            && counts["repairs"] == json!({})
            && counts["retries"] == json!({})
            && actions(&s, Author).len() == 1
            && actions(&s, Capture).len() == 1,
        &format!("direct delivery counts {counts}"),
    )?;

    let checks = actions(&s, Verify);
    let [check] = checks.as_slice() else {
        return Err("INV-027: expected exactly one check of a direct commit".into());
    };
    let w = check.work.as_ref().unwrap();
    ensure(
        actions(&s, Recheck).is_empty()
            && project_checks(&s, "J1", &w.candidate).len() == 1
            && actions(&s, Integrate)[0].inputs["source"].value == w.candidate
            && actions(&s, CheckCriteria).is_empty()
            && s.step("J1/deliver").questions.is_empty()
            && actions(&s, CheckTarget)
                .first()
                .is_some_and(|a| a.inputs["candidate"].value == w.candidate),
        "INV-027: expected automatic acceptance of the commit checked once",
    )?;
    deliveries(&s, &["J1"])?;

    let author = &actions(&s, Author)[0].attempt_id;
    let capture = &actions(&s, Capture)[0].attempt_id;
    let detail = super::public("inspect", s.inspect("J1", "run", false)?)?;
    let final_view = s.summary("run", false, s.time());
    ensure(
        final_view.progress.kind == crate::app::view::Kind::Completed,
        "typed completion",
    )?;
    let final_json = super::public("status", &final_view)?;
    ensure(
        final_json["gitResult"]["filesChanged"] == 2
            && final_json["jobs"][0]["accepted"]["candidateSha"]
                == detail["delivery"]["candidateSha"]
            && final_json["gitResult"]["resultSha"] == detail["delivery"]["candidateSha"],
        "final delivery projection",
    )?;
    let restored: crate::app::view::Summary =
        serde_json::from_value(final_json.clone()).map_err(|e| e.to_string())?;
    ensure(restored == final_view, "owner summary roundtrip")?;
    let mut bad = final_json;
    bad["progress"]["kind"] = json!("unsupported");
    ensure(
        serde_json::from_value::<crate::app::view::Summary>(bad).is_err(),
        "unknown owner progress accepted",
    )?;
    let step = &detail["nodes"]["J1/impl"];
    let first = super::public(
        "inspect",
        s.inspect_attempt(&s.attempt(author)?, "run", false, s.time()),
    )?;
    let next = serde_json::json!(s.inspect_attempt(&s.attempt(capture)?, "run", false, s.time()));

    ensure(
        step["attemptIds"] == json!([author])
            && detail["nodes"]["J1/snapshot"]["attemptIds"] == json!([capture])
            && first["executor"]["kind"] == "agent"
            && first["phase"] == "author"
            && next["phase"] == "capture"
            && next["executor"]["kind"] == "git"
            && next["outcome"]["outputs"]["tree"] == "TJ1-1",
        &format!("author and Git: {first}, {next}"),
    )?;
    Ok(s)
}

fn heavy() -> Add {
    Add {
        workflow: Some("implement-heavy".into()),
        ..add(&["010"])
    }
}

fn with_approval(graph: &str) -> String {
    graph.replace(
        "after = [\"audit\"]",
        r#"after = ["audit","approve"]
[[nodes]]
id="approve"
uses="project.approve@1"
inputs.subject={from="candidate.commit"}
inputs.question={value="Accept?"}"#,
    )
}

fn recheck_project() -> String {
    format!(
        r#"{PROJECT}
[operations."recheck@1"]
kind="agent"
agent="codex"
instruction="Recheck reported issues"
inputs.subject={{type="string"}}
inputs.issues={{type="array"}}
outputs.accepted={{type="boolean"}}"#
    )
}

fn recheck_snapshot() -> String {
    HEAVY
        .replace(
            "id = \"verify\"",
            r#"id="recheck"
uses="recheck@1"
check=true
inputs.subject={from="snapshot.tree"}
inputs.issues={rejections=["performance","architecture"]}
when={nonEmpty="issues"}

[[nodes]]
id = "verify""#,
        )
        .replace(
            "after = [\"architecture\", \"performance\"]",
            "after=['recheck']",
        )
}

pub(super) fn reviews(seed: u64) -> Result<Session, Message> {
    let mut files = workflows();
    files.insert(
        "implement-heavy".into(),
        with_approval(&recheck_snapshot())
            .replace(
                "id = \"architecture\"",
                "id = \"architecture\"\nretry={limit=1,delay='1s',on=['invalidResponse']}",
            )
            .replace("maxRepairs = 1", "maxRepairs = 2")
            .replace("[[nodes]]", "[[nodes]]\ntimeout='10m'")
            .replace("timeout='10m'\nid = \"snapshot\"", "id = \"snapshot\"")
            .replace("timeout='10m'\nid=\"approve\"", "id=\"approve\"")
            .replace("timeout='10m'\nid = \"deliver\"", "id = \"deliver\""),
    );
    let project = recheck_project().replace(
        "[operations.\"project.arch-review@1\"]\nkind = \"agent\"\nagent = \"codex\"",
        "[agents.arch]\nexecutor='codex'\nargs=['--arch']\n[operations.'project.arch-review@1']\nkind='agent'\nagent='arch'",
    );
    let c = Catalog::read(&project, &files)?;
    switched_repair(&c, seed)?;
    let mut retry = begin(&c, heavy())?;
    let auto_retry = seed == 42;
    let chosen = "J1/architecture";
    drive(&mut retry, seed, |s, a, p| {
        Some(if p == Execute && a.node_id == chosen {
            if auto_retry {
                out("accepted", json!("bad"))
            } else {
                failed()
            }
        } else {
            automatic(s, a)
        })
    })?;
    let first = retry
        .state
        .latest(chosen)
        .ok_or("missing reviewer")?
        .clone();
    ensure(
        actions(&retry, Verify).is_empty()
            && actions(&retry, AcceptCopy)
                .iter()
                .all(|a| a.node_id != chosen),
        "accepted failed reviewer",
    )?;
    if auto_retry {
        ensure(
            retry.retry_proposal("run", chosen).is_err() && retry.state.repairs().is_empty(),
            "automatic competed with manual or repair",
        )?;
        at(&mut retry, 1001, Event::Wake)?;
        ensure(
            retry.state.retries()[chosen] == 1,
            "missing automatic reviewer",
        )?;
    } else {
        let proposal = retry.retry_proposal("run", chosen)?;
        send(&mut retry, proposal.event(0))?;
        send(&mut retry, Event::Wake)?;
    }
    let second = retry.state.latest(chosen).unwrap();
    ensure(
        second.retry.is_some()
            && json!(second.assignment.operation)["args"] == json!(["--arch"])
            && second.session == Some(format!("session-{}", first.attempt_id))
            && second.work == first.work
            && second.inputs == first.inputs
            && second.assignment == first.assignment,
        "review changed copy or session",
    )?;
    settle(&mut retry, seed)?;
    ensure(
        actions(&retry, AcceptCopy)
            .iter()
            .filter(|a| a.node_id == chosen && a.retry.is_none())
            .count()
            == 1
            && actions(&retry, Copy)
                .iter()
                .filter(|a| a.node_id == chosen)
                .count()
                == 1
            && actions(&retry, Execute)
                .iter()
                .filter(|a| a.node_id == "J1/performance")
                .count()
                == 1
            && actions(&retry, Capture).len() == 1
            && actions(&retry, Verify).len() == 1,
        "retry bypassed acceptance or repeated snapshot",
    )?;
    retry.replay()?;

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
        let detail = serde_json::json!(s.inspect_attempt(&attempt, "run", false, s.time()));
        let phase = a.work.as_ref().unwrap().phase;
        let expected = match phase {
            PrepareBase | Prepare | Verify | Recheck => "command",
            Author | Execute => "agent",
            _ => "git",
        };
        ensure(
            detail["executor"]["kind"] == expected
                && if expected == "git" || phase == PrepareBase {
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
            "request.workspace",
            "request.repair",
            "request.previousOutputs",
        ]
        .iter()
        .all(|part| task.contains(part))
            && !task.contains('$')
            && !task.contains("subagent")
            && !task.contains("Review")
            && authors[0].inputs["spec"].value == "spec/actual/010-inventory.md"
            && authors[0].work.as_ref().unwrap().base == "initial",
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
                && (phase == Author
                    || matches!(
                        step.attempts.last().unwrap().source,
                        crate::app::steps::Source::Git
                    )),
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
        .filter(|a| s.plan.nodes[&a.node_id].check && a.node_id != "J1/recheck")
        .collect();
    let commands = actions(&s, Verify);
    let rechecks: Vec<_> = actions(&s, Execute)
        .into_iter()
        .filter(|a| a.node_id == "J1/recheck")
        .collect();
    let expected:Vec<_>=["J1/architecture","J1/performance"].iter().map(|node|
        json!({"nodeId":node,"attemptId":authors[0].attempt_id,"message":"result accepted","output":"J1/snapshot.tree"})
    ).collect();
    ensure(
        rechecks.len() == 2
            && rechecks.iter().zip(&commands).all(|(a, v)| {
                a.inputs["issues"].value == json!(expected)
                    && a.inputs["subject"] == v.inputs["subject"]
                    && a.session.is_none()
            }),
        "INV-024: expected only confirmed snapshot refusals across a verify failure",
    )?;
    ensure(
        reviewers.len() == 6
            && commands.len() == 2
            && actions(&s, Commit).len() == 2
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
        actions(&s, CheckTarget).is_empty() && s.state.requests().len() == 1,
        "missing approval",
    )?;
    let original = s.state.requests().values().next().unwrap().clone();
    answer(&mut s, Answer::Reject)?;
    ensure(actions(&s, CheckTarget).is_empty(), "reject")?;
    restart(&mut s)?;
    settle(&mut s, seed)?;
    ensure(
        s.state.requests().values().any(|q| {
            q.request_id != original.request_id
                && q.node_id == "J1/approve"
                && q.inputs == original.inputs
                && q.kind == original.kind
        }) && actions(&s, CheckTarget).is_empty(),
        "INV-027: expected a new graph question on the same candidate",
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
    Ok(s)
}

fn audit_range(s: &Session, audit: &Action, first: &str, last: &str) -> Result<(), Message> {
    for (job, port) in [(first, "base"), (last, "commit")] {
        let node = format!("{job}/deliver");
        if !matches!(s.state.status(&node), Some(Status::Succeeded { outputs })
            if outputs.get(port).is_some_and(|m| audit.inputs.get(port) == Some(m)))
        {
            return Err(format!(
                "INV-028: expected {} to receive {node}.{port}",
                audit.attempt_id
            )
            .into());
        }
    }
    Ok(())
}

fn blocked(message: &str) -> Outcome {
    Outcome::Blocked {
        message: message.into(),
    }
}

fn develop(prompt: &str) -> Add {
    Add {
        workflow: Some("develop".into()),
        input: vec![format!("prompt={prompt}")],
        ..Default::default()
    }
}

fn remove(key: &str) -> Edit {
    Edit::Remove {
        key: key.into(),
        abandon: true,
    }
}

fn first(key: &str) -> Edit {
    Edit::Move {
        key: key.into(),
        before: None,
    }
}

fn reply(s: &mut Session, job: &str, answer: Answer) -> Result<(), Message> {
    let request = s.state.requests().values().find(|q| q.job_id == job);
    let request_id = request
        .ok_or_else(|| format!("missing question of {job}"))?
        .request_id
        .clone();
    send(s, Event::Answer { request_id, answer })?;
    send(s, Event::Wake)
}

fn wait(s: &Session, node: &str) -> Value {
    json!(s.summary("run", true, s.time()))["waits"][node].clone()
}

fn group(s: &Session, audit: &str, jobs: &[&str]) -> Result<(), Message> {
    let expected: Names = jobs.iter().map(|j| j.to_string()).collect();
    let actual = &s.plan.queue.as_ref().unwrap().audits[audit].group;
    let status = json!(s.summary("run", true, s.time()));
    if *actual != expected
        || !status["audits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["jobId"] == audit && a["group"] == json!(expected))
    {
        return Err(format!("expected {audit} after {expected:?}, got {actual:?}").into());
    }
    let prepare = &s.plan.nodes[&format!("{audit}/@base")];
    ensure(
        prepare.needs == jobs.iter().map(|j| format!("{j}/deliver")).collect(),
        "the bounds of a group are available before all of its deliveries",
    )
}

// J1 and J2 are issued, J3 stands between them. Raising J5 moves it into the
// current group in place of J3.
fn regrouping(seed: u64) -> Result<(), Message> {
    let c = Catalog::read(&PROJECT.replace("every = 4", "every = 3"), &workflows())?;
    let mut s = begin(&c, add(&["009a", "010"]))?;
    ensure(
        s.state.issued("J1")
            && s.state.issued("J2")
            && s.plan.queue.as_ref().unwrap().audits.is_empty(),
        "audit of a partial group",
    )?;
    select(&mut s, &c, add(&["abcd0001"]))?;
    change(
        &mut s,
        &c,
        Edit::Move {
            key: "J3".into(),
            before: Some("J2".into()),
        },
    )?;
    select(&mut s, &c, add(&["abcd0002"]))?;
    select(&mut s, &c, develop("extra"))?;
    group(&s, "M1-1", &["J1", "J2", "J3"])?;

    // The references are checked before a start and name no neighbour.
    let plan = super::public("plan", &s.plan)?;
    let outputs = &plan["definitions"]["@group"]["outputs"];
    for node in ["M1-1", "M1-1/audit"] {
        let inputs = &plan["nodes"][node]["inputs"];
        ensure(
            inputs["base"] == json!({"from": "M1-1/@base.base"})
                && inputs[if node == "M1-1" { "head" } else { "commit" }]
                    == json!({"from": "M1-1/@base.head"}),
            &format!("unexpected audit range {inputs}"),
        )?;
    }
    ensure(
        plan["version"] == 3
            && plan["queue"].get("order").is_none()
            && plan["nodes"]["M1-1/@base"]["uses"] == "@group"
            && outputs["base"]["type"] == "string"
            && outputs["head"]["type"] == "string",
        "undeclared bounds of the group",
    )?;

    for key in ["J1", "J2"] {
        ensure(
            change(&mut s, &c, first(key)).is_err_and(|e| e.english().contains("already issued")),
            "moved an issued job",
        )?;
    }
    let preview = s.plan.propose(&s.state, &c, first("J5"))?;
    let before = s.clone();
    change(&mut s, &c, first("J5"))?;
    ensure(
        s.plan == preview.plan && before.plan != s.plan && before.state.statuses().len() > 1,
        "the preview differs from the write",
    )?;
    let regrouped = |s: &Session| {
        group(s, "M1-1", &["J1", "J2", "J5"])?;
        for job in ["J3", "J4"] {
            let node = format!("{job}/@base");
            if s.plan.nodes.contains_key(&node) {
                let reason = wait(s, &node);
                ensure(
                    reason[0]["kind"] == "barrier" && reason[0]["nodeId"] == "M1-1",
                    &format!("{job} does not wait for the audit: {reason}"),
                )?;
            }
        }
        ensure(
            s.plan.nodes["J5/@base"].needs.is_empty(),
            "the raised job still waits for the audit",
        )
    };
    regrouped(&s)?;
    change(&mut s, &c, remove("J3"))?;
    regrouped(&s)?;
    s = Session::restore(s.plan.clone(), s.history.clone())?;
    restart(&mut s)?;
    regrouped(&s)?;

    // J1 asks before its integration, so both neighbours are accepted first.
    let respond = |s: &Session, a: &Action, p: Phase| {
        Some(match p {
            Author if a.job_id == "J1" && s.step("J1/impl").questions.is_empty() => {
                blocked("which one?")
            }
            Execute if a.job_id == "M1-1" && s.step("M1-1/audit").questions.is_empty() => {
                blocked("critical")
            }
            _ => automatic(s, a),
        })
    };
    drive(&mut s, seed, respond)?;
    let order = json!(s.summary("run", true, s.time()))["order"].clone();
    let order: Vec<_> = order
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let (early, late) = (order[0].to_owned(), order[1].to_owned());
    ensure(
        order.len() == 2 && !order.contains(&"J1") && !s.state.issued("M1-1"),
        "a question before the integration held the neighbours",
    )?;
    reply(&mut s, "J1", Answer::Text("this one".into()))?;
    drive(&mut s, seed, respond)?;
    deliveries(&s, &[&early, &late, "J1"])?;
    let audit = s.state.latest("M1-1/audit").ok_or("missing audit")?.clone();
    audit_range(&s, &audit, &early, "J1")?;
    let head = audit.inputs["commit"].value.as_str().unwrap();
    let opened = actions(&s, Checkout)
        .into_iter()
        .find(|a| a.job_id == "M1-1")
        .ok_or("missing audit worktree")?;
    let view = json!(s.summary("run", true, s.time()));
    ensure(
        opened.work.as_ref().unwrap().base == head
            && audit.work.as_ref().unwrap().base == head
            && audit.inputs["base"].value == "initial"
            && view["audits"][0]["base"]["outputs"]["head"]["source"] == "J1/deliver.commit",
        "the audit worktree does not match its head",
    )?;

    // The plan still lists the group by its members, not by the acceptance.
    select(&mut s, &c, develop("later"))?;
    group(&s, "M1-1", &["J1", "J2", "J5"])?;
    ensure(
        change(&mut s, &c, remove("J2")).is_err_and(|e| e.english().contains("already delivered")),
        "removed accepted delivery",
    )?;
    send(&mut s, Event::Wake)?;
    ensure(
        !s.state.issued("J4") && !s.state.issued("J6"),
        "INV-028: the next group started during the audit",
    )?;
    reply(&mut s, "M1-1", Answer::Text("fine".into()))?;
    settle(&mut s, seed)?;
    let order = json!(s.summary("run", true, s.time()))["order"].clone();
    ensure(
        s.closed()
            && s.exit_code() == 0
            && order.as_array().is_some_and(|o| o.len() == 5)
            && actions(&s, Checkout)
                .iter()
                .filter(|a| a.job_id == "M1-1")
                .count()
                == 1,
        "the rest of the queue did not follow the audit",
    )?;
    s.replay()
}

fn shared_boundary(seed: u64) -> Result<(), Message> {
    let project = PROJECT.replace(
        "every = 4",
        "every = 2\nworkflow = \"whole\"\n[[milestones]]\nevery = 2",
    );
    let mut files = workflows();
    files.insert("whole".into(), "version=1\n[[nodes]]\nid='read'\nuses='project.report@1'\ninputs.topic={value='whole repository'}".into());
    let c = Catalog::read(&project, &files)?;
    let mut s = begin(&c, add(&["009a", "010", "abcd0001"]))?;
    drive(&mut s, seed, |s, a, p| {
        Some(if p == Execute {
            blocked("check")
        } else {
            automatic(s, a)
        })
    })?;
    ensure(
        s.plan.nodes["J3/@base"].needs == Names::from(["M1-1".into(), "M2-1".into()])
            && s.state.requests().len() == 2,
        "expected two audits on one boundary",
    )?;
    for (done, open) in [("M1-1", "M2-1"), ("M2-1", "")] {
        ensure(
            !s.state.issued("J3"),
            "INV-028: one of two audits opened the next group",
        )?;
        reply(&mut s, done, Answer::Text("fine".into()))?;
        drive(&mut s, seed, |s, a, _| {
            (a.job_id == done).then(|| automatic(s, a))
        })?;
        ensure(
            open.is_empty() || wait(&s, "J3/@base")[0]["nodeId"] == open,
            "the remaining audit is not the reason to wait",
        )?;
    }
    ensure(s.state.issued("J3"), "the next group did not start")?;
    settle(&mut s, seed)?;
    ensure(s.closed(), "the last delivery did not finish")
}

// Another kind of job neither takes a place in a group nor waits for an audit.
fn assignments(seed: u64) -> Result<(), Message> {
    let c = Catalog::read(&PROJECT.replace("every = 4", "every = 2"), &workflows())?;
    let mut s = begin(&c, report("same"))?;
    drive(&mut s, seed, |s, a, p| {
        Some(if p == Execute {
            blocked("Hold")
        } else {
            automatic(s, a)
        })
    })?;
    ensure(s.state.requests().len() == 1, "expected blocked J1")?;
    let after = |key: &str, job: Add| Add {
        after: Names::from([key.into()]),
        ..job
    };
    select(&mut s, &c, after("J1", add(&["010"])))?;
    select(&mut s, &c, add(&["009a"]))?;
    select(&mut s, &c, after("J1", report("same")))?;
    select(&mut s, &c, add(&["abcd0001", "abcd0002"]))?;
    group(&s, "M1-1", &["J2", "J3"])?;

    // A new dependency of an unissued job moves it to the group behind.
    select(
        &mut s,
        &c,
        after(
            "J5",
            Add {
                replace: true,
                ..add(&["010"])
            },
        ),
    )?;
    group(&s, "M1-1", &["J3", "J5"])?;
    ensure(
        s.plan.nodes["J2/@base"].needs == Names::from(["J5".into(), "M1-1".into()]),
        "an explicit dependency was lost in the new group",
    )?;
    send(&mut s, Event::Wake)?;
    settle(&mut s, seed)?;
    let accepted: Vec<_> = integrations(&s)?;
    let members =
        |range: std::ops::Range<usize>| accepted[range].iter().cloned().collect::<Names>();
    ensure(
        accepted.len() == 4
            && members(0..2) == Names::from(["J3".into(), "J5".into()])
            && members(2..4) == Names::from(["J2".into(), "J6".into()])
            && !s.state.issued("J4")
            && s.state.requests().len() == 1,
        "INV-028: a group waited for an unrelated question or for its priority",
    )?;
    // J2 has a higher priority than the members of the group before it.
    select(&mut s, &c, develop("tail"))?;
    group(&s, "M1-1", &["J3", "J5"])?;
    reply(&mut s, "J1", Answer::Text("continue".into()))?;
    settle(&mut s, seed)?;
    ensure(s.closed(), "the job without a delivery did not finish")?;
    s.replay()?;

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
        select(&mut s, &c, add(&["010"])).is_err()
            && actions(&s, Checkout).iter().any(|a| a.job_id == "J2"),
        "removed key reimported or history lost",
    )
}

// Two ready authors on the same head. Keep the first export open across
// the second acceptance, then fail it and recover from the journal.
fn audit_delivery(seed: u64, first: &str, last: &str) -> Result<(), Message> {
    let project = PROJECT
        .replace("maxParallel = 2", "maxParallel = 4")
        .replace("every = 4", "every = 2")
        + "\n[[milestones]]\nevery=2\nworkflow='audit'\n[operations.'ship@1']\nkind='workflow'\nworkflow='git-delivery'";
    let mut files = workflows();
    files.get_mut("audit").unwrap().push_str(
        r#"
[[nodes]]
id="ship"
uses="ship@1"
after=["audit"]
[[nodes]]
id="export"
uses="project.audit@1"
inputs.commit={from="ship.commit"}
"#,
    );
    files.insert(
        "patch".into(),
        apart(include_str!("../development/develop.toml")),
    );
    let c = Catalog::read(&project, &files)?;
    let mut s = begin(&c, add(&["009a", "010"]))?;
    for job in ["J1", "J2"] {
        prepare(&mut s, job, None)?;
    }
    for id in [first, last] {
        prepare(&mut s, id, Some(Author))?;
    }
    let running = actions(&s, Author)
        .into_iter()
        .filter(|a| a.job_id == first || a.job_id == last)
        .cloned()
        .collect::<Vec<_>>();
    ensure(running.len() == 2, "expected parallel audit authors")?;
    for a in &running {
        audit_range(&s, a, "J1", "J2")?;
        ensure(
            a.work.as_ref().unwrap().base == a.inputs["commit"].value,
            "audit started on another head",
        )?;
    }

    for addition in [
        develop("third"),
        develop("fourth"),
        Add {
            workflow: Some("patch".into()),
            ..develop("apart")
        },
    ] {
        select(&mut s, &c, addition)?;
    }
    send(&mut s, Event::Wake)?;
    prepare(&mut s, "J5", None)?;
    separately(&s, &["J5"])?;
    for a in &running {
        ensure(
            s.state.latest(&a.node_id) == Some(a),
            "queue edit replaced an active audit",
        )?;
    }
    prepare(&mut s, first, Some(Integrate))?;
    prepare(&mut s, last, None)?;
    deliveries(&s, &["J1", "J2"])?;
    prepare(&mut s, first, Some(Execute))?;
    prepare(&mut s, last, None)?;
    let order = ["J1", "J2", first, last];
    deliveries(&s, &order)?;
    let export = format!("{first}/export");
    let action = s.state.latest(&export).ok_or("missing export")?.clone();
    finish(&mut s, &action, failed())?;
    settle(&mut s, seed)?;
    restart(&mut s)?;
    deliveries(&s, &order)?;
    let blockers = wait(&s, "J3/@base");
    ensure(
        !s.state.issued("J3")
            && !s.state.issued("J4")
            && blockers
                .as_array()
                .is_some_and(|w| w.len() == 1 && w[0]["nodeId"] == first)
            && matches!(s.state.status(last), Some(Status::Succeeded { .. })),
        &format!("INV-028: expected only {first} to hold the next group, got {blockers}"),
    )?;
    answer(&mut s, Answer::Approve)?;
    prepare(&mut s, first, None)?;
    deliveries(&s, &order)?;
    let head = acceptances(&s)?.last().unwrap().commit;
    for job in ["J3", "J4"] {
        let checkout = s
            .state
            .latest(&format!("{job}/@base"))
            .ok_or("next group not started")?;
        ensure(
            checkout.work.as_ref().unwrap().base == head,
            "INV-028: next checkout lost the last audit",
        )?;
    }
    for phase in [Integrate, CheckTarget] {
        ensure(
            actions(&s, phase)
                .iter()
                .filter(|a| a.job_id == first || a.job_id == last)
                .map(|a| a.job_id.as_str())
                .eq([first, last]),
            "INV-028: repeated audit delivery",
        )?;
    }
    prepare(&mut s, "J3", None)?;
    prepare(&mut s, "J4", None)?;
    settle(&mut s, seed)?;
    for id in ["M1-2", "M2-2"] {
        group(&s, id, &["J3", "J4"])?;
        audit_range(
            &s,
            s.state.latest(&format!("{id}/audit")).unwrap(),
            "J3",
            "J4",
        )?;
    }
    ensure(
        s.exit_code() == 0 && acceptances(&s)?.len() == 9,
        "audit series incomplete",
    )
}

fn overlapping_audits() -> Result<(), Message> {
    let project = format!(
        "{PROJECT}\n[[milestones]]\nevery=2\nworkflow='audit'\n[operations.'ship@1']\nkind='workflow'\nworkflow='git-delivery'"
    );
    let mut files = workflows();
    files
        .get_mut("audit")
        .unwrap()
        .push_str("\n[[nodes]]\nid='ship'\nuses='ship@1'\nafter=['audit']");
    let c = Catalog::read(&project, &files)?;
    let mut s = begin(&c, add(&["009a", "010", "012", "abcd0001"]))?;
    for id in ["J1", "J2", "M2-1", "J3", "J4", "M1-1", "M2-2"] {
        prepare(&mut s, id, None)?;
    }
    deliveries(&s, &["J1", "J2", "M2-1", "J3", "J4", "M1-1", "M2-2"])?;
    group(&s, "M1-1", &["J1", "J2", "J3", "J4"])?;
    group(&s, "M2-2", &["J3", "J4"])?;
    audit_range(&s, s.state.latest("M1-1/audit").unwrap(), "J1", "J4")?;
    audit_range(&s, s.state.latest("M2-2/audit").unwrap(), "J3", "J4")
}

fn audit_cycles() -> Result<(), Message> {
    let project = format!(
        "{PROJECT}\n[operations.'write@1']\nkind='external'\nargv=['write']\noutputs.text={{type='string'}}"
    );
    let mut files = workflows();
    let audit = files.get_mut("audit").unwrap();
    for (author, other) in [("a", "b"), ("b", "a")] {
        // Each observer waits for one verdict. Grouping parallel checks
        // creates a cycle only after both authors have their review edges.
        audit.push_str(&format!(
            r#"
[[nodes]]
id="{author}"
uses="write@1"
[[nodes]]
id="{author}1"
uses="project.arch-review@1"
inputs.subject={{from="{author}.text"}}
check=true
[[nodes]]
id="{author}2"
uses="project.perf-review@1"
inputs.subject={{from="{author}.text"}}
check=true
after=["{other}3"]
[[nodes]]
id="{author}3"
uses="project.report@1"
inputs.topic={{value="ok"}}
after=["{author}1"]
"#
        ));
    }
    let graph = audit.clone();
    let c = Catalog::read(&project, &files)?;
    let mut s = empty(&c);
    let before = s.history.clone();
    ensure(
        select(&mut s, &c, add(&["009a"]))
            .is_err_and(|e| e.english().contains("cyclic") && e.english().contains("audit"))
            && s.history == before,
        "accepted a cycle through the new audit checks",
    )?;

    let plain = graph.replace("check=true", "");
    files.insert("audit".into(), plain.clone());
    let c = Catalog::read(&project, &files)?;
    let mut s = empty(&c);
    select(&mut s, &c, add(&["009a", "010", "012", "abcd0001"]))?;
    ensure(
        s.plan.nodes.contains_key("M1-1/a3"),
        "missing unreviewed audit",
    )?;
    files.insert(
        "audit".into(),
        plain
            .replace("after=[\"a1\"]", "after=[\"a2\"]")
            .replace("after=[\"b1\"]", "after=[\"b2\"]"),
    );
    ensure(
        Catalog::read(&project, &files)
            .is_err_and(|e| Message::from(e).english().contains("cycle")),
        "accepted a cycle without checks",
    )
}

pub(super) fn barriers(seed: u64) -> Result<Session, Message> {
    audit_cycles()?;
    audit_delivery(seed, "M1-1", "M2-1")?;
    audit_delivery(seed, "M2-1", "M1-1")?;
    overlapping_audits()?;
    regrouping(seed)?;
    shared_boundary(seed)?;
    assignments(seed)?;
    let c = Catalog::read(PROJECT, &workflows())?;
    for question in [true, false] {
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
        if question {
            select(&mut s, &c, add(&["abcd0002"]))?;
            send(&mut s, Event::Wake)?;
        }
        drive(&mut s, seed, |s, a, p| {
            Some(if p == Execute && a.node_id.starts_with("M1-1/") {
                if question {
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
        // J3 depends on J1 and J2. The other pairs may finish in any order.
        let order = integrations(&s)?;
        let mut order: Vec<_> = order.iter().map(String::as_str).collect();
        let place = |job: &str| order.iter().position(|id| *id == job);
        ensure(
            order.len() == 4 && place("J3") > place("J1") && place("J3") > place("J2"),
            "INV-028: an explicit dependency was overtaken",
        )?;
        let events = actions(&s, Execute);
        let audit = events.first().ok_or("missing audit")?;
        deliveries(&s, &order)?;
        audit_range(&s, audit, order[0], order[3])?;
        ensure(
            events.len() == 1 && !s.closed() && !s.state.issued("J5"),
            "INV-028: next group started before successful audit",
        )?;
        if question {
            let mut updated = inventory();
            let record = updated.items.remove("010").unwrap();
            updated.accepted.insert(
                "010".into(),
                crate::app::Proof {
                    revision: record.revision,
                    ..Default::default()
                },
            );
            let mut copy = s.clone();
            let again = clients::add(&mut copy, &updated, add(&["010"]), false)?;
            ensure(
                copy.plan == s.plan
                    && copy.history == s.history
                    && again["change"]["reused"] == json!(["J2"]),
                "duplicate after delivery during audit",
            )?;
            let moved = clients::edit(
                &mut copy,
                &updated,
                Change::Move {
                    key: "J5".into(),
                    before: None,
                },
            )?;
            ensure(
                moved["started"] == true
                    && moved["change"]["jobId"] == "J5"
                    && moved["queue"]["jobs"][0]["jobId"] == "J5"
                    && moved["queue"]["order"] == json!(order)
                    && moved["change"]["before"]["order"] == json!(order)
                    && !copy.state.issued("J5"),
                "move changed the accepted history during audit",
            )?;
            let waits = serde_json::json!(s.summary("run", true, s.time()));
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
            ensure(!s.state.issued("J5"), "INV-028: answer bypassed the audit")?;
            settle(&mut s, seed)?;
            ensure(
                s.closed() && actions(&s, CheckTarget).len() == 5,
                "post audit",
            )?;
            order.push("J5");
            deliveries(&s, &order)?;
        } else {
            select(&mut s, &c, add(&["abcd0002"]))?;
            send(&mut s, Event::Wake)?;
            ensure(
                !s.state.issued("J5"),
                "INV-028: checkout after failed audit",
            )?;
            send(&mut s, Event::Cancel)?;
            ensure(
                s.wait("run", false, false, 0, None)
                    .map(|(code, data)| (code, serde_json::json!(data)))
                    .unwrap()
                    .0
                    == 4
                    && matches!(s.state.status("M1-1/audit").unwrap(), Status::Failed { .. }),
                "abandon lost audit",
            )?;
            let cancelled = super::public("status", s.summary("run", false, s.time()))?;
            ensure(
                cancelled["progress"]["kind"] == "cancelled"
                    && cancelled["gitResult"]["resultSha"].is_string()
                    && cancelled["gitResult"]["complete"] == false,
                "partial result lost after cancellation",
            )?;
            deliveries(&s, &order)?;
            return Ok(s);
        }
    }
    unreachable!()
}

// J1 is taken into the integration and stops there. J2 is ready and waits.
fn stopped_integration(seed: u64) -> Result<(), Message> {
    for mode in ["conflict", "failure", "question", "unknown"] {
        let mut project = PROJECT.to_owned();
        let mut files = workflows();
        if mode == "conflict" {
            project = project.replace("[integration]\nresolve = \"project.resolve@1\"", "");
        }
        if mode == "question" {
            files.insert("implement-heavy".into(), with_approval(HEAVY));
        }
        let c = Catalog::read(&project, &files)?;
        let mut s = begin(&c, heavy())?;
        prepare(&mut s, "J1", Some(Integrate))?;
        select(&mut s, &c, add(&["009a"]))?;
        send(&mut s, Event::Wake)?;
        drive(&mut s, seed, |s, a, p| {
            Some(match (mode, p) {
                ("conflict", Integrate) => fact(Fact::MergeConflict {
                    paths: vec!["file".into()],
                    message: "file".into(),
                    dependency: false,
                }),
                // Only a new commit is prepared and checked again.
                ("failure" | "unknown", Integrate) => fact(Fact::ReadyToSeal),
                ("failure", Prepare) if a.node_id == "J1/candidate" => failed(),
                ("unknown", Recheck) => Outcome::Unknown {
                    message: "interrupted".into(),
                },
                _ => automatic(s, a),
            })
        })?;
        let stopped = wait(&s, "J2/candidate");
        let row = json!(s.summary("run", true, s.time()))["jobs"][1].clone();
        ensure(
            integrations(&s)? == ["J1"]
                && row["progress"]["nodeId"] == "J2/candidate"
                && row["waitingFor"] == stopped[0]["reason"]
                && matches!(s.state.status("J2/verify"), Some(Status::Succeeded { .. }))
                && matches!(s.state.status("J2/candidate"), Some(Status::Held { .. }))
                && stopped[0]["kind"] == "barrier"
                && stopped[0]["nodeId"] == "J1/deliver"
                && stopped[0]["reason"] == "the integration of J1 has stopped",
            &format!("{mode}: a stopped integration let J2 through or hid it: {stopped}"),
        )?;

        // The waiting job can leave without a stop, and J1 keeps its place.
        let mut copy = s.clone();
        change(&mut copy, &c, remove("J2"))?;
        ensure(
            !copy.state.paused()
                && copy.state.integration(&copy.plan) == Some("J1/deliver")
                && copy.state.requests() == s.state.requests(),
            "removal of the waiting job changed the integration",
        )?;

        if mode == "unknown" {
            let effect = s.state.latest("J1/candidate").unwrap().clone();
            ensure(
                change(&mut s, &c, remove("J1"))
                    .is_err_and(|e| e.english().contains("already issued")),
                "removed a job with an unknown outcome",
            )?;
            let Event::Finished {
                attempt_id,
                outcome,
                diagnostics,
            } = finished(
                &effect,
                Outcome::Unstarted {
                    message: "not started".into(),
                    temporary: false,
                },
            )
            else {
                unreachable!()
            };
            send(
                &mut s,
                Event::Reconciled {
                    attempt_id,
                    outcome,
                    diagnostics,
                },
            )?;
            send(&mut s, Event::Wake)?;
        }
        change(&mut s, &c, remove("J1"))?;
        send(&mut s, Event::Wake)?;
        settle(&mut s, seed)?;
        deliveries(&s, &["J2"])?;
        ensure(
            s.closed() && integrations(&s)? == ["J1", "J2"],
            "INV-028: removal did not give the integration back",
        )?;
        s.replay()?;
    }
    Ok(())
}

// The check of the author commit rejects J1 before its integration. J2 goes
// first and the repaired J1 is integrated on the result of J2.
fn rejected_commit(seed: u64) -> Result<(), Message> {
    let mut s = begin(&catalog()?, add(&["010", "009a"]))?;
    prepare(&mut s, "J1", Some(Verify))?;
    let check = s.state.latest("J1/verify").unwrap().clone();
    let old = check.work.as_ref().unwrap().candidate.clone();
    finish(&mut s, &check, failed())?;
    ensure(
        integrations(&s)?.is_empty()
            && s.state.integration(&s.plan).is_none()
            && actions(&s, Author)
                .iter()
                .filter(|a| a.job_id == "J1")
                .count()
                == 2,
        "INV-028: a rejected commit took the integration",
    )?;
    prepare(&mut s, "J2", None)?;
    deliveries(&s, &["J2"])?;
    settle(&mut s, seed)?;
    deliveries(&s, &["J2", "J1"])?;

    let targets: Vec<_> = actions(&s, Integrate)
        .into_iter()
        .map(|a| (a.job_id.as_str(), a.work.as_ref().unwrap().target.clone()))
        .collect();
    let [second, first] =
        <[_; 2]>::try_from(acceptances(&s)?).map_err(|_| "expected both deliveries".to_owned())?;
    let merge = actions(&s, Integrate).pop().unwrap().work.as_ref().unwrap();
    let copies: std::collections::BTreeSet<_> = actions(&s, Verify)
        .into_iter()
        .filter(|a| a.job_id == "J1")
        .map(|a| &a.work.as_ref().unwrap().slot)
        .collect();
    ensure(
        s.closed()
            && targets == [("J2", "initial".into()), ("J1", second.commit.into())]
            && copies.len() == 2
            && merge.source != old
            && first.base == second.commit
            && project_checks(&s, "J1", &old).is_empty()
            && project_checks(&s, "J1", &merge.source).len() == 1
            && project_checks(&s, "J1", first.commit).len() == 1,
        &format!("INV-028: the repaired job missed the new base: {targets:?}"),
    )?;
    s.replay()
}

pub(super) fn candidates(seed: u64) -> Result<Session, Message> {
    switch_resolver(seed)?;
    stopped_integration(seed)?;
    rejected_commit(seed)?;
    let mut last = None;
    let project = PROJECT
        .replace(
            "[implementation]\nagent = \"codex\"",
            "[agents.writer]\nexecutor = \"codex\"\nargs=['--author']\nmodel='writer'\n[implementation]\nagent='writer'\neffort='medium'",
        )
        .replace(
            "[operations.\"project.resolve@1\"]\nkind = \"agent\"\nagent = \"codex\"",
            "[agents.resolver]\nexecutor = \"codex\"\nargs=['--resolver']\n[operations.'project.resolve@1']\nkind='agent'\nagent='resolver'\nmodel='merger'\neffort='high'",
        );
    for mode in [
        "direct",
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
        let mut project = project.clone();
        if mode == "manual" {
            project = project.replace("[integration]\nresolve = \"project.resolve@1\"", "");
        }
        let mut files = workflows();
        let job = if mode == "question" {
            files.insert(
                "implement-heavy".into(),
                HEAVY.replace(
                    "id = \"candidate\"",
                    "id = \"candidate\"\nmodel='custom'\neffort='deep'",
                ),
            );
            heavy()
        } else {
            add(&["010"])
        };
        let c = Catalog::read(&project, &files)?;
        let mut s = begin(&c, job)?;
        if mode == "question" {
            let before = json!(s.inspect("J1/candidate", "run", true)?);
            let node = &before["nodes"]["J1/candidate"];
            ensure(
                node["planned"]["uses"] == "git.candidate@1"
                    && node["planned"]["model"] == "custom"
                    && node["planned"]["effort"] == "deep"
                    && node["planned"]["args"] == json!(["--resolver"])
                    && node["executor"] == json!({"kind":"local"}),
                "unissued candidate",
            )?;
        }
        drive(&mut s, seed, |s, a, p| {
            Some(match p {
                Verify if mode == "reject" && actions(s, Verify).len() == 1 => failed(),
                // A merge without a conflict makes a new commit.
                Integrate if mode == "install" => fact(Fact::ReadyToSeal),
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
                    fact(Fact::MergeConflict {
                        paths: vec!["file".into(), "file".into()],
                        message: "file in integration workspace".into(),
                        dependency: false,
                    })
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
                CheckTarget if mode == "stopped" => return None,
                _ => automatic(s, a),
            })
        })?;
        if mode == "manual" || mode == "conflict" {
            let d = s
                .inspect("J1", "run", false)?
                .delivery
                .ok_or("no integration")?;
            ensure(
                d.conflicted_files == 1
                    && d.resolution
                        == if mode == "manual" {
                            crate::app::delivery::Resolution::Pending
                        } else {
                            crate::app::delivery::Resolution::Agent
                        },
                "conflict paths and confirmed resolver",
            )?;
        }
        if mode == "conflict" {
            let author = json!(actions(&s, Author)[0].assignment.operation);
            ensure(
                author["agent"] == "writer"
                    && author["model"] == "writer"
                    && author["effort"] == "medium"
                    && author["args"] == json!(["--author"]),
                "author settings",
            )?;
            for action in actions(&s, Resolve) {
                let agent = json!(action.assignment.operation);
                ensure(
                    agent["agent"] == "resolver"
                        && agent["model"] == "merger"
                        && agent["effort"] == "high"
                        && agent["args"] == json!(["--resolver"]),
                    "resolver settings",
                )?;
            }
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
            "direct" => ensure(
                actions(&s, Verify).len() == 1
                    && actions(&s, Recheck).is_empty()
                    && actions(&s, Resolve).is_empty()
                    && s.exit_code() == 0,
                "a direct commit must be verified once",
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
                        && actions(&s, CheckTarget).is_empty(),
                    "shared repair limit",
                )?;
            }
            "retry-command" => {
                let q = s.state.requests().values().next().ok_or("missing retry")?;
                ensure(
                    q.session.is_none()
                        && q.operation == "git.verify"
                        && q.message.english().contains("git.verify"),
                    "retry inherited resolver identity",
                )?;
            }
            "question" => {
                let node = json!(s.inspect("J1/candidate", "run", false)?);
                let agent = json!(actions(&s, Resolve)[0].assignment.operation);
                ensure(
                    agent["kind"] == "agent"
                        && agent["agent"] == "resolver"
                        && agent["executor"] == "codex"
                        && agent["model"] == "custom"
                        && agent["effort"] == "deep"
                        && agent["args"] == json!(["--resolver"])
                        && node["nodes"]["J1/candidate"]["executor"] == agent,
                    "wrong conflict executor",
                )?;
                answer(&mut s, Answer::Text("only integration".into()))?;
                drive(&mut s, seed, |s, a, p| {
                    Some(if p == Resolve {
                        Outcome::Blocked {
                            message: "confirm?".into(),
                        }
                    } else {
                        automatic(s, a)
                    })
                })?;
                answer(&mut s, Answer::Text("agent".into()))?;
                settle(&mut s, seed)?;
                ensure(
                    s.inspect("J1", "run", false)?
                        .delivery
                        .is_some_and(|d| d.resolution == crate::app::delivery::Resolution::Manual),
                    "unchanged agent turn replaced manual fix",
                )?;
                ensure(
                    actions(&s, Resolve)[1].session.is_some() && actions(&s, Author).len() == 1,
                    "resolve answer",
                )?;
                for phase in [Integrate, PrepareResolve, Resolve, Seal, Prepare, Recheck] {
                    let mut seen = false;
                    for a in actions(&s, phase)
                        .into_iter()
                        .filter(|a| a.node_id == "J1/candidate")
                    {
                        seen = true;
                        let view = json!(s.inspect_attempt(
                            &s.attempt(&a.attempt_id)?,
                            "run",
                            false,
                            s.time()
                        ));
                        let op = json!(a.assignment.operation);
                        if phase == Resolve {
                            ensure(
                                view["phase"] == "resolve"
                                    && view["operation"] == "project.resolve@1"
                                    && view["executor"] == agent
                                    && op == agent,
                                "changed resolve assignment",
                            )?;
                        } else {
                            for executor in [&op, &view["executor"]] {
                                ensure(
                                    executor.get("agent").is_none()
                                        && executor.get("model").is_none()
                                        && executor.get("effort").is_none()
                                        && executor.get("args").is_none()
                                        && executor["kind"] != "agent",
                                    "resolver leaked to another phase",
                                )?;
                            }
                        }
                    }
                    ensure(seen, &format!("missing candidate {phase:?}"))?;
                }
                let after = json!(s.inspect("J1/candidate", "run", false)?);
                ensure(
                    after["nodes"]["J1/candidate"]["executor"] == json!({"kind":"git"}),
                    "last candidate executor",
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
                        && actions(&s, CheckTarget).is_empty()
                        && select(&mut s, &c, replace()).is_err()
                        && s.history.len() == prior,
                    "drift opened a replacement request",
                )?;
                super::public("status", s.summary("run", false, s.time()))?;
                if mode == "changed-author" {
                    let key = &actions(&s, Author)[0].attempt_id;
                    ensure(
                        s.logs("J1", 100, super::missing_output())?
                            .into_iter()
                            .map(|line| serde_json::json!(line))
                            .collect::<Vec<_>>()
                            .iter()
                            .any(|l| {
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
                    !matches!(s.state.status("J1/deliver"), Some(Status::Succeeded { .. })),
                    "stop before acceptance advanced the result",
                )?;
            }
            _ => ensure(
                s.state.repairs().is_empty()
                    && actions(&s, CheckTarget).is_empty()
                    && s.exit_code() == 1,
                "failed prepare",
            )?,
        }
        s.replay()?;
        last = Some(s)
    }
    Ok(last.unwrap())
}

pub(super) fn invalid_graphs() -> Result<Session, Message> {
    let config = format!(
        "{PROJECT}\n[operations.'validate@1']\nkind='external'\nargv=['check']\ninputs.path={{type='string',maxLength=1}}"
    );
    let mut files = workflows();
    files.insert("implement-heavy".into(),HEAVY.replace("id = \"impl\"", "id='validate'\nuses='validate@1'\ninputs.path={from='input.spec'}\n[[nodes]]\nid='impl'\nafter=['validate']"));
    let checked = Catalog::read(&config, &files)?;
    let mut s = empty(&checked);
    let error = select(&mut s, &checked, heavy()).unwrap_err();
    ensure(
        error.english().contains("input.spec")
            && error.english().contains("maxLength")
            && s.history.is_empty(),
        "source value bypassed schema",
    )?;

    let mut variants=vec![
        HEAVY.replace("after = [\"audit\"]","after=['audit','side']").replace("[outputs]","[[nodes]]\nid='side'\nuses='project.report@1'\ninputs.topic={from='snapshot.tree'}\nafter=['architecture','performance']\n[outputs]"),
        HEAVY.replace("maxRepairs = 1", "maxRepairs = 3"),
        HEAVY.replace(
            "uses = \"git.verify@1\"",
            "uses = \"git.verify@1\"\nmaxRepairs=0",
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
            "inputs.subject = { from = \"snapshot.tree\" }",
            "inputs.payload={from='snapshot.tree'}",
        ),
        HEAVY.replace(
            "inputs.subject = { from = \"snapshot.tree\" }",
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
            "{HEAVY}\n[[nodes]]\nid='other'\nuses='git.snapshot@1'"
        ),
    ];
    for graph in &mut variants {
        *graph = graph
            .replace("id = \"impl\"", "id='writer'")
            .replace("after = [\"impl\"]", "after=['writer']");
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
    files.insert(
        "sub".into(),
        "version=1\n[[nodes]]\nid='hidden'\nuses='git.snapshot@1'".into(),
    );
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

    // Dynamic foreach placement rules in Git queues.
    let dyn_project = format!(
        r#"{PROJECT}
[operations."find@1"]
kind = "external"
argv = ["find"]
outputs.items = {{ type = "array", items = {{ type = "string" }} }}
[operations."scan@1"]
kind = "external"
argv = ["scan"]
inputs.item = {{ type = "string" }}
outputs.report = {{ type = "string", format = "artifact" }}
[operations."scan-spec@1"]
kind = "external"
argv = ["scan"]
inputs.item = {{ type = "string" }}
inputs.spec = {{ type = "string" }}
[operations."scan-reuse@1"]
kind = "external"
reuse = true
argv = ["./bin/scan"]
inputs.item = {{ type = "string" }}
outputs.report = {{ type = "string" }}
[operations."writer@1"]
kind = "external"
argv = ["write"]
inputs.reports = {{ type = "array", items = {{ type = "string", format = "artifact" }} }}
[operations."other@1"]
kind = "command"
argv = ["edit"]
[operations."ship@1"]
kind = "workflow"
workflow = "git-delivery"
"#
    );
    // 1. Dynamic foreach after snapshot / after verify / parallel to snapshot in delivery job -> rejected.
    for (name, graph, expected) in [
        (
            "after-snapshot",
            r#"version = 1
[[nodes]]
id = "find"
uses = "find@1"
[[nodes]]
id = "ship"
uses = "ship@1"
after = ["find"]
[[nodes]]
id = "scan"
uses = "scan@1"
foreach = { from = "find.items", as = "item" }
after = ["ship"]
"#,
            "only allowed before",
        ),
        (
            "parallel-to-snapshot",
            r#"version = 1
[[nodes]]
id = "find"
uses = "find@1"
[[nodes]]
id = "scan"
uses = "scan@1"
foreach = { from = "find.items", as = "item" }
[[nodes]]
id = "ship"
uses = "ship@1"
after = ["find"]
"#,
            "only allowed before",
        ),
        (
            "parallel-writers-with-group",
            r#"version = 1
[[nodes]]
id = "find"
uses = "find@1"
[[nodes]]
id = "scan"
uses = "scan@1"
foreach = { from = "find.items", as = "item" }
[[nodes]]
id = "write"
uses = "writer@1"
inputs.reports = { from = "scan.report" }
[[nodes]]
id = "other"
uses = "other@1"
[[nodes]]
id = "ship"
uses = "ship@1"
after = ["write", "other"]
"#,
            "unordered writers",
        ),
        (
            "reuse-in-git",
            r#"version = 1
[[nodes]]
id = "find"
uses = "find@1"
[[nodes]]
id = "scan"
uses = "scan-reuse@1"
foreach = { from = "find.items", as = "item" }
"#,
            "cannot use reuse in a Git queue",
        ),
    ] {
        let mut w = workflows();
        w.insert(name.into(), graph.into());
        let cfg = Catalog::read(&dyn_project, &w)?;
        let err = select(
            &mut empty(&cfg),
            &cfg,
            Add {
                workflow: Some(name.into()),
                ..Default::default()
            },
        )
        .expect_err(&format!("invalid dynamic Git graph {name} accepted"))
        .english();
        ensure(err.contains(expected), &format!("{name}: {err}"))?;
    }
    // 2. Dynamic foreach in a milestone audit (with or without delivery) -> rejected before start.
    for audit_graph in [
        r#"version = 1
[[nodes]]
id = "find"
uses = "find@1"
[[nodes]]
id = "scan"
uses = "scan@1"
foreach = { from = "find.items", as = "item" }
"#,
        r#"version = 1
[[nodes]]
id = "find"
uses = "find@1"
[[nodes]]
id = "scan"
uses = "scan@1"
foreach = { from = "find.items", as = "item" }
[[nodes]]
id = "write"
uses = "writer@1"
inputs.reports = { from = "scan.report" }
[[nodes]]
id = "ship"
uses = "ship@1"
after = ["write"]
"#,
    ] {
        let mut w = workflows();
        w.insert("audit".into(), audit_graph.into());
        let cfg = Catalog::read(&dyn_project, &w)?;
        let err = select(&mut empty(&cfg), &cfg, add(&["010"]))
            .expect_err("dynamic foreach in milestone audit accepted")
            .english();
        ensure(err.contains("milestone audit"), &err)?;
    }
    // 3. Dynamic foreach cannot replace the mandatory spec writer.
    {
        let mut w = workflows();
        w.insert(
            "spec-only-group".into(),
            r#"version = 1
inputs = ["spec"]
[[nodes]]
id = "find"
uses = "find@1"
[[nodes]]
id = "scan"
uses = "scan-spec@1"
foreach = { from = "find.items", as = "item" }
inputs.spec = { from = "input.spec" }
[[nodes]]
id = "ship"
uses = "ship@1"
after = ["scan"]
"#
            .into(),
        );
        let cfg = Catalog::read(&dyn_project, &w)?;
        let err = select(
            &mut empty(&cfg),
            &cfg,
            Add {
                workflow: Some("spec-only-group".into()),
                ..add(&["010"])
            },
        )
        .expect_err("dynamic group satisfied mandatory spec writer")
        .english();
        ensure(err.contains("assigned spec path"), &err)?;
    }
    Ok(s)
}

fn manual_snapshot(seed: u64) -> Result<(), Message> {
    let mut files = workflows();
    let manual = HEAVY
        .replace("maxRepairs = 1", "")
        .replace(
            "id = \"verify\"",
            r#"id="consent"
uses="project.approve@1"
inputs.subject={from="snapshot.tree"}
inputs.question={value="Verify?"}
after=["architecture","performance"]

[[nodes]]
id = "verify""#,
        )
        .replace(
            "after = [\"architecture\", \"performance\"]",
            "after=['consent']",
        );
    files.insert("implement-heavy".into(), manual);
    let mut review = begin(&Catalog::read(PROJECT, &files)?, heavy())?;
    drive(&mut review, seed, |s, a, _| Some(automatic(s, a)))?;
    answer(&mut review, Answer::Approve)?;
    drive(&mut review, seed, |s, a, p| {
        Some(if p == Verify {
            failed()
        } else {
            automatic(s, a)
        })
    })?;
    ensure(
        review
            .step("J1/consent")
            .questions
            .first()
            .is_some_and(|q| {
                q.invalidated
                    .as_ref()
                    .is_some_and(|(_, why)| why.english().contains("J1/verify"))
            }),
        "manual snapshot lost the reason for invalidation",
    )?;

    files.insert(
        "implement-heavy".into(),
        recheck_snapshot().replace("maxRepairs = 1", ""),
    );
    let c = Catalog::read(&recheck_project(), &files)?;
    let mut s = begin(
        &c,
        Add {
            keys: vec!["009a".into(), "010".into()],
            ..heavy()
        },
    )?;
    drive(&mut s, seed, |s, a, p| {
        Some(match p {
            Capture => out("tree", json!("same")),
            Execute if a.node_id == "J1/architecture" => out("accepted", json!(false)),
            _ => automatic(s, a),
        })
    })?;
    let snapshot = actions(&s, Capture)
        .into_iter()
        .find(|a| a.job_id == "J1")
        .ok_or("missing snapshot")?
        .attempt_id
        .clone();
    ensure(
        s.state.requests().len() == 1
            && s.state.latest("J1/verify").is_none()
            && matches!(s.state.status("J2/recheck"), Some(Status::Skipped { .. })),
        "manual return or job isolation",
    )?;
    restart(&mut s)?;
    answer(&mut s, Answer::Approve)?;
    drive(&mut s, seed, |s, a, p| {
        Some(if p == Capture {
            out("tree", json!("same"))
        } else {
            automatic(s, a)
        })
    })?;
    let checks: Vec<_> = actions(&s, Execute)
        .into_iter()
        .filter(|a| a.node_id.ends_with("/recheck"))
        .collect();
    ensure(
        matches!(checks.as_slice(),[a] if a.node_id=="J1/recheck" && a.inputs["issues"].value==json!([{
            "nodeId":"J1/architecture","attemptId":snapshot,"output":"J1/snapshot.tree","message":"result accepted"
        }])) && actions(&s, Author).len() == 2
            && s.state.repairs().is_empty()
            && s.exit_code() == 0,
        "INV-024: expected manual snapshot refusal without author turn or budget charge",
    )?;
    s.replay()
}

pub(super) fn review_budget(seed: u64) -> Result<Session, Message> {
    manual_snapshot(seed)?;
    let mut last = None;
    for (max, used, code) in [
        ("", 0, 3),
        ("maxRepairs = 0", 0, 1),
        ("maxRepairs = 1", 1, 1),
        ("maxRepairs = 2", 2, 1),
    ] {
        let mut files = workflows();
        files.insert(
            "implement-heavy".into(),
            HEAVY.replace("maxRepairs = 1", max),
        );
        let c = Catalog::read(PROJECT, &files)?;
        let mut s = begin(&c, heavy())?;
        drive(&mut s, seed, |s, a, p| {
            Some(if p == Execute {
                out("accepted", json!(false))
            } else {
                automatic(s, a)
            })
        })?;
        ensure(
            actions(&s, Author).len() == used + 1
                && s.state.author_repairs("J1/impl") == used
                && s.state
                    .repairs()
                    .get("J1/impl")
                    .copied()
                    .unwrap_or_default()
                    == used
                && actions(&s, Commit).is_empty()
                && s.exit_code() == code,
            &format!(
                "INV-024: expected {used} author rounds for '{max}', got {:?}",
                s.state.repairs()
            ),
        )?;
        if code == 1 {
            let summary = json!(s.summary("run", false, s.time()));
            let issue = &summary["attention"][0];
            let view = json!(s.inspect("J1/impl", "run", false)?);
            let review = &view["nodes"]["J1/impl"]["review"];
            ensure(
                review["used"] == used && review["remaining"] == 0,
                &format!("exhausted budget in inspect {review}"),
            )?;
            ensure(
                issue["repairLimit"]["scope"] == "author"
                    && issue["repairLimit"]["limit"] == used
                    && issue["repairLimit"]["rejectedAttemptId"]
                        == actions(&s, Author).last().unwrap().attempt_id
                    && issue.get("attemptId").is_none(),
                &format!("author budget {issue}"),
            )?;
        }
        last = Some(s);
    }
    Ok(last.unwrap())
}

fn criteria() -> Inventory {
    let path = "spec/actual/010-task.md";
    let text = task("", "3,7", "1. one\n2. two");
    let source = Documents {
        files: Map::from([(path.into(), text)]),
        ..Default::default()
    };
    specs::read("spec/actual", &source, &Names::new(), Some("initial"))
}

pub(super) fn delivery_queue(run: &str) -> Result<Session, Message> {
    let mut files = workflows();
    files.insert("implement-heavy".into(), with_approval(HEAVY));
    let c = Catalog::read(PROJECT, &files)?;
    let mut s = empty(&c);
    for (mut items, job) in [(criteria(), heavy()), (inventory(), add(&["009a"]))] {
        let edit = s.select(&c, &mut items, job)?.edit;
        let proposal = s.plan.propose(&s.state, &c, edit)?;
        s.revise(
            &mut Memory::snapshot(&s).journal(),
            run,
            proposal,
            s.history.len() as u64,
            || Ok(()),
        )?;
    }
    Ok(s)
}

// The question about a pair of commits holds an independent ready job.
fn criteria_hold(c: &Catalog, seed: u64) -> Result<(), Message> {
    let mut s = empty(c);
    let edit = s.select(c, &mut criteria(), add(&["010"]))?.edit;
    change(&mut s, c, edit)?;
    select(&mut s, c, add(&["009a"]))?;
    send(
        &mut s,
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    prepare(&mut s, "J1", Some(Integrate))?;
    settle(&mut s, seed)?;
    let held = |s: &Session| {
        ensure(
            integrations(s)? == ["J1"]
                && matches!(s.state.status("J2/candidate"), Some(Status::Held { .. }))
                && wait(s, "J2/candidate")[0]["nodeId"] == "J1/deliver",
            "INV-027: J2 changed the base while its owner decided on J1",
        )
    };
    held(&s)?;
    answer(&mut s, Answer::Reject)?;
    held(&s)?;
    restart(&mut s)?;
    settle(&mut s, seed)?;
    held(&s)?;
    answer(&mut s, Answer::Approve)?;
    settle(&mut s, seed)?;
    deliveries(&s, &["J1", "J2"])?;
    ensure(s.closed(), "J2 did not follow the accepted J1")?;
    s.replay()
}

pub(super) fn owner_criteria(c: &Catalog, seed: u64) -> Result<Session, Message> {
    criteria_hold(c, seed)?;
    let mut session = empty(c);
    let edit = session.select(c, &mut criteria(), add(&["010"]))?.edit;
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
    let original = session.state.requests()[key].clone();
    let first = super::public("show", session.show(key).unwrap())?;
    let checked = session.inspect("J1", "run", false)?;
    ensure(
        checked
            .advice
            .next_read
            .as_ref()
            .is_some_and(|args| args[0] == "show" && args[1] == *key)
            && first["delivery"] == json!(checked.delivery)
            && first["delivery"]["filesChanged"] == 2
            && session
                .summary("run", false, session.time())
                .git_result
                .unwrap()
                .result_sha
                .is_none(),
        "criteria and inspection disagree",
    )?;
    ensure(
        first["subject"] == "accept-criteria"
            && first["message"].as_str().unwrap().contains("[3, 7]")
            && first["message"]
                .as_str()
                .unwrap()
                .contains("spec/archive/010-task-log.md")
            && actions(&session, CheckTarget).is_empty(),
        "implicit owner acceptance",
    )?;
    answer(&mut session, Answer::Reject)?;
    restart(&mut session)?;
    ensure(
        actions(&session, CheckTarget).is_empty(),
        "rejection bypass",
    )?;
    settle(&mut session, seed)?;
    ensure(
        session.state.requests().values().any(|q| {
            q.request_id != original.request_id
                && q.attempt_id != original.attempt_id
                && q.inputs == original.inputs
                && q.kind == original.kind
        }) && actions(&session, CheckTarget).is_empty(),
        "INV-027: expected a fresh criteria question after another document check",
    )?;
    answer(&mut session, Answer::Approve)?;

    settle(&mut session, seed)?;
    ensure(
        session.exit_code() == 0 && actions(&session, CheckTarget).len() == 1,
        "approved candidate not delivered",
    )?;
    Ok(session)
}

pub(super) fn project_check(seed: u64) -> Result<Session, Message> {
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
        Ok::<_, Message>(s)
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
    let no = r#"{"status":"completed","message":"Excellent","outputs":{"accepted":false}}"#;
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
                && actions(&s, CheckTarget).is_empty(),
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
            && matches!(&actions(&s,Author)[1].turn,Turn::Repair { previous_outputs, repair } if previous_outputs.is_empty() && repair[0].output=="J1/snapshot.tree" && repair[0].message=="Excellent"),
        "rejected tree or lost feedback",
    )?;
    let copy = &actions(&s, Copy)
        .last()
        .ok_or("missing revised copy")?
        .attempt_id;
    let detail = serde_json::json!(s.inspect_attempt(&s.attempt(copy)?, "run", false, s.time()));
    ensure(
        detail["reason"]
            .as_str()
            .unwrap()
            .contains("new input version"),
        "revision shown as phase",
    )?;

    let revision = revised.clone();
    let mut exhausted = Session::restore(s.plan.clone(), s.history.clone())?;
    reply(&mut s, 0, yes)?;
    let delivery = s
        .inspect("J1", "run", false)?
        .delivery
        .ok_or("missing snapshot delivery")?;
    ensure(
        delivery.checks.contains_key("J1/language"),
        "missing snapshot review",
    )?;
    ensure(
        actions(&s, Verify)[0].inputs["subject"] == revision
            && actions(&s, Verify).len() == 1
            && actions(&s, Recheck).is_empty()
            && actions(&s, CheckTarget).is_empty(),
        "unverified delivery",
    )?;
    answer(&mut s, Answer::Approve)?;
    settle(&mut s, seed)?;
    ensure(
        s.exit_code() == 0 && actions(&s, CheckTarget).len() == 1,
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

    let read = |s: &Session| -> Result<_, Message> {
        let a = s.attempt(&key)?;
        ensure(a.output_done(true), "subscription continued on Git")?;
        let mut output = crate::app::activity::Output::new(
            "run",
            &a,
            crate::app::activity::Range::Tail(0),
            super::missing_output().open,
        );
        Ok(output
            .tail(&a, true, 0)
            .into_iter()
            .map(|line| json!(line))
            .collect::<Vec<_>>())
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
                && v["line"].as_str().unwrap().contains("Excellent")
        }),
        "missing confirmed verdict",
    )?;

    let mut invalid = start()?;
    reply(
        &mut invalid,
        0,
        r#"{"status":"completed","message":"bad","outputs":{"accepted":false,"extra":1}}"#,
    )?;
    let rows = invalid
        .logs("J1/language", 1, super::missing_output())?
        .into_iter()
        .map(|line| serde_json::json!(line))
        .collect::<Vec<_>>();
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

    let rows = s
        .logs("J1", 1, super::missing_output())?
        .into_iter()
        .map(|line| serde_json::json!(line))
        .collect::<Vec<_>>();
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
    let summary = serde_json::json!(exhausted.summary("run", false, exhausted.time()));
    ensure(
        !summary.to_string().contains("Excellent"),
        "feedback exposed in summary",
    )?;
    let failure = exhausted.inspect("J1", "run", false)?;
    let reason = failure
        .nodes
        .values()
        .filter_map(|n| match &n.state {
            Status::Failed { reason } => Some(reason.english()),
            _ => None,
        })
        .find(|r| r.contains("maxRepairs"))
        .ok_or("missing refusal detail")?;
    let check = actions(&exhausted, Execute)
        .last()
        .unwrap()
        .attempt_id
        .clone();
    let detail = serde_json::json!(exhausted.inspect("J1/language", "run", false)?);
    let logs = exhausted
        .logs("J1/language", 1, super::missing_output())?
        .into_iter()
        .map(|line| serde_json::json!(line))
        .collect::<Vec<_>>();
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
            && reason.contains("Excellent")
            && reason.contains("J1/language"),
        &format!("missing rejection cause: {reason}"),
    )?;
    Ok(s)
}

fn edit_results(c: &Catalog, pending: &Session, started: &Session) -> Result<(), Message> {
    let mut queued = pending.clone();
    let mut active = started.clone();
    let manual = |s: &mut Session| clients::add(s, &inventory(), report("third"), true);
    let before = manual(&mut queued)?;
    let during = manual(&mut active)?;
    send(&mut active, Event::Pause)?;
    let paused = manual(&mut active)?;
    ensure(
        before["started"] == false
            && during["started"] == true
            && paused == during
            && before["plan"] == during["plan"]
            && before["change"] == during["change"]
            && before["change"]["reused"] == json!([])
            && before["plan"]["queue"]["jobs"][2]["source"].is_null(),
        "preview confused started with the plan or queue revision",
    )?;
    let mut s = empty(c);
    select(&mut s, c, add(&["010"]))?;
    let items = inventory();
    let package = Add {
        with_deps: true,
        ..add(&["012"])
    };
    let preview = clients::add(&mut s, &items, package.clone(), true)?;
    let saved = clients::add(&mut s, &items, package, false)?;
    ensure(
        saved["change"]["reused"] == json!([])
            && saved["queue"]["jobs"] == preview["plan"]["queue"]["jobs"]
            && saved["queue"]["order"] == json!([])
            && saved["queue"]["jobs"][2]["source"]["key"] == "009a",
        "automatic dependency confused with explicit reuse",
    )?;
    let again = |s: &mut Session, keys: &[&str]| clients::add(s, &items, add(keys), false);
    let first = again(&mut s, &["inventory"])?;
    let second = again(&mut s, &["009"])?;
    let both = again(&mut s, &["009", "first", "010"])?;
    ensure(
        first["queue"] == saved["queue"]
            && second["queue"] == saved["queue"]
            && first["change"]["reused"] == json!(["J1"])
            && second["change"]["reused"] == json!(["J3"])
            && both["change"]["reused"] == json!(["J3", "J1"])
            && both["queue"]["jobs"][3]["jobId"] == "J4",
        "selection order or job identity lost",
    )?;
    let remove = |key: &str| Change::Remove {
        key: key.into(),
        abandon: false,
    };
    ensure(
        clients::edit(&mut s, &items, remove("J1"))
            .is_err_and(|e| e.english().contains("missing predecessor"))
            && again(&mut s, &["last", "033"]).is_err_and(|e| e.english().contains("999")),
        "removed a predecessor or accepted a defective package",
    )?;
    let first = || Change::Move {
        key: "J4".into(),
        before: None,
    };
    let moved = clients::edit(&mut s, &items, first())?;
    let same = clients::edit(&mut s, &items, first())?;
    ensure(
        moved["change"]["jobId"] == "J4"
            && moved["queue"]["jobs"][0]["jobId"] == "J4"
            && moved["queue"]["order"] == json!([])
            && same["change"]["jobId"] == "J4"
            && same["queue"] == moved["queue"]
            && same["queue"] == same["change"]["before"],
        "changed priority lost selected job or reported an unaccepted one",
    )?;
    clients::edit(&mut queued, &items, remove("J2"))?;
    let empty = clients::edit(&mut queued, &items, remove("J1"))?;
    ensure(
        empty["queue"]["jobs"] == json!([])
            && empty["change"]["jobId"] == "J1"
            && empty["change"]["before"]["jobs"][0]["workflow"] == "report",
        "last removal lost manual job",
    )?;
    let mut invalid = items;
    // 002 is only in the archive, a batch has not left it out.
    invalid
        .items
        .retain(|k, _| matches!(k.as_str(), "002" | "033"));
    let nothing = clients::add(
        &mut queued,
        &invalid,
        Add {
            all: true,
            ..Default::default()
        },
        true,
    )?;
    ensure(
        nothing["plan"]["queue"]["jobs"] == json!([])
            && nothing["change"]["excluded"].as_object().unwrap().len() == 1
            && nothing["change"]["excluded"]["033"]
                .as_str()
                .is_some_and(|s| s.contains("999")),
        "empty --all lost its exclusion or listed the archive",
    )
}

pub(super) fn edits(c: &Catalog, seed: u64) -> Result<Session, Message> {
    let mut pending = empty(c);
    select(&mut pending, c, report("first"))?;
    let mut db = Memory::snapshot(&pending);
    let mut starter = db.read("run")?;
    pending = db.read("run")?;
    let second = pending.select(c, &mut inventory(), report("second"))?.edit;
    let proposal = pending.plan.propose(&pending.state, c, second)?;
    pending.revise(&mut db.journal(), "run", proposal, 1, || Ok(()))?;

    let begin_event = Event::Begin {
        run_id: "run".into(),
    };
    let mut driver = super::Simulation::default();
    ensure(
        matches!(
            starter.execute(&mut driver, &mut db.journal(), "run", begin_event.clone()),
            Err(crate::app::Error::Conflict(_))
        ) && db.conflicts == 1
            && starter.history.len() == 1
            && db.records == pending.history
            && db.records.len() == 2
            && db.records.iter().all(|r| r.actions.is_empty())
            && driver.submitted.is_empty()
            && !starter.state.begun(),
        "INV-025: stale Begin bypassed the addition of J2",
    )?;
    let fresh = super::clients::continuation(&db, "run", starter, begin_event)?;
    ensure(
        fresh.plan == pending.plan && fresh.state.issued("J1") && fresh.state.issued("J2"),
        "INV-025: fresh Begin did not reserve both jobs",
    )?;

    if seed == 42 {
        edit_results(c, &pending, &fresh)?;
    }
    clients::edits(&pending)?;
    let mut renamed = begin(c, heavy())?;
    drive(&mut renamed, seed, |s, a, phase| {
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
    let edit = renamed
        .select(
            c,
            &mut inventory(),
            Add {
                workflow: Some("implement".into()),
                replace: true,
                ..add(&["010"])
            },
        )?
        .edit;
    ensure(
        renamed.state.issued("J1")
            && matches!(change(&mut renamed, c, edit), Err(reason) if reason.english().contains("already issued in Git")),
        "INV-026: expected refusal to replace issued Git assignment",
    )?;
    ensure(
        renamed
            .logs("J1", 100, super::missing_output())?
            .into_iter()
            .map(|line| serde_json::json!(line))
            .collect::<Vec<_>>()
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
    let edit = changed
        .select(
            c,
            &mut fresh,
            Add {
                replace: true,
                with_deps: true,
                ..add(&["010"])
            },
        )?
        .edit;
    change(&mut changed, c, edit)?;
    ensure(
        changed.plan.nodes["J1/@base"].needs == Names::from(["J2".into()]),
        "new dependency before start",
    )?;
    let mut s = begin(c, add(&["009a", "010"]))?;
    let mut db = Memory::snapshot(&s);
    let mut stale = db.read("run")?;
    s = db.read("run")?;
    let before = s
        .attempts()
        .iter()
        .map(|a| a.action.clone())
        .collect::<Vec<_>>();
    let edit = s.select(c, &mut inventory(), add(&["abcd0001"]))?.edit;
    let next = s.plan.propose(&s.state, c, edit)?;
    let other = stale.select(c, &mut inventory(), add(&["abcd0002"]))?.edit;
    let competing = stale.plan.propose(&stale.state, c, other)?;
    s.revise(&mut db.journal(), "run", next, 0, || Ok(()))?;
    ensure(
        matches!(
            stale.revise(&mut db.journal(), "run", competing, 0, || Ok(())),
            Err(crate::app::Error::Conflict(_))
        ) && db.conflicts == 1
            && db.records == s.history
            && s.history.len() == stale.history.len() + 1
            && s.history.last().unwrap().actions.is_empty()
            && s.attempts()
                .iter()
                .map(|a| a.action.clone())
                .collect::<Vec<_>>()
                == before,
        "INV-025: two clients and pinned attempts",
    )?;
    super::clients::continuation(&db, "run", stale, Event::Pause)?;
    // J1 fails before its integration. J2 is taken into the result meanwhile.
    let until_target = |s: &Session, a: &Action, p: Phase| {
        if a.node_id == "J1/impl" {
            Some(failed())
        } else if p == CheckTarget {
            None
        } else {
            Some(automatic(s, a))
        }
    };
    drive(&mut s, 0, until_target)?;
    ensure(
        integrations(&s)? == ["J2"] && s.state.running().count() == 1,
        "INV-028: a failed preparation held the integration",
    )?;
    prepare(&mut s, "J3", None)?;

    // Edits leave the current integration alone.
    let items = inventory();
    select(&mut s, c, add(&["abcd0002"]))?;
    let raise = || Change::Move {
        key: "J4".into(),
        before: None,
    };
    let moved = clients::edit(&mut s, &items, raise())?;
    send(&mut s, Event::Wake)?;
    prepare(&mut s, "J4", None)?;
    let held = wait(&s, "J4/candidate");
    ensure(
        moved["queue"]["jobs"][0]["jobId"] == "J4"
            && moved["queue"]["order"] == json!([])
            && integrations(&s)? == ["J2"]
            && held[0]["kind"] == "barrier"
            && held[0]["nodeId"] == "J2/deliver"
            && s.state.status("J4/candidate") == Some(&Status::Waiting),
        "INV-028: a change of priority displaced the current integration",
    )?;

    let removed = s.state.latest("J1/impl").unwrap().clone();
    change(&mut s, c, remove("J1"))?;
    let cursor = s.history.len();
    ensure(
        !s.closed()
            && matches!(select(&mut s, c, add(&["009a"])), Err(reason) if reason.english().contains("already issued and removed"))
            && s.history.len() == cursor,
        "INV-026: reimported retired key before closure",
    )?;
    let target = s.state.latest("J2/deliver").unwrap().clone();
    finish(&mut s, &target, ok())?;
    deliveries(&s, &["J2"])?;
    select(&mut s, c, develop("last"))?;
    let raised = clients::edit(
        &mut s,
        &items,
        Change::Move {
            key: "J5".into(),
            before: None,
        },
    )?;
    let back = clients::edit(
        &mut s,
        &items,
        Change::Remove {
            key: "J5".into(),
            abandon: false,
        },
    )?;
    ensure(
        [&raised, &back].iter().all(|r| {
            r["queue"]["order"] == json!(["J2"]) && r["change"]["before"]["order"] == json!(["J2"])
        }),
        "an edit reported an order other than the acceptances",
    )?;
    send(&mut s, Event::Wake)?;
    settle(&mut s, 1)?;
    ensure(
        s.closed()
            && actions(&s, CheckTarget).len() == 3
            && select(&mut s, c, add(&["009a"])).is_err(),
        "abandon failed or reopened closed run",
    )?;
    deliveries(&s, &["J2", "J4", "J3"])?;
    s.replay()?;
    let restored = Session::restore(s.plan.clone(), s.history.clone())?;
    for scope in ["J1", "J1/impl", "queue"] {
        let old = restored
            .logs(scope, 20, super::missing_output())?
            .into_iter()
            .map(|line| serde_json::json!(line))
            .collect::<Vec<_>>();
        ensure(
            old.iter()
                .any(|r| r["attemptId"] == removed.attempt_id && r["kind"] == "notice"),
            "lost removed assignment in logs",
        )?;
    }
    let past = serde_json::json!(restored.inspect_attempt(
        &restored.attempt(&removed.attempt_id)?,
        "run",
        false,
        s.time(),
    ));
    let mut issued = false;
    restored.events(Some(&removed.attempt_id), 0, None, |v| {
        let v = serde_json::json!(v);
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
    drive(&mut s, seed, |s, a, p| {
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
    Ok(s)
}

pub(super) fn artifact(seed: u64) -> Result<Session, Message> {
    let config = PROJECT.replace(
        "inputs.topic =",
        "outputs.attachment={type='string',format='artifact'}\ninputs.topic =",
    );
    let graph=HEAVY.replace("after = [\"audit\"]","after=['audit','extra']").replace("[outputs]","[[nodes]]\nid='extra'\nuses='project.report@1'\ninputs.topic={from='candidate.commit'}\n[outputs]\nattachment={from='extra.attachment'}");
    let mut files = workflows();
    files.insert("implement-heavy".into(), graph);
    let c = Catalog::read(&config, &files)?;
    let mut s = begin(&c, heavy())?;
    drive(&mut s, seed, |s, a, p| {
        Some(if p == Execute && a.node_id == "J1/extra" {
            out("attachment", json!("data"))
        } else {
            automatic(s, a)
        })
    })?;
    ensure(s.exit_code() == 0, "lost attachment")?;
    Ok(s)
}

// The author of J1 asks before its integration. J2 is accepted meanwhile.
fn overtaking(c: &Catalog, seed: u64) -> Result<(), Message> {
    let mut s = begin(c, add(&["009a", "010"]))?;
    let asked = |s: &Session, a: &Action, p: Phase| {
        let first = a.job_id == "J1" && s.step("J1/impl").questions.is_empty();
        Some(if p == Author && first {
            blocked("which one?")
        } else {
            automatic(s, a)
        })
    };
    drive(&mut s, seed, asked)?;
    deliveries(&s, &["J2"])?;
    let status = super::public("status", s.summary("run", true, s.time()))?;
    let accepted = &status["jobs"][1]["accepted"]["candidateSha"];
    ensure(
        status["order"] == json!(["J2"])
            && status["gitResult"]["resultSha"] == *accepted
            && status["gitResult"]["complete"] == false
            && status["jobs"][0]["progress"]["kind"] == "needsAttention"
            && s.state.requests().len() == 1,
        "INV-028: the question of J1 held an independent delivery",
    )?;
    let prepared = actions(&s, Checkout).len();
    answer(&mut s, Answer::Text("this one".into()))?;
    drive(&mut s, seed, asked)?;
    deliveries(&s, &["J2", "J1"])?;
    let merge = actions(&s, Integrate).pop().ok_or("missing integration")?;
    let work = merge.work.as_ref().unwrap();
    ensure(
        s.closed()
            && merge.job_id == "J1"
            && work.base == "initial"
            && work.target == *accepted
            && actions(&s, Checkout).len() == prepared
            && actions(&s, Recheck).iter().any(|a| a.job_id == "J1"),
        "INV-028: J1 was prepared again or skipped the check on the accepted base",
    )?;
    s.replay()
}

pub(super) fn question(c: &Catalog, seed: u64, dependent: bool) -> Result<Session, Message> {
    if !dependent {
        overtaking(c, seed)?;
    }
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
        actions(&s, CheckTarget).is_empty() == dependent,
        "unrelated question or delivery bypass",
    )?;
    answer(&mut s, Answer::Text("approved".into()))?;
    settle(&mut s, seed)?;
    ensure(
        s.attempts()
            .iter()
            .filter(|a| a.action.assignment.git())
            .all(|a| !matches!(a.action.turn, Turn::Answer { .. })),
        "answer leaked to Git after Execute",
    )?;
    ensure(
        s.exit_code() == 0 && actions(&s, CheckTarget).len() == 1,
        "answer did not resume",
    )?;
    Ok(s)
}

pub(super) fn obstacles(c: &Catalog, seed: u64) -> Result<Session, Message> {
    let mut last = None;
    for obstruction in [
        "missing pin",
        "changed private checkout",
        "unavailable object",
    ] {
        let mut s = begin(c, add(&["010"]))?;
        drive(&mut s, seed, |s, a, p| {
            Some(if p == CheckTarget {
                fact(Fact::Obstacle(obstruction.into()))
            } else {
                automatic(s, a)
            })
        })?;
        ensure(
            !matches!(s.state.status("J1/deliver"), Some(Status::Succeeded { .. }))
                && s.summary("simulation", true, s.time())
                    .advice
                    .next_read
                    .as_ref()
                    .is_some_and(|a| a[0] == "inspect" && a[1] == "J1/deliver")
                && s.summary("simulation", true, s.time()).attention[0]
                    .progress
                    .reason
                    .as_ref()
                    .is_some_and(|r| r.english() == obstruction)
                && serde_json::json!(s.inspect("J1", "simulation", true)?)
                    .to_string()
                    .contains(obstruction),
            "invalid checkout",
        )?;
        restart(&mut s)?;
        settle(&mut s, seed)?;
        ensure(
            actions(&s, Commit).len() == 1 && s.exit_code() == 0,
            "resume recomputed submission",
        )?;
        last = Some(s);
    }
    Ok(last.unwrap())
}

fn report(input: &str) -> Add {
    Add {
        workflow: Some("report".into()),
        input: vec![format!("topic={input}")],
        ..Default::default()
    }
}

fn check_mode(s: &Session, mode: &str) -> Result<(), Message> {
    let restored = Session::restore(s.plan.clone(), s.history.clone())?;
    let full = restored.report();

    ensure(
        full == s.report()
            && full["state"]["mode"] == mode
            && serde_json::json!(restored.summary("run", false, s.time()))["mode"] == mode
            && serde_json::json!(restored.inspect("J1", "run", false)?)["mode"] == mode
            && serde_json::json!(restored.inspect("J1/report", "run", false)?)["mode"] == mode,
        &format!("expected mode {mode} after replay"),
    )
}

fn emptied(seed: u64) -> Result<(), Message> {
    let c = &Catalog::read(
        &format!("{PROJECT}\n[notifications]\nchannels=['terminal']"),
        &workflows(),
    )?;
    let mut failed_run = begin(c, add(&["010"]))?;
    let first = failed_run
        .state
        .latest("J1/@base")
        .ok_or("missing checkout")?
        .clone();
    finish(&mut failed_run, &first, failed())?;
    for command in [None, Some(Event::Pause), Some(Event::Stop)] {
        let mut s = Memory::snapshot(&failed_run).read("run")?;
        if let Some(event) = command {
            send(&mut s, event)?;
        }
        let mode = s.state.mode();
        change(
            &mut s,
            c,
            Edit::Remove {
                key: "J1".into(),
                abandon: true,
            },
        )?;
        let mut restored = Memory::snapshot(&s).read("run")?;
        let expected = if s.state.paused() {
            "paused"
        } else {
            "attention"
        };
        ensure(
            !restored.closed()
                && restored.state.mode() == mode
                && restored.state.begun()
                && restored.plan.queue.as_ref().unwrap().target
                    == failed_run.plan.queue.as_ref().unwrap().target
                && restored.history.starts_with(&failed_run.history)
                && restored.attempt(&first.attempt_id)?.action == &first
                && select(&mut restored, c, add(&["010"])).is_err()
                && send(
                    &mut restored,
                    Event::Begin {
                        run_id: "new".into(),
                    },
                )
                .is_err(),
            "INV-018: last removal closed the run or lost its history, mode, base or retired key",
        )?;
        for live in [false, true] {
            let (code, summary) = restored
                .wait("run", live, true, 3, None)
                .ok_or("missing attention")?;
            let status = super::public("wait", summary)?;
            let resolution = status["resolution"].as_str().unwrap_or_default();
            ensure(
                code == 3
                    && status["state"] == expected
                    && status["active"] == true
                    && status["runId"] == "run"
                    && status["counts"]["jobs"] == 0
                    && status["notifications"]
                        .as_array()
                        .is_some_and(|n| n.len() == 1 && n[0]["notice"]["kind"] == "failed")
                    && status["nextStep"].is_null()
                    && resolution.contains("add")
                    && resolution.contains("cancel")
                    && restored.wait("run", live, false, 3, None).is_none(),
                "INV-018: empty started queue must wait for add or cancellation",
            )?;
        }

        send(&mut s, Event::Cancel)?;
        ensure(
            s.closed() && s.exit_code() == 4,
            "INV-018: could not cancel empty queue",
        )?;
        restart(&mut restored)?;
        ensure(
            !restored.closed() && restored.exit_code() == 3,
            "INV-018: resume closed empty queue",
        )?;
        select(&mut restored, c, report("refill"))?;
        restart(&mut restored)?;
        settle(&mut restored, seed)?;
        ensure(
            restored.exit_code() == 0
                && restored.state.issued("J2")
                && restored
                    .history
                    .iter()
                    .filter(|r| matches!(r.event, Event::Begin { .. }))
                    .count()
                    == 1,
            "INV-018: refill did not complete within the original run",
        )?;
    }
    Ok(())
}

pub(super) fn control(c: &Catalog, seed: u64) -> Result<Session, Message> {
    emptied(seed)?;
    let project = PROJECT.replace(
        "[agents.claude]",
        "[agents.claude]\nargs=['--additional-permissions']",
    );
    let custom = Catalog::read(&project, &workflows())?;
    let mut queue = empty(&custom);
    select(&mut queue, &custom, add(&["010", "009a", "abcd0001"]))?;
    clients::confirm_agents(&queue, &inventory(), add(&["abcd0002"]))?;

    // The first job is being integrated. The candidate of the second one waits
    // for it, even though its cleanup is also waiting for the call.
    let mut delivery = begin(c, add(&["010", "009a"]))?;
    prepare(&mut delivery, "J1", Some(Integrate))?;
    prepare(&mut delivery, "J2", None)?;

    let waiting = serde_json::json!(delivery.summary("run", true, delivery.time()));
    let progress = &waiting["jobs"][1]["progress"];
    ensure(
        progress["nodeId"] == "J2/candidate"
            && progress["reason"] == "the integration of J1 is in progress"
            && integrations(&delivery)? == ["J1"],
        &format!("delivery wait hidden by a local dependency: {progress}"),
    )?;

    let mut retired = empty(c);
    ensure(
        serde_json::json!(retired.summary("unused", false, 0))["runId"].is_null(),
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
    super::clients::controls(&retired)?;
    let snapshot = super::public("status", retired.summary("run", false, 0))?;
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
                serde_json::json!(pending.summary("run", false, 0))["jobs"][0]["jobId"] == "J2",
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
        let view = serde_json::json!(pending.summary("run", false, pending.time()));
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
        super::public(
            "queue",
            s.summary("run", false, 0).into_queue().reading(c, false),
        )?["resolution"]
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
    let queue = super::public(
        "queue",
        s.summary("run", false, s.time())
            .into_queue()
            .reading(c, false),
    )?;
    ensure(
        queue["nextRead"] == json!(["status", "--run", "run", "--json"])
            && queue.get("waits").is_none()
            && queue["jobs"][2]["dependencies"] == json!(["J1"])
            && queue["state"] == "queued",
        "queued rows",
    )?;
    let mut reserved = Memory::snapshot(&s).read("run")?;
    let mut db = Memory::snapshot(&reserved);
    reserved.apply(
        &mut db.journal(),
        "run",
        Event::Begin {
            run_id: "run".into(),
        },
        1,
    )?;
    reserved.apply(&mut db.journal(), "run", Event::Pause, 1)?;
    let waiting = reserved.summary("run", true, 1);
    ensure(
        waiting.counts.active == 2 && waiting.admitted().next().is_none(),
        "unadmitted reservations counted as running",
    )?;

    let queued = serde_json::json!(s.summary("run", false, s.time()));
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
    let running = super::public("watch", s.summary("run", true, s.time() + 7000))?;
    ensure(
        running["state"] == "running"
            && running["progress"]["kind"] == "running"
            && serde_json::json!(s.inspect("J1", "run", true)?)["nodes"]["J1/@base"]["state"]["status"]
                == "running"
            && running["counts"]["active"] == 2
            && running["progress"]["durationMs"] == 7000
            && running["jobs"][2]["progress"]["reason"] == "dependency J1",
        &format!("running or dependency {running}"),
    )?;

    super::clients::cancellation(&s, report("D"))?;
    send(&mut s, Event::Pause)?;
    ensure(
        s.step("J1/@base").attempts.len() == 1 && s.step("J3/report").preferred().is_none(),
        "pause changed visible attempts",
    )?;
    check_mode(&s, "paused")?;
    let snapshot = s.summary("run", true, 5000);
    ensure(
        snapshot.counts.active == 2 && snapshot.admitted().count() == 2,
        "pause hid admitted steps",
    )?;
    let paused = super::public("pause", snapshot)?;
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
    let idle = super::public("status", s.summary("run", false, 5000))?;
    let detail = super::public("inspect", s.inspect("J3/@base", "run", false)?)?;
    let waits = &idle["waits"]["J3/@base"];
    ensure(
        idle["live"] == false
            && idle["counts"]["active"] == 2
            && waits == &detail["nodes"]["J3/@base"]["waits"]
            && waits
                .as_array()
                .unwrap()
                .iter()
                .rev()
                .take(2)
                .map(|r| r["kind"].as_str().unwrap())
                .eq(["noDriver", "pause"]),
        "missing shared wait reasons",
    )?;
    let mut stopping = Memory::snapshot(&s).read("run")?;
    send(&mut stopping, Event::Stop)?;
    super::clients::controls(&s)?;
    super::clients::controls(&stopping)?;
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
    super::public("wait", failed_run.summary("run", true, 0))?;
    let failure = failed_run
        .wait("run", true, true, 0, None)
        .map(|(code, data)| (code, serde_json::json!(data)))
        .ok_or("missing failure")?;
    ensure(
        failure.0 == 1
            && failure.1["progress"]["kind"] == "failed"
            && failure.1["jobs"][1]["progress"]["kind"] == "running"
            && failure.1["attention"][0]["nodeId"] == "J1/report",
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
    let question = serde_json::json!(s.summary("run", true, s.time() + 5000));
    ensure(
        s.wait("run", true, true, s.time() + 5000, None)
            .map(|(code, data)| (code, serde_json::json!(data)))
            .ok_or("expected attention")?
            .1
            == question
            && question["executors"][0]["durationMs"] == 5000,
        "stale live time",
    )?;
    let rows = super::public(
        "queue",
        s.summary("run", true, s.time() + 5000)
            .into_queue()
            .reading(c, false),
    )?;
    ensure(
        rows["jobs"][0]["progress"]
            == json!({"kind":"needsAttention","jobId":"J1","nodeId":"J1/report",
        "requestId":question["attention"][0]["requestId"],"attemptId":first.attempt_id,"reason":"owner decision"})
            && question["jobs"][0]["progress"].get("reason").is_none(),
        "queue progress lost reason",
    )?;
    let request = question["attention"][0]["requestId"]
        .as_str()
        .ok_or("missing request")?;
    let detail = serde_json::json!(s.inspect("J1/report", "simulation", true)?);
    ensure(
        question["progress"]["kind"] == "needsAttention"
            && question["jobs"][0]["progress"]["requestId"] == request
            && question["jobs"][1]["progress"]["kind"] == "running"
            && question["nextRead"][1] == request
            && detail["nodes"]["J1/report"]["state"]["status"] == "blocked"
            && detail["nodes"]["J1/report"]["attemptIds"]
                .as_array()
                .unwrap()
                .last()
                == Some(&json!(first.attempt_id))
            && serde_json::json!(s.show(request).ok_or("show")?)["message"] == "first\nrunning"
            && s.history.len() == cursor,
        "inconsistent reads",
    )?;

    answer(&mut s, Answer::Text("  owner  ".into()))?;
    settle(&mut s, seed)?;
    check_mode(&s, "normal")?;
    let done = super::public("status", s.summary("run", false, s.time()))?;
    ensure(
        done["active"] == false
            && s.report()["state"]["result"]["status"] == "succeeded"
            && done["progress"]["kind"] == "completed"
            && done["state"] == "succeeded"
            && done["attention"] == json!([])
            && s.show(request).is_none(),
        "stale decision",
    )?;
    let mut closed = Memory::snapshot(&s).read("run")?;
    for event in [
        Event::Resume,
        Event::Wake,
        Event::Answer {
            request_id: request.into(),
            answer: Answer::Text("late".into()),
        },
        Event::Reconciled {
            attempt_id: first.attempt_id.clone(),
            outcome: ok(),
            diagnostics: super::stopped(),
        },
        Event::Finished {
            attempt_id: first.attempt_id.clone(),
            outcome: failed(),
            diagnostics: super::stopped(),
        },
    ] {
        let mut db = Memory::snapshot(&closed);
        let result = closed.apply(&mut db.journal(), "run", event, closed.time());
        ensure(
            matches!(
                result,
                Ok(()) | Err(crate::app::Error::Stale | crate::app::Error::Request(_))
            ) && closed.history == s.history
                && closed.state == s.state
                && closed.plan == s.plan,
            "INV-018: late input changed a closed result, materials or assignments",
        )?;
    }
    Ok(s)
}

fn prepare_reports(s: &mut Session) -> Result<(), Message> {
    for node in ["J1/@base", "J2/@base"] {
        while matches!(s.state.status(node).unwrap(), Status::Running { .. }) {
            let base = s.state.latest(node).unwrap().clone();
            let result = automatic(s, &base);
            finish(s, &base, result)?;
        }
    }
    Ok(())
}

// Two reminders become due with a single answer. Seven slots per channel
// are already held by earlier answers from this watch client.
fn answer_capacity(project: &str, workflow: &str) -> Result<(), Message> {
    use crate::app::{Channel, Delivery, Journal};
    let graph =
        format!("{workflow}\n[[nodes]]\nid='a'\nuses='run@1'\n[[nodes]]\nid='b'\nuses='run@1'");
    let c = Catalog::read(
        &project.replace("maxParallel=2", "maxParallel=3"),
        &Map::from([("ask".into(), graph)]),
    )?;
    let mut s = Session::new(c.plan("/virtual".into(), "ask", &[])?);
    send(
        &mut s,
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    let attempt_id = s.state.latest("question").unwrap().attempt_id.clone();
    send(
        &mut s,
        Event::Finished {
            attempt_id,
            outcome: Outcome::Blocked {
                message: "question".into(),
            },
            diagnostics: super::stopped(),
        },
    )?;
    let request = s
        .state
        .requests()
        .keys()
        .next()
        .ok_or("missing question")?
        .clone();
    let mut db = Memory::snapshot(&s);
    let answer = Answer::Text("continue".into());
    let seq = s
        .submit_answer(
            db.journal(),
            "run",
            request.clone(),
            answer.clone(),
            1001,
            None,
        )?
        .ok_or("expected notification batch")?;
    ensure(
        s.submit_answer(db.journal(), "run", request, answer, 1002, None)?
            .is_none(),
        "duplicate answer reissued a batch",
    )?;
    let mut channels = Memory::channels();
    channels.insert(
        "desktop".into(),
        Channel::Async(|_| Ok(Box::new(|| Ok(true)))),
    );
    let slots = Journal::reserve(7, s.history[seq - 1].notifications.len())?;
    let mut worker = db.read("run")?;
    worker.deliver_answer(
        &mut Journal::new(&mut db, channels, Locale::ENGLISH),
        "run",
        seq,
        slots,
    )?;
    let notices = db.read("run")?.summary("run", true, 1002).notifications;
    let delivered = |name: &str| {
        notices
            .iter()
            .filter(|n| n.cursor == seq && n.channel == name && n.delivery == Delivery::Delivered)
            .count()
    };
    ensure(
        delivered("terminal") == 2
            && delivered("desktop") == 1
            && notices.iter().any(|n| {
                n.cursor == seq
                    && n.channel == "desktop"
                    && matches!(&n.delivery, Delivery::Failed{message} if message=="channel busy")
            }),
        "answer exceeded capacity or suppressed another channel",
    )
}

fn notification_deadlines() -> Result<(), Message> {
    let project = r#"version=2
[execution]
maxParallel=2
[notifications]
channels=["desktop","terminal"]
longRunningAfter="1s"
[operations."run@1"]
kind="command"
argv=["tool"]
"#;
    let graph = r#"version=1
[[nodes]]
id="first"
uses="run@1"
timeout="2s"
[[nodes]]
id="other"
uses="run@1"
"#;
    let files = Map::from([("work".into(), graph.into())]);
    let catalog = Catalog::read(project, &files)?;
    let mut channels = Memory::channels();
    catalog.check_channels(&channels)?;
    channels.remove("desktop");
    ensure(
        catalog
            .check_channels(&channels)
            .is_err_and(|e| e.english().contains("desktop") && e.english().contains("terminal")),
        "Linux admitted desktop",
    )?;
    Catalog::read(&project.replace("\"desktop\",", ""), &files)?.check_channels(&channels)?;

    channels.insert(
        "desktop".into(),
        crate::app::Channel::Async(|_| Ok(Box::new(|| Ok(false)))),
    );
    let mut s = Session::new(catalog.plan("/virtual".into(), "work", &[])?);
    let mut db = Memory::snapshot(&s);
    let mut runtime = super::Simulation::default();
    for name in ["first", "other"] {
        runtime.replies.insert(
            name.into(),
            super::Reply {
                delay: 4000,
                ..Default::default()
            },
        );
    }
    runtime.pending.insert((1500, String::new()), Event::Pause);
    runtime.pending.insert((2100, String::new()), Event::Stop);
    s.execute(
        &mut runtime,
        &mut crate::app::Journal::new(&mut db, channels, Locale::ENGLISH),
        "run",
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    let notices = s.summary("run", false, 9000).notifications;
    ensure(
        s.history
            .iter()
            .any(|r| r.time == 1000 && matches!(r.event, Event::Activity))
            && s.history
                .iter()
                .any(|r| r.time == 2000 && matches!(r.event, Event::AttemptTimeout { .. }))
            && s.history
                .iter()
                .any(|r| r.time == 2100 && matches!(r.event, Event::Stop))
            && s.state.running().next().is_none()
            && notices.len() >= 4
            && notices.iter().all(|n| {
                matches!(
                    (n.channel.as_str(), &n.delivery),
                    ("desktop", crate::app::Delivery::Unknown)
                        | ("terminal", crate::app::Delivery::Delivered)
                )
            }),
        "a stalled channel masked a deadline, the stop or another channel",
    )?;
    s.replay()?;

    // No child or subsequent event can wake this client. Its only remaining
    // deadline belongs to the receiver of the owner's question.
    let ask = project.replace("kind=\"command\"", "kind=\"external\"");
    let workflow = "version=1\n[[nodes]]\nid='question'\nuses='run@1'";
    answer_capacity(&ask, workflow)?;
    let c = Catalog::read(&ask, &Map::from([("ask".into(), workflow.into())]))?;
    let mut recovered = Session::new(c.plan("/virtual".into(), "ask", &[])?);
    send(
        &mut recovered,
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    let attempt = recovered
        .state
        .latest("question")
        .ok_or("no issued action")?
        .attempt_id
        .clone();
    let mut stored = Memory::snapshot(&recovered);
    let mut restarted = super::Simulation::default();
    restarted.receipts.insert(
        attempt.clone(),
        Event::Reconciled {
            attempt_id: attempt,
            outcome: ok(),
            diagnostics: super::stopped(),
        },
    );
    let mut available = Memory::channels();
    available.insert(
        "desktop".into(),
        crate::app::Channel::Async(|_| Ok(Box::new(|| Ok(true)))),
    );
    recovered.execute(
        &mut restarted,
        &mut crate::app::Journal::new(&mut stored, available, Locale::ENGLISH),
        "run",
        Event::Resume,
    )?;
    let final_state = stored.read("run")?;
    ensure(
        final_state.closed()
            && restarted.submitted.is_empty()
            && final_state.receipts.len() == 2
            && final_state
                .receipts
                .values()
                .all(|d| *d == crate::app::Delivery::Delivered),
        "final reconciliation lost a notification or ran the last step again",
    )?;

    let mut waiting = Session::new(c.plan("/virtual".into(), "ask", &[])?);
    let mut db = Memory::snapshot(&waiting);
    let mut runtime = super::Simulation::default();
    runtime.replies.insert(
        "question".into(),
        super::Reply {
            stdout: json!({"status":"blocked","message":"question"}).to_string(),
            ..Default::default()
        },
    );
    let mut channels = Memory::channels();
    channels.insert(
        "desktop".into(),
        crate::app::Channel::Async(|_| Ok(Box::new(|| Ok(false)))),
    );
    waiting.execute(
        &mut runtime,
        &mut crate::app::Journal::new(&mut db, channels, Locale::ENGLISH),
        "run",
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    ensure(
        runtime.now == 2000
            && waiting.exit_code() == 3
            && waiting.receipts.len() == 1
            && waiting.time() == 0,
        "a lost receiver delayed the owner or consumed active time",
    )
}

pub(super) fn notifications(seed: u64) -> Result<Session, Message> {
    notification_deadlines()?;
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
    // What a person reads: the event, the task and the project.
    let signals = |s: &Session, expected: &[&str]| {
        let notices = s.history.iter().flat_map(|r| &r.notifications);
        let texts: Vec<_> = notices.map(|n| s.plan.signal(n).english()).collect();
        ensure(texts == expected, &format!("notification text {texts:?}"))
    };
    let project = PROJECT.replace(
        "[execution]",
        "[execution]\nretry = { limit = 1, on = ['unstarted'] }",
    ) + "\n[notifications]\nchannels=['terminal','desktop']\n";
    let disabled = Catalog::read(&project, &workflows())?;
    let mut quiet = begin(&disabled, report("SECRET"))?;
    at(&mut quiet, 90, Event::Activity)?;
    settle(&mut quiet, seed)?;
    ensure(
        serde_json::json!(quiet.summary("run", false, quiet.time()))["notifications"]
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
    let notices = serde_json::json!(changed.summary("run", false, changed.time()));
    ensure(
        notices["notifications"].as_array().unwrap().len() == 2
            && notices["notifications"][0]["notice"]["kind"] == "obstacle",
        "duplicate replacement obstacle",
    )?;
    signals(
        &changed,
        &["Step snapshot is blocked · 010 inventory · virtual"],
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
        .map(|(code, data)| (code, serde_json::json!(data)))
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
        .map(|(code, data)| (code, serde_json::json!(data)))
        .ok_or("wait for failure")?;
    ensure(
        refusal.0 == 1 && refusal.1["notifications"][2]["notice"]["kind"] == "failed",
        "failure notice",
    )?;
    send(&mut failure, Event::Resume)?;
    ensure(
        serde_json::json!(failure.summary("run", true, failure.time()))["notifications"][4]["notice"]
            ["kind"]
            == "decision",
        "retry decision",
    )?;
    send(&mut failure, Event::Cancel)?;
    let stopped = result(&failure, "J2/report", Outcome::Cancelled);
    send(&mut failure, stopped)?;
    let cancelled = failure
        .wait("run", false, false, 0, None)
        .map(|(code, data)| (code, serde_json::json!(data)))
        .ok_or("wait for terminal cancellation")?;
    ensure(
        cancelled.0 == 4 && cancelled.1["notifications"][6]["notice"]["kind"] == "cancelled",
        "abandoned notice",
    )?;
    signals(
        &failure,
        &[
            "An answer is needed · J1 report · virtual",
            "Error in step report · J1 report · virtual",
            "An answer is needed · J1 report · virtual",
            "Cancelled · virtual",
        ],
    )?;

    let temporary = Outcome::Unstarted {
        message: "SECRET".into(),
        temporary: true,
    };
    let retry = result(&s, "J1/report", temporary.clone());
    at(&mut s, 100, retry)?;
    ensure(
        s.wait("run", true, true, s.time(), None).is_none()
            && s.history.last().unwrap().notifications.is_empty(),
        "intermediate failure signalled",
    )?;
    let mut exhausted = s.clone();
    let last = result(&exhausted, "J1/report", temporary);
    at(&mut exhausted, 101, last)?;
    ensure(
        exhausted
            .wait("run", true, true, exhausted.time(), None)
            .is_some()
            && exhausted.history.last().unwrap().notifications.len() == 1,
        "final failure silent",
    )?;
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
    let missing = format!("{}:0:terminal", s.history.len());
    let delivered = crash
        .receipts
        .remove(&missing)
        .ok_or("missing terminal delivery")?;
    s = crash.read("run")?;
    let mut observer = crash.read("run")?;
    crash.receipt("run", &missing, &delivered)?;
    crash.sync("run", &mut observer)?;
    ensure(
        observer.history == s.history && observer.receipts.get(&missing) == Some(&delivered),
        "receipt required a new event",
    )?;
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
    let done = Memory::snapshot(&s)
        .read("run")?
        .wait("run", false, true, 0, None)
        .ok_or("wait for success")?;
    let data = json!(done.1);
    let notices = data["notifications"]
        .as_array()
        .ok_or("missing notifications")?;
    ensure(
        done.0 == 0
            && notices.len() == 8
            && notices[6]["notice"]["kind"] == "completed"
            && !json!(notices).to_string().contains("SECRET"),
        "completion or duplicate",
    )?;
    signals(
        &s,
        &[
            "An answer is needed · J1 report · virtual",
            "Step report has been running longer than 45 min · J2 report · virtual",
            "Step report has been running longer than 45 min · J1 report · virtual",
            "Completed · virtual",
        ],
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
            "invalid send, missing diagnostics or blind retry",
        )?;
    }
    Ok(s)
}

// A persisted result can outlive its driver. Count its confirmed interval
// just once, even if another attempt finished earlier in the same run.
fn recovered_activity(c: &Catalog) -> Result<(), Message> {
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
    let status = serde_json::json!(s.summary("run", true, s.time()));
    ensure(
        status["notifications"].as_array().unwrap().len() == 2
            && status["notifications"][0]["notice"]["nodeId"] == "J1/report"
            && status["notifications"][0]["notice"]["durationMs"] == 2_800_000,
        "lost or overstated recovered activity",
    )?;
    s.replay()
}

pub(super) fn nested_editions(seed: u64) -> Result<Session, Message> {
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
        with_approval(HEAVY).replace("project.audit@1", "group@1"),
    );
    let c = Catalog::read(&project, &files)?;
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
    let cursor = s.history.len();
    send(&mut s, approval)?;
    ensure(
        s.history.len() == cursor
            && send(
                &mut s,
                Event::Answer {
                    request_id: old,
                    answer: Answer::Reject,
                },
            )
            .is_err(),
        "duplicate or conflicting answer",
    )?;
    settle(&mut s, seed)?;
    let count = |id: &str| {
        actions(&s, Execute)
            .iter()
            .filter(|a| a.node_id == id)
            .count()
    };
    ensure(
        s.closed() && count("J1/audit/audit") == 1 && count("J1/audit/independent") == 1,
        "repeated independent nested step",
    )?;
    Ok(s)
}

fn assignment_order(c: &Catalog, seed: u64) -> Result<(), Message> {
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
        let event = serde_json::json!(event);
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

fn batch_withdrawal(c: &Catalog) -> Result<(), Message> {
    let mut waiting = empty(c);
    for topic in ["first", "second", "third"] {
        select(&mut waiting, c, report(topic))?;
    }
    ensure(
        serde_json::json!(waiting.summary("run", false, 0))["jobs"][2]["waitingFor"].is_null()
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

fn shared_budget(c: &Catalog, seed: u64) -> Result<(), Message> {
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
    let exhausted = json!(s.summary("run", false, s.time()));
    let issue = &exhausted["attention"][0];
    ensure(
        issue["repairLimit"]["scope"] == "git"
            && issue["repairLimit"]["limit"] == 2
            && issue.get("attemptId").is_none(),
        &format!("shared budget {issue}"),
    )?;
    restart(&mut s)?;
    let summary = serde_json::json!(s.summary("run", false, s.time()));
    let detail = serde_json::json!(s.inspect("J1/impl", "run", false)?);
    ensure(
        actions(&s, Author).len() == 2
            && actions(&s, Resolve).len() == 1
            && actions(&s, CheckTarget).is_empty()
            && summary["counts"]["repairs"]["J1/impl"] == 2
            && detail["nodes"]["J1/impl"]["review"]["used"] == 1
            && s.state
                .requests()
                .values()
                .any(|q| q.message.english().contains("maxRepairs=2 exhausted")),
        "author limit and shared budget conflated",
    )?;
    s.replay()
}

fn protected_stop(seed: u64) -> Result<(), Message> {
    let c = Catalog::read(PROJECT, &workflows())?;
    let mut s = begin(&c, add(&["010"]))?;
    drive(&mut s, seed, |s, a, p| {
        (p != Commit).then(|| automatic(s, a))
    })?;
    let key = actions(&s, Commit)[0].attempt_id.clone();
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
            outcome: prepared("confirmed".into()),
            diagnostics: Diagnostics::default(),
        },
    )?;
    restart(&mut s)?;
    settle(&mut s, seed)?;
    ensure(
        s.closed()
            && s.show(&request_id).is_none()
            && actions(&s, Commit).len() == 1
            && project_checks(&s, "J1", "confirmed").len() == 1,
        "protected commit repeated after success or accepted without its check",
    )?;
    s.replay()
}

fn sibling_withdrawal(seed: u64) -> Result<(), Message> {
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
            actions(&s, Execute).len() == 2 && actions(&s, CheckTarget).is_empty(),
            "sibling reply changed blocked assignment",
        )?;
    }
    s.replay()
}

fn switch_series(seed: u64) -> Result<(), Message> {
    let c = catalog()?;
    let mut s = begin(&c, add(&["010", "009a", "abcd0001", "abcd0002"]))?;
    prepare(&mut s, "J1", None)?;
    deliveries(&s, &["J1"])?;
    let accepted = s.state.status("J1/deliver").cloned();
    for job in ["J2", "J3"] {
        prepare(&mut s, job, Some(Author))?;
    }
    for id in ["J2/impl", "J3/impl"] {
        let a = s.state.latest(id).unwrap().clone();
        finish(&mut s, &a, failed())?;
    }
    let stale = s.retry_proposal("run", "J3/impl")?;
    send(&mut s, Event::Resume)?;
    let request_id = s
        .state
        .requests()
        .values()
        .find(|q| q.job_id == "J2")
        .unwrap()
        .request_id
        .clone();
    send(
        &mut s,
        Event::Answer {
            request_id,
            answer: Answer::Approve,
        },
    )?;
    let rule = crate::app::control::SwitchRequest {
        agent: Some("claude".into()),
        scope: crate::app::SwitchScope {
            from: Some("codex".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    clients::switch(&mut s, None, rule)?;
    ensure(
        send(&mut s, stale.event(0)).is_err(),
        "old retry after switch",
    )?;
    select(&mut s, &c, add(&["012"]))?;
    reply(&mut s, "J3", Answer::Approve)?;
    settle(&mut s, seed)?;
    let authors = actions(&s, Author);
    let accepted_jobs = acceptances(&s)?;
    ensure(
        s.exit_code() == 0
            && accepted_jobs.len() == 5
            && s.state.status("J1/deliver") == accepted.as_ref()
            && authors.len() == 7
            && authors
                .iter()
                .filter(|a| a.assignment.provider() == Some("claude"))
                .map(|a| a.job_id.as_str())
                .collect::<std::collections::BTreeSet<_>>()
                == ["J2", "J3", "J4", "J5"].into_iter().collect()
            && actions(&s, Execute)
                .iter()
                .any(|a| a.node_id == "M1-1/audit" && a.assignment.provider() == Some("claude")),
        "switch changed a base, lost a consent or skipped pending work",
    )?;
    let fresh = begin(&c, add(&["010"]))?;
    ensure(
        fresh.plan.agent("J1/impl").unwrap().name == "codex",
        "switch escaped the run",
    )?;
    s.replay()
}

fn switch_resolver(seed: u64) -> Result<(), Message> {
    let project = PROJECT.replace(
        "maxParallel = 2",
        "maxParallel = 2\nretry={limit=1,delay='1s',on=['transient']}",
    );
    let c = Catalog::read(&project, &workflows())?;
    let mut s = begin(&c, add(&["010"]))?;
    prepare(&mut s, "J1", Some(Integrate))?;
    let id = "J1/candidate";
    let a = s.state.latest(id).unwrap();
    let event = finished(
        a,
        fact(Fact::MergeConflict {
            paths: vec!["file".into()],
            message: "fix".into(),
            dependency: false,
        }),
    );
    s.apply(&mut Memory::snapshot(&s).journal(), "run", event, 1)?;
    let pending = s.state.reservation().ok_or("expected preparation")?.clone();
    ensure(
        pending.work.as_ref().unwrap().phase == PrepareResolve,
        "wrong phase",
    )?;
    let rule = crate::app::control::SwitchRequest {
        agent: Some("claude".into()),
        scope: crate::app::SwitchScope {
            operation: Some("project.resolve@1".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    clients::switch(&mut s, None, rule)?;
    ensure(
        s.state.pending(&pending.attempt_id) && s.plan.nodes[id].next_retry.is_none(),
        "switch revoked Git preparation or changed service retry",
    )?;
    send(&mut s, Event::Wake)?;
    prepare(&mut s, "J1", Some(Resolve))?;
    let first = s.state.latest(id).unwrap().clone();
    ensure(
        first.assignment.provider() == Some("claude"),
        "wrong resolver",
    )?;
    let mut event = finished(&first, failed());
    if let Event::Finished { diagnostics, .. } = &mut event {
        diagnostics.program_start = Some(crate::app::ProgramStart::Confirmed);
        diagnostics.agent_fact = Some(crate::app::AgentFact::Transient { status: 429 });
    }
    send(&mut s, event)?;
    ensure(
        s.state.automatic(id).is_none() && s.retry_proposal("run", id).is_err(),
        "Resolve acquired an ordinary retry",
    )?;
    let switch = super::switch_to(&s, id, "codex");
    send(&mut s, switch)?;
    send(&mut s, Event::Resume)?;
    answer(&mut s, Answer::Approve)?;
    let next = s.state.latest(id).unwrap();
    ensure(
        next.work == first.work
            && next.assignment.provider() == Some("codex")
            && next.session.is_none()
            && next.retry.is_some(),
        "resolver lost work or consent",
    )?;
    drive(&mut s, seed, |s, a, p| {
        Some(if p == Recheck && actions(s, Recheck).len() == 1 {
            failed()
        } else {
            automatic(s, a)
        })
    })?;
    let repairs = actions(&s, Resolve);
    ensure(
        repairs.len() == 3
            && repairs[2]
                .work
                .as_ref()
                .unwrap()
                .detail
                .contains("stderr diagnostic"),
        "Recheck feedback missing from resolution",
    )?;
    s.replay()
}

fn switched_repair(c: &Catalog, seed: u64) -> Result<(), Message> {
    let mut s = begin(c, heavy())?;
    prepare(&mut s, "J1", Some(Author))?;
    let author = s.state.latest("J1/impl").unwrap();
    let mut event = finished(author, ok());
    if let Event::Finished { diagnostics, .. } = &mut event {
        diagnostics.stderr = "private author".into();
    }
    send(&mut s, event)?;
    prepare(&mut s, "J1", Some(Verify))?;
    let switch = super::switch_to(&s, "J1/impl", "claude");
    send(&mut s, switch)?;
    let a = s.state.latest("J1/verify").unwrap().clone();
    finish(&mut s, &a, failed())?;
    prepare(&mut s, "J1", Some(Author))?;
    let author = s.state.latest("J1/impl").unwrap();
    let packet = json!(author).to_string();
    ensure(
        author.session.is_none()
            && author.assignment.provider() == Some("claude")
            && matches!(author.turn, Turn::Repair { .. })
            && packet.contains("stderr diagnostic")
            && !packet.contains("private author"),
        "wrong Verify feedback or leaked provider diagnostics",
    )?;
    settle(&mut s, seed)?;
    s.replay()
}
