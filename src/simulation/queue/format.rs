use super::{
    HEAVY, PROJECT, actions, add, answer, automatic, begin, change, drive, empty, ensure, fact,
    failed, log, select, send, settle, task, workflows,
};
use crate::app::{
    Answer, Catalog, Event, Fact, Map, Names, Outcome,
    Phase::*,
    Plan, Session, Turn,
    queue::Add,
    sources::{Documents, Inventory},
    specs,
};
use crate::message::Message;

pub(in crate::simulation) fn run(seed: u64) -> Result<Session, Message> {
    let c = &Catalog::read(PROJECT, &workflows())?;
    corpus(c)?;
    listing(c)?;
    local_dependencies()?;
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

fn reject(c: &Catalog, docs: &Documents, reason: &str) -> Result<(), Message> {
    let mut s = empty(c);
    let mut records = read(docs);
    let why = match s.select(c, &mut records, add(&[KEY])) {
        Ok(_) => return Err(format!("accepted {reason}").into()),
        Err(e) => e,
    };
    ensure(
        why.english().contains(KEY) && why.english().contains(reason) && s.history.is_empty(),
        &format!("expected {reason}: {}", why.english()),
    )?;
    let problem = records.items[KEY]
        .problem
        .as_deref()
        .ok_or("available without diagnosis")?;
    ensure(
        !why.english().contains("private-header-value")
            && !problem.contains("private-header-value"),
        "invalid header value leaked through add or available",
    )?;
    let shown = super::super::public(
        "available",
        records.summary("specs", s.plan.queue.as_ref().unwrap()),
    )?;
    let rows = shown["items"].as_array().unwrap();
    ensure(
        rows.iter()
            .any(|r| r["key"] == KEY && r["problem"] == problem)
            && rows
                .iter()
                .all(|r| r["path"].as_str().unwrap().starts_with("spec/actual/")),
        "the list offered an archived record or lost a live one",
    )?;
    if records.items.contains_key("010") && records.items["010"].problem.is_none() {
        let edit = s.select(c, &mut records, add(&["010"]))?.edit;
        change(&mut s, c, edit)?;
    }
    Ok(())
}

fn listing(c: &Catalog) -> Result<(), Message> {
    let mut docs = Documents::default();
    for (id, deps) in [
        ("001", ""),
        ("002", "'001'"),
        ("003", "'007'"),
        ("004", "'002'"),
        ("008", "'005'"),
    ] {
        docs.files.insert(
            format!("spec/actual/{id}-item.md"),
            task(deps, "", "private-body"),
        );
    }
    // 005 and 006 are only in the archive. The log of 009 was left behind.
    for (path, text) in [
        ("archive/005-item.md", task("", "", "")),
        ("archive/005-item-log.md", log("deferred")),
        ("archive/006-item.md", "# 006. Old".into()),
        ("archive/009-item.md", task("", "", "")),
        ("actual/009-item-log.md", log("completed")),
    ] {
        docs.files.insert(format!("spec/{path}"), text);
    }
    let mut s = empty(c);
    let view = |s: &Session, mut records: Inventory| {
        let q = s.plan.queue.as_ref().unwrap();
        records.diagnose(q, "specs", c, &c.config.sources["specs"].workflow)?;
        super::super::public("available", records.summary("specs", q))
    };
    let list = |s: &Session, docs: &Documents| view(s, read(docs));
    let shared = view(&s, super::inventory())?;
    ensure(
        shared["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["key"].as_str().unwrap(), r["problem"].is_string()))
            .eq([
                ("009a", false),
                ("010", false),
                ("012", false),
                ("031", true),
                ("032", true),
                ("033", true),
                ("034", true),
                ("035", true),
                ("036", true),
                ("abcd0001", false),
                ("abcd0002", false),
            ]),
        "the list offered an archived record or hid an error of a live one",
    )?;
    let before = list(&s, &docs)?;
    let items = before["items"].as_array().unwrap();
    ensure(
        before["provenance"] == "git:initial"
            && !before.to_string().contains("private-body")
            && items
                .iter()
                .map(|r| r["key"].as_str().unwrap())
                .eq(["001", "002", "003", "004", "008", "009"])
            && items.iter().all(|r| {
                r.get("source").is_none()
                    && r.get("provenance").is_none()
                    && r.get("jobId").is_none()
                    && r["changed"] == false
            })
            && items[1]["references"] == serde_json::json!(["001"])
            && items[3]["references"] == serde_json::json!(["002"])
            && items[2]["problem"] == "003 → 007: missing"
            && items[4]["problem"]
                == "008 → 005: spec/archive/005-item-log.md: expected state = \"completed\""
            && items[5]["problem"].is_string()
            && items[2]["revision"]
                == crate::app::receipt::digest(docs.files["spec/actual/003-item.md"].as_bytes()),
        "source listing lost a key, dependency, diagnosis or known revision",
    )?;
    for (key, why) in [
        ("005", "005-item-log.md: expected state"),
        ("006", "006-item.md: format"),
    ] {
        ensure(
            s.select(c, &mut read(&docs), add(&[key]))
                .is_err_and(|e| e.english().contains(why)),
            "an unlisted archived record lost its reason",
        )?;
    }
    let edit = s
        .select(
            c,
            &mut read(&docs),
            Add {
                with_deps: true,
                ..add(&["004"])
            },
        )?
        .edit;
    change(&mut s, c, edit)?;
    let assigned = list(&s, &docs)?;
    let rows = &assigned["items"];
    ensure(
        rows[0]["jobId"] == "J3"
            && rows[1]["jobId"] == "J2"
            && rows[3]["jobId"] == "J1"
            && rows[2] == items[2]
            && rows[0]["generation"] == 0
            && rows[0]["changed"] == false,
        "assignments disagree with dependency closure",
    )?;
    let mut deferred = docs.clone();
    let text = deferred.files.remove("spec/actual/004-item.md").unwrap();
    for (path, text) in [("004-item.md", text), ("004-item-log.md", log("deferred"))] {
        deferred.files.insert(format!("spec/archive/{path}"), text);
    }
    let row = &list(&s, &deferred)?["items"][3];
    ensure(
        row["key"] == "004"
            && row["jobId"] == "J1"
            && row["changed"] == false
            && row["problem"] == "spec/archive/004-item-log.md: expected state = \"completed\"",
        "an assigned record disappeared from the list with its archive",
    )?;
    docs.files
        .get_mut("spec/actual/001-item.md")
        .unwrap()
        .push('x');
    let modified = list(&s, &docs)?;
    let hash = modified["items"][0]["revision"].as_str().unwrap();
    ensure(
        modified["items"][1]["problem"]
            .as_str()
            .is_some_and(|reason| reason.contains("002 → 001") && !reason.contains(hash)),
        "dependent entry repeated the full revision",
    )?;
    docs.files.insert(
        "spec/actual/001-item.md".into(),
        task("'007'", "", "private"),
    );
    let changed = list(&s, &docs)?;
    let row = &changed["items"][0];
    ensure(
        row["problem"] == "001 → 007: missing"
            && row["changed"] == true
            && row["revision"].as_str().is_some_and(|r| r.len() == 64),
        "source problem hid a changed assignment",
    )?;
    for id in ["001", "003"] {
        docs.files
            .insert(format!("spec/actual/{id}-item-log.md"), "broken".into());
    }
    let damaged = list(&s, &docs)?;
    let rows = &damaged["items"];
    ensure(
        rows[0]["jobId"] == "J3"
            && rows[0].get("changed").is_none()
            && rows[2]["changed"] == false
            && [0, 2]
                .iter()
                .all(|&i| rows[i].get("revision").is_none() && rows[i]["problem"].is_string()),
        "damaged pairs exposed an invented revision or assignment change",
    )
}

fn corpus(c: &Catalog) -> Result<(), Message> {
    reject(
        c,
        &input(&task("'private-header-value'", "", "")),
        "depends[0]",
    )?;
    reject(
        c,
        &input(&task("", "1,'private-header-value'", "")),
        "ownerCriteria[1]",
    )?;
    for value in ["0", "-1", "1.3", "'1'", "true", "2,2", "{}"] {
        reject(c, &input(&task("", value, "")), "ownerCriteria")?;
    }
    for value in [
        "'01'",
        "'12345678'",
        "'010A'",
        "'012aa'",
        "'054-audit'",
        "'054-task1'",
        "'054-k7m2'",
        "'054-1abcd'",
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
    for text in ["# 010. Old\n## Dependencies\n- 009: no", "+++\nformat=1\n"] {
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
    let mut gap = input(EXPORT);
    gap.files.insert(
        "spec/archive/a7bc2de3-rows.md".into(),
        task("'009'", "", ""),
    );
    reject(c, &gap, "009")?;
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
    let mut records = read(&d);
    ensure(
        records.accepted.contains_key("010"),
        "log suffix determines kind",
    )?;
    ensure(
        empty(c).select(c, &mut records, add(&["010"])).is_err()
            && records.find("01").is_err()
            && records.find("010a")? == "010a",
        "archived exact ID or ambiguous prefix redirected to a live task",
    )?;

    let mut d = Documents::default();
    for (name, deps) in [
        ("053-audit-delivery", ""),
        ("054-k7m2x-storage", "'053'"),
        ("054-p9w3z-auth", ""),
        ("055-k7m2x-import", "'054-k7m2x'"),
    ] {
        d.files
            .insert(format!("spec/actual/{name}.md"), task(deps, "", ""));
    }
    let records = read(&d);
    let import = &records.items[records.find("055")?];
    ensure(
        records.find("054").is_err()
            && records.find("054-k")? == "054-k7m2x"
            && records.find("auth")? == "054-p9w3z"
            && records.find("audit-delivery")? == "053"
            && import.problem.is_none()
            && import.references == Names::from(["054-k7m2x".into()]),
        "series prefix, dependency or legacy title resolved to the wrong task",
    )
}

fn external(c: &Catalog, seed: u64) -> Result<(), Message> {
    let marker = "**n\u{f3}** | 1.\n[owner] <b>probe</b>";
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
    let edit = s.select(c, &mut read(&docs), add(&[KEY]))?.edit;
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
        "+++\nformat=1\nstate='completed'\n+++\nThe decision is clarified.",
    ] {
        docs.files.insert(report.clone(), body.into());
        specs::validate(spec, &docs, true, &required)?;
    }
    for bad in [AWAITING, "State — completed"] {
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
                .all(|a| !serde_json::to_string(a.action).unwrap().contains("probe")),
        "criteria or private answer leaked",
    )?;
    answer(&mut s, Answer::Approve)?;
    settle(&mut s, seed)?;
    ensure(s.exit_code() == 0, "approval missing")?;
    s.replay()
}

const READ: &str = "version=1\ninputs=['spec']\n[[nodes]]\nid='read'\nuses='read@1'\ninputs.path={from='input.spec'}";

fn local_dependencies() -> Result<(), Message> {
    let project = r#"version=2
execution.maxParallel=2
[sources.specs]
adapter="specs"
directory="spec/actual"
workflow="read"
inputs.spec={from="path"}
[operations.'read@1']
kind="external"
argv=["read"]
inputs.path={type="string",pattern="item"}
"#;
    let c = Catalog::read(project, &Map::from([("read".into(), READ.into())]))?;
    let mut s = Session::new(Plan::empty("/virtual".into(), None, &c));
    let scan = |docs: &Documents| specs::read("spec/actual", docs, &Names::new(), None);
    let source = "spec/actual/010-item.md";
    let mut docs = Documents::default();
    docs.files.insert(source.into(), task("", "", "original"));
    docs.files
        .insert("spec/actual/011-item.md".into(), task("'010'", "", ""));
    docs.files
        .insert("spec/actual/012-item.md".into(), task("", "", ""));
    let edit = s.select(&c, &mut scan(&docs), add(&["010"]))?.edit;
    change(&mut s, &c, edit)?;
    let q = s.plan.queue.as_ref().unwrap();
    let original = docs.files.remove(source).unwrap();

    // A dependency can use a compatible assignment even when its source
    // disappeared. The already saved generation must still finish first.
    let missing = s.select(&c, &mut scan(&docs), add(&["011"]))?.edit;

    for (path, why) in [
        (source, "mode"),
        ("spec/actual/010-item-new.md", "010-item-new.md"),
        ("spec/actual/010-other.md", "pattern"),
    ] {
        let mut changed = docs.clone();
        changed.files.insert(path.into(), original.clone());
        if path == source {
            changed.executable.insert(path.into());
        }
        let mut list = scan(&changed);
        let edit = s
            .select(
                &c,
                &mut list,
                Add {
                    all: true,
                    ..Default::default()
                },
            )?
            .edit;
        let shown = super::super::public("available", list.summary("specs", q))?;
        let next = s.plan.propose(&s.state, &c, edit)?;
        let jobs = &next.plan.queue.as_ref().unwrap().jobs;
        ensure(
            shown["items"][0]["changed"] == true
                && list
                    .excluded(q, "specs", "010")
                    .is_some_and(|p| p.english().contains(why))
                && shown["items"][1]["problem"]
                    .as_str()
                    .is_some_and(|p| p.contains(why))
                && jobs.len() == 2
                && jobs[1].source.as_ref().unwrap().key == "012",
            "changed material hid an independent record or replaced a dependency",
        )?;
        for key in ["010", "011"] {
            let attempt = s
                .select(&c, &mut scan(&changed), add(&[key]))
                .and_then(|selected| {
                    s.plan
                        .propose(&s.state, &c, selected.edit)
                        .map_err(Message::from)
                });
            ensure(
                attempt.is_err_and(|e| e.english().contains(why)),
                "missing assignment conflict",
            )?;
        }
    }
    change(&mut s, &c, missing)?;
    // A new path or executable bit changes the assigned document even when
    // its byte digest is identical. An existing consumer still pins the old one.
    for (path, why) in [(source, "mode"), ("spec/actual/010-item-new.md", "path")] {
        let mut changed = docs.clone();
        changed.files.insert(path.into(), original.clone());
        if path == source {
            changed.executable.insert(path.into());
        }
        let edit = s
            .select(
                &c,
                &mut scan(&changed),
                Add {
                    replace: true,
                    ..add(&["010"])
                },
            )?
            .edit;
        ensure(
            s.plan.propose(&s.state, &c, edit).is_err_and(|e| {
                let error = Message::from(e).english();
                error.contains("011") && error.contains("010") && error.contains(why)
            }),
            "replacement changed a pinned predecessor",
        )?;
    }
    send(
        &mut s,
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    ensure(
        s.plan.inputs["J1/spec"] == source
            && s.state.latest("J1/read").is_some()
            && s.state.latest("J2/read").is_none(),
        "missing file hid the pinned predecessor",
    )?;
    s.replay()
}

fn graph(seed: u64) -> Result<(), Message> {
    let config = format!(
        "{PROJECT}\n[operations.'read@1']\nkind='external'\nargv=['read']\ninputs.path={{type='string'}}"
    );
    let mut graphs = workflows();
    graphs.insert("read".into(), READ.into());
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
        listed.diagnose(partial.plan.queue.as_ref().unwrap(), "specs", &c, run)?;
        ensure(
            listed.items["012"].problem.is_some(),
            "available ignored incompatible assignment",
        )?;
        let all = partial
            .select(
                &c,
                &mut listed,
                Add {
                    all: true,
                    workflow: Some(run.into()),
                    ..Default::default()
                },
            )?
            .edit;
        let next = partial.plan.propose(&partial.state, &c, all)?;
        let q = next.plan.queue.as_ref().unwrap();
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
                &mut read(&docs),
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
    let edit = accepted.select(&c, &mut read(&pair), add(&["010"]))?.edit;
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
    let edit = s.select(&c, &mut read(&records), add_job(KEY))?.edit;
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
    let edit = s.select(&c, &mut read(&pair), add_job("010"))?.edit;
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

fn provenance(c: &Catalog, seed: u64) -> Result<(), Message> {
    let mut docs = input(&task("", "2", "[link](spec/actual/010-a.md)"));
    // Only a real program can satisfy the assigned path requirement.
    let mut graphs = workflows();
    graphs.insert(
        "batch".into(),
        HEAVY
            .replace("inputs = [\"spec\"]", "inputs = ['spec','items']")
            .replace("spec.author@1", "project.range-review@1")
            .replace("inputs.spec", "inputs.commit")
            .replace("maxRepairs = 1", "foreach={from='input.items',as='base'}"),
    );
    for (items, refusal) in [
        ("[]", Some("assigned spec path")),
        ("['one']", None),
        ("['one','two']", Some("unordered writers")),
    ] {
        let config = PROJECT.replace(
            "workflow = \"implement\"",
            &format!("workflow='batch'\ninputs.items={{value={items}}}"),
        );
        let cfg = Catalog::read(&config, &graphs)?;
        let mut s = empty(&cfg);
        let edit = s.select(&cfg, &mut read(&docs), add(&[KEY]))?.edit;
        let result = change(&mut s, &cfg, edit);
        if let Some(reason) = refusal {
            let error = result.expect_err("invalid writers").english();
            ensure(error.contains(reason), &error)?;
        } else {
            result?;
            let queue = s.plan.queue.as_ref().unwrap();
            ensure(
                queue.chains["J1"].writers == Names::from(["J1/impl/0".into()])
                    && !queue.routes.contains_key("J1/impl"),
                "expected one executable writer",
            )?;
        }
    }
    // Dynamic foreach is allowed in an ordinary Git job without delivery,
    // and rejected outside allowed positions in a delivery job.
    let dyn_config = format!(
        "{PROJECT}\n[operations.'find@1']\nkind='external'\nargv=['find']\noutputs.items={{type='array',items={{type='string'}}}}\n[operations.'work@1']\nkind='external'\nargv=['work']\ninputs.item={{type='string'}}\n[operations.'work-spec@1']\nkind='external'\nargv=['work']\ninputs.item={{type='string'}}\ninputs.spec={{type='string'}}\n[operations.'ship@1']\nkind='workflow'\nworkflow='git-delivery'\n"
    );
    let mut dyn_graphs = graphs.clone();
    dyn_graphs.insert(
        "dynamic".into(),
        "version=1\n[[nodes]]\nid='find'\nuses='find@1'\n[[nodes]]\nid='each'\nuses='work@1'\nforeach={from='find.items',as='item'}\n".into(),
    );
    dyn_graphs.insert(
        "dynamic-after".into(),
        "version=1\n[[nodes]]\nid='find'\nuses='find@1'\n[[nodes]]\nid='ship'\nuses='ship@1'\nafter=['find']\n[[nodes]]\nid='each'\nuses='work@1'\nforeach={from='find.items',as='item'}\nafter=['ship']\n".into(),
    );
    dyn_graphs.insert(
        "dynamic-spec".into(),
        "version=1\ninputs=['spec']\n[[nodes]]\nid='find'\nuses='find@1'\n[[nodes]]\nid='each'\nuses='work-spec@1'\nforeach={from='find.items',as='item'}\ninputs.spec={from='input.spec'}\n[[nodes]]\nid='ship'\nuses='ship@1'\nafter=['each']\n".into(),
    );
    let dyn_cfg = Catalog::read(&dyn_config, &dyn_graphs)?;
    let mut dyn_session = empty(&dyn_cfg);
    change(
        &mut dyn_session,
        &dyn_cfg,
        crate::app::Edit::Manual {
            workflow: "dynamic".into(),
            input: vec![],
            after: Names::new(),
        },
    )?;
    let dyn_routes = &dyn_session.plan.queue.as_ref().unwrap().routes["J1/each"];
    ensure(
        dyn_routes.contains(&GroupCheckout)
            && dyn_routes.contains(&PrepareGroup)
            && dyn_routes.contains(&GroupExecute)
            && dyn_routes.contains(&GroupRelease),
        &format!("unexpected dynamic Git routes: {dyn_routes:?}"),
    )?;
    let mut after_session = empty(&dyn_cfg);
    let after_err = change(
        &mut after_session,
        &dyn_cfg,
        crate::app::Edit::Manual {
            workflow: "dynamic-after".into(),
            input: vec![],
            after: Names::new(),
        },
    )
    .expect_err("expected refusal for dynamic foreach after snapshot")
    .english();
    ensure(after_err.contains("only allowed before"), &after_err)?;
    let mut spec_session = empty(&dyn_cfg);
    let spec_edit = spec_session
        .select(
            &dyn_cfg,
            &mut read(&docs),
            Add {
                workflow: Some("dynamic-spec".into()),
                ..add(&[KEY])
            },
        )?
        .edit;
    let spec_err = change(&mut spec_session, &dyn_cfg, spec_edit)
        .expect_err("expected refusal when only dynamic group reads assigned spec")
        .english();
    ensure(spec_err.contains("assigned spec path"), &spec_err)?;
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
        let edit = s.select(&cfg, &mut read(&docs), add(&[KEY]))?.edit;
        let err = change(&mut s, &cfg, edit).expect_err("untracked input");
        ensure(
            err.english().contains("assigned spec path") && s.history.is_empty(),
            &err.english(),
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

    let body = "## Dependencys\n- 010: sample\n## Acceptance criteria\n```\n[owner]\n+++\nstate='rejected'\n```\n## Open questions";
    for prose in ["新しい本文", body] {
        let text = task("'a7bc2de3'", "", prose).replace('\n', "\r\n");
        let mut records = read(&input(&text));
        let mut s = empty(c);
        let edit = s.select(c, &mut records, add(&[KEY]))?.edit;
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
