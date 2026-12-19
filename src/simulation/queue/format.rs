use super::{
    HEAVY, PROJECT, actions, add, answer, automatic, begin, change, drive, empty, ensure, fact,
    failed, log, select, send, settle, task, workflows,
};
use crate::app::{
    Answer, Catalog, Event, Fact, Map, Names, Outcome,
    Phase::*,
    Session, Turn,
    queue::Add,
    sources::{Documents, Inventory},
    specs,
};

pub(in crate::simulation) fn run(seed: u64) -> Result<Session, String> {
    let c = &Catalog::read(PROJECT, &workflows())?;
    corpus(c)?;
    external(c, seed)?;
    graph(seed)?;
    provenance(c, seed)?;
    let mut s = begin(c, add(&["010"]))?;
    let spec = &s.plan.queue.as_ref().unwrap().editions["J1"];
    let [path, log_path] = &spec.review_paths;
    let mut docs = Documents::default();
    docs.files.insert(path.clone(), spec.text.clone());
    specs::original(spec, &docs, true)?;
    ensure(
        specs::validate(spec, &docs, true, &Map::new()).is_err(),
        "partial pair accepted",
    )?;
    docs.files.insert(log_path.clone(), log("completed"));
    specs::validate(spec, &docs, true, &Map::new())?;
    docs.files.insert(spec.path.clone(), spec.text.clone());
    let why = specs::validate(spec, &docs, true, &Map::new()).expect_err("active duplicate");
    drive(&mut s, seed, |s, a, p| {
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
    s.replay()?;
    Ok(s)
}

const ROWS: &str = include_str!("../../../tests/specs/fixtures/valid/a7bc2de3-rows.md");
const ROW_LOG: &str = include_str!("../../../tests/specs/fixtures/valid/a7bc2de3-rows-log.md");
const EXPORT: &str = include_str!("../../../tests/specs/fixtures/valid/r8tm30sv-export.md");
const EXPORT_LOG: &str = include_str!("../../../tests/specs/fixtures/valid/r8tm30sv-export-log.md");
const AWAITING: &str =
    include_str!("../../../tests/specs/fixtures/awaiting/r8tm30sv-export-log.md");
const THIRD: &str = include_str!("../../../tests/specs/fixtures/owner-3/r8tm30sv-export.md");
const EMPTY: &str =
    include_str!("../../../tests/specs/fixtures/no-evidence/r8tm30sv-export-log.md");
const PATH: &str = "spec/actual/r8tm30sv-export.md";
const KEY: &str = "r8tm30sv";

fn read(docs: &Documents) -> Inventory {
    specs::read("spec/actual", docs, &Names::new(), Some("initial"))
}

fn input(text: &str) -> Documents {
    Documents {
        files: Map::from([
            ("spec/archive/a7bc2de3-rows.md".into(), ROWS.into()),
            ("spec/archive/a7bc2de3-rows-log.md".into(), ROW_LOG.into()),
            ("spec/archive/099-past.md".into(), "# 099. past".into()),
            ("spec/draft/r8tm30sv-ignored.md".into(), "bad header".into()),
            (PATH.into(), text.into()),
        ]),
        ..Default::default()
    }
}

fn reject(c: &Catalog, docs: &Documents, reason: &str) -> Result<(), String> {
    let mut s = empty(c);
    let records = read(docs);
    let why = match s.select(c, &records, add(&[KEY])) {
        Ok(_) => return Err(format!("accepted {reason}")),
        Err(e) => e,
    };
    ensure(
        why.contains(KEY) && why.contains(reason) && s.history.is_empty(),
        &format!("expected {reason}: {why}"),
    )?;
    let record = &records.items[KEY];
    ensure(record.problem.is_some(), "available without diagnosis")?;
    if records.items.contains_key("010") && records.items["010"].problem.is_none() {
        let edit = s.select(c, &records, add(&["010"]))?;
        change(&mut s, c, edit)?;
    }
    Ok(())
}

fn corpus(c: &Catalog) -> Result<(), String> {
    for value in ["0", "-1", "1.3", "'1'", "true", "2,2", "{}"] {
        reject(c, &input(&task("", value, "")), "ownerCriteria")?;
    }
    for value in [
        "'01'",
        "'12345678'",
        "'010A'",
        "'012aa'",
        "'Å1234567'",
        "'ABCd1234'",
        "'abc1234'",
        "'012','012'",
        "true",
        "1",
    ] {
        reject(c, &input(&task(value, "", "")), "depends")?;
    }
    for (from, to, reason) in [
        ("format = 1", "format = true", "format"),
        ("format = 1", "format = 2", "format"),
        ("format = 1", "", "format"),
        ("format = 1", "format = 1\nformat=1", "duplicate"),
        ("depends = [\"a7bc2de3\"]", "", "depends"),
        ("ownerCriteria = [2]", "", "ownerCriteria"),
        ("ownerCriteria = [2]", "ownerCriteria = 1", "ownerCriteria"),
        ("ownerCriteria = [2]", "state = 'completed'", "depends"),
        ("format = 1", "format=1\nanswers=[]", "answers"),
        ("format = 1", "format=1\nextra=[]", "extra"),
        ("+++", " +++", "format"),
        ("+++", "\u{feff}+++", "format"),
        ("a7bc2de3", "r8tm30sv", "cycle"),
        ("a7bc2de3", "999", "999"),
        ("\"a7bc2de3\"", "'''a7bc2de3'''", "multiline"),
    ] {
        reject(c, &input(&EXPORT.replacen(from, to, 1)), reason)?;
    }
    for text in ["# 010. Old\n## Зависимости\n- 009: no", "+++\nformat=1\n"] {
        reject(c, &input(text), "format")?;
    }
    for (state, reason) in [
        ("rejected", "completed"),
        ("deferred", "completed"),
        ("unknown", "state"),
    ] {
        let mut d = input(EXPORT);
        d.files
            .insert("spec/archive/a7bc2de3-rows-log.md".into(), log(state));
        d.files
            .insert("spec/actual/010-other.md".into(), task("", "", ""));
        reject(c, &d, reason)?;
    }
    let mut cycle = input(EXPORT);
    cycle.files.insert(
        "spec/archive/a7bc2de3-rows.md".into(),
        task("'r8tm30sv'", "", ""),
    );
    reject(c, &cycle, "cycle")?;
    let mut d = input(EXPORT);
    d.files
        .insert("spec/actual/r8tm30sv-export-log.md".into(), AWAITING.into());
    reject(c, &d, "awaiting-owner")?;
    d.files.remove(PATH);
    reject(c, &d, "orphan")?;
    d.files
        .insert("spec/actual/r8tm30sv-wrong.md".into(), EXPORT.into());
    reject(c, &d, "wrong-log.md")?;
    for bad in ["answers=[]", "depends=[]", "format=2", "other=1"] {
        let mut d = input(EXPORT);
        d.files.insert(
            "spec/archive/a7bc2de3-rows-log.md".into(),
            ROW_LOG.replace("format = 1", &format!("format = 1\n{bad}")),
        );
        reject(c, &d, "rows-log.md")?;
    }
    let mut d = input(EXPORT);
    d.files
        .insert("spec/actual/010-export-log.md".into(), task("", "", ""));
    d.files
        .insert("spec/actual/010a-export.md".into(), task("", "", ""));
    d.files
        .insert("spec/archive/009-export.md".into(), task("", "", ""));
    d.files
        .insert("spec/archive/009-export-log.md".into(), log("completed"));
    let records = read(&d);
    ensure(
        records.find("010")? == "010"
            && records.find("01").is_err()
            && records.find("export-log")? == "010"
            && records.find(PATH)? == KEY,
        "ambiguous or incomplete key",
    )?;
    d.files
        .insert("spec/actual/008-manual.md".into(), task("", "", ""));
    d.files
        .insert("spec/actual/008-manual-log.md".into(), log("working"));
    let active = read(&d);
    ensure(
        active.find("manual")? == "008"
            && active.items["008"].problem.is_some()
            && active.find("manual-log").is_err(),
        "log exposed as a task",
    )?;
    let moved = d.files.remove("spec/actual/010-export-log.md").unwrap();
    d.files
        .insert("spec/archive/010-export-log.md".into(), moved);
    d.files.insert(
        "spec/archive/010-export-log-log.md".into(),
        log("completed"),
    );
    let records = read(&d);
    ensure(
        records.accepted.contains_key("010"),
        "log suffix determines kind",
    )?;
    ensure(
        empty(c).select(c, &records, add(&["010"])).is_err()
            && records.find("01").is_err()
            && records.find("010a")? == "010a",
        "archived exact ID or ambiguous prefix redirected to a live task",
    )?;
    Ok(())
}

fn external(c: &Catalog, seed: u64) -> Result<(), String> {
    let marker = "**нет** | 1.\n[владелец] <b>проба</b>";
    let mut valid = input(EXPORT);
    let records = read(&valid);
    let export = records.items[KEY].edition.as_ref().unwrap();
    ensure(export.owner_criteria == [2], "wrong fixture criteria")?;
    let [path, report] = &export.review_paths;
    let original = valid.files.remove(PATH).unwrap();
    valid.files.insert(path.clone(), original);
    for body in [EXPORT_LOG, EMPTY] {
        valid.files.insert(report.clone(), body.into());
        specs::validate(export, &valid, true, &records.accepted)?;
    }

    let mut docs = input(THIRD);
    let mut s = empty(c);
    let edit = s.select(c, &read(&docs), add(&[KEY]))?;
    change(&mut s, c, edit)?;
    let origin = s.plan.queue.as_ref().unwrap().jobs[0]
        .source
        .as_ref()
        .unwrap();
    ensure(
        origin.proofs["a7bc2de3"].revision == crate::app::receipt::digest(ROWS.as_bytes())
            && origin.proofs["a7bc2de3"].log_revision
                == crate::app::receipt::digest(ROW_LOG.as_bytes()),
        "lost base evidence",
    )?;
    let required = origin.proofs.clone();
    send(
        &mut s,
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    for n in 1..=2 {
        drive(&mut s, seed, |s, a, p| {
            Some(if p == Author {
                Outcome::Blocked {
                    message: format!("question {n}"),
                }
            } else {
                automatic(s, a)
            })
        })?;
        let key = s
            .state
            .requests()
            .keys()
            .next()
            .ok_or("missing question")?
            .clone();
        let event = Event::Answer {
            request_id: key.clone(),
            answer: Answer::Text(marker.into()),
        };
        send(&mut s, event.clone())?;
        s = Session::restore(s.plan.clone(), s.history.clone())?;
        send(&mut s, event)?;
        send(&mut s, Event::Wake)?;
        ensure(
            matches!(&actions(&s,Author).last().unwrap().turn,Turn::Answer{answer,request_id} if answer==marker && request_id==&key),
            "lost answer",
        )?;
    }
    let questions = &s.step("J1/impl").questions;
    ensure(
        questions.len() == 2
            && questions[0].id != questions[1].id
            && questions
                .iter()
                .all(|q| matches!(q.resolution(&s),Some((_,Some(Answer::Text(t)))) if t==marker)),
        "answer history",
    )?;
    let spec = &s.plan.queue.as_ref().unwrap().editions["J1"];
    let [path, report] = spec.review_paths.clone();
    let text = docs.files.remove(PATH).unwrap();
    ensure(specs::original(spec, &docs, true).is_err(), "lost original")?;
    docs.files.insert(path.clone(), text);
    specs::original(spec, &docs, true)?;
    ensure(
        specs::original(spec, &docs, false).is_err(),
        "premature transfer",
    )?;
    ensure(
        specs::validate(spec, &docs, true, &required).is_err(),
        "missing pair",
    )?;
    for body in [
        EXPORT_LOG,
        "+++\nformat=1\nstate='completed'\n+++\nРешение уточнено.",
    ] {
        docs.files.insert(report.clone(), body.into());
        specs::validate(spec, &docs, true, &required)?;
    }
    for bad in [AWAITING, "Состояние — выполнена"] {
        docs.files.insert(report.clone(), bad.into());
        ensure(
            specs::validate(spec, &docs, true, &required).is_err(),
            "invalid report",
        )?;
    }
    docs.files.insert(report.clone(), EXPORT_LOG.into());
    docs.executable.insert(path.clone());
    ensure(
        specs::validate(spec, &docs, true, &required).is_err(),
        "changed mode",
    )?;
    docs.executable.clear();
    docs.files
        .get_mut("spec/archive/a7bc2de3-rows-log.md")
        .unwrap()
        .push(' ');
    ensure(
        specs::validate(spec, &docs, true, &required).is_err(),
        "changed dependency log",
    )?;
    docs.files
        .insert("spec/archive/a7bc2de3-rows-log.md".into(), ROW_LOG.into());
    specs::validate(spec, &docs, true, &required)?;
    settle(&mut s, seed)?;
    let req = serde_json::json!(
        s.show(s.state.requests().keys().next().ok_or("missing approval")?)
            .unwrap()
    );
    let w = actions(&s, CheckCriteria)[0].work.as_ref().unwrap();
    ensure(
        req["subject"] == "accept-criteria"
            && ["[3]", &path, &report, &w.target, &w.candidate]
                .iter()
                .all(|part| req["message"].as_str().unwrap().contains(*part))
            && actions(&s, CheckTarget).is_empty()
            && actions(&s, Author).len() == 3
            && s.attempts()
                .iter()
                .filter(|a| a.action.assignment.git())
                .all(|a| !serde_json::to_string(a.action).unwrap().contains("проба")),
        "criteria or private answer leaked",
    )?;
    answer(&mut s, Answer::Approve)?;
    settle(&mut s, seed)?;
    ensure(s.exit_code() == 0, "approval missing")?;
    s.replay()
}

fn graph(seed: u64) -> Result<(), String> {
    let config = format!(
        "{PROJECT}\n[operations.'read@1']\nkind='external'\nargv=['read']\ninputs.path={{type='string'}}"
    );
    let mut graphs = workflows();
    graphs.insert("read".into(), "version=1\ninputs=['spec']\n[[nodes]]\nid='read'\nuses='read@1'\ninputs.path={from='input.spec'}".into());
    let c = Catalog::read(&config, &graphs)?;
    let closure = |workflow: &str| Add {
        workflow: Some(workflow.into()),
        with_deps: true,
        ..add(&["012"])
    };
    for (run, other) in [("read", "implement"), ("implement", "read")] {
        let mut s = empty(&c);
        select(&mut s, &c, closure(run))?;
        let q = s.plan.queue.as_ref().unwrap();
        ensure(
            q.jobs.len() == 3
                && q.jobs.iter().all(|j| j.workflow == run)
                && q.dependencies(&q.jobs[0])? == Names::from(["J2".into(), "J3".into()]),
            "wrong closure",
        )?;
        let replace = Add {
            replace: true,
            workflow: Some(other.into()),
            ..add(&["009a"])
        };
        ensure(
            select(&mut s, &c, replace).is_err(),
            "incompatible replacement",
        )?;
        let mut partial = empty(&c);
        select(
            &mut partial,
            &c,
            Add {
                workflow: Some(other.into()),
                ..add(&["010"])
            },
        )?;
        let mut listed = super::inventory();
        listed.diagnose(partial.plan.queue.as_ref().unwrap(), "specs", &c, run);
        ensure(
            listed.items["012"].problem.is_some(),
            "available ignored incompatible assignment",
        )?;
        let all = partial.select(
            &c,
            &listed,
            Add {
                all: true,
                workflow: Some(run.into()),
                ..Default::default()
            },
        )?;
        let next = partial.plan.propose(&partial.state, &c, all)?;
        let q = next.queue.as_ref().unwrap();
        ensure(
            q.producer("specs", "012").is_none() && q.producer("specs", "009a").is_some(),
            "lost independent task",
        )?;
        ensure(
            select(&mut partial, &c, closure(run)).is_err(),
            "incompatible predecessor",
        )?;
        send(
            &mut s,
            Event::Begin {
                run_id: "run".into(),
            },
        )?;
        settle(&mut s, seed)?;
        let dependent = actions(&s, Checkout)
            .into_iter()
            .find(|a| a.job_id == "J1")
            .unwrap();
        let w = dependent.work.as_ref().unwrap();
        ensure(
            s.exit_code() == 0
                && if run == "read" {
                    actions(&s, Execute).len() == 3
                        && actions(&s, Author).is_empty()
                        && actions(&s, Capture).is_empty()
                        && actions(&s, CheckTarget).is_empty()
                        && w.dependencies.is_empty()
                } else {
                    w.dependencies.len() == 2
                        && w.dependencies.values().all(|sha| {
                            actions(&s, CheckTarget)
                                .iter()
                                .any(|a| a.work.as_ref().unwrap().candidate == *sha)
                        })
                },
            "delivery mixed with reading",
        )?;
    }

    let docs = input(EXPORT);
    ensure(
        empty(&c)
            .select(
                &c,
                &read(&docs),
                Add {
                    keys: vec![KEY.into()],
                    ..closure("read")
                },
            )
            .is_err(),
        "implementation substituted for research",
    )?;
    let mut pair = docs.clone();
    pair.files.remove(PATH);
    pair.files
        .insert("spec/archive/r8tm30sv-export.md".into(), EXPORT.into());
    pair.files.insert(
        "spec/archive/r8tm30sv-export-log.md".into(),
        EXPORT_LOG.into(),
    );
    pair.files
        .insert("spec/actual/010-next.md".into(), task("'r8tm30sv'", "", ""));
    let mut accepted = empty(&c);
    let edit = accepted.select(&c, &read(&pair), add(&["010"]))?;
    change(&mut accepted, &c, edit)?;
    ensure(
        accepted.plan.queue.as_ref().unwrap().jobs[0]
            .source
            .as_ref()
            .unwrap()
            .proofs[KEY]
            .log_revision
            == crate::app::receipt::digest(EXPORT_LOG.as_bytes()),
        "trusted pair not retained",
    )?;

    let mut records = input(EXPORT);
    records
        .files
        .insert("spec/actual/010-next.md".into(), task("'r8tm30sv'", "", ""));
    graphs.insert(
        "publish".into(),
        format!(
            "{HEAVY}\n[[nodes]]\nid='publish'\nuses='read@1'\ninputs.path={{from='deliver.commit'}}"
        ),
    );
    let c = Catalog::read(&config, &graphs)?;
    let mut s = empty(&c);
    let add_job = |key: &str| Add {
        workflow: Some("publish".into()),
        ..add(&[key])
    };
    let edit = s.select(&c, &read(&records), add_job(KEY))?;
    change(&mut s, &c, edit)?;
    send(
        &mut s,
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    settle(&mut s, seed)?;
    ensure(
        actions(&s, CheckTarget).is_empty(),
        "candidate counted as success",
    )?;
    answer(&mut s, Answer::Approve)?;
    drive(&mut s, seed, |s, a, p| {
        Some(if p == Execute && a.node_id == "J1/publish" {
            failed()
        } else {
            automatic(s, a)
        })
    })?;
    ensure(
        s.exit_code() == 1 && actions(&s, CheckTarget).len() == 1,
        "post-acceptance failure",
    )?;
    let edit = s.select(&c, &read(&pair), add_job("010"))?;
    change(&mut s, &c, edit)?;
    send(&mut s, Event::Wake)?;
    ensure(
        actions(&s, Checkout).len() == 1
            && s.plan.queue.as_ref().unwrap().jobs[1]
                .source
                .as_ref()
                .unwrap()
                .requires
                .contains_key(KEY),
        "archive bypassed failed assignment",
    )?;
    Ok(())
}

fn provenance(c: &Catalog, seed: u64) -> Result<(), String> {
    let mut docs = input(&task("", "2", "[ссылка](spec/actual/010-a.md)"));
    for config in [
        PROJECT.replace(
            "from = \"path\"",
            "value = \"spec/actual/r8tm30sv-export.md\"",
        ),
        PROJECT
            .replace("workflow = \"implement\"", "workflow = \"develop\"")
            .replace(
                "inputs.spec = { from = \"path\" }",
                "inputs.prompt={from='text'}",
            ),
    ] {
        let cfg = Catalog::read(&config, &workflows())?;
        let mut s = empty(&cfg);
        let edit = s.select(&cfg, &read(&docs), add(&[KEY]))?;
        let err = change(&mut s, &cfg, edit).expect_err("untracked input");
        ensure(
            err.contains("assigned spec path") && s.history.is_empty(),
            &err,
        )?;
    }
    let record = read(&docs);
    let spec = record.items[KEY].edition.as_ref().unwrap();
    let [dest, proof] = &spec.review_paths;
    let mut changed = Names::from([PATH.into(), dest.clone(), proof.clone()]);
    specs::changes(Some(spec), &changed)?;
    for other in [
        "spec/draft/broken",
        "spec/actual/010-a.md",
        "else/archive/010-log.md",
    ] {
        changed.insert(other.into());
        ensure(
            specs::changes(Some(spec), &changed).is_err()
                && specs::changes(None, &changed).is_err(),
            "foreign change",
        )?;
        changed.remove(other);
    }
    ensure(
        specs::changes(None, &changed).is_err(),
        "unassigned transfer",
    )?;
    let text = docs.files.remove(PATH).unwrap();
    docs.files
        .insert(dest.clone(), text.replace("actual", "archive"));
    docs.files.insert(proof.clone(), log("completed"));
    ensure(
        specs::validate(spec, &docs, true, &Map::new()).is_err(),
        "link substitution",
    )?;

    let body = "## Зависимсти\n- 010: sample\n## Критерии готовности\n```\n[владелец]\n+++\nstate='rejected'\n```\n## Открытые вопросы";
    for prose in ["新しい本文", body] {
        let text = task("'a7bc2de3'", "", prose).replace('\n', "\r\n");
        let records = read(&input(&text));
        let mut s = empty(c);
        let edit = s.select(c, &records, add(&[KEY]))?;
        change(&mut s, c, edit)?;
        let q = s.plan.queue.as_ref().unwrap();
        ensure(
            q.editions["J1"].text == text
                && q.jobs[0]
                    .source
                    .as_ref()
                    .unwrap()
                    .proofs
                    .contains_key("a7bc2de3"),
            "lost dependency",
        )?;
        send(
            &mut s,
            Event::Begin {
                run_id: "run".into(),
            },
        )?;
        settle(&mut s, seed)?;
        ensure(
            actions(&s, CheckCriteria).is_empty() && s.exit_code() == 0,
            "Markdown changed outcome",
        )?;
    }
    Ok(())
}
