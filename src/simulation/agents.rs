use serde_json::{Value, json};

use crate::app::{
    Action, Answer, Catalog, Diagnostics, Event, Map, Outcome, Plan, ProgramStart, Session, Status,
    Turn, protocol,
};
use crate::message::Message;

const PROJECT: &str = include_str!("../../examples/article/autopilot.toml");
const REPORT: &str = include_str!("../../examples/article/workflows/report.toml");
pub(super) const RECHECK: &str =
    include_str!("../../examples/article/workflows/report-recheck.toml");
const SUBMISSION: &str = include_str!("../../examples/article/workflows/submission.toml");
pub(super) const AUTHOR: &str = "article/write";

macro_rules! require {
    ($test:expr) => {
        if !$test {
            return Err(format!("expected {}", stringify!($test)).into());
        }
    };
}

fn plan(slots: usize, limit: usize) -> Result<Plan, Message> {
    plan_with_retries(slots, limit, 1)
}

fn plan_with_retries(slots: usize, limit: usize, retries: usize) -> Result<Plan, Message> {
    configured(slots, limit, retries, "")
}

fn configured(slots: usize, limit: usize, retries: usize, author: &str) -> Result<Plan, Message> {
    report_plan(
        &PROJECT
            .replace(
                "[operations.\"project.compose@1\"]\nkind = \"agent\"\nagent = \"codex\"",
                r#"[agents.writer]
executor = "codex"
args = ["--writer"]
[agents.left]
executor = "codex"
args = ["--left"]
[operations."left@1"]
kind = "agent"
agent = "left"
model = "research"
effort = "medium"
instruction = "Collect notes."
inputs.topic = { type = "string" }
outputs.notes = { type = "string" }
[operations."project.compose@1"]
kind = "agent"
agent = "writer""#,
            )
            .replace(
                "maxParallel = 2",
                &format!(
                    "maxParallel = {slots}\nretry = {{ limit = {retries}{} }}",
                    if retries == 0 {
                        ""
                    } else {
                        ", on = ['unstarted']"
                    }
                ),
            )
            .replace(
                "[operations.\"project.collect@1\"]",
                "[operations.\"project.collect@1\"]\nmodel='research'\neffort='medium'",
            ),
        REPORT
            .replacen("project.collect@1", "left@1", 1)
            .replace("id = \"left\"", "id = \"left\"\neffort='high'")
            .replace("id = \"right\"", "id = \"right\"\nmodel='other'"),
        SUBMISSION.replace(
            "maxRepairs = 1",
            &format!(
                "{author}\nmaxRepairs = {limit}\ntimeout=\"1s\"\nmodel='writer'\neffort='deep'"
            ),
        ),
    )
}

pub(super) fn report() -> Result<Plan, Message> {
    report_plan(PROJECT, REPORT.into(), SUBMISSION.into())
}

pub(super) fn recheck_plan(graph: &str, bounds: &str, limit: usize) -> Result<Plan, Message> {
    report_plan(
        &PROJECT.replace("type = \"array\"", &format!("type = 'array'{bounds}")),
        graph.into(),
        SUBMISSION.replace("maxRepairs = 1", &format!("maxRepairs = {limit}")),
    )
}

fn report_plan(project: &str, report: String, submission: String) -> Result<Plan, Message> {
    Catalog::read(
        project,
        &Map::from([("report".into(), report), ("submission".into(), submission)]),
    )?
    .plan("/simulation".into(), "report", &[])
    .map_err(Message::from)
}

fn send(s: &mut Session, event: Event) -> Result<(), Message> {
    let mut db = super::Memory::snapshot(s);
    if matches!(
        event,
        Event::Answer { .. } | Event::Pause | Event::Stop | Event::Cancel
    ) {
        return s
            .apply(
                &mut db.journal(),
                "simulation",
                event,
                s.history.len() as u64,
            )
            .map_err(Message::from);
    }

    let mut runtime = super::Simulation {
        run_id: "simulation".into(),
        ..Default::default()
    };
    s.execute(&mut runtime, &mut db.journal(), "simulation", event)
        .map_err(Message::from)
}

fn restart(s: &mut Session) -> Result<(), Message> {
    s.replay()?;
    *s = Session::restore(s.initial.clone(), s.history.clone())?;
    Ok(())
}

fn resume(s: &mut Session) -> Result<(), Message> {
    send(s, Event::Resume)
}

fn action<'a>(s: &'a Session, id: &str) -> Result<&'a Action, Message> {
    s.state
        .latest(id)
        .filter(|a| s.state.running().any(|v| v == &a.attempt_id))
        .ok_or_else(|| format!("expected running {id}, got {:?}", s.state.statuses()).into())
}

fn respond(s: &mut Session, id: &str, outcome: Outcome) -> Result<Event, Message> {
    let event = finished(action(s, id)?, outcome);
    send(s, event.clone())?;
    Ok(event)
}

fn refused_turn(s: &mut Session, id: &str) -> Result<(), Message> {
    let a = action(s, id)?;
    let event = Event::Finished {
        attempt_id: a.attempt_id.clone(),
        outcome: Outcome::Failed {
            message: "private failure".into(),
        },
        diagnostics: Diagnostics {
            session: Some(
                a.session
                    .clone()
                    .unwrap_or_else(|| format!("session-{}", a.attempt_id)),
            ),
            stderr: "private stderr".into(),
            directory: Some("private directory".into()),
            ..super::answers::diagnostics(0, 1, "private stdout".into())
        },
    };
    send(s, event)
}

pub(super) fn finished(a: &Action, outcome: Outcome) -> Event {
    let mut diagnostics = super::stopped();

    if matches!(outcome, Outcome::Completed { .. } | Outcome::Blocked { .. }) {
        diagnostics.session = Some(
            a.session
                .clone()
                .unwrap_or_else(|| format!("session-{}", a.attempt_id)),
        );
    }
    if let Outcome::Completed { outputs, .. } = &outcome
        && outputs.contains_key("draft")
    {
        diagnostics
            .artifacts
            .insert("draft".into(), format!("content-{}", a.attempt_id));
    }

    Event::Finished {
        attempt_id: a.attempt_id.clone(),
        outcome,
        diagnostics,
    }
}

fn finish(s: &mut Session, id: &str, outputs: Value) -> Result<Event, Message> {
    respond(
        s,
        id,
        Outcome::Completed {
            message: format!("{id}\n\n**full**"),
            outputs: serde_json::from_value(outputs).map_err(|e| e.to_string())?,
        },
    )
}

fn decide(s: &mut Session, id: &str, answer: Answer) -> Result<Event, Message> {
    let request_id = s
        .state
        .requests()
        .values()
        .find(|q| q.node_id == id)
        .ok_or_else(|| format!("missing request {id}"))?
        .request_id
        .clone();
    let event = Event::Answer { request_id, answer };
    send(s, event.clone())?;
    Ok(event)
}

fn submission(slots: usize, limit: usize) -> Result<Session, Message> {
    start_submission(plan(slots, limit)?)
}

fn start_submission(plan: Plan) -> Result<Session, Message> {
    let slots = plan.execution.max_parallel;
    let mut s = Session::new(plan);
    send(
        &mut s,
        Event::Begin {
            run_id: "simulation".into(),
        },
    )?;
    require!(s.state.running().count() == slots);

    for id in ["left", "right"] {
        finish(&mut s, id, json!({"notes":"same"}))?;
    }
    let a = action(&s, AUTHOR)?;
    require!(a.inputs["left"].source == "left.notes" && a.inputs["right"].source == "right.notes");
    finish(&mut s, AUTHOR, json!({"draft":"article.txt"}))?;
    require!(s.state.running().count() == slots && s.plan.reviews[AUTHOR].groups[0].len() == 2);
    Ok(s)
}

fn review_logs() -> Result<(), Message> {
    use crate::app::activity::{Activity, Batch, Entry};
    use crate::app::events::Timeline;

    let mut s = submission(2, 1)?;
    let reject = || Outcome::Completed {
        outputs: Map::from([("accepted".into(), json!(false))]),
        message: "one issue".into(),
    };
    let mut stopped = Session::restore(s.plan.clone(), s.history.clone())?;
    send(&mut stopped, Event::Stop)?;
    respond(&mut stopped, "facts", reject())?;
    require!(stopped.state.unknown().contains_key("facts"));
    require!(
        stopped
            .logs("facts", 0, super::missing_output())?
            .into_iter()
            .map(|line| serde_json::json!(line))
            .collect::<Vec<_>>()
            .iter()
            .all(|row| row["status"] != "rejected")
    );

    respond(&mut s, "facts", reject())?;
    respond(&mut s, "review", reject())?;
    restart(&mut s)?;
    let before = s.report();
    let stream = || Timeline {
        run: "r",
        live: true,
        open: |_, a, _| {
            let count = match a.action.node_id.as_str() {
                "review" => 1,
                "facts" => 2,
                _ => 0,
            };
            let time = a.start;
            Ok(Box::new(move |_| Batch {
                entries: (0..count)
                    .map(|_| Entry {
                        time: Some(time),
                        activity: Activity::Message("one issue".into()),
                    })
                    .collect(),
                ..Default::default()
            }))
        },
    };
    for limit in [20, 1, 0] {
        let rows = s
            .logs("1", limit, stream())?
            .into_iter()
            .map(|line| serde_json::json!(line))
            .collect::<Vec<_>>();
        let messages: Vec<_> = rows.iter().filter(|v| v["kind"] == "message").collect();
        require!(messages.len() == limit.min(3));

        for id in ["1:facts:1", "1:review:1"] {
            let notice = rows
                .iter()
                .find(|v| v["attemptId"] == id && v["status"] == "rejected")
                .ok_or("missing rejected verdict")?;
            let visible = messages.iter().any(|m| m["attemptId"] == id);
            let line = notice["line"].as_str().unwrap();

            require!(
                notice["kind"] == "notice"
                    && line.contains("accepted=false")
                    && line.contains("draft v")
                    && line.contains("one issue") != visible
            );
        }
    }
    let rows = s
        .logs(
            "review",
            3,
            Timeline {
                run: "r",
                live: true,
                open: |_, _, _| {
                    Ok(Box::new(|_| Batch {
                        entries: [
                            Activity::Message("one issue".into()),
                            Activity::Message("one".into()),
                            Activity::Stdout("one issue".into()),
                        ]
                        .into_iter()
                        .map(|activity| Entry {
                            time: None,
                            activity,
                        })
                        .collect(),
                        ..Default::default()
                    }))
                },
            },
        )?
        .into_iter()
        .map(|line| serde_json::json!(line))
        .collect::<Vec<_>>();
    require!(
        rows.last().unwrap()["line"]
            .as_str()
            .unwrap()
            .contains("one issue")
    );
    let invisible = s
        .logs(
            "facts",
            1,
            Timeline {
                run: "r",
                live: false,
                open: |_, _, _| Ok(Box::new(|_| Batch::default())),
            },
        )?
        .into_iter()
        .map(|line| serde_json::json!(line))
        .collect::<Vec<_>>();
    require!(invisible.iter().any(|v| v["status"] == "rejected" && v["line"].as_str().unwrap().contains("one issue")));
    let detail =
        serde_json::json!(s.inspect_attempt(&s.attempt("1:facts:1")?, "r", false, s.time()));
    require!(
        detail["outcome"]["message"] == "one issue"
            && detail["problem"]["line"]
                .as_str()
                .unwrap()
                .contains("one issue")
    );
    require!(s.report() == before);
    let Turn::Repair { repair, .. } = &action(&s, AUTHOR)?.turn else {
        return Err("missing feedback".into());
    };
    require!(repair.len() == 2 && repair.iter().all(|f| f.message == "one issue"));
    Ok(())
}

fn paired(s: &mut Session, facts: bool, review: bool) -> Result<(), Message> {
    for (id, yes) in [("review", review), ("facts", facts)] {
        let a = action(s, id)?;
        require!(a.session.is_none() && a.inputs.len() == 1 && matches!(a.turn, Turn::Initial));
        finish(s, id, json!({"accepted":yes}))?;
    }
    Ok(())
}

fn issued_issues(s: &Session) -> Result<Value, Message> {
    let a = action(s, "recheck")?;
    require!(a.session.is_none() && matches!(a.turn, Turn::Initial));
    let request = json!(protocol::request("/simulation", "simulation", a));
    require!(request.get("repair").is_none() && request["inputs"]["subject"] == "article.txt");
    Ok(request["inputs"]["issues"].clone())
}

fn skipped_recheck() -> Result<(), Message> {
    let graph = RECHECK.replace(
        "id = \"export\"",
        "id='export'\nwhen={from='recheck.accepted',eq=true}",
    );
    // The article also depends on right.notes. Its check repeats article
    // work, but does not own the verdict on the draft.
    let graph = graph.replace("after = [\"recheck\"]", "after=['notes']")
        + "\n[[nodes]]\nid='notes'\nuses='notes@1'\ncheck=true\ninputs.subject={from='right.notes'}\nafter=['recheck']";
    let project = PROJECT.replace("type = \"array\"", "type='array',minItems=1")
        + "\n[operations.'notes@1']\nkind='agent'\nagent='codex'\ninstruction='Review notes'\ninputs.subject={type='string'}\noutputs.accepted={type='boolean'}";
    let mut s = start_submission(report_plan(&project, graph, SUBMISSION.into())?)?;
    paired(&mut s, true, true)?;
    restart(&mut s)?;
    require!(s.state.latest("recheck").is_none() && s.state.requests().is_empty());
    let inspect = super::public("inspect", s.inspect("recheck", "simulation", true)?)?;
    let review = &inspect["nodes"]["recheck"]["review"];
    let verdict = &review["verdicts"]["recheck"];
    let writer = json!(s.inspect(AUTHOR, "simulation", true)?);
    require!(writer["nodes"][AUTHOR]["review"]["author"] == AUTHOR);
    require!(
        verdict["accepted"] == "skipped"
            && verdict["status"]["status"] == "skipped"
            && verdict["status"]["reason"]
                .as_str()
                .is_some_and(|r| r.contains("issues"))
            && review["pending"] == json!([])
    );
    finish(&mut s, "notes", json!({"accepted":true}))?;
    decide(&mut s, "approve", Answer::Approve)?;
    resume(&mut s)?;
    require!(
        matches!(s.state.status("export"),Some(crate::app::Status::Failed{reason}) if reason.english().contains("recheck.accepted"))
            && s.state.latest("export").is_none()
    );
    Ok(())
}

fn recheck_rounds() -> Result<(), Message> {
    skipped_recheck()?;
    let mut s = start_submission(recheck_plan(RECHECK, ",maxItems=2", 3)?)?;
    let mut expected = Vec::new();
    for id in ["review", "facts"] {
        let subject = action(&s, id)?.inputs["subject"].clone();
        expected.push(json!({"nodeId":id,"attemptId":subject.attempt_id,"output":"draft","message":format!("{id}\n\n**full**")}));
        paired(&mut s, id != "facts", id != "review")?;
        require!(s.state.latest("recheck").is_none() && s.state.requests().is_empty());
        finish(&mut s, AUTHOR, json!({"draft":"article.txt"}))?;
    }
    for accepted in [false, true] {
        paired(&mut s, true, true)?;
        restart(&mut s)?;
        require!(
            issued_issues(&s)? == json!(expected)
                && s.step("approve").questions.is_empty()
                && s.state.latest("export").is_none()
        );
        let a = action(&s, "recheck")?;
        let detail = super::public(
            "inspect",
            s.inspect_attempt(&s.attempt(&a.attempt_id)?, "simulation", true, s.time()),
        )?;
        require!(
            detail["inputs"]["issues"]["value"] == json!(expected)
                && detail["when"] == json!({"nonEmpty":"issues","matched":true})
        );
        finish(&mut s, "recheck", json!({"accepted":accepted}))?;
        if !accepted {
            require!(
                matches!(&action(&s,AUTHOR)?.turn,Turn::Repair{repair,..} if repair.len()==1 && repair[0].node_id=="recheck")
            );
            finish(&mut s, AUTHOR, json!({"draft":"article.txt"}))?;
        }
    }
    require!(s.state.requests().len() == 1 && s.state.author_repairs(AUTHOR) == 3);

    let unconditional = RECHECK.replace("when = { nonEmpty = \"issues\" }", "");
    let mut s = start_submission(recheck_plan(&unconditional, ",maxItems=0", 1)?)?;
    paired(&mut s, true, true)?;
    require!(issued_issues(&s)? == json!([]));
    let mut s = start_submission(recheck_plan(RECHECK, ",maxItems=1", 1)?)?;
    paired(&mut s, false, false)?;
    finish(&mut s, AUTHOR, json!({"draft":"article.txt"}))?;
    paired(&mut s, true, true)?;
    require!(
        matches!(s.state.status("recheck"),Some(crate::app::Status::Failed{reason}) if reason.english().contains("maxItems"))
            && s.state.latest("recheck").is_none()
            && s.state.requests().is_empty()
    );
    Ok(())
}

const EARLY_PROJECT: &str = include_str!("../../scenarios/approval/autopilot.toml");
const EARLY: &str = include_str!("../../scenarios/approval/workflows/early.toml");

pub(super) fn early_dynamic_list_plan() -> Result<Plan, Message> {
    dynamic_approval(EARLY_PROJECT)?
        .plan("/simulation".into(), "early", &[])
        .map_err(Message::from)
}

fn dynamic_approval(base: &str) -> Result<Catalog, Message> {
    let project = format!(
        "{base}\ninputs.item = {{ type = 'string' }}\n[operations.'write-list@1']\nkind='external'\nargv=['/usr/bin/perl','approval.pl']\noutputs.text={{type='string'}}\noutputs.items={{type='array',items={{type='string'}}}}\n[operations.'collect@1']\nkind='external'\nargv=['collect']\ninputs.records={{type='array'}}"
    );
    let graph = EARLY
        .replace(
            "id = \"A\"\nuses = \"write@1\"",
            "id = \"A\"\nuses = \"write-list@1\"",
        )
        .replace(
            "id = \"P\"\nuses = \"approve@1\"\ninputs.subject = { from = \"A.text\" }",
            "id = \"P\"\nuses = \"approve@1\"\ninputs.subject = { from = \"A.items\" }",
        )
        .replace(
            "inputs.document = { from = \"P.subject\" }",
            "foreach = { from = \"P.subject\", as = \"item\" }\ninputs.document = { from = \"A.text\" }",
        )
        + "\n[[nodes]]\nid='F'\nuses='collect@1'\ninputs.records={from='E.out'}";
    Catalog::read(&project, &Map::from([("early".into(), graph)])).map_err(Message::from)
}

pub(super) fn early_list_plan() -> Result<Plan, Message> {
    let project = format!(
        "{EARLY_PROJECT}\ninputs.item = {{ type = 'string' }}\n[operations.'collect@1']\nkind='external'\nargv=['collect']\ninputs.records={{type='array'}}"
    );
    let graph = EARLY
        .replace("version = 1", "version = 1\ninputs=['items']")
        .replace(
            "inputs.document =",
            "foreach = { from = 'input.items', as = 'item' }\ninputs.document =",
        )
        + "\n[[nodes]]\nid='F'\nuses='collect@1'\ninputs.records={from='E.out'}";
    Catalog::read(&project, &Map::from([("early".into(), graph)]))?
        .plan(
            "/simulation".into(),
            "early",
            &[r#"items=["one","two"]"#.into()],
        )
        .map_err(Message::from)
}

pub(super) fn early_plan() -> Result<Plan, Message> {
    early_graph(EARLY_PROJECT, EARLY, Map::new())
}

fn early_graph(project: &str, entry: &str, mut workflows: Map<String>) -> Result<Plan, Message> {
    workflows.insert("early".into(), entry.into());
    Catalog::read(project, &workflows)?
        .plan("/simulation".into(), "early", &[])
        .map_err(Message::from)
}

fn early_start(plan: Plan, author: &str) -> Result<Session, Message> {
    let mut s = Session::new(plan);
    send(
        &mut s,
        Event::Begin {
            run_id: "simulation".into(),
        },
    )?;
    for id in [author, "I", "Z"] {
        finish(&mut s, id, json!({"text":"same"}))?;
    }
    finish(&mut s, "C", json!({"accepted":true}))?;
    action(&s, "D")?;
    Ok(s)
}

fn recheck_article(s: &mut Session, change: bool) -> Result<(), Message> {
    finish(s, "Z", json!({"text":"same"}))?;
    if change {
        finish(s, "C", json!({"accepted":false}))?;
        require!(s.step("P").questions.len() == 1);
        finish(s, "A", json!({"text":"same"}))?;
    }
    finish(s, "C", json!({"accepted":true}))?;
    finish(s, "D", json!({"accepted":true}))?;
    Ok(())
}

fn early_review(answer: Option<Answer>, change: bool) -> Result<(), Message> {
    let mut s = early_start(early_plan()?, "A")?;
    let before = s.state.material(&s.plan, "A.text")?;
    let q1 = s.step("P").questions[0].id.clone();
    let other = s.step("U").questions[0].id.clone();
    if let Some(a) = &answer {
        decide(&mut s, "P", a.clone())?;
    }
    let mut reader = s.clone();
    finish(&mut s, "D", json!({"accepted":false}))?;
    if answer.is_none() {
        let mut db = super::Memory::snapshot(&s);
        let stale = Event::Answer {
            request_id: q1.clone(),
            answer: Answer::Approve,
        };
        require!(
            matches!(
                reader.apply(&mut db.journal(), "simulation", stale, s.time()),
                Err(crate::app::Error::Stale)
            ) && reader.state == s.state
                && db.records == s.history
                && reader.show(&q1).is_none()
        );
    }
    restart(&mut s)?;
    require!(s.show(&q1).is_none() && s.state.material(&s.plan, "P.subject").is_err());
    require!(s.state.requests().len() == 1 && s.show(&other).is_some());
    let step = super::public("inspect", s.inspect("P", "simulation", true)?)?;
    require!(
        step["nodes"]["P"]["waits"]
            .as_array()
            .is_some_and(|v| v.iter().any(|w| w["nodeId"] == "C"))
    );
    recheck_article(&mut s, change)?;
    let current = s.state.material(&s.plan, "A.text")?;
    require!(before.value == current.value && (before == current) == !change);
    let inbox = super::public("inbox", s.inbox())?;
    restart(&mut s)?;
    require!(
        json!(s.inbox()) == inbox && s.show(&other).is_some() && s.state.latest("E").is_none()
    );
    let step = s.step("P");
    let [old, new] = step.questions.as_slice() else {
        return Err("expected two article questions".into());
    };
    require!(
        old.id == q1
            && old.id != new.id
            && old.resolution(&s).unwrap().1 == answer.as_ref()
            && new.closed.is_none()
    );
    for (q, subject) in [(old, before), (new, current.clone())] {
        let version = format!(
            "{}:{}:{}",
            subject.attempt_id.unwrap(),
            subject.source,
            subject.version
        );
        require!(q.approval.as_ref().unwrap().1 == version);
    }
    require!(
        s.replacement_question(&old.id)
            .is_some_and(|q| q.request_id == new.id)
    );
    let mut history = Vec::new();
    s.events(None, 0, Some(super::missing_output()), |event| {
        if let crate::app::events::Entry::Record(r) = &event
            && (r.questions.iter().flatten().any(|q| q.node_id == "P") || r.reason.is_some())
        {
            history.push(super::public("events", &event));
        }
        true
    });
    let history = history.into_iter().collect::<Result<Vec<_>, _>>()?;
    let outcomes: Vec<_> = history
        .iter()
        .flat_map(|r| r["questions"].as_array().into_iter().flatten())
        .filter(|q| q["nodeId"] == "P")
        .map(|q| &q["status"])
        .collect();
    require!(
        outcomes
            == [
                "opened",
                if answer.is_some() {
                    "answered"
                } else {
                    "withdrawn"
                },
                "opened"
            ]
    );
    if answer != Some(Answer::Reject) {
        let (index, why) = old.invalidated.as_ref().ok_or("missing return reason")?;
        require!(
            why.english().contains("D")
                && why.english().contains("Z")
                && history.iter().any(|r| r["cursor"] == index + 1
                    && !r["changes"]["P"].is_null()
                    && r["reason"].as_str().is_some_and(|v| v.contains(&q1)))
        );
    }
    let show = super::public("show", s.show(&new.id).ok_or("missing replacement")?)?;
    require!(show["inputs"]["subject"] == json!(current));
    decide(&mut s, "U", Answer::Approve)?;
    decide(&mut s, "P", Answer::Approve)?;
    send(&mut s, Event::Wake)?;
    require!(action(&s, "E")?.inputs["document"] == current);
    finish(&mut s, "E", json!({"out":"receipt"}))?;
    require!(s.exit_code() == 0 && s.state.author_repairs("A") == usize::from(change));
    Ok(())
}

fn before_question() -> Result<(), Message> {
    let graph = EARLY
        .replace("\"A\"", "\"article\"")
        .replace("A.text", "article.text");
    let mut s = Session::new(early_graph(EARLY_PROJECT, &graph, Map::new())?);
    send(
        &mut s,
        Event::Begin {
            run_id: "simulation".into(),
        },
    )?;
    for id in ["I", "article", "Z"] {
        finish(&mut s, id, json!({"text":"same"}))?;
    }
    finish(&mut s, "C", json!({"accepted":false}))?;
    require!(s.step("P").questions.is_empty());
    finish(&mut s, "article", json!({"text":"same"}))?;
    finish(&mut s, "C", json!({"accepted":true}))?;
    restart(&mut s)?;
    let view = super::public("inspect", s.inspect("P", "simulation", true)?)?;
    require!(view["nodes"]["P"]["review"]["author"] == "article");
    let editions = s.editions("P");
    let questions = s.step("P").questions;
    require!(
        editions.len() == 2
            && questions.len() == 1
            && questions[0].edition == Some(editions[1].version)
            && editions[0].version < editions[1].version
    );
    Ok(())
}

fn nested_review() -> Result<(), Message> {
    let extra = r#"
[operations."article@1"]
kind="workflow"
workflow="author"
[operations."sign@1"]
kind="workflow"
workflow="sign"
[operations."follow@1"]
kind="external"
argv=["follow"]
inputs.subject={type="string"}
inputs.issues={type="array"}
outputs.accepted={type="boolean"}
"#;
    let author = r#"version=1
outputs.text={from="write.text"}
[[nodes]]
id="write"
uses="write@1"
maxRepairs=1
"#;
    let sign = r#"version=1
inputs=["text"]
outputs.text={from="sign.subject"}
[[nodes]]
id="sign"
uses="approve@1"
inputs.subject={from="input.text"}
inputs.question={value="Publish article?"}
[[nodes]]
id="copy"
uses="publish@1"
inputs.document={from="input.text"}
after=["sign"]
"#;
    let graph = EARLY
        .replacen(
            "uses = \"write@1\"\nmaxRepairs = 1",
            "uses = \"article@1\"",
            1,
        )
        .replace(
            "id = \"P\"",
            r#"id="follow"
uses="follow@1"
check=true
inputs.subject={from="A.text"}
inputs.issues={rejections=["C"]}
when={nonEmpty="issues"}

[[nodes]]
id="P""#,
        )
        .replace("after = [\"C\"]", "after = [\"follow\"]")
        .replace("from = \"P.subject\"", "from = \"sign.text\"")
        + r#"
[[nodes]]
id="sign"
uses="sign@1"
inputs.text={from="P.subject"}
"#;
    let plan = early_graph(
        &format!("{EARLY_PROJECT}{extra}"),
        &graph,
        Map::from([
            ("author".into(), author.into()),
            ("sign".into(), sign.into()),
        ]),
    )?;
    let mut s = early_start(plan, "A/write")?;
    for id in ["U", "P"] {
        decide(&mut s, id, Answer::Approve)?;
    }
    send(&mut s, Event::Wake)?;
    let old = s.step("sign/sign").questions[0].id.clone();
    let independent = s.state.material(&s.plan, "U.subject")?;
    finish(&mut s, "D", json!({"accepted":false}))?;
    require!(s.show(&old).is_none() && s.state.requests().is_empty());
    require!(
        s.state.material(&s.plan, "U.subject")? == independent
            && s.state.latest("follow").is_none()
    );
    recheck_article(&mut s, false)?;
    decide(&mut s, "P", Answer::Approve)?;
    send(&mut s, Event::Wake)?;
    restart(&mut s)?;
    require!(s.step("sign/sign").questions.len() == 2 && s.step("U").questions.len() == 1);
    decide(&mut s, "sign/sign", Answer::Approve)?;
    send(&mut s, Event::Wake)?;
    finish(&mut s, "sign/copy", json!({"out":"copy"}))?;
    require!(action(&s, "E")?.inputs["document"] == s.state.material(&s.plan, "A/write.text")?);
    Ok(())
}

fn publication(late: bool) -> Result<(), Message> {
    let graph = format!(
        "{EARLY}{}",
        r#"
[[nodes]]
id="receipt"
uses="approve@1"
inputs.subject={from="E.out"}
inputs.question={value="Confirm receipt?"}
"#
    );
    let (plan, publish, receipt) = if late {
        (
            early_graph(EARLY_PROJECT, &graph, Map::new())?,
            "E",
            "receipt",
        )
    } else {
        let (outer, inner) = graph.split_once("id = \"E\"").unwrap();
        let outer = format!("{outer}id='X'\nuses='wrap@1'\ninputs.document={{from='P.subject'}}");
        let inner = format!("version=1\ninputs=['document']\n[[nodes]]\nid='E'{inner}")
            .replace("P.subject", "input.document");
        let project =
            format!("{EARLY_PROJECT}\n[operations.'wrap@1']\nkind='workflow'\nworkflow='wrap'");
        (
            early_graph(&project, &outer, Map::from([("wrap".into(), inner)]))?,
            "X/E",
            "X/receipt",
        )
    };
    let mut s = early_start(plan, "A")?;
    decide(&mut s, "P", Answer::Approve)?;
    send(&mut s, Event::Wake)?;
    let published = action(&s, publish)?.clone();
    if !late {
        finish(&mut s, publish, json!({"out":"done"}))?;
        decide(&mut s, receipt, Answer::Approve)?;
    }
    finish(&mut s, "D", json!({"accepted":false}))?;
    if late {
        finish(&mut s, publish, json!({"out":"done"}))?;
    }
    recheck_article(&mut s, true)?;
    if late {
        decide(&mut s, receipt, Answer::Approve)?;
    }
    restart(&mut s)?;
    require!(
        s.state
            .material(&s.plan, &format!("{receipt}.subject"))?
            .attempt_id
            == Some(published.attempt_id)
    );
    require!(s.state.material(&s.plan, "A.text")? != published.inputs["document"]);
    for id in ["U", "P"] {
        decide(&mut s, id, Answer::Approve)?;
    }
    send(&mut s, Event::Wake)?;
    require!(s.exit_code() == 0 && s.step(publish).attempts.len() == 1);
    Ok(())
}

fn interrupted_dialogue(change: bool, outcome: Outcome) -> Result<(), Message> {
    let project = EARLY_PROJECT.replace(
        "[operations.\"publish@1\"]\nkind = \"external\"\nargv = [\"/usr/bin/perl\", \"approval.pl\"]",
        "[agents.codex]\nexecutor='codex'\n[operations.'publish@1']\nkind='agent'\nagent='codex'\ninstruction='publish'",
    );
    let mut s = early_start(early_graph(&project, EARLY, Map::new())?, "A")?;
    decide(&mut s, "P", Answer::Approve)?;
    send(&mut s, Event::Wake)?;
    respond(
        &mut s,
        "E",
        Outcome::Blocked {
            message: "page?".into(),
        },
    )?;
    decide(&mut s, "E", Answer::Text("stale reply".into()))?;
    send(&mut s, Event::Wake)?;
    require!(action(&s, "E")?.session.is_some());
    finish(&mut s, "D", json!({"accepted":false}))?;
    let failed = matches!(outcome, Outcome::Failed { .. });
    respond(&mut s, "E", outcome)?;
    if failed {
        resume(&mut s)?;
        decide(&mut s, "E", Answer::Approve)?;
    }
    recheck_article(&mut s, change)?;
    decide(&mut s, "P", Answer::Approve)?;
    send(&mut s, Event::Wake)?;
    restart(&mut s)?;
    require!(s.step("E").attempts.len() == 2);
    let executed = s.step("E").attempts[1].action.attempt_id.clone();
    if change {
        require!(s.state.dialogue_stop("E").is_some());
        // The permission to repeat went away with the reply. It must not
        // hold the job after its question has been closed for good.
        send(&mut s, Event::Pause)?;
        require!(s.state.removable(&s.plan.job_id));
    } else {
        let mut other = s.clone();
        let switch = super::switch_to(&other, "E", "claude");
        other.apply(
            &mut super::Memory::snapshot(&other).journal(),
            "simulation",
            switch,
            other.time(),
        )?;
        decide(&mut other, "E", Answer::Text("current reply".into()))?;
        send(&mut other, Event::Wake)?;
        let transferred = action(&other, "E")?;
        require!(
            transferred.session.is_none()
                && !json!(transferred.recovery)
                    .to_string()
                    .contains("stale reply")
                && json!(transferred.recovery)
                    .to_string()
                    .contains("current reply")
        );
        decide(&mut s, "E", Answer::Text("new reply".into()))?;
        send(&mut s, Event::Wake)?;
        let a = action(&s, "E")?;
        require!(
            !json!(a).to_string().contains("stale reply")
                && matches!(&a.turn,Turn::Answer{answer,..} if answer=="new reply")
        );
        // A fresh session learns that the program has already run once.
        require!(json!(a.recovery).to_string().contains(&executed));
    }
    Ok(())
}

fn dialogue(late: bool, change: bool, answered: bool) -> Result<(), Message> {
    let graph = if late && change {
        EARLY.replace(
            "inputs.document = { from = \"P.subject\" }",
            "inputs.document={from='A.text'}\nwhen={from='P.subject',eq='same'}",
        )
    } else {
        EARLY.to_owned()
    };
    let plan = early_graph(
        &format!("{EARLY_PROJECT}\n[resources]\nwriter=1"),
        &graph
            .replace("id = \"Z\"", "id = \"Z\"\nresources=['writer']")
            .replace("id = \"E\"", "id = \"E\"\nresources=['writer']"),
        Map::new(),
    )?;
    let mut s = early_start(plan, "A")?;
    for id in ["U", "P"] {
        decide(&mut s, id, Answer::Approve)?;
    }
    send(&mut s, Event::Wake)?;
    let original = action(&s, "E")?.clone();
    let blocked = Outcome::Blocked {
        message: "Which page?".into(),
    };
    if !late {
        respond(&mut s, "E", blocked.clone())?;
        if answered {
            decide(&mut s, "E", Answer::Text("old".into()))?;
            // The undelivered reply holds the only resource needed for Z's repair.
            let mut db = super::Memory::snapshot(&s);
            s.apply(&mut db.journal(), "simulation", Event::Wake, s.time())?;
            require!(s.state.reservation().is_some_and(|a| a.node_id == "E"));
        }
    }
    finish(&mut s, "D", json!({"accepted":false}))?;
    if late {
        respond(&mut s, "E", blocked.clone())?;
    }
    action(&s, "Z")?;
    restart(&mut s)?;
    require!(
        s.state.requests().is_empty()
            && s.state.receipt(&original.attempt_id).unwrap().0 == &blocked
    );
    require!(s.step("E").questions.len() == usize::from(!late));
    recheck_article(&mut s, change)?;
    decide(&mut s, "P", Answer::Approve)?;
    send(&mut s, Event::Wake)?;
    restart(&mut s)?;
    if change {
        resume(&mut s)?;
        let Some(crate::app::Status::Blocked { reason }) = s.state.status("E") else {
            return Err("expected changed dialogue block".into());
        };
        require!(
            ["1:E:1", "1:A:1", "1:A:2", "Check"]
                .iter()
                .all(|v| reason.english().contains(v))
        );
        require!(s.state.requests().is_empty() && s.step("E").attempts.len() == 1);
    } else {
        let questions = s.step("E").questions;
        require!(
            questions.len() == 1 + usize::from(!late)
                && questions.last().unwrap().attempt.as_ref() == Some(&original.attempt_id)
        );
        require!(s.state.requests().values().any(|q| q.node_id == "E"
            && q.message.english() == "Which page?"
            && q.inputs == original.inputs));
        decide(&mut s, "E", Answer::Text("fresh".into()))?;
        send(&mut s, Event::Wake)?;
        require!(matches!(&action(&s,"E")?.turn, Turn::Answer{answer,..} if answer=="fresh"));
    }
    Ok(())
}

pub(super) fn reviews(seed: u64) -> Result<Session, Message> {
    if seed == 42 {
        early_review(None, true)?;
        early_review(None, false)?;
        early_review(Some(Answer::Approve), true)?;
        early_review(Some(Answer::Reject), false)?;
        before_question()?;
        nested_review()?;
        publication(false)?;
        interrupted_dialogue(
            true,
            Outcome::Failed {
                message: "failed".into(),
            },
        )?;
        publication(true)?;
        for change in [false, true] {
            interrupted_dialogue(
                change,
                Outcome::Lost {
                    message: "lost".into(),
                },
            )?;
            dialogue(false, change, false)?;
            dialogue(true, change, false)?;
        }
        dialogue(false, false, true)?;
        recheck_rounds()?;
    }
    review_logs()?;
    let slots = if seed & 8 == 0 { 2 } else { 1 };
    let mut s = if seed == 42 {
        start_submission(configured(
            slots,
            1,
            1,
            "retry={limit=1,delay='1s',on=['invalidResponse']}",
        )?)?
    } else {
        submission(slots, 1)?
    };
    let order = if slots == 2 && seed & 4 != 0 {
        ["review", "facts"]
    } else {
        ["facts", "review"]
    };
    let yes = |id: &str| seed & (if id == "facts" { 1 } else { 2 }) == 0;
    let old = action(&s, order[0])?.inputs["subject"].clone();

    let late = finish(&mut s, order[0], json!({"accepted":yes(order[0])}))?;
    require!(s.state.requests().is_empty() && s.state.running().count() == 1);
    require!(action(&s, order[1])?.inputs["subject"] == old);
    let why = serde_json::json!(s.inspect(AUTHOR, "simulation", true)?);
    require!(why["nodes"][AUTHOR]["review"]["verdicts"][order[1]]["accepted"] == "pending");
    let view = &why["nodes"][AUTHOR]["review"];
    let output = &view["submission"]["outputs"]["draft"];
    require!(
        why["result"]["outputs"]["draft"] == json!(old)
            && output["version"] == old.version
            && output.get("value").is_none()
            && view["verdicts"][order[0]]["status"]["outputs"]["accepted"]
                .get("value")
                .is_none()
    );
    require!(
        view["pending"] == json!([order[1]])
            && view["author"] == AUTHOR
            && view["remaining"] == 1
            && view["verdicts"][order[0]]["version"] == old.version
            && serde_json::json!(s.summary("simulation", true, s.time()))["progress"]["kind"]
                == "running"
    );
    finish(&mut s, order[1], json!({"accepted":yes(order[1])}))?;

    let mut accepted = old;
    if seed & 3 != 0 {
        require!(
            !s.closed() && matches!(s.state.status("article"), Some(crate::app::Status::Active))
        );
        let a = action(&s, AUTHOR)?;
        require!(a.session.as_deref() == Some("session-1:article/write:1"));
        let writer = json!(a.assignment.operation);
        require!(writer["model"] == "writer" && writer["effort"] == "deep");
        check_assignment(&s, a, "--writer")?;
        let Turn::Repair {
            previous_outputs,
            repair,
        } = &a.turn
        else {
            return Err("expected repair".into());
        };
        require!(previous_outputs["draft"] == accepted);
        let view = json!(s.inspect(AUTHOR, "simulation", true)?);
        let node = &view["nodes"][AUTHOR];
        let draft = &node["review"]["repair"]["previousOutputs"]["draft"];
        require!(
            draft == &node["currentTurn"]["previousOutputs"]["draft"]
                && draft.get("value").is_none()
                && draft["version"] == accepted.version
                && draft["artifact"] == json!(accepted.artifact)
        );
        let names: Vec<_> = ["facts", "review"]
            .into_iter()
            .filter(|k| !yes(k))
            .collect();
        require!(repair.len() == names.len());

        for (item, id) in repair.iter().zip(names) {
            require!(
                item.node_id == id
                    && item.message == format!("{id}\n\n**full**")
                    && item.output == "draft"
            );
        }
        require!(s.state.requests().is_empty() && s.state.running().count() == 1);

        let prior = a.clone();
        if seed == 42 {
            let mut event = finished(&prior, super::queue::failed());
            if let Event::Finished { diagnostics, .. } = &mut event {
                *diagnostics = Diagnostics {
                    session: prior.session.clone(),
                    agent_fact: Some(crate::app::AgentFact::InvalidResponse),
                    ..super::answers::diagnostics(0, 0, String::new())
                };
            }
            send(&mut s, event)?;
            require!(s.state.retries()[AUTHOR] == 1);
        } else {
            refused_turn(&mut s, AUTHOR)?;
            let retry = s.retry_proposal("simulation", AUTHOR)?;
            send(&mut s, retry.event(0))?;
        }
        let next = action(&s, AUTHOR)?;
        require!(
            next.assignment == prior.assignment
                && next.turn == prior.turn
                && next.session == prior.session
                && next.inputs == prior.inputs
                && next.retry.is_some()
                && s.state.author_repairs(AUTHOR) == 1
        );
        finish(&mut s, AUTHOR, json!({"draft":"article.txt"}))?;
        require!(send(&mut s, late).is_err());
        let new = action(&s, "facts")?.inputs["subject"].clone();
        require!(new.artifact != accepted.artifact && new.version > accepted.version);
        let view =
            &serde_json::json!(s.inspect("facts", "simulation", true)?)["nodes"]["facts"]["review"];
        require!(
            view["remaining"] == 0
                && view["current"] == true
                && ["facts", "review"]
                    .iter()
                    .all(|check| view["verdicts"][check]["accepted"] == "pending"
                        && view["verdicts"][check]["version"] == new.version)
        );
        accepted = new;

        for check in ["facts", "review"] {
            require!(action(&s, check)?.session.is_none() && s.state.requests().is_empty());
            finish(&mut s, check, json!({"accepted":true}))?;
        }
    }

    require!(s.state.requests().len() == 1 && s.state.finished());
    restart(&mut s)?;
    let question = s.state.requests().values().next().unwrap();
    require!(
        question.message.english() == "Allow this version to be exported?"
            && question.inputs["subject"] == accepted
    );
    let details = serde_json::json!(s.inspect("approve", "r", true)?);
    require!(
        details["nodes"]["approve"]["attemptIds"] == json!([]) && details["nextRead"][0] == "show"
    );
    let submitted = json!(s.inspect(AUTHOR, "r", true)?);
    require!(submitted["nextRead"] == details["nextRead"]);
    let approval = s.step("approve");
    require!(
        approval.preferred().is_none()
            && approval.questions.len() == 1
            && approval.questions[0]
                .approval
                .as_ref()
                .is_some_and(|(_, revision)| revision.ends_with(&format!(":{}", accepted.version)))
    );
    let mut withdrawn = Session::restore(s.plan.clone(), s.history.clone())?;
    send(&mut withdrawn, Event::Cancel)?;
    require!(matches!(
        withdrawn.step("approve").questions[0].resolution(&withdrawn),
        Some((_, None))
    ));

    require!(decide(&mut s, "approve", Answer::Text("yes".into())).is_err());
    let rejection = decide(&mut s, "approve", Answer::Reject)?;
    require!(s.state.finished() && s.state.requests().is_empty());
    resume(&mut s)?;
    if let Event::Answer { request_id, .. } = rejection {
        require!(
            send(
                &mut s,
                Event::Answer {
                    request_id,
                    answer: Answer::Approve
                }
            )
            .is_err()
        );
    }

    decide(&mut s, "approve", Answer::Approve)?;
    resume(&mut s)?;
    let details = serde_json::json!(s.inspect("approve", "r", true)?);
    require!(
        details["nodes"]["approve"]["attemptIds"] == json!([])
            && details["nextRead"][0] == "wait"
            && details["nodes"]["approve"]["requestId"].is_null()
    );
    let approval = s.step("approve");
    require!(
        approval.attempts.is_empty()
            && approval.questions.len() == 2
            && matches!(
                approval.questions[0].resolution(&s),
                Some((_, Some(Answer::Reject)))
            )
            && matches!(
                approval.questions[1].resolution(&s),
                Some((_, Some(Answer::Approve)))
            )
    );
    require!(action(&s, "export")?.inputs["document"] == accepted);
    finish(&mut s, "export", json!({}))?;
    require!(
        s.exit_code() == 0 && s.state.attempts()["left"] == 1 && s.state.attempts()["right"] == 1
    );
    Ok(s)
}

fn check_assignment(s: &Session, action: &Action, arg: &str) -> Result<(), Message> {
    let original = &s.step(&action.node_id).attempts[0]
        .action
        .assignment
        .operation;
    let issued = json!(action.assignment.operation);
    let attempt = s.attempt(&action.attempt_id)?;
    let detail = json!(s.inspect_attempt(&attempt, "simulation", true, s.time()));
    require!(issued["args"] == json!([arg]));
    require!(issued == json!(original) && detail["executor"] == issued);
    Ok(())
}

fn check_cause(s: &Session, id: &str, expected: &str) -> Result<(), Message> {
    let key = &action(s, id)?.attempt_id;
    let detail = serde_json::json!(s.inspect_attempt(&s.attempt(key)?, "r", true, s.time()));

    require!(detail["reason"].as_str().unwrap().contains(expected));
    Ok(())
}

pub(super) fn blocked() -> Result<Session, Message> {
    let mut s = Session::new(plan(2, 1)?);
    let before = super::public("inspect", s.inspect("left", "simulation", false)?)?;
    let left = &before["nodes"]["left"];
    require!(before["result"] == json!({"status":"waiting"}) && before["result"] == left["state"]);
    let planned = json!(s.inspect(AUTHOR, "simulation", false)?);
    require!(planned["nodes"][AUTHOR]["review"]["verdicts"]["facts"]["accepted"] == "pending");
    require!(left["planned"]["model"] == "research" && left["planned"]["effort"] == "high");
    require!(left["executor"]["model"] == "research" && left["executor"]["effort"] == "high");
    send(
        &mut s,
        Event::Begin {
            run_id: "simulation".into(),
        },
    )?;
    let right = json!(action(&s, "right")?.assignment.operation);
    require!(right["model"] == "other" && right["effort"] == "medium");
    require!(right.get("args").is_none() && left["planned"]["args"] == json!(["--left"]));
    require!(json!(action(&s, "left")?.assignment.operation) == left["executor"]);
    let text = "Yes.\n\n2. later.\n";
    let blocked = || Outcome::Blocked {
        message: "1. Format?\n\n2. Style?".into(),
    };
    respond(&mut s, "left", blocked())?;
    send(&mut s, Event::Pause)?;
    let response = decide(&mut s, "left", Answer::Text(text.into()))?;
    let cursor = s.history.len();
    send(&mut s, response)?;
    require!(s.history.len() == cursor);

    finish(&mut s, "right", json!({"notes":"independent"}))?;
    require!(s.state.finished() && s.exit_code() == 3);
    restart(&mut s)?;
    resume(&mut s)?;
    check_cause(&s, "left", "answer to a question")?;
    let a = action(&s, "left")?;
    require!(a.session.as_deref() == Some("session-1:left:1") && s.state.attempts()["right"] == 1);
    require!(json!(a.assignment.operation) == left["executor"]);
    check_assignment(&s, a, "--left")?;
    let raw: Value = serde_json::to_value(protocol::request(&s.plan.workspace, "run", a).unwrap())
        .map_err(|e| e.to_string())?;
    require!(
        raw["answer"] == text && raw["requestId"] == "Q1-simulation" && raw.get("repair").is_none()
    );
    respond(&mut s, "left", blocked())?;
    require!(
        send(
            &mut s,
            Event::Answer {
                request_id: "Q1-simulation".into(),
                answer: Answer::Text("other".into())
            }
        )
        .is_err()
    );

    decide(&mut s, "left", Answer::Text("2. plain".into()))?;
    resume(&mut s)?;
    let attempt_id = action(&s, "left")?.attempt_id.clone();
    let lost = Outcome::Lost {
        message: "session lost".into(),
    };
    let mut effect = s.clone();
    send(
        &mut effect,
        Event::Finished {
            attempt_id: attempt_id.clone(),
            outcome: lost.clone(),
            diagnostics: Diagnostics {
                irreversible_effect: true,
                ..super::stopped()
            },
        },
    )?;
    require!(
        effect.state.attempts()["left"] == 3
            && matches!(effect.state.status("left"), Some(Status::Failed { .. }))
            && effect.retry_proposal("simulation", "left").is_err()
    );
    send(
        &mut s,
        Event::Finished {
            attempt_id,
            outcome: lost,
            diagnostics: Diagnostics {
                stderr: "hidden-recovery".into(),
                ..super::stopped()
            },
        },
    )?;
    check_cause(&s, "left", "session recovery")?;
    let restored = action(&s, "left")?;
    let attempt = s.attempt(&restored.attempt_id)?;
    let view = super::public(
        "inspect",
        s.inspect_attempt(&attempt, "run", true, s.time()),
    )?;
    require!(
        view["executor"] == left["executor"]
            && json!(restored.assignment.operation) == left["executor"]
    );
    require!(
        restored.session.is_none()
            && !restored.recovery.is_empty()
            && view["requestedSession"].is_null()
            && view["requestedOutputs"] == json!(restored.assignment.outputs)
            && view["site"] == json!(attempt.site)
            && view["recovery"].to_string().contains("2. plain")
    );
    require!(
        json!(restored.recovery)
            .to_string()
            .contains("hidden-recovery")
    );
    let after = json!(s.inspect("left", "r", true)?);
    require!(after["nodes"]["left"]["executor"] == left["executor"]);
    require!(!after.to_string().contains("hidden-recovery"));
    finish(&mut s, "left", json!({"notes":"done"}))?;
    require!(action(&s, AUTHOR)?.inputs["right"].value == "independent");
    finish(&mut s, AUTHOR, json!({"draft":"report.md"}))?;
    for check in ["facts", "review"] {
        finish(&mut s, check, json!({"accepted":true}))?;
    }
    decide(&mut s, "approve", Answer::Approve)?;
    resume(&mut s)?;
    finish(&mut s, "export", json!({}))?;
    require!(
        s.wait("r", false, true, 0, None)
            .map(|(code, data)| (code, serde_json::json!(data)))
            .is_some_and(|(code, _)| code == 0)
    );
    Ok(s)
}

pub(super) fn temporary() -> Outcome {
    Outcome::Unstarted {
        message: "temporary launch failure".into(),
        temporary: true,
    }
}

// Attempt numbers follow the recorded Start actions. Admission and spending
// a retry are separate observations, including after driver recovery.
fn check_turn(
    s: &Session,
    node: &str,
    issued: usize,
    admitted: &[usize],
    retries: usize,
) -> Result<(), Message> {
    let attempts = s.step(node).attempts;
    let ids: Vec<_> = attempts.iter().map(|a| &a.action.attempt_id).collect();
    let actual: Vec<_> = s
        .history
        .iter()
        .filter_map(|r| match &r.event {
            Event::Admit { attempt_id, .. } => {
                ids.iter().position(|id| *id == attempt_id).map(|i| i + 1)
            }
            _ => None,
        })
        .collect();
    let spent = s.state.retries().get(node).copied().unwrap_or_default();
    if ids.len() != issued
        || actual != admitted
        || spent != retries
        || attempts.iter().enumerate().any(|(i, a)| {
            ids[..i].contains(&ids[i])
                || a.action.inputs != attempts[0].action.inputs
                || a.action.turn != attempts[0].action.turn
        })
    {
        return Err(format!(
            "INV-021: {node} retry limit {}, expected {issued} distinct assignments for the same turn and inputs, admissions {admitted:?}, retries {retries}, got {ids:?}, admissions {actual:?}, retries {spent}",
            s.plan.execution.retry.as_ref().unwrap().limit
        ).into());
    }
    Ok(())
}

fn no_launch(s: &Session, id: &str) -> Result<(), Message> {
    use crate::app::{Intent, ProgramStart};
    let releases = s
        .history
        .iter()
        .filter(|r| {
            matches!(&r.event,
                Event::Reconciled {attempt_id, outcome: Outcome::Unstarted {..}, diagnostics}
                if attempt_id == id && diagnostics.program_start == Some(ProgramStart::NotStarted)
            )
        })
        .count();
    let stopped = s
        .history
        .iter()
        .flat_map(|r| &r.actions)
        .any(|intent| matches!(intent, Intent::Stop {attempt_id} if attempt_id == id));
    if releases != 1
        || stopped
        || s.state.pending(id)
        || s.state.running().any(|a| a == id)
        || !matches!(s.state.receipt(id), Some((Outcome::Unstarted {..}, d)) if d.program_start == Some(ProgramStart::NotStarted))
    {
        return Err(format!(
            "INV-021: expected one release of unadmitted {id} without Stop, got {releases} releases, stop {stopped}, receipt {:?}",
            s.state.receipt(id)
        ).into());
    }
    Ok(())
}

fn launch_limits() -> Result<(), Message> {
    for (limit, failure) in [
        (0, temporary()),
        (
            1,
            Outcome::Unstarted {
                message: "permanent launch failure".into(),
                temporary: false,
            },
        ),
    ] {
        let mut s = Session::new(plan_with_retries(2, 1, limit)?);
        send(
            &mut s,
            Event::Begin {
                run_id: "simulation".into(),
            },
        )?;
        respond(&mut s, "left", failure)?;
        check_turn(&s, "left", 1, &[1], 0)?;
        require!(matches!(
            s.state.status("left"),
            Some(crate::app::Status::Failed { .. })
        ));
        restart(&mut s)?;
        resume(&mut s)?;
        check_turn(&s, "left", 1, &[1], 0)?;
    }
    Ok(())
}

fn admission() -> Result<(), Message> {
    use super::{BeforeAdmission, Memory, Simulation, Storage};
    use crate::app::{Error, Status};

    let id = "simulation";
    let begin = Event::Begin { run_id: id.into() };
    for race in [
        BeforeAdmission::Pause,
        BeforeAdmission::Stop,
        BeforeAdmission::Failure,
    ] {
        let mut s = Session::new(plan(2, 1)?);
        let mut db = Memory::snapshot(&s);
        let mut runtime = Simulation::default();
        let paused = matches!(race, BeforeAdmission::Pause);
        let failed = matches!(race, BeforeAdmission::Failure);
        db.before_admission = Some(race);

        let result = s.execute(&mut runtime, &mut db.journal(), id, begin.clone());
        if failed {
            require!(matches!(result, Err(Error::Storage(_))));
        } else {
            result?;
        }

        if !runtime.submitted.is_empty()
            || db.conflicts != usize::from(!failed)
            || db.before_admission.is_some()
            || s.history != db.records
            || !matches!(
                (failed, paused, db.records.get(1).map(|r| &r.event)),
                (true, _, None)
                    | (false, true, Some(Event::Pause))
                    | (false, false, Some(Event::Stop))
            )
        {
            return Err(format!(
                "INV-025: expected no submission on lost Admit (pause={paused}, storage failure={failed}), got {:?}",
                runtime.submitted
            ).into());
        }
        super::clients::continuation(&db, id, s, Event::Resume)?;
        let mut restored = db.read(id)?;
        let first = restored.state.latest("left").unwrap().attempt_id.clone();
        if failed {
            let pending = serde_json::json!(restored.summary(id, true, 60_000));
            require!(pending["executors"][0]["durationMs"] == 0);
        }
        require!(restored.state.unknown().is_empty());
        for node in ["left", "right"] {
            check_turn(&restored, node, 1, &[], 0)?;
            let original = &restored.state.latest(node).unwrap().attempt_id;
            if paused || failed {
                require!(
                    restored.state.pending(original) && restored.state.receipt(original).is_none()
                );
            } else {
                no_launch(&restored, original)?;
            }
        }

        restored.execute(&mut runtime, &mut db.journal(), id, Event::Resume)?;
        for node in ["left", "right"] {
            if paused {
                check_turn(&restored, node, 1, &[1], 0)?;
            } else {
                check_turn(&restored, node, 2, &[2], 0)?;
                no_launch(
                    &restored,
                    &restored.step(node).attempts[0].action.attempt_id,
                )?;
            }
        }
        require!(runtime.submitted.len() == 2);
        require!(runtime.submitted.contains(&first) == paused);
        restored.replay()?;
    }

    let mut during = Simulation::default();
    let mut session = Session::new(plan(2, 1)?);
    let mut store = Memory::snapshot(&session);
    store.before_admission = Some(BeforeAdmission::Interrupt(during.signal.clone()));
    session.execute(&mut during, &mut store.journal(), id, begin.clone())?;
    require!(during.submitted.is_empty() && session.state.finished() && session.state.paused());
    require!(
        session
            .history
            .iter()
            .all(|r| !matches!(r.event, Event::Admit { .. }))
    );

    let mut runtime = Simulation {
        interrupt_at: Some(0),
        ..Default::default()
    };
    let mut s = Session::new(plan(2, 1)?);
    let mut db = Memory::snapshot(&s);
    require!(
        s.execute(&mut runtime, &mut db.journal(), id, begin.clone())
            .is_err()
    );
    require!(db.records.is_empty() && runtime.submitted.is_empty());

    runtime.interrupt_at = Some(1);
    s.execute(&mut runtime, &mut db.journal(), id, begin)?;
    require!(runtime.submitted.len() == 1 && s.state.paused());
    let first = runtime.submitted[0].clone();
    require!(s.state.withdrawn(&first) && s.state.status("right").unwrap() == &Status::Waiting);

    let mut restored = db.read(id)?;
    runtime.receipts.insert(
        first.clone(),
        Event::Reconciled {
            attempt_id: first.clone(),
            outcome: Outcome::Completed {
                message: "late".into(),
                outputs: Map::from([("notes".into(), json!("done"))]),
            },
            diagnostics: super::stopped(),
        },
    );
    restored.execute(&mut runtime, &mut db.journal(), id, Event::Stop)?;
    require!(restored.state.finished() && restored.state.unknown()["left"] == first);
    require!(runtime.submitted == [first] && restored.exit_code() == 3);
    restored.replay()
}

fn recovery(seed: u64) -> Result<Session, Message> {
    launch_limits()?;
    admission()?;
    reservation(None, false)?;
    reservation(None, true)?;
    if seed == 42 {
        new_before_start()?;
        delayed_retry()?;
    }
    changed_path()?;
    let mut s = Session::new(plan(2, 1)?);
    let mut db = super::Memory::snapshot(&s);
    let mut runtime = super::Simulation::default();
    db.reject = true;
    let begin = Event::Begin {
        run_id: "simulation".into(),
    };
    require!(
        s.execute(&mut runtime, &mut db.journal(), "simulation", begin.clone())
            .is_err()
    );
    require!(s.history.is_empty() && s.state.finished() && runtime.missing.is_none());

    db.reject = false;
    s.execute(&mut runtime, &mut db.journal(), "simulation", begin)?;
    let mut other = Session::restore(s.plan.clone(), s.history.clone())?;
    other.apply(&mut db.journal(), "simulation", Event::Pause, 1)?;
    let first = action(&s, "left")?.attempt_id.clone();
    s.apply(
        &mut db.journal(),
        "simulation",
        Event::Finished {
            attempt_id: first,
            outcome: temporary(),
            diagnostics: super::stopped(),
        },
        2,
    )?;
    require!(s.state.paused() && s.state.attempts()["left"] == 1);
    check_turn(&s, "left", 1, &[1], 0)?;
    restart(&mut s)?;
    resume(&mut s)?;
    check_turn(&s, "left", 2, &[1, 2], 1)?;
    let retry = action(&s, "left")?;
    check_assignment(&s, retry, "--left")?;
    let retried = json!(retry.assignment.operation);
    require!(retried["model"] == "research" && retried["effort"] == "high");

    respond(&mut s, "right", temporary())?;
    check_turn(&s, "right", 2, &[1, 2], 1)?;
    send(&mut s, Event::Pause)?;
    restart(&mut s)?;
    resume(&mut s)?;
    respond(&mut s, "right", temporary())?;
    check_turn(&s, "right", 2, &[1, 2], 1)?;
    require!(
        s.wait("r", true, true, 0, None)
            .map(|(code, data)| (code, serde_json::json!(data)))
            .is_some_and(|(code, data)| code == 1 && data["attention"][0]["nodeId"] == "right")
    );
    let attempt_id = action(&s, "left")?.attempt_id.clone();
    send(
        &mut s,
        Event::Reconciled {
            attempt_id: attempt_id.clone(),
            outcome: Outcome::Completed {
                message: "confirmed".into(),
                outputs: Map::from([("notes".into(), json!("ready"))]),
            },
            diagnostics: super::stopped(),
        },
    )?;
    require!(
        s.wait("r", false, true, 0, None)
            .map(|(code, data)| (code, serde_json::json!(data)))
            .is_some_and(|(code, _)| code == 1)
    );
    restart(&mut s)?;
    resume(&mut s)?;
    require!(
        s.state.attempts()["right"] == 2
            && s.state.retries()["left"] == 1
            && s.state.retries()["right"] == 1
    );
    require!(
        send(
            &mut s,
            Event::Finished {
                attempt_id,
                outcome: temporary(),
                diagnostics: super::stopped()
            }
        )
        .is_err()
    );
    decide(&mut s, "right", Answer::Reject)?;
    resume(&mut s)?;
    decide(&mut s, "right", Answer::Approve)?;
    resume(&mut s)?;
    check_turn(&s, "right", 3, &[1, 2, 3], 1)?;
    finish(&mut s, "right", json!({"notes":"ready"}))?;
    let attempt_id = action(&s, AUTHOR)?.attempt_id.clone();

    let mut expired = Session::restore(s.plan.clone(), s.history.clone())?;
    let mut expired_db = super::Memory::snapshot(&expired);
    expired.apply(
        &mut expired_db.journal(),
        "simulation",
        Event::AttemptTimeout {
            attempt_id: attempt_id.clone(),
            elapsed_ms: 1000,
        },
        expired.time() + 1000,
    )?;
    // Even proof of a temporary refusal cannot turn an expired attempt into an automatic retry.
    respond(&mut expired, AUTHOR, temporary())?;
    require!(expired.retry_proposal("simulation", AUTHOR).is_err());
    resume(&mut expired)?;
    check_turn(&expired, AUTHOR, 1, &[1], 0)?;
    require!(expired.state.expired(&attempt_id) && expired.state.finished());
    expired.replay()?;

    let unknown = Event::Reconciled {
        attempt_id,
        outcome: Outcome::Unknown {
            message: "result missing".into(),
        },
        diagnostics: super::stopped(),
    };
    send(&mut s, unknown.clone())?;
    check_turn(&s, AUTHOR, 1, &[1], 0)?;
    decide(&mut s, AUTHOR, Answer::Reject)?;
    resume(&mut s)?;
    decide(&mut s, AUTHOR, Answer::Approve)?;
    require!(s.state.finished());
    let mut runtime = super::Simulation::default();
    runtime
        .receipts
        .insert(s.state.unknown()[AUTHOR].clone(), unknown);
    let mut db = super::Memory::snapshot(&s);
    s.execute(&mut runtime, &mut db.journal(), "simulation", Event::Resume)?;
    require!(s.state.attempts()[AUTHOR] == 2);
    require!(action(&s, AUTHOR)?.retry.is_some());
    check_turn(&s, AUTHOR, 2, &[1, 2], 0)?;

    finish(&mut s, AUTHOR, json!({"draft":"article.txt"}))?;
    finish(&mut s, "facts", json!({"accepted":false}))?;
    finish(&mut s, "review", json!({"accepted":true}))?;
    check_cause(&s, AUTHOR, "repair after feedback")?;
    respond(&mut s, AUTHOR, temporary())?;
    restart(&mut s)?;
    check_cause(&s, AUTHOR, "automatic retry")?;
    require!(s.state.repairs()[AUTHOR] == 1);
    match seed % 3 {
        0 => {
            respond(&mut s, AUTHOR, temporary())?;
            require!(s.state.repairs()[AUTHOR] == 0 && s.state.finished() && s.exit_code() == 1);
        }
        1 => {
            respond(
                &mut s,
                AUTHOR,
                Outcome::Unknown {
                    message: "no receipt".into(),
                },
            )?;
            require!(s.state.repairs()[AUTHOR] == 1 && s.state.finished() && s.exit_code() == 3);
        }
        _ => {
            finish(&mut s, AUTHOR, json!({"draft":"article.txt"}))?;
            require!(s.state.repairs()[AUTHOR] == 1 && s.state.running().count() == 2);
        }
    }
    require!(s.state.attempts()[AUTHOR] == 4);
    Ok(s)
}

fn new_before_start() -> Result<(), Message> {
    let mut s = Session::new(plan(2, 1)?);
    send(
        &mut s,
        Event::Begin {
            run_id: "simulation".into(),
        },
    )?;
    finish(&mut s, "right", json!({"notes":"accepted"}))?;
    respond(
        &mut s,
        "left",
        Outcome::Blocked {
            message: "which style?".into(),
        },
    )?;
    decide(&mut s, "left", Answer::Text("plain".into()))?;
    resume(&mut s)?;
    let original = action(&s, "left")?.clone();
    refused_turn(&mut s, "left")?;
    restart(&mut s)?;
    let proposal = s.retry_proposal("simulation", "left")?;
    require!(proposal.session_choices.len() == 2);
    send(&mut s, proposal.event(1))?;
    for n in [3, 4] {
        restart(&mut s)?;
        let retry = action(&s, "left")?;
        let transcript = json!(retry.recovery).to_string();
        require!(
            retry.session.is_none()
                && retry.turn == original.turn
                && retry.attempt_id == format!("1:left:{n}")
                && transcript.contains("plain")
                && !transcript.contains("private")
                && !transcript.contains("accepted")
                && s.state.attempts()["right"] == 1
        );
        respond(&mut s, "left", temporary())?;
    }
    restart(&mut s)?;
    let again = s.retry_proposal("simulation", "left")?;
    require!(again.session_choices.len() == 2 && s.state.retries()["left"] == 1);
    send(&mut s, again.event(0))?;
    require!(action(&s, "left")?.session == original.session && original.session.is_some());
    s.replay()
}

fn retry_repair() -> Result<(), Message> {
    let mut s = submission(2, 1)?;
    let first = action(&s, "facts")?.inputs["subject"].clone();
    finish(&mut s, "facts", json!({"accepted":false}))?;
    refused_turn(&mut s, "review")?;
    restart(&mut s)?;
    let reviewer = s.retry_proposal("simulation", "review")?;
    require!(reviewer.session_choices.len() == 2);
    send(&mut s, reviewer.event(0))?;
    require!(
        action(&s, "review")?.session.as_deref() == Some("session-1:review:1")
            && s.state.attempts()["facts"] == 1
    );
    finish(&mut s, "review", json!({"accepted":true}))?;
    let repair = action(&s, AUTHOR)?.clone();
    refused_turn(&mut s, AUTHOR)?;
    restart(&mut s)?;
    let author = s.retry_proposal("simulation", AUTHOR)?;
    require!(author.session_choices.len() == 2);
    send(&mut s, author.event(1))?;
    let next = action(&s, AUTHOR)?;
    require!(
        next.turn == repair.turn
            && matches!(&next.turn, Turn::Repair {repair, ..} if repair[0].node_id == "facts")
            && next.session.is_none()
            && next.inputs == repair.inputs
            && next.work == repair.work
            && !json!(next.recovery).to_string().contains("private")
            && s.state.author_repairs(AUTHOR) == 1
            && s.state.attempts()["review"] == 2
    );
    finish(&mut s, AUTHOR, json!({"draft":"article.txt"}))?;
    for id in ["review", "facts"] {
        require!(
            action(&s, id)?.inputs["subject"].version > first.version
                && action(&s, id)?.session.is_none()
        );
        finish(&mut s, id, json!({"accepted":true}))?;
    }
    require!(
        s.state
            .requests()
            .values()
            .any(|q| q.inputs["subject"].version > first.version)
    );
    s.replay()
}

pub(super) fn interruptions(seed: u64) -> Result<Session, Message> {
    if seed == 42 {
        retry_repair()?;
    }
    let mut s = start_submission(recheck_plan(RECHECK, "", 0)?)?;
    finish(&mut s, "facts", json!({"accepted":false}))?;
    let interruption = match seed % 4 {
        0 => Outcome::Blocked {
            message: "question".into(),
        },
        1 => Outcome::Unknown {
            message: "missing".into(),
        },
        2 => Outcome::Failed {
            message: "unavailable".into(),
        },
        _ => Outcome::Completed {
            message: "bad".into(),
            outputs: Map::new(),
        },
    };
    let event = respond(&mut s, "review", interruption)?;
    if matches!(
        event,
        Event::Finished {
            outcome: Outcome::Failed { .. },
            ..
        }
    ) {
        let mut branch = s.clone();
        let previous = branch.state.latest("review").unwrap().clone();
        let proposal = branch.retry_proposal("simulation", "review")?;
        send(&mut branch, proposal.event(0))?;
        require!(
            action(&branch, "review")?.inputs == previous.inputs
                && branch.state.attempts()["facts"] == 1
        );
        finish(&mut branch, "review", json!({"accepted":true}))?;
        require!(branch.retry_proposal("simulation", AUTHOR).is_err());
    }
    require!(s.state.attempts()[AUTHOR] == 1 && s.state.finished());
    restart(&mut s)?;
    resume(&mut s)?;

    let answer = if seed.is_multiple_of(4) {
        Answer::Text("owner".into())
    } else {
        Answer::Approve
    };
    let decision = decide(&mut s, "review", answer)?;
    send(&mut s, decision)?;
    if let Event::Finished {
        attempt_id,
        outcome: outcome @ Outcome::Unknown { .. },
        diagnostics,
    } = event
    {
        send(
            &mut s,
            Event::Reconciled {
                attempt_id,
                outcome,
                diagnostics,
            },
        )?;
    }
    resume(&mut s)?;
    finish(&mut s, "review", json!({"accepted":true}))?;
    require!(s.exit_code() == 1 && s.state.attempts()[AUTHOR] == 1);
    let status = super::public("status", s.summary("simulation", false, s.time()))?;
    let issue = &status["attention"][0];
    let prior = "1:article/write:1";
    require!(s.retry_proposal("simulation", AUTHOR).is_err());
    require!(
        issue["repairLimit"] == json!({"scope":"author","limit":0,"rejectedAttemptId":prior})
            && ["attemptId", "outcome", "exitCode"]
                .iter()
                .all(|k| issue.get(k).is_none())
            && issue["nodeId"] == AUTHOR
            && issue["kind"] == "failed"
    );
    let author = super::public("inspect", s.inspect(AUTHOR, "simulation", false)?)?;
    let previous = &author["nodes"][AUTHOR]["currentTurn"]["previousOutputs"]["draft"];
    require!(
        previous.get("value").is_none()
            && previous["attemptId"] == prior
            && author["nextRead"].is_null()
    );
    let attempt = s.attempt(prior)?;
    let decision = super::public(
        "inspect",
        s.inspect_attempt(&attempt, "simulation", false, s.time()),
    )?;
    let original = &decision["decision"]["outputs"]["draft"];
    require!(
        previous["version"] == original["version"]
            && previous["artifact"] == original["artifact"]
            && previous["source"] == original["source"]
            && original["value"] == "article.txt"
    );
    require!(
        decision["decision"]["status"] == "succeeded"
            && decision["outcome"]["status"] == "completed"
    );
    let view = serde_json::json!(s.inspect("review", "simulation", true)?);
    let review = &view["nodes"]["review"];
    require!(
        review["attemptIds"].as_array().unwrap().len() == 2
            && review.get("lastAttempt").is_none()
            && review["review"]["verdicts"]["review"]["accepted"] == true
            && review["review"]["verdicts"]["facts"]["accepted"] == false
    );
    resume(&mut s)?;
    decide(&mut s, AUTHOR, Answer::Reject)?;
    resume(&mut s)?;
    decide(&mut s, AUTHOR, Answer::Approve)?;
    resume(&mut s)?;
    resume(&mut s)?;
    require!(
        s.state.attempts()[AUTHOR] == 2
            && s.state.repairs()[AUTHOR] == 1
            && s.state.running().count() == 1
    );
    let mut retried = s.clone();
    respond(
        &mut retried,
        AUTHOR,
        Outcome::Failed {
            message: "interrupted".into(),
        },
    )?;
    let failed = json!(retried.summary("simulation", false, retried.time()));
    let issue = &failed["attention"][0];
    require!(
        issue["outcome"] == "failed"
            && issue["attemptId"] == "1:article/write:2"
            && issue.get("repairLimit").is_none()
    );
    restart(&mut retried)?;
    resume(&mut retried)?;
    decide(&mut retried, AUTHOR, Answer::Approve)?;
    resume(&mut retried)?;
    finish(&mut retried, AUTHOR, json!({"draft":"article.txt"}))?;
    paired(&mut retried, true, true)?;
    require!(
        issued_issues(&retried)?
            == json!([{"nodeId":"facts","attemptId":"1:article/write:1","output":"draft","message":"facts\n\n**full**"}])
            && retried.state.repairs()[AUTHOR] == 1
    );

    finish(&mut s, AUTHOR, json!({"draft":"article.txt"}))?;
    finish(&mut s, "facts", json!({"accepted":false}))?;
    finish(&mut s, "review", json!({"accepted":true}))?;
    require!(s.exit_code() == 1 && s.state.repairs()[AUTHOR] == 1);
    Ok(s)
}

fn assignments() -> Result<(), Message> {
    use crate::app::{AgentTask, Operation};

    for (id, field, text) in [
        ("impl", "instruction", "The check did not run"),
        ("work", "skill", "impl"),
        ("review", "skill", "analysis"),
        ("impl", "skill", "other"),
    ] {
        let project = format!(
            r#"version=2
[agents.codex]
executor = "codex"
[operations."work@1"]
kind="agent"
agent = "codex"
{field}="{text}"
"#
        );
        let graph = format!(
            r#"version=1
[[nodes]]
id="{id}"
uses="work@1"
"#
        );
        let plan = Catalog::read(&project, &Map::from([("work".into(), graph)]))?.plan(
            "/simulation".into(),
            "work",
            &[],
        )?;

        let Operation::Agent { task, .. } = &plan.definitions["work@1"].operation else {
            return Err("missing agent".into());
        };
        require!(match task {
            AgentTask::Skill(value) => field == "skill" && value == text,
            AgentTask::Instruction(value) => field == "instruction" && value == text,
        });

        let mut s = Session::new(plan);
        send(
            &mut s,
            Event::Begin {
                run_id: "simulation".into(),
            },
        )?;
        require!(action(&s, id)?.work.is_none() && s.state.running().count() == 1);
        respond(
            &mut s,
            id,
            Outcome::Blocked {
                message: text.into(),
            },
        )?;
        restart(&mut s)?;
        require!(s.exit_code() == 3 && s.state.requests().len() == 1);

        decide(&mut s, id, Answer::Text(text.into()))?;
        resume(&mut s)?;
        require!(matches!(&action(&s,id)?.turn, Turn::Answer{answer,..} if answer==text));
        respond(
            &mut s,
            id,
            Outcome::Completed {
                message: text.into(),
                outputs: Map::new(),
            },
        )?;
        restart(&mut s)?;
        require!(
            s.exit_code() == 0 && s.state.attempts()[id] == 2 && s.state.attempts().len() == 1
        );
    }
    Ok(())
}

pub(super) fn external(seed: u64) -> Result<Session, Message> {
    assignments()?;
    let project = r#"version=2
[operations."write@1"]
kind="external"
argv=["write"]
inputs.topic={type="string"}
outputs.draft={type="string"}
outputs.summary={type="string"}
[operations."check@1"]
kind="external"
argv=["check"]
inputs.subject={type="string"}
outputs.accepted={type="boolean"}
[operations."send@1"]
kind="external"
argv=["send"]
inputs.text={type="string"}
"#;
    let mut graph = r#"version=1
[[nodes]]
id="write"
uses="write@1"
maxRepairs=1
inputs.topic={value="same"}
[[nodes]]
id="review"
uses="check@1"
inputs.subject={from="write.draft"}
check=true
[[nodes]]
id="send"
uses="send@1"
when={from="review.accepted",eq=true}
inputs.text={from="write.summary"}
"#
    .to_string();
    if seed % 3 == 1 {
        graph.push_str("after=['second']\n[[nodes]]\nid='second'\nuses='check@1'\ncheck=true\nafter=['review']\ninputs.subject={from='write.summary'}");
    }
    if seed % 3 == 2 {
        graph = graph.replace("check=true", "check=false");
    }

    let project = if seed == 11 {
        project.replace(
            "inputs.text={type=\"string\"}",
            "inputs.text={type=\"string\",enum=[\"B\"]}",
        )
    } else {
        project.into()
    };
    let plan = Catalog::read(&project, &Map::from([("external".into(), graph)]))?.plan(
        "/simulation".into(),
        "external",
        &[],
    )?;
    let mut s = Session::new(plan);
    send(
        &mut s,
        Event::Begin {
            run_id: "simulation".into(),
        },
    )?;
    let request = |s: &Session| -> Result<Value, Message> {
        let request = protocol::request(&s.plan.workspace, "r", action(s, "write")?).unwrap();
        serde_json::to_value(request).map_err(|e| e.to_string().into())
    };
    let before = request(&s)?;
    finish(&mut s, "write", json!({"draft":"A","summary":"A"}))?;
    let draft = super::accepted(&s, s.state.latest("write").unwrap(), "draft")?;
    require!(action(&s, "review")?.inputs.get("subject") == Some(draft));
    let revision = draft.version;
    finish(&mut s, "review", json!({"accepted":seed==11}))?;
    if seed == 11 {
        require!(s.exit_code() == 1 && !s.state.attempts().contains_key("send"));
        resume(&mut s)?;
        require!(s.exit_code() == 3 && s.state.requests().values().any(|r| r.node_id == "send"));
        return Ok(s);
    }
    if seed % 3 == 2 {
        require!(
            s.exit_code() == 0
                && s.state.attempts()["write"] == 1
                && !s.state.attempts().contains_key("send")
        );
        return Ok(s);
    }

    require!(
        !s.state.attempts().contains_key("second") && !s.state.attempts().contains_key("send")
    );
    let mut next = request(&s)?;
    require!(before["inputs"] == next["inputs"] && next["attemptId"] != before["attemptId"]);
    require!(
        next["previousOutputs"]["draft"]["revision"] == revision
            && next["previousOutputs"]["summary"]["value"] == "A"
    );
    require!(
        next["repair"]
            == json!([{"output":"draft","message":"review\n\n**full**","nodeId":"review","attemptId":before["attemptId"]}])
    );
    let schema = json!(schemars::schema_for!(protocol::Request));
    let validator = jsonschema::validator_for(&schema).map_err(|e| e.to_string())?;
    require!(validator.is_valid(&next));
    next["answer"] = json!("modified");
    next["requestId"] = json!("Q1-simulation");
    require!(!validator.is_valid(&next));

    if seed & 4 != 0 {
        let bad = protocol::finished(
            action(&s, "write")?.attempt_id.clone(),
            true,
            Diagnostics {
                exit_code: Some(0),
                stdout: r#"{"status":"completed","message":"trust me","approve":true}"#.into(),
                ..super::stopped()
            },
            None,
        );
        send(&mut s, bad)?;
        require!(s.exit_code() == 1 && !s.state.attempts().contains_key("send"));
    } else {
        finish(&mut s, "write", json!({"draft":"B","summary":"B"}))?;
        let writer = s.state.latest("write").unwrap();
        let draft = super::accepted(&s, writer, "draft")?;
        let summary = super::accepted(&s, writer, "summary")?.clone();
        require!(
            draft.version > revision
                && draft.value == "B"
                && action(&s, "review")?.inputs.get("subject") == Some(draft)
        );
        finish(&mut s, "review", json!({"accepted":true}))?;
        if seed % 3 == 1 {
            require!(action(&s, "second")?.inputs.get("subject") == Some(&summary));
            finish(&mut s, "second", json!({"accepted":true}))?;
        }
        let verdict = super::accepted(&s, s.state.latest("review").unwrap(), "accepted")?;
        require!(
            verdict.value == true
                && verdict.version > summary.version
                && summary.value == "B"
                && action(&s, "send")?.inputs.get("text") == Some(&summary)
        );
        finish(&mut s, "send", json!({}))?;
    }
    Ok(s)
}

fn nested_failure() -> Result<(), Message> {
    let project = r#"version=2
[execution]
maxParallel=2
[notifications]
channels=["terminal"]
[operations."call@1"]
kind="workflow"
workflow="inner"
[operations."probe@1"]
kind="external"
argv=["probe"]
outputs.text={type="string"}
"#;
    let outer = r#"version=1
[[nodes]]
id="call"
uses="call@1"
[[nodes]]
id="other"
uses="probe@1"
"#;
    let inner = r#"version=1
[[nodes]]
id="gate"
uses="probe@1"
[[nodes]]
id="optional"
uses="probe@1"
when={from="gate.text", eq="yes"}
[outputs]
text={from="optional.text"}
"#;
    let c = Catalog::read(
        project,
        &Map::from([
            ("outer".into(), outer.into()),
            ("inner".into(), inner.into()),
        ]),
    )?;
    let mut s = Session::new(c.plan("/simulation".into(), "outer", &[])?);
    send(
        &mut s,
        Event::Begin {
            run_id: "simulation".into(),
        },
    )?;
    finish(&mut s, "call/gate", json!({"text":"no"}))?;

    let (code, status) = s
        .wait("simulation", true, true, 0, None)
        .map(|(code, data)| (code, serde_json::json!(data)))
        .ok_or("silent nested failure")?;
    require!(
        code == 1
            && status["attention"][0]["nodeId"] == "call"
            && status["counts"]["active"] == 1
            && status["progress"]["kind"] == "failed"
            && status["notifications"][0]["notice"]["nodeId"] == "call"
    );
    finish(&mut s, "other", json!({"text":"done"}))?;
    let summary = json!(s.summary("simulation", false, s.time()));
    require!(
        summary["state"] == "attention"
            && summary["counts"]["steps"] == json!({"total":3,"succeeded":2,"skipped":1})
    );
    resume(&mut s)?;
    require!(serde_json::json!(s.summary("simulation", false, s.time()))["nextStep"].is_null());
    require!(
        s.exit_code() == 1
            && serde_json::json!(s.summary("simulation", false, s.time()))["notifications"]
                .as_array()
                .unwrap()
                .len()
                == 1
    );
    let c = Catalog::read(
        project,
        &Map::from([
            ("outer".into(), outer.replace("id=\"call\"", "id=\"1\"")),
            ("inner".into(), inner.into()),
        ]),
    )?;
    let mut s = Session::new(c.plan("/simulation".into(), "outer", &[])?);
    send(
        &mut s,
        Event::Begin {
            run_id: "simulation".into(),
        },
    )?;
    let mut blocked = s.clone();
    finish(&mut blocked, "1/gate", json!({"text":"no"}))?;
    respond(
        &mut blocked,
        "other",
        Outcome::Blocked {
            message: "question".into(),
        },
    )?;
    let summary = blocked.summary("simulation", false, blocked.time());
    require!(
        summary.advice.next_read.as_ref().unwrap()[0] == "show"
            && summary
                .advice
                .resolution
                .english()
                .contains("nodes[\"1\"].state")
    );

    for (id, text) in [
        ("1/gate", "yes"),
        ("1/optional", "nested"),
        ("other", "other"),
    ] {
        finish(&mut s, id, json!({"text":text}))?;
    }
    let before = s.report();
    let root = super::public("inspect", s.inspect("1", "simulation", false)?)?;
    require!(
        root.get("nodeId").is_none()
            && root["result"] == json!({"status":"succeeded","outputs":{}})
            && root["nodes"]["1"]["attemptIds"] == json!([])
            && root["nodes"]["1"]["state"]["outputs"]["text"]["value"] == "nested"
            && root["nodes"]["1/optional"]["state"]["outputs"]["text"]
                .get("value")
                .is_none()
            && s.report() == before
    );
    Ok(())
}

fn rejected_call_input() -> Result<(), Message> {
    let project = r#"version=2
[operations."produce@1"]
kind="external"
argv=["producer"]
outputs.text={type="string"}
[operations."nested@1"]
kind="workflow"
workflow="child"
[operations."consume@1"]
kind="external"
argv=["consumer"]
inputs.text={type="string",enum=["wanted"]}
"#;
    let child = r#"version=1
inputs=["arg"]
[[nodes]]
id="consumer"
uses="consume@1"
inputs.text={from="input.arg"}
"#;
    let outer = r#"version=1
[[nodes]]
id="start"
uses="produce@1"
[[nodes]]
id="call"
uses="nested@1"
inputs.arg={from="start.text"}
"#;
    let catalog = Catalog::read(
        project,
        &Map::from([
            ("child".into(), child.into()),
            ("outer".into(), outer.into()),
        ]),
    )?;
    let mut session = Session::new(catalog.plan("/simulation".into(), "outer", &[])?);
    send(
        &mut session,
        Event::Begin {
            run_id: "simulation".into(),
        },
    )?;
    finish(&mut session, "start", json!({"text": "other"}))?;

    for _ in 0..2 {
        restart(&mut session)?;
        resume(&mut session)?;
        let summary = serde_json::json!(session.summary("simulation", false, session.time()));
        require!(
            summary["attention"][0]["nodeId"] == "call"
                && summary["nextStep"].is_null()
                && summary["resolution"]
                    .as_str()
                    .unwrap()
                    .contains("corrected plan")
                && summary["counts"]["attempts"] == 1
                && summary["counts"]["requests"] == 0
                && session.exit_code() == 1
        );
    }
    Ok(())
}

fn clients(plan: Plan) -> Result<(), Message> {
    use super::Storage;

    let id = "simulation";
    let mut cli = Session::new(plan);
    send(&mut cli, Event::Begin { run_id: id.into() })?;
    respond(
        &mut cli,
        "ask",
        Outcome::Blocked {
            message: "decision".into(),
        },
    )?;
    let mut db = super::clients::answers(&cli)?;
    let mut screen = db.read(id)?;
    let mut runtime = super::Simulation::default();
    screen.execute(&mut runtime, &mut db.journal(), id, Event::Resume)?;
    cli.apply(&mut db.journal(), id, Event::Pause, cli.time())?;
    require!(runtime.submitted == ["1:ask:2"] && cli.state.paused());
    require!(cli.state.attempts()["ask"] == 2 && cli.history.len() == db.records.len());
    cli.replay()
}

fn observers(plan: Plan) -> Result<(), Message> {
    use crate::app::{Error, reading::Wait};
    use std::{cell::Cell, time::Duration};

    let id = "simulation";
    let mut s = Session::new(plan);
    send(&mut s, Event::Begin { run_id: id.into() })?;
    require!(
        s.wait(id, false, true, s.time(), None)
            .map(|(code, data)| (code, serde_json::json!(data)))
            .is_some_and(|(code, data)| code == 3 && data["nextStep"][0] == "resume")
    );
    let before = s.history.len();
    let short = Wait {
        attention: false,
        timeout: Some(Wait::duration("1s")?),
    };
    let elapsed = Cell::new(Duration::ZERO);
    let tick = |delay| elapsed.set(elapsed.get() + delay);

    let result = short.observe(
        id,
        |attention| Ok(s.wait(id, true, attention, s.time(), None)),
        || elapsed.get(),
        tick,
    );
    require!(matches!(result,Err(Error::WaitTimeout(run)) if run==id) && s.history.len() == before);
    require!(elapsed.get() == Duration::from_secs(1));

    respond(
        &mut s,
        "ask",
        Outcome::Failed {
            message: "failed".into(),
        },
    )?;
    require!(s.exit_code() == 1 && !s.closed());
    send(&mut s, Event::Stop)?;
    resume(&mut s)?;
    decide(&mut s, "ask", Answer::Approve)?;
    resume(&mut s)?;
    let open = s.history.len();
    finish(&mut s, "ask", json!({}))?;

    // A second client sees every committed state, including the failure,
    // driver loss, Stop, the retry question and the successful resumption.
    let mut history = (before..=s.history.len())
        .map(|n| Session::restore(s.plan.clone(), s.history[..n].to_vec()));
    let unlimited = Wait {
        attention: false,
        timeout: None,
    };
    let result = unlimited.observe(
        id,
        |attention| {
            let current = history
                .next()
                .ok_or_else(|| Error::Storage("missed completion".into()))?
                .map_err(Error::Storage)?;
            Ok(current.wait(id, false, attention, current.time(), None))
        },
        || elapsed.get(),
        |_| tick(Duration::from_secs(86400)),
    )?;
    require!(result.0 == 0 && json!(result.1)["state"] == "succeeded" && history.next().is_none());

    let pending = Session::restore(s.plan.clone(), s.history[..open].to_vec())?;
    for start in [Duration::ZERO, Duration::from_secs(1)] {
        elapsed.set(start);
        let result = short.observe(
            id,
            |attention| {
                let current = if elapsed.get() == Duration::from_secs(1) {
                    &s
                } else {
                    &pending
                };
                Ok(current.wait(id, true, attention, current.time(), None))
            },
            || elapsed.get(),
            tick,
        )?;
        require!(result.0 == 0 && elapsed.get() == Duration::from_secs(1));
    }

    let broken = short.observe(
        id,
        |_| Err(Error::Storage("damaged".into())),
        || elapsed.get(),
        tick,
    );
    require!(matches!(broken, Err(Error::Storage(_))));
    Ok(())
}

fn switched_failures(mut s: Session, catalog: &Catalog) -> Result<(), Message> {
    let stale = s.retry_proposal("simulation", "J1/right")?;
    let decision = super::clients::switch(
        &mut s,
        None,
        crate::app::control::SwitchRequest {
            agent: Some("claude".into()),
            scope: crate::app::SwitchScope {
                from: Some("codex".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    )?;
    require!(
        decision["steps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["nodeId"] == "J1/ask" && v["active"] == true)
    );
    require!(send(&mut s, stale.event(0)).is_err());
    restart(&mut s)?;
    super::queue::change(
        &mut s,
        catalog,
        crate::app::Edit::Manual {
            workflow: "branch".into(),
            input: vec![],
            after: Default::default(),
        },
    )?;
    finish(&mut s, "J1/ask", json!({}))?;
    for id in ["J1/left", "J1/right"] {
        let p = s.retry_proposal("simulation", id)?;
        require!(p.executor == "codex" && p.next_agent.name == "claude");
        send(&mut s, p.event(0))?;
    }
    loop {
        let Some(id) = s.state.running().next().cloned() else {
            break;
        };
        let a = s.state.assigned(&id).unwrap();
        require!(a.assignment.provider() == Some("claude"));
        let path = a.node_id.clone();
        finish(&mut s, &path, json!({}))?;
    }
    require!(s.exit_code() == 0 && s.state.attempts()["J1/author"] == 1);
    Ok(())
}

fn parallel_failures() -> Result<(), Message> {
    let config = r#"version=2
[execution]
maxParallel=3
[notifications]
channels=["desktop"]
longRunningAfter="1h"
[agents.claude]
executor="claude"
[agents.codex]
executor = "codex"
[operations."test@1"]
kind="agent"
agent = "codex"
instruction="test"
"#;
    let graph = r#"version=1
[[nodes]]
id="author"
uses="test@1"
[[nodes]]
id="ask"
uses="test@1"
after=["author"]
[[nodes]]
id="left"
after=["author"]
uses="test@1"
[[nodes]]
id="right"
uses="test@1"
after=["author"]
[[nodes]]
id="join"
uses="test@1"
after=["left","right"]
"#;
    let catalog = Catalog::read(config, &Map::from([("branch".into(), graph.into())]))?;
    let mut s = Session::new(Plan::empty("/simulation".into(), None, &catalog));
    super::queue::change(
        &mut s,
        &catalog,
        crate::app::Edit::Manual {
            workflow: "branch".into(),
            input: vec![],
            after: Default::default(),
        },
    )?;
    send(
        &mut s,
        Event::Begin {
            run_id: "simulation".into(),
        },
    )?;
    finish(&mut s, "J1/author", json!({}))?;
    for (id, code) in [("J1/right", 1), ("J1/left", 0)] {
        let attempt_id = action(&s, id)?.attempt_id.clone();
        send(
            &mut s,
            Event::Finished {
                attempt_id,
                outcome: Outcome::Failed {
                    message: format!("private {id}"),
                },
                diagnostics: Diagnostics {
                    session: (code == 1).then(|| "original-session".into()),
                    stderr: "private diagnostic".into(),
                    ..super::answers::diagnostics(0, code, String::new())
                },
            },
        )?;
    }
    for _ in 0..2 {
        let before = s.report();
        let status = super::public("status", s.summary("simulation", false, s.time()))?;
        require!(
            status["attention"].as_array().unwrap().len() == 2
                && !status.to_string().contains("private")
                && status.get("nodeId").is_none()
                && status.get("reason").is_none()
                && status["progress"].get("reason").is_none()
                && status["jobs"][0]["progress"] == status["progress"]
                && status["nextRead"]
                    == json!(["inspect", "J1/left", "--run", "simulation", "--json"])
        );
        for (code, id) in ["J1/left", "J1/right"].iter().enumerate() {
            let issue = &status["attention"][code];
            let step = super::public("inspect", s.inspect(id, "simulation", false)?)?;
            let proposal = super::public("retry", s.retry_proposal("simulation", id)?)?;
            let attempt = super::public(
                "inspect",
                s.inspect_attempt(&s.step(id).attempts[0], "simulation", false, s.time()),
            )?;
            require!(
                issue["nextRead"] == json!(["inspect", id, "--run", "simulation", "--json"])
                    && status.get("nextStep").is_none()
                    && step.get("nextStep").is_none()
                    && step["nextRead"] == json!(["retry", id, "--run", "simulation", "--json"])
                    && proposal["cursor"] == status["cursor"]
                    && proposal["attemptId"] == issue["attemptId"]
                    && proposal["confirmation"].is_string()
                    && attempt["attemptId"] == issue["attemptId"]
            );
            require!(
                step["nodeId"] == *id
                    && step["jobId"] == "J1"
                    && step["result"]["reason"] == format!("private {id}")
                    && step["result"] == step["nodes"][id]["state"]
                    && step["nodes"].as_object().unwrap().len() == 1
                    && proposal["nextRead"]
                        == json!([
                            "inspect",
                            "--run",
                            "simulation",
                            "--attempt",
                            issue["attemptId"],
                            "--json"
                        ])
            );
            require!(
                issue["nodeId"] == *id
                    && issue["attemptId"] == format!("J1:{id}:1")
                    && issue["outcome"] == "failed"
                    && issue["exitCode"] == code
                    && issue["kind"] == "failed"
            );
        }
        let join = json!(s.inspect("join", "simulation", false)?);
        require!(
            join["nodeId"] == "J1/join"
                && join["result"]["status"] == "held"
                && join["nodes"]["J1/join"]["waits"] == status["waits"]["J1/join"]
        );
        require!(
            status["waits"]["J1/join"][0]["nodeId"] == "J1/left"
                && status["waits"]["J1/join"][1]["nodeId"] == "J1/right"
        );
        require!(before == s.report());
        restart(&mut s)?;
    }
    switched_failures(s.clone(), &catalog)?;
    super::clients::retry_takeover(&s, "J1/right")?;
    for selected in [0, 1] {
        let mut branch = s.clone();
        restart(&mut branch)?;
        let id = "J1/right";
        let p = branch.retry_proposal("simulation", id)?;
        let choices = json!(p.session_choices);
        require!(
            choices[0]["mode"] == "continue"
                && choices[1]["mode"] == "new"
                && choices[0]["confirmation"] == p.confirmation
                && choices[1]["confirmation"] != p.confirmation
                && !json!(p).to_string().contains("original-session")
        );
        send(&mut branch, p.event(selected))?;
        let a = action(&branch, id)?;
        require!(a.session.as_deref() == (selected == 0).then_some("original-session"));
        if selected == 0 {
            respond(
                &mut branch,
                id,
                Outcome::Lost {
                    message: "gone".into(),
                },
            )?;
            require!(branch.state.attempts()[id] == 2);
        } else {
            require!(!json!(a.recovery).to_string().contains("private"));
            let mut later = branch.clone();
            respond(
                &mut later,
                id,
                Outcome::Blocked {
                    message: "choice?".into(),
                },
            )?;
            decide(&mut later, id, Answer::Text("current answer".into()))?;
            send(&mut later, Event::Wake)?;
            restart(&mut later)?;
            respond(
                &mut later,
                id,
                Outcome::Lost {
                    message: "gone".into(),
                },
            )?;
            let recovery = json!(action(&later, id)?.recovery).to_string();
            require!(recovery.contains("current answer") && !recovery.contains("private"));
            respond(&mut branch, id, super::queue::failed())?;
        }
        restart(&mut branch)?;
        let next = branch.retry_proposal("simulation", id)?;
        require!(
            next.session_choices.len() == 1 && json!(next.session_choices)[0]["mode"] == "new"
        );
        send(&mut branch, next.event(0))?;
        require!(action(&branch, id)?.session.is_none());
        refused_turn(&mut branch, id)?;
        let next = branch.retry_proposal("simulation", id)?;
        send(&mut branch, next.event(0))?;
        require!(action(&branch, id)?.session.as_deref() == Some("session-J1:J1/right:3"));
    }
    let stale = s.retry_proposal("simulation", "J1/right")?;
    respond(
        &mut s,
        "J1/ask",
        Outcome::Blocked {
            message: "owner".into(),
        },
    )?;
    let questions = s.state.requests().clone();
    let summary = s.summary("simulation", false, s.time());
    require!(summary.advice.next_read.unwrap()[0] == "show");
    require!(send(&mut s, stale.event(0)).is_err());
    require!(s.retry_proposal("simulation", "right").is_err());
    let retry = s.retry_proposal("simulation", "J1/right")?;
    send(&mut s, retry.event(0))?;
    let active = action(&s, "J1/right")?;
    require!(
        active.attempt_id == "J1:J1/right:2"
            && json!(active)["retry"] == json!({"kind":"manual","attemptId":retry.attempt_id})
    );
    finish(&mut s, "J1/right", json!({}))?;
    restart(&mut s)?;
    require!(
        s.state.requests() == &questions
            && s.state.attempts()["J1/author"] == 1
            && s.state.attempts()["J1/left"] == 1
            && matches!(
                s.state.status("J1/left"),
                Some(crate::app::Status::Failed { .. })
            )
            && matches!(
                s.state.status("J1/join"),
                Some(crate::app::Status::Held { .. })
            )
    );
    Ok(())
}

pub(super) mod switching;

fn operator() -> Result<Session, Message> {
    parallel_failures()?;
    nested_failure()?;
    rejected_call_input()?;
    let config = r#"version=2
[notifications]
channels=["terminal"]
[operations."ask@1"]
kind="external"
argv=["ask"]
"#;
    let graph = "version=1\n[[nodes]]\nid='ask'\nuses='ask@1'";
    let c = Catalog::read(config, &Map::from([("question".into(), graph.into())]))?;
    clients(c.plan("/simulation".into(), "question", &[])?)?;
    observers(c.plan("/simulation".into(), "question", &[])?)?;
    let three =
        format!("{graph}\n[[nodes]]\nid='b'\nuses='ask@1'\n[[nodes]]\nid='c'\nuses='ask@1'");
    let catalog = Catalog::read(
        &config.replace("version=2", "version=2\n[execution]\nmaxParallel=3"),
        &Map::from([("three".into(), three)]),
    )?;
    let mut multi = Session::new(catalog.plan("/simulation".into(), "three", &[])?);
    send(&mut multi, Event::Begin { run_id: "r".into() })?;
    for id in ["ask", "b", "c"] {
        respond(&mut multi, id, Outcome::Blocked { message: id.into() })?;
    }
    restart(&mut multi)?;
    resume(&mut multi)?;
    use crate::app::view::AfterAnswer;

    for (live, paused) in [(true, false), (false, false), (true, true)] {
        let mut branch = Session::restore(multi.plan.clone(), multi.history.clone())?;
        if paused {
            send(&mut branch, Event::Pause)?;
        }
        for (id, count) in [("b", 3), ("ask", 2), ("c", 1)] {
            let summary = super::public("status", branch.summary("r", live, branch.time()))?;
            let inbox = super::public("inbox", branch.inbox())?;
            require!(
                !inbox.to_string().contains("done")
                    && !summary.to_string().contains("done")
                    && !summary.to_string().contains("argv")
            );
            require!(
                summary["counts"]["requests"] == count
                    && summary["attention"].as_array().unwrap().len() == count
            );
            if count > 1 {
                require!(summary["nextRead"] == json!(["inbox", "--run", "r"]));
            } else {
                require!(
                    summary["nextRead"][0] == "show" && summary["attention"][0]["nodeId"] == "c"
                );
            }
            let detail = super::public("inspect", branch.inspect(id, "r", live)?)?;
            let q = &detail["nodes"][id]["requestId"];
            require!(
                detail["nextRead"] == json!(["show", q, "--run", "r", "--json"])
                    && summary["attention"].as_array().unwrap().iter().any(
                        |item| item["requestId"] == *q
                            && item["outcome"] == "blocked"
                            && item.get("exitCode").is_none()
                    )
            );
            let before = branch.history.len();
            decide(&mut branch, id, Answer::Text("done".into()))?;
            let result = branch.answer_result(live, "q");
            let data = super::public("answer", result.data("q", "r"))?;

            require!(
                branch.history.len() == before + 1 && branch.history[before].actions.is_empty()
            );
            require!(result.needs_resume == (!live || paused));
            if count > 1 {
                require!(
                    result.next == AfterAnswer::Questions(count - 1)
                        && data["remainingRequests"] == count - 1
                        && data["nextRead"] == json!(["inbox", "--run", "r"])
                );
            } else {
                require!(data.get("remainingRequests").is_none() && data.get("nextRead").is_none());
                require!(
                    result.next
                        == if live && !paused {
                            AfterAnswer::None
                        } else {
                            AfterAnswer::Resume { rejected: false }
                        }
                );
            }
        }
    }

    let mut cut = Session::new(multi.plan.clone());
    send(&mut cut, Event::Begin { run_id: "r".into() })?;
    restart(&mut cut)?;
    let mut runtime = super::Simulation::default();
    for key in cut.state.running() {
        runtime.receipts.insert(
            key.clone(),
            Event::Reconciled {
                attempt_id: key.clone(),
                outcome: Outcome::Unknown {
                    message: "interrupted".into(),
                },
                diagnostics: super::stopped(),
            },
        );
    }
    let mut db = super::Memory::snapshot(&cut);
    cut.execute(&mut runtime, &mut db.journal(), "r", Event::Resume)?;
    require!(cut.state.unknown().len() == 3 && cut.state.requests().len() == 3);

    let refusal = decide(&mut cut, "c", Answer::Reject)?;
    require!(cut.answer_result(false, "q").next == AfterAnswer::Questions(2));
    decide(&mut cut, "b", Answer::Approve)?;
    require!(cut.answer_result(false, "q").next == AfterAnswer::Questions(1));
    decide(&mut cut, "ask", Answer::Approve)?;
    require!(cut.answer_result(false, "q").next == AfterAnswer::Resume { rejected: true });
    require!(cut.state.attempts().values().all(|n| *n == 1) && cut.state.finished());

    let mut db = super::Memory::snapshot(&cut);
    cut.execute(&mut runtime, &mut db.journal(), "r", Event::Resume)?;
    require!(
        cut.state.attempts()["c"] == 1
            && cut.state.attempts()["b"] == 2
            && cut.state.attempts()["ask"] == 2
            && cut.state.requests().len() == 1
    );
    let before = cut.report();
    send(&mut cut, refusal.clone())?;
    require!(cut.answer_result(false, "q").next == AfterAnswer::Questions(1));
    let Event::Answer { request_id, .. } = &refusal else {
        unreachable!()
    };
    require!(
        send(
            &mut cut,
            Event::Answer {
                request_id: request_id.clone(),
                answer: Answer::Approve
            }
        )
        .is_err()
    );
    require!(cut.report() == before);

    decide(&mut cut, "c", Answer::Approve)?;
    send(&mut cut, refusal)?;
    require!(cut.answer_result(false, "q").next == AfterAnswer::Resume { rejected: false });

    let schema = config.to_owned() + "outputs.value={type='string'}\n";
    let schema = Catalog::read(&schema, &Map::from([("question".into(), graph.into())]))?;
    let mut retry = Session::new(schema.plan("/simulation".into(), "question", &[])?);
    send(
        &mut retry,
        Event::Begin {
            run_id: "simulation".into(),
        },
    )?;
    for value in [json!(42), json!("ok")] {
        let reply = protocol::finished(
            action(&retry, "ask")?.attempt_id.clone(),
            true,
            Diagnostics {
                stdout: json!({"status":"completed","message":"done","outputs":{"value":value}})
                    .to_string(),
                exit_code: Some(0),
                ..super::stopped()
            },
            None,
        );
        send(&mut retry, reply)?;
        if value == 42 {
            let issue = &json!(retry.summary("simulation", false, retry.time()))["attention"][0];
            require!(
                retry.exit_code() == 1
                    && issue["kind"] == "failed"
                    && issue["outcome"] == "completed"
                    && issue["exitCode"] == 0
            );
            resume(&mut retry)?;
            decide(&mut retry, "ask", Answer::Approve)?;
            resume(&mut retry)?;
        }
    }
    restart(&mut retry)?;
    let before = retry.report();
    let step = retry.step("ask");
    require!(retry.exit_code() == 0 && step.attempts.len() == 2 && step.preferred() == Some(1));
    let refusal = serde_json::json!(retry.inspect_attempt(&step.attempts[0], "r", false, 0));
    require!(
        refusal["exitCode"] == 0
            && refusal["outcome"]["status"] == "completed"
            && refusal["decision"]["status"] == "failed"
            && serde_json::json!(retry.inspect_attempt(&step.attempts[1], "r", false, 0))["decision"]
                ["status"]
                == "succeeded"
    );
    let logs = retry
        .logs("ask", 1, super::missing_output())?
        .into_iter()
        .map(|line| serde_json::json!(line))
        .collect::<Vec<_>>();
    require!(logs.iter().any(|row| row["status"] == "rejected"
        && row["line"].as_str().unwrap().contains("outputs.value")));
    require!(
        logs.iter()
            .any(|row| row["status"] == "rejected" && row["historical"] == true)
    );
    let first = step.attempts[0].result.ok_or("missing refusal")?;
    require!(
        matches!(first.outcome, Outcome::Completed { .. })
            && first.diagnostics.exit_code == Some(0)
            && matches!(&first.record.changes["ask"],crate::app::Status::Failed{reason} if reason.english().contains("outputs.value"))
            && matches!(
                step.attempts[1].result.unwrap().record.changes["ask"],
                crate::app::Status::Succeeded { .. }
            )
            && retry.report() == before
    );

    let mut concurrent = Session::new(c.plan("/simulation".into(), "question", &[])?);
    let mut db = super::Memory::snapshot(&concurrent);
    db.answer_during_notification = Some("owner".into());
    let mut runtime = super::Simulation {
        run_id: "r".into(),
        ..Default::default()
    };
    runtime.replies.insert(
        "ask".into(),
        super::Reply {
            stdout: json!({"status":"blocked","message":"question"}).to_string(),
            ..Default::default()
        },
    );
    concurrent.execute(
        &mut runtime,
        &mut db.journal(),
        "r",
        Event::Begin { run_id: "r".into() },
    )?;
    require!(matches!(&action(&concurrent,"ask")?.turn,Turn::Answer{answer,..} if answer=="owner"));

    let mut s = Session::new(plan(2, 1)?);
    send(&mut s, Event::Begin { run_id: "r".into() })?;
    let mut cancelling = Session::restore(s.plan.clone(), s.history.clone())?;
    respond(
        &mut cancelling,
        "right",
        Outcome::Blocked {
            message: "pending?".into(),
        },
    )?;
    let key = cancelling.state.requests().keys().next().unwrap().clone();
    send(&mut cancelling, Event::Cancel)?;
    let status = serde_json::json!(cancelling.summary("r", true, cancelling.time()));
    require!(
        !cancelling.closed()
            && !cancelling.answerable()
            && cancelling.show(&key).is_none()
            && status["counts"]["requests"] == 0
            && status["counts"]["active"] == 1
            && status["nextRead"][0] == "wait"
            && status["nextStep"].is_null()
            && serde_json::json!(cancelling.summary("r", false, 0))["nextStep"]
                == serde_json::json!(["cancel", "--run", "r"])
    );
    let mut rows = Vec::new();
    cancelling.events(Some("1:right:1"), 0, None, |v| {
        let v = serde_json::json!(v);
        rows.push(v);
        true
    });
    require!(rows.last().unwrap()["event"]["type"] == "cancel");
    require!(
        s.wait("r", true, true, 0, None)
            .map(|(code, data)| (code, serde_json::json!(data)))
            .is_none()
    );
    let attempt_id = action(&s, "left")?.attempt_id.clone();
    send(
        &mut s,
        Event::Finished {
            attempt_id,
            outcome: Outcome::Failed {
                message: "failed".into(),
            },
            diagnostics: Diagnostics {
                stderr: "first\n[truncated]".into(),
                stderr_tail: Some("second\nlast".into()),
                ..super::stopped()
            },
        },
    )?;
    let failure = s
        .wait("r", true, true, 0, None)
        .map(|(code, data)| (code, serde_json::json!(data)))
        .ok_or("no attention")?;
    require!(
        failure.0 == 1
            && failure.1["nextRead"] == json!(["inspect", "left", "--run", "r", "--json"])
    );
    let cursor = s.history.len();
    for path in ["1", "left"] {
        let logs = s
            .logs(path, 1, super::missing_output())?
            .into_iter()
            .map(|line| serde_json::json!(line))
            .collect::<Vec<_>>();
        require!(!json!(logs).to_string().contains("last") && s.history.len() == cursor);
        require!(
            logs.iter()
                .any(|row| row["status"] == "failed" && row["kind"] == "notice")
        );
    }
    respond(
        &mut s,
        "right",
        Outcome::Blocked {
            message: "What next?".into(),
        },
    )?;
    let request = s
        .wait("r", false, true, 0, None)
        .map(|(code, data)| (code, serde_json::json!(data)))
        .ok_or("no question")?;
    require!(request.0 == 3 && request.1["nextRead"][0] == "show");
    decide(&mut s, "right", Answer::Text("go".into()))?;
    resume(&mut s)?;
    let attempt = action(&s, "right")?.attempt_id.clone();
    send(&mut s, Event::Stop)?;
    require!(
        s.wait("r", false, false, 0, None)
            .map(|(code, data)| (code, serde_json::json!(data)))
            .is_none()
    );
    let late = finish(&mut s, "right", json!({"notes":"late"}))?;
    require!(s.state.unknown()["right"] == attempt && send(&mut s, late).is_err());
    let stopped_at = s.time();
    let unknown = super::public("status", s.summary("r", false, s.time()))?;
    require!(
        unknown["progress"]["kind"] == "needsAttention"
            && unknown["attention"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["nodeId"] == "right"
                    && v["reason"] == "unknown outcome"
                    && v["attemptId"] == attempt
                    && v["outcome"] == "completed"
                    && v["requestId"].is_string())
            && unknown["unknown"]["right"] == attempt
    );
    restart(&mut s)?;
    resume(&mut s)?;
    s.apply(
        &mut super::Memory::snapshot(&s).journal(),
        "r",
        Event::Wake,
        stopped_at + 3600000,
    )?;
    decide(&mut s, "right", Answer::Approve)?;
    let mut runtime = super::Simulation::default();
    runtime.receipts.insert(
        attempt.clone(),
        Event::Reconciled {
            attempt_id: attempt,
            outcome: Outcome::Unknown {
                message: "stopped".into(),
            },
            diagnostics: super::stopped(),
        },
    );
    let mut db = super::Memory::snapshot(&s);
    s.execute(&mut runtime, &mut db.journal(), "r", Event::Resume)?;
    require!(s.state.attempts()["right"] == 3);
    let history = s.step("right");
    let original = serde_json::json!(s.inspect_attempt(&history.attempts[1], "r", true, s.time()));
    require!(original["resultKnown"] == true && original["outcome"]["outputs"]["notes"] == "late");
    let repeated = serde_json::json!(s.inspect_attempt(&history.attempts[2], "r", true, s.time()));
    require!(
        repeated["reason"]
            .as_str()
            .unwrap()
            .contains("retry approved")
            && repeated["response"]["revision"].is_string()
    );
    require!(
        history.attempts.len() == 3
            && history.attempts[1].end() == Some(stopped_at)
            && history.preferred() == Some(2)
            && history.attempts[1]
                .result
                .is_some_and(|r| matches!(r.record.event, Event::Reconciled { .. }))
    );
    send(&mut s, Event::Cancel)?;
    require!(!s.closed());
    respond(&mut s, "right", Outcome::Cancelled)?;
    require!(
        s.wait("r", false, true, 0, None)
            .map(|(code, data)| (code, serde_json::json!(data)))
            .is_some_and(|(code, v)| code == 4
                && v["progress"]["reason"].is_string()
                && v["progress"]["kind"] == "cancelled"
                && v["nextStep"].is_null())
    );
    let mut new = Session::new(s.plan.clone());
    send(
        &mut new,
        Event::Begin {
            run_id: "new".into(),
        },
    )?;
    require!(new.state.running().count() == 2 && new.state.requests().is_empty());
    Ok(s)
}

fn reserved(plan: Plan) -> Result<Session, Message> {
    let mut s = Session::new(plan);
    let mut db = super::Memory::snapshot(&s);
    s.apply(
        &mut db.journal(),
        "simulation",
        Event::Begin {
            run_id: "simulation".into(),
        },
        0,
    )?;
    Ok(s)
}

fn transferred_material() -> Result<(), Message> {
    use crate::app::ProgramStart;
    const READ: &str = "read/0/extract";
    const CHECK: &str = "read/0/verify";
    let plan = reuse_plan()?;
    let mut original = Session::new(plan.clone());
    send(
        &mut original,
        Event::Begin {
            run_id: "previous".into(),
        },
    )?;
    let id = action(&original, READ)?.attempt_id.clone();
    let end = |outcome, program_start| Event::Finished {
        attempt_id: id.clone(),
        outcome,
        diagnostics: Diagnostics {
            program_start: Some(program_start),
            ..super::stopped()
        },
    };
    let admitted = original.clone();
    let success = Outcome::Completed {
        message: "ok".into(),
        outputs: Map::from([("text".into(), json!("one"))]),
    };
    send(&mut original, end(success, ProgramStart::Confirmed))?;
    finish(&mut original, CHECK, json!({"accepted":true}))?;
    decide(&mut original, "P", Answer::Approve)?;
    send(&mut original, Event::Wake)?;
    finish(&mut original, "C", json!({"report":"ok"}))?;
    restart(&mut original)?;

    let mut next = reserved(plan)?;
    let request = action(&next, READ)?;
    let lookup = |a: &Action| {
        original.matching("previous", &original.plan.definitions["read@1"].contract, a)
    };
    let (_, fact) = lookup(request).ok_or("missing transfer")?;
    let mut changed = request.clone();
    changed.inputs.get_mut("document").unwrap().value = json!(1);
    require!(lookup(&changed).is_none());
    let mut log = crate::app::activity::Output::new(
        "simulation",
        &next.attempt(&id)?,
        crate::app::activity::Range::Tail(10),
        super::missing_output().open,
    );
    require!(
        log.tail(&next.attempt(&id)?, true, 10)
            .iter()
            .all(|line| line.kind != "gap")
    );
    send(&mut next, fact.clone())?;
    restart(&mut next)?;
    let rows = log.follow(&next.attempt(&id)?, true);
    require!(rows.len() == 1 && rows[0].status.as_deref() == Some("notApplicable"));
    let accepted = super::accepted(&next, next.state.latest(READ).unwrap(), "text")?;
    require!(
        accepted.value == "one"
            && accepted.version == 2
            && accepted.version
                != original
                    .state
                    .material(&original.plan, "read/0/extract.text")?
                    .version
            && action(&next, CHECK)?.inputs["subject"] == *accepted
            && next.state.requests().is_empty()
            && next.state.latest("C").is_none()
    );
    let attempt = next.attempt(&id)?;
    let view = json!(next.inspect_attempt(&attempt, "simulation", false, next.time()));
    let policy = &view["diagnostics"]["reuse"];
    require!(
        *policy
            == json!({"decision":"reused","reason":"matched","runId":"previous","attemptId":id})
            && *policy == json!(next.history[1].event)["diagnostics"]["reuse"]
            && attempt.site.is_none()
            && view.get("programStart").is_none()
            && view["diagnostics"].get("stdout").is_none()
    );

    let mut rejected = next.clone();
    finish(&mut rejected, CHECK, json!({"accepted":false}))?;
    require!(lookup(action(&rejected, READ)?).is_none());
    finish(&mut next, CHECK, json!({"accepted":true}))?;
    require!(next.state.requests().len() == 1 && next.state.latest("C").is_none());
    decide(&mut next, "P", Answer::Approve)?;
    send(&mut next, Event::Wake)?;
    require!(action(&next, "C")?.inputs["records"].value == json!(["one"]));

    let mut dialogue = admitted.clone();
    send(
        &mut dialogue,
        end(
            Outcome::Blocked {
                message: "question".into(),
            },
            ProgramStart::Confirmed,
        ),
    )?;
    decide(&mut dialogue, READ, Answer::Text("continue".into()))?;
    send(&mut dialogue, Event::Wake)?;
    require!(lookup(action(&dialogue, READ)?).is_none());

    // Losing an approved retry before admission must not turn its next
    // reservation into a new computation, even though no new retry is charged.
    let mut retry = admitted.clone();
    send(
        &mut retry,
        end(
            Outcome::Failed {
                message: "failed".into(),
            },
            ProgramStart::Confirmed,
        ),
    )?;
    resume(&mut retry)?;
    decide(&mut retry, READ, Answer::Approve)?;
    let mut db = super::Memory::snapshot(&retry);
    retry.apply(&mut db.journal(), "simulation", Event::Wake, retry.time())?;
    let lost = action(&retry, READ)?;
    require!(
        lost.retry.is_some() && retry.state.pending(&lost.attempt_id) && lookup(lost).is_none()
    );
    restart(&mut retry)?;
    resume(&mut retry)?;
    let restored = action(&retry, READ)?;
    require!(restored.retry.is_none() && lookup(restored).is_none());

    let mut uncertain = admitted.clone();
    let unknown = Outcome::Unknown {
        message: "no result".into(),
    };
    send(
        &mut uncertain,
        end(unknown.clone(), ProgramStart::Confirmed),
    )?;
    decide(&mut uncertain, READ, Answer::Approve)?;
    let mut db = super::Memory::snapshot(&uncertain);
    uncertain.apply(
        &mut db.journal(),
        "simulation",
        Event::Reconciled {
            attempt_id: id.clone(),
            outcome: unknown,
            diagnostics: Diagnostics {
                program_start: Some(ProgramStart::Unknown),
                ..super::stopped()
            },
        },
        uncertain.time(),
    )?;
    let evidence = json!(uncertain.inspect_attempt(
        &uncertain.attempt(&id)?,
        "simulation",
        false,
        uncertain.time()
    ));
    require!(
        evidence["programStart"] == "confirmed"
            && evidence["diagnostics"]["reuse"]["decision"] == "executed"
    );

    let no_decision = |s: &Session| -> Result<bool, Message> {
        let a = s.attempt(&id)?;
        let d = json!(s.inspect_attempt(&a, "simulation", false, s.time()));
        Ok(d["diagnostics"]["reuse"]["reason"].is_string()
            && d["diagnostics"]["reuse"].get("decision").is_none())
    };
    require!(no_decision(&admitted)?);
    for (start, outcome) in [
        (
            ProgramStart::NotStarted,
            Outcome::Unstarted {
                message: "no start".into(),
                temporary: false,
            },
        ),
        (
            ProgramStart::Unknown,
            Outcome::Unknown {
                message: "unknown".into(),
            },
        ),
    ] {
        let mut branch = admitted.clone();
        send(&mut branch, end(outcome, start))?;
        restart(&mut branch)?;
        require!(no_decision(&branch)?);
        let mut db = super::Memory::snapshot(&branch);
        require!(
            branch
                .apply(&mut db.journal(), "simulation", fact.clone(), branch.time())
                .is_err()
        );
    }
    Ok(())
}

fn ordered_materials() -> Result<(), Message> {
    let project = r#"version=2
[operations."item@1"]
kind="external"
argv=["./item"]
inputs.item={type="string"}
outputs.file={type="string",format="artifact"}
[operations."merge@1"]
kind="external"
argv=["./merge"]
reuse=true
inputs.files={type="array",items={type="string",format="artifact"}}
inputs.meta={type="object"}
outputs.file={type="string",format="artifact"}
outputs.count={type="integer"}
"#;
    let graph = r#"version=1
inputs=["files","meta"]
[[nodes]]
id="item"
uses="item@1"
foreach={from="input.files",as="item"}
[[nodes]]
id="merge"
uses="merge@1"
inputs.files={from="item.file"}
inputs.meta={from="input.meta"}
[outputs]
file={from="merge.file"}
"#;
    let catalog = Catalog::read(project, &Map::from([("merge".into(), graph.into())]))?;
    let make = |files: &str, meta: &str| -> Result<Session, Message> {
        let mut plan = catalog.plan(
            "/simulation".into(),
            "merge",
            &[format!("files={files}"), format!("meta={meta}")],
        )?;
        if let crate::app::Operation::External { program_sha256, .. } =
            &mut plan.definitions.get_mut("merge@1").unwrap().operation
        {
            *program_sha256 = Some("b".repeat(64));
        }
        let mut session = reserved(plan)?;
        let mut db = super::Memory::snapshot(&session);
        for (i, file) in session.plan.inputs["files"]
            .clone()
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            let a = action(&session, &format!("item/{i}"))?;
            let attempt_id = a.attempt_id.clone();
            let site = super::site(&session.plan, a);
            session.apply(
                &mut db.journal(),
                "simulation",
                Event::Admit {
                    attempt_id: attempt_id.clone(),
                    site,
                },
                i as u64,
            )?;
            session.apply(
                &mut db.journal(),
                "simulation",
                Event::Finished {
                    attempt_id,
                    outcome: Outcome::Completed {
                        message: "ok".into(),
                        outputs: Map::from([("file".into(), file.clone())]),
                    },
                    diagnostics: Diagnostics {
                        artifacts: Map::from([(
                            "file".into(),
                            if file == "b" { "2" } else { "1" }.repeat(64),
                        )]),
                        ..super::stopped()
                    },
                },
                i as u64,
            )?;
        }
        Ok(session)
    };
    let meta = r#"{"a":[1,2],"n":18446744073709551617}"#;
    let mut s = make(r#"["a","b","a"]"#, meta)?;
    send(&mut s, Event::Wake)?;
    let id = action(&s, "merge")?.attempt_id.clone();
    let hash = "c".repeat(64);
    send(
        &mut s,
        Event::Finished {
            attempt_id: id,
            outcome: Outcome::Completed {
                message: "ok".into(),
                outputs: Map::from([("file".into(), json!("out")), ("count".into(), json!(3))]),
            },
            diagnostics: Diagnostics {
                artifacts: Map::from([("file".into(), hash.clone())]),
                program_start: Some(crate::app::ProgramStart::Confirmed),
                ..super::stopped()
            },
        },
    )?;
    for (files, data, hit) in [
        (
            r#"["renamed","b","a"]"#,
            r#"{"n":18446744073709551617,"a":[1,2]}"#,
            true,
        ),
        (r#"["a","a","b"]"#, meta, false),
        (r#"["a","b"]"#, meta, false),
        (
            r#"["a","b","a"]"#,
            r#"{"n":18446744073709551616,"a":[1,2]}"#,
            false,
        ),
        (
            r#"["a","b","a"]"#,
            r#"{"n":18446744073709551617,"a":[2,1]}"#,
            false,
        ),
    ] {
        let mut next = make(files, data)?;
        let fact = s.matching(
            "previous",
            &next.plan.definitions["merge@1"].contract,
            action(&next, "merge")?,
        );
        require!(hit == fact.is_some());
        if let Some((_, event)) = fact {
            send(&mut next, event)?;
            let a = next.state.latest("merge").unwrap();
            let file = super::accepted(&next, a, "file")?;
            let count = super::accepted(&next, a, "count")?;
            require!(
                file.version == count.version
                    && file.artifact.as_ref() == Some(&hash)
                    && count.value == 3
            );
        }
    }
    Ok(())
}

fn package_material() -> Result<(), Message> {
    use crate::app::{Operation, PackageSources, ProgramStart, Sources};

    let build_plan =
        |pkg_sha: &str, pkg_rev: Option<&str>, other_sha: &str| -> Result<Plan, Message> {
            let sources = Sources {
                project: "version = 2\n".into(),
                workflows: Map::from([(
                    "main".into(),
                    r#"version = 1
inputs = ["text"]
[[nodes]]
id = "prep"
uses = "pkg.prepare@1"
inputs.text = { from = "input.text" }
[[nodes]]
id = "send"
uses = "other.emit@1"
inputs.text = { from = "prep.out" }
[outputs]
done = { from = "send.out" }
"#
                    .into(),
                )]),
                packages: Map::from([
                    (
                        "pkg".into(),
                        PackageSources {
                            source_sha256: "a".repeat(64),
                            commit: "1".repeat(40),
                            sha256: pkg_sha.into(),
                            rev: pkg_rev.map(str::to_owned),
                            project: r#"version = 2
[operations."prepare@1"]
kind = "external"
reuse = true
argv = ["./bin/prepare"]
inputs.text = { type = "string" }
outputs.out = { type = "string" }
"#
                            .into(),
                            workflows: Map::new(),
                        },
                    ),
                    (
                        "other".into(),
                        PackageSources {
                            source_sha256: "b".repeat(64),
                            commit: "2".repeat(40),
                            sha256: other_sha.into(),
                            rev: Some("v1.0.0".into()),
                            project: r#"version = 2
[operations."emit@1"]
kind = "external"
argv = ["./bin/emit"]
inputs.text = { type = "string" }
outputs.out = { type = "string" }
"#
                            .into(),
                            workflows: Map::new(),
                        },
                    ),
                ]),
            };
            let catalog = Catalog::read_sources(&sources)?;
            let mut plan = catalog.plan("/simulation".into(), "main", &["text=hello".into()])?;
            if let Operation::External { program_sha256, .. } =
                &mut plan.definitions.get_mut("pkg.prepare@1").unwrap().operation
            {
                *program_sha256 = Some("f".repeat(64));
            }
            Ok(plan)
        };

    let sha_v1 = "c".repeat(64);
    let sha_v2 = "d".repeat(64);
    let other_v1 = "e".repeat(64);
    let other_v2 = "9".repeat(64);

    let plan_v1 = build_plan(&sha_v1, None, &other_v1)?;
    let mut original = Session::new(plan_v1.clone());
    send(
        &mut original,
        Event::Begin {
            run_id: "pkg-prev".into(),
        },
    )?;
    let prep = action(&original, "prep")?.clone();
    require!(
        prep.assignment.package.as_deref() == Some("pkg")
            && prep.assignment.package_sha256.as_deref() == Some(sha_v1.as_str())
    );
    send(
        &mut original,
        Event::Finished {
            attempt_id: prep.attempt_id.clone(),
            outcome: Outcome::Completed {
                message: "ok".into(),
                outputs: Map::from([("out".into(), json!("ready"))]),
            },
            diagnostics: Diagnostics {
                program_start: Some(ProgramStart::Confirmed),
                ..super::stopped()
            },
        },
    )?;
    let emit = action(&original, "send")?.clone();
    // Non-reusable package operation still pins its package identity in Assignment.
    require!(
        emit.assignment.package.as_deref() == Some("other")
            && emit.assignment.package_sha256.as_deref() == Some(other_v1.as_str())
            && !emit.can_reuse()
    );
    send(
        &mut original,
        Event::Finished {
            attempt_id: emit.attempt_id.clone(),
            outcome: Outcome::Completed {
                message: "sent".into(),
                outputs: Map::from([("out".into(), json!("done"))]),
            },
            diagnostics: Diagnostics {
                program_start: Some(ProgramStart::Confirmed),
                ..super::stopped()
            },
        },
    )?;
    restart(&mut original)?;

    let attempt = original.attempt(&prep.attempt_id)?;
    let view = json!(original.inspect_attempt(&attempt, "pkg-prev", false, original.time()));
    require!(view["package"] == json!({"name": "pkg", "commit": "1".repeat(40), "sha256": sha_v1}));

    // Same package digest with updated sibling package and added rev -> reuse matches.
    let same_pkg = build_plan(&sha_v1, Some("v1.0.0"), &other_v2)?;
    let mut next_same = reserved(same_pkg)?;
    let req_same = action(&next_same, "prep")?;
    let contract = &original.plan.definitions["pkg.prepare@1"].contract;
    let (_, transferred) = original
        .matching("pkg-prev", contract, req_same)
        .ok_or("expected package reuse match")?;
    send(&mut next_same, transferred)?;
    restart(&mut next_same)?;

    // Changed package digest with identical programSha256 and inputs -> reuse MUST NOT match.
    let changed_pkg = build_plan(&sha_v2, None, &other_v1)?;
    let next_changed = reserved(changed_pkg)?;
    let req_changed = action(&next_changed, "prep")?;
    require!(
        original
            .matching("pkg-prev", contract, req_changed)
            .is_none()
    );
    Ok(())
}

pub(super) fn material(seed: u64) -> Result<Session, Message> {
    transferred_material()?;
    package_material()?;
    ordered_materials()?;
    let mut s = Session::new(plan(2, 1)?);
    send(&mut s, Event::Begin { run_id: "r".into() })?;
    for id in ["left", "right"] {
        finish(&mut s, id, json!({"notes":"ready"}))?;
    }
    let attempt_id = action(&s, AUTHOR)?.attempt_id.clone();
    let outcome = if seed.is_multiple_of(2) {
        Outcome::Completed {
            message: "missing version".into(),
            outputs: Map::from([("draft".into(), json!("draft"))]),
        }
    } else {
        Outcome::Failed {
            message: "artifact ../parent outside workspace".into(),
        }
    };
    send(
        &mut s,
        Event::Finished {
            attempt_id,
            outcome,
            diagnostics: super::stopped(),
        },
    )?;
    require!(
        s.exit_code() == 1
            && s.state.requests().is_empty()
            && ["facts", "review", "export"]
                .iter()
                .all(|id| !s.state.attempts().contains_key(*id))
    );
    restart(&mut s)?;
    Ok(s)
}

pub(super) fn attempt_timeout() -> Result<Session, Message> {
    use super::{Memory, Reply, Simulation};
    use crate::app::{Intent, ProgramStart, Status};

    let project = r#"version=2
[execution]
maxParallel=2
retry={limit=2,on=['unstarted']}
[resources]
slot=1
[operations."run@1"]
kind="command"
argv=["tool"]
[operations."ask@1"]
kind="external"
argv=["ask"]
"#;
    let graph = r#"version=1
[[nodes]]
id="a"
uses="run@1"
timeout="1s"
resources=["slot"]
[[nodes]]
id="b"
uses="run@1"
[[nodes]]
id="c"
uses="run@1"
after=["a"]
[[nodes]]
id="d"
uses="run@1"
resources=["slot"]
timeout="1s"
"#;
    let compile = |graph: &str| -> Result<Plan, Message> {
        Catalog::read(project, &Map::from([("work".into(), graph.into())]))?
            .plan("/simulation".into(), "work", &[])
            .map_err(Message::from)
    };
    for bad in ["0s", "01m", "1", "1ms", "18446744073709551615h"] {
        require!(compile(&graph.replace("1s", bad)).is_err());
    }

    let plan = compile(graph)?;
    for delay in [999, 1000, 1001] {
        let mut runtime = Simulation {
            run_id: "deadline".into(),
            ..Default::default()
        };
        for (name, elapsed) in [("a", delay), ("b", 1500), ("c", 10), ("d", 999)] {
            runtime.replies.insert(
                name.into(),
                Reply {
                    delay: elapsed,
                    ..Default::default()
                },
            );
        }
        let mut s = Session::new(plan.clone());
        runtime.begin(&mut s)?;
        s.replay()?;
        require!(
            matches!(s.state.status("b").unwrap(), Status::Succeeded { .. })
                && matches!(s.state.status("d").unwrap(), Status::Succeeded { .. })
        );
        require!(s.state.attempts()["a"] == 1 && s.state.attempts()["d"] == 1);
        if delay <= 1000 {
            require!(
                s.closed()
                    && s.attempts().iter().all(|a| !a.expired)
                    && s.state.attempts()["c"] == 1
            );
        } else {
            require!(
                !s.state.attempts().contains_key("c")
                    && s.state.requests().len() == 1
                    && s.state.expired("1:a:1")
            );
        }
    }

    let mut s = Session::new(plan);
    let mut db = Memory::snapshot(&s);
    let mut apply = |s: &mut Session, t, event| {
        s.apply(&mut db.journal(), "r", event, t)
            .map_err(Message::from)
    };
    apply(&mut s, 0, Event::Begin { run_id: "r".into() })?;
    let a = action(&s, "a")?.clone();
    let id = &a.attempt_id;
    let site = super::site(&s.plan, &a);
    let expire = |elapsed_ms| Event::AttemptTimeout {
        attempt_id: id.clone(),
        elapsed_ms,
    };
    require!(apply(&mut s, 1000, expire(1000)).is_err());
    apply(
        &mut s,
        2000,
        Event::Admit {
            attempt_id: id.clone(),
            site: site.clone(),
        },
    )?;
    apply(&mut s, 2100, Event::Pause)?;
    require!(apply(&mut s, 2999, expire(999)).is_err());
    apply(&mut s, 3000, expire(1000))?;
    require!(s.state.running().any(|v| v == id) && !s.state.attempts().contains_key("d"));
    restart(&mut s)?;
    apply(&mut s, 3001, expire(1001))?;
    apply(&mut s, 3002, Event::Stop)?;
    apply(&mut s, 3003, Event::Stop)?;
    let late = Event::Reconciled {
        attempt_id: id.clone(),
        outcome: Outcome::Completed {
            message: "late".into(),
            outputs: Map::new(),
        },
        diagnostics: Diagnostics {
            program_start: Some(ProgramStart::Confirmed),
            group_stopped: Some(true),
            ..Default::default()
        },
    };
    apply(&mut s, 3004, late.clone())?;
    require!(apply(&mut s, 3005, late).is_err());
    require!(
        s.state.unknown()["a"] == *id
            && !s.state.attempts().contains_key("c")
            && s.state.attempts()["a"] == 1
    );
    let mut events = Vec::new();
    s.events(Some(id), 0, None, |event| {
        let event = serde_json::json!(event);
        events.push(event);
        true
    });
    require!(
        events
            .iter()
            .filter(|v| v["event"]["type"] == "attempt_timeout")
            .count()
            == 1
    );
    require!(
        s.history
            .iter()
            .flat_map(|r| &r.actions)
            .filter(|i| matches!(i,Intent::Stop{attempt_id} if attempt_id==id))
            .count()
            == 1
    );
    let detail = serde_json::json!(s.inspect_attempt(&s.attempt(id)?, "r", false, s.time()));
    require!(
        detail["site"] == json!(site)
            && detail["stopReason"] == "attempt_timeout"
            && detail["timeoutMs"] == 1000
            && detail["outcome"]["status"] == "completed"
            && detail["decision"]["status"] == "blocked"
    );

    let mut question = Session::new(compile(
        "version=1\n[[nodes]]\nid='ask'\nuses='ask@1'\ntimeout='1s'",
    )?);
    send(&mut question, Event::Begin { run_id: "r".into() })?;
    respond(
        &mut question,
        "ask",
        Outcome::Blocked {
            message: "question".into(),
        },
    )?;
    let mut runtime = Simulation {
        now: 20_000,
        run_id: "r".into(),
        ..Default::default()
    };
    runtime.replies.insert(
        "ask".into(),
        Reply {
            delay: 1000,
            stdout: r#"{"status":"completed","message":"ok"}"#.into(),
            ..Default::default()
        },
    );
    decide(&mut question, "ask", Answer::Text("ok".into()))?;
    let mut store = Memory::snapshot(&question);
    question.execute(&mut runtime, &mut store.journal(), "r", Event::Resume)?;
    require!(
        question.closed()
            && question.attempts().iter().all(|a| !a.expired)
            && question.state.attempts()["ask"] == 2
    );

    for started in [false, true] {
        let mut repair = submission(2, 1)?;
        finish(&mut repair, "facts", json!({"accepted":false}))?;
        finish(&mut repair, "review", json!({"accepted":true}))?;
        let key = action(&repair, AUTHOR)?.attempt_id.clone();
        send(
            &mut repair,
            Event::AttemptTimeout {
                attempt_id: key.clone(),
                elapsed_ms: 1000,
            },
        )?;
        let outcome = if started {
            Outcome::Unknown {
                message: "interrupted".into(),
            }
        } else {
            temporary()
        };
        send(
            &mut repair,
            Event::Finished {
                attempt_id: key,
                outcome,
                diagnostics: Diagnostics {
                    program_start: Some(if started {
                        ProgramStart::Confirmed
                    } else {
                        ProgramStart::NotStarted
                    }),
                    group_stopped: Some(true),
                    ..Default::default()
                },
            },
        )?;
        require!(
            repair.state.repairs()[AUTHOR] == usize::from(started)
                && repair.state.attempts()[AUTHOR] == 2
                && repair.state.finished()
        );
        repair.replay()?;
    }
    Ok(s)
}

fn changed_path() -> Result<(), Message> {
    let catalog = Catalog::read(
        r#"version=2
[agents.codex]
executor = "codex"
[operations."write@1"]
kind="agent"
agent = "codex"
instruction="editor"
"#,
        &Map::from([(
            "one".into(),
            "version=1\n[[nodes]]\nid='write'\nuses='write@1'".into(),
        )]),
    )?;
    let mut s = Session::new(catalog.plan("/simulation".into(), "one", &[])?);
    // A driver can die after saving an unavailable program and before
    // submitting anything. There is no process receipt to read.
    let mut absent = Session::new(s.plan.clone());
    let mut store = super::Memory::snapshot(&absent);
    absent.apply(
        &mut store.journal(),
        "r",
        Event::Begin { run_id: "r".into() },
        0,
    )?;
    absent.apply(
        &mut store.journal(),
        "r",
        Event::Admit {
            attempt_id: "1:write:1".into(),
            site: crate::app::Site {
                workspace: "/simulation".into(),
                launch: crate::app::Launch::Unavailable {
                    message: "missing executable".into(),
                },
            },
        },
        1,
    )?;
    restart(&mut absent)?;
    let mut probe = super::Simulation::default();
    absent.execute(&mut probe, &mut store.journal(), "r", Event::Resume)?;
    require!(
        probe.submitted.is_empty() && absent.state.finished() && absent.state.unknown().is_empty()
    );
    require!(matches!(
        absent.attempt("1:write:1")?.result.unwrap().outcome,
        Outcome::Unstarted { .. }
    ));
    let mut runtime = super::Simulation {
        run_id: "path".into(),
        ..Default::default()
    };
    runtime
        .programs
        .insert("codex".into(), "/original/model".into());
    runtime.begin(&mut s)?;
    let original = "1:write:1";
    let inspect = |s: &Session, id: &str| -> Result<Value, Message> {
        Ok(serde_json::json!(s.inspect_attempt(
            &s.attempt(id)?,
            "path",
            false,
            s.time()
        )))
    };
    let before = inspect(&s, original)?;
    require!(before["site"]["program"] == "/original/model");
    restart(&mut s)?;

    let mut driver = super::Simulation {
        run_id: "path".into(),
        ..Default::default()
    };
    driver
        .programs
        .insert("codex".into(), "/replacement/model".into());
    driver.receipts.insert(
        original.into(),
        Event::Reconciled {
            attempt_id: original.into(),
            outcome: Outcome::Unknown {
                message: "no receipt".into(),
            },
            diagnostics: Diagnostics {
                program_start: Some(crate::app::ProgramStart::Unknown),
                ..super::stopped()
            },
        },
    );
    let mut db = super::Memory::snapshot(&s);
    s.execute(&mut driver, &mut db.journal(), "path", Event::Resume)?;
    require!(driver.submitted.is_empty() && inspect(&s, original)?["site"] == before["site"]);
    decide(&mut s, "write", Answer::Approve)?;
    let mut db = super::Memory::snapshot(&s);
    s.execute(&mut driver, &mut db.journal(), "path", Event::Resume)?;
    require!(
        driver.submitted == ["1:write:2"]
            && inspect(&s, "1:write:2")?["site"]["program"] == "/replacement/model"
            && inspect(&s, original)?["site"] == before["site"]
    );
    s.replay()
}

pub(super) fn lifecycle(seed: u64) -> Result<Session, Message> {
    result_before_release(seed.is_multiple_of(2))?;
    release_before_retry(seed)?;
    for automatic in [false, true] {
        reservation(Some(Event::Pause), automatic)?;
        reservation(Some(Event::Stop), automatic)?;
    }
    stopped_repair()?;
    withdrawn_session(seed.is_multiple_of(2))?;

    let mut s = Session::new(plan(2, 0)?);
    send(&mut s, Event::Begin { run_id: "r".into() })?;
    restart(&mut s)?;

    let mut order = ["left", "right"];
    if seed % 2 == 1 {
        order.reverse();
    }

    let [first, second] = order;
    let attempt_id = action(&s, first)?.attempt_id.clone();
    let diagnostics = Diagnostics {
        program_start: Some(crate::app::ProgramStart::Confirmed),
        group_stopped: Some(true),
        ..Default::default()
    };
    send(
        &mut s,
        Event::Reconciled {
            attempt_id: attempt_id.clone(),
            outcome: Outcome::Unknown {
                message: "missing receipt".into(),
            },
            diagnostics: diagnostics.clone(),
        },
    )?;
    let request_id = s.state.requests().keys().next().unwrap().clone();
    let answer = Event::Answer {
        request_id,
        answer: Answer::Approve,
    };
    if seed.is_multiple_of(3) {
        send(&mut s, answer.clone())?;
    }
    restart(&mut s)?;

    let action_id = attempt_id.clone();
    let receipt = Event::Reconciled {
        attempt_id,
        outcome: Outcome::Completed {
            message: "found".into(),
            outputs: Map::from([("notes".into(), json!("confirmed"))]),
        },
        diagnostics,
    };
    let mut driver = super::Simulation::default();
    driver.receipts.insert(action_id, receipt);
    let mut db = super::Memory::snapshot(&s);
    s.execute(&mut driver, &mut db.journal(), "r", Event::Resume)?;
    require!(driver.submitted.is_empty());
    if !seed.is_multiple_of(3) {
        require!(send(&mut s, answer).is_err());
    }
    require!(s.state.requests().is_empty() && s.step(first).attempts.len() == 1);

    let mut restored = Session::restore(s.plan.clone(), s.history.clone())?;
    for session in [&mut s, &mut restored] {
        finish(session, second, json!({"notes":"other"}))?;
        resume(session)?;
    }
    require!(action(&s, AUTHOR)? == action(&restored, AUTHOR)?);
    require!(action(&s, AUTHOR)?.inputs[first].value == "confirmed");

    let nodes = json!(&s.plan.nodes);
    require!(nodes[AUTHOR]["maxRepairs"] == 0 && nodes["left"].get("maxRepairs").is_none());
    Ok(s)
}

fn delayed_retry() -> Result<(), Message> {
    use super::{Memory, Simulation};
    use crate::app::{AgentFact, ProgramStart, Status, Storage};
    let plan = |other: &str| -> Result<Plan, Message> {
        Ok(Catalog::read("version=2\n[execution]\nretry={limit=2,on=['transient','unstarted'],delay='2s'}\n[resources]\nseat=1\n[agents.claude]\nexecutor='claude'\nargs=['--same']\n[operations.'a@1']\nkind='agent'\nagent='claude'\ninstruction='work'",
            &Map::from([("work".into(),format!("version=1\n[[nodes]]\nid='a'\nuses='a@1'\nresources=['seat']\n{other}"))]))?.plan("/simulation".into(),"work",&[])?)
    };
    let apply = |s: &mut Session, time, event| -> Result<(), Message> {
        let mut db = Memory::snapshot(s);
        s.apply(&mut db.journal(), "simulation", event, time)
            .map_err(Message::from)
    };
    let start = |other: &str| -> Result<Session, Message> {
        let mut s = Session::new(plan(other)?);
        send(
            &mut s,
            Event::Begin {
                run_id: "simulation".into(),
            },
        )?;
        Ok(s)
    };
    for evidence in [
        Diagnostics {
            exit_code: Some(0),
            ..super::stopped()
        },
        Diagnostics {
            pipe_errors: vec!["pipe".into()],
            ..super::stopped()
        },
        Diagnostics {
            conflict_versions: Some(Err("changed".into())),
            ..super::stopped()
        },
    ] {
        let mut conflict = start("")?;
        let a = action(&conflict, "a")?.clone();
        apply(&mut conflict, 50, finished(&a, temporary()))?;
        apply(
            &mut conflict,
            100,
            Event::Reconciled {
                attempt_id: a.attempt_id,
                outcome: temporary(),
                diagnostics: evidence,
            },
        )?;
        apply(&mut conflict, 2200, Event::Wake)?;
        require!(
            conflict.state.attempts()["a"] == 1
                && matches!(conflict.state.status("a"), Some(Status::Failed { .. }))
        );
    }
    // A session or an exit was already seen. A later "not started" must not
    // open the automatic retry that is meant for a program that never ran.
    let mut seen = start("")?;
    let a = action(&seen, "a")?.clone();
    for (time, outcome, diagnostics) in [
        (
            50,
            Outcome::Unknown {
                message: "interrupted".into(),
            },
            Diagnostics {
                session: Some("seen".into()),
                exit_code: Some(1),
                group_stopped: Some(false),
                ..Default::default()
            },
        ),
        (100, temporary(), super::stopped()),
    ] {
        let event = Event::Reconciled {
            attempt_id: a.attempt_id.clone(),
            outcome,
            diagnostics: Diagnostics {
                program_start: None,
                ..diagnostics
            },
        };
        apply(&mut seen, time, event)?;
    }
    apply(&mut seen, 2200, Event::Wake)?;
    let (_, saved) = seen.state.receipt(&a.attempt_id).ok_or("missing receipt")?;
    require!(
        saved.session.as_deref() == Some("seen")
            && saved.exit_code == Some(1)
            && seen.state.attempts()["a"] == 1
            && matches!(seen.state.status("a"), Some(Status::Failed { .. }))
    );
    let mut invalid = start("retry={limit=1,on=['invalidResponse'],delay='2s'}")?;
    for (time, message) in [(100, "first"), (400, "reworded")] {
        apply(
            &mut invalid,
            time,
            Event::Reconciled {
                attempt_id: "1:a:1".into(),
                outcome: Outcome::Completed {
                    message: message.into(),
                    outputs: Map::from([("extra".into(), json!(1))]),
                },
                diagnostics: Diagnostics {
                    session: Some("malformed".into()),
                    agent_fact: Some(AgentFact::Response),
                    ..super::answers::diagnostics(0, 0, String::new())
                },
            },
        )?;
    }
    let attempt = invalid.attempt("1:a:1")?;
    let evidence = json!(invalid.inspect_attempt(&attempt, "simulation", true, 400));
    require!(evidence["recordedAt"] == 100 && evidence["decision"]["status"] == "waiting");
    let mut damaged = invalid.clone();
    apply(
        &mut damaged,
        500,
        Event::Reconciled {
            attempt_id: attempt.action.attempt_id.clone(),
            outcome: attempt.result.unwrap().outcome.clone(),
            diagnostics: Diagnostics {
                pipe_errors: vec!["pipe".into()],
                ..super::stopped()
            },
        },
    )?;
    restart(&mut damaged)?;
    let p = damaged.retry_proposal("simulation", "a")?;
    let info = json!(damaged.inspect_attempt(&damaged.attempt("1:a:1")?, "simulation", false, 500));
    require!(info["session"]["status"] == "unknown" && p.session_choices.len() == 1);
    apply(&mut invalid, 2100, Event::Wake)?;
    require!(invalid.state.attempts()["a"] == 2);
    let mut s = start("")?;
    let first = action(&s, "a")?.clone();
    let mut failure = finished(&first, temporary());
    if let Event::Finished { diagnostics, .. } = &mut failure {
        diagnostics.group_stopped = Some(false);
    }
    apply(&mut s, 100, failure)?;
    require!(s.state.running().count() == 1 && s.state.retries().is_empty());
    let release = Event::Reconciled {
        attempt_id: first.attempt_id.clone(),
        outcome: temporary(),
        diagnostics: super::stopped(),
    };
    apply(&mut s, 500, release.clone())?;
    apply(&mut s, 800, release)?;
    let wait = json!([
        "wait",
        "--run",
        "simulation",
        "--for",
        "attention,completed",
        "--json"
    ]);
    for live in [true, false, true] {
        restart(&mut s)?;
        let before = s.history.len();
        let status = super::public("status", s.summary("simulation", live, 2499))?;
        let inspect = super::public("inspect", s.inspect_at("a", "simulation", live, 2499)?)?;
        let delay = &status["waits"]["a"][0];
        require!(
            delay["kind"] == "retryDelay"
                && delay["number"] == 1
                && delay["limit"] == 2
                && delay["cause"] == "unstarted"
                && delay["attemptId"] == first.attempt_id
                && delay["dueAt"] == 2500
                && inspect["nodes"]["a"]["waits"] == status["waits"]["a"]
        );
        if live {
            require!(
                status["attention"] == json!([])
                    && status["nextRead"] == wait
                    && inspect["nextRead"] == wait
                    && s.wait("simulation", true, true, 2499, None).is_none()
            );
        } else {
            require!(
                status["waits"]["a"][1]["kind"] == "noDriver" && status["nextStep"][0] == "resume"
            );
        }
        require!(s.history.len() == before && s.retry_proposal("simulation", "a").is_err());
    }
    let mut blocked = s.clone();
    apply(
        &mut blocked,
        900,
        Event::Reconciled {
            attempt_id: first.attempt_id.clone(),
            outcome: temporary(),
            diagnostics: Diagnostics {
                irreversible_effect: true,
                ..super::stopped()
            },
        },
    )?;
    apply(&mut blocked, 2600, Event::Wake)?;
    require!(
        matches!(blocked.state.status("a"), Some(Status::Failed { .. }))
            && blocked.state.attempts()["a"] == 1
    );
    let mut late = s.clone();
    apply(
        &mut late,
        900,
        Event::Reconciled {
            attempt_id: first.attempt_id.clone(),
            outcome: Outcome::Completed {
                message: "late".into(),
                outputs: Map::new(),
            },
            diagnostics: Diagnostics {
                program_start: Some(ProgramStart::Confirmed),
                ..super::stopped()
            },
        },
    )?;
    require!(late.closed() && late.state.attempts()["a"] == 1);
    for event in [Event::Pause, Event::Stop, Event::Cancel] {
        let mut paused = s.clone();
        apply(&mut paused, 1000, event.clone())?;
        if event == Event::Cancel {
            require!(paused.closed() && paused.state.retry_deadlines().next().is_none());
            continue;
        }
        apply(&mut paused, 2700, Event::Wake)?;
        require!(
            paused.state.attempts()["a"] == 1
                && json!(paused.summary("simulation", true, 2700))["waits"]["a"][0]["kind"]
                    == "pause"
        );
        let mut db = Memory::snapshot(&paused);
        let mut restored = db.read("simulation")?;
        let mut driver = Simulation {
            now: 2800,
            ..Default::default()
        };
        restored.execute(&mut driver, &mut db.journal(), "simulation", Event::Resume)?;
        require!(driver.now == 2800 && driver.submitted == ["1:a:2"]);
    }

    let mut occupied = start("[[nodes]]\nid='b'\nuses='a@1'\nresources=['seat']")?;
    respond(&mut occupied, "a", temporary())?;
    require!(action(&occupied, "b").is_ok());
    apply(&mut occupied, 2000, Event::Wake)?;
    let status = json!(occupied.summary("simulation", true, 2000));
    require!(
        status["waits"]["a"][0]["kind"] == "maxParallel"
            && status["waits"]["a"][1]["kind"] == "resource"
    );
    finish(&mut occupied, "b", json!({}))?;
    require!(action(&occupied, "a")?.attempt_id == "1:a:2");

    apply(&mut s, 2499, Event::Wake)?;
    require!(s.state.attempts()["a"] == 1 && s.state.retries().is_empty());
    let mut driver = Simulation {
        now: 2499,
        ..Default::default()
    };
    let mut db = Memory::snapshot(&s);
    s = db.read("simulation")?;
    s.execute(&mut driver, &mut db.journal(), "simulation", Event::Resume)?;
    require!(driver.now == 2500 && driver.submitted == ["1:a:2"] && s.state.requests().is_empty());
    let transient = |s: &Session| -> Result<Event, Message> {
        Ok(Event::Finished {
            attempt_id: action(s, "a")?.attempt_id.clone(),
            outcome: super::queue::failed(),
            diagnostics: Diagnostics {
                agent_fact: Some(AgentFact::Transient { status: 429 }),
                program_start: Some(ProgramStart::Confirmed),
                session: Some("busy".into()),
                exit_code: Some(1),
                ..super::stopped()
            },
        })
    };
    let mut manual = s.clone();
    respond(&mut manual, "a", super::queue::failed())?;
    let retry = manual.retry_proposal("simulation", "a")?;
    send(&mut manual, retry.event(0))?;
    let failure = transient(&manual)?;
    send(&mut manual, failure)?;
    check_turn(&manual, "a", 4, &[1, 2, 3, 4], 2)?;
    for n in 1..=2 {
        let a = action(&s, "a")?;
        let r = json!(a.retry);
        require!(
            r["kind"] == "automatic"
                && r["number"] == n
                && r["limit"] == 2
                && r["dueAt"] == 500 + n * 2000
                && r["attemptId"] == format!("1:a:{n}")
                && a.assignment == first.assignment
        );
        if n == 2 {
            require!(a.session.as_deref() == Some("busy") && r["cause"] == "transient");
        }
        let failure = transient(&s)?;
        send(&mut s, failure)?;
    }
    check_turn(&s, "a", 3, &[1, 2, 3], 2)?;
    require!(
        s.retry_proposal("simulation", "a").is_ok()
            && s.state
                .retry_block("1:a:3")
                .is_some_and(|b| b.english() == "The automatic retry limit is used up")
    );
    s.replay()
}

fn reservation(interrupt: Option<Event>, automatic: bool) -> Result<(), Message> {
    use super::{BeforeAdmission, Memory, Simulation, Storage, site};
    use crate::app::Error;
    let run = "simulation";
    let mut s = Session::new(plan(2, 1)?);
    send(&mut s, Event::Begin { run_id: run.into() })?;
    finish(&mut s, "right", json!({"notes":"ok"}))?;
    let mut db = Memory::snapshot(&s);
    let event = if automatic {
        finished(action(&s, "left")?, temporary())
    } else {
        respond(
            &mut s,
            "left",
            Outcome::Unstarted {
                message: "refused".into(),
                temporary: false,
            },
        )?;
        db = Memory::snapshot(&s);
        s.retry_proposal(run, "left")?.event(0)
    };
    let cursor = s.history.len();
    db.reject = true;
    require!(
        matches!(
            s.apply(&mut db.journal(), run, event.clone(), s.time()),
            Err(Error::Storage(_))
        ) && s.history.len() == cursor
            && s.state.retries().is_empty()
    );
    db.reject = false;
    db.lose_reply = !automatic;
    db.before_admission = Some(BeforeAdmission::Failure);
    let mut driver = Simulation::default();
    let result = s.execute(&mut driver, &mut db.journal(), run, event);
    require!(matches!(result, Err(Error::Storage(_))) && driver.submitted.is_empty());
    check_turn(&s, "left", 2, &[1], usize::from(automatic))?;
    let second = action(&s, "left")?;
    let t2 = second.attempt_id.clone();
    let late = Event::Admit {
        attempt_id: t2.clone(),
        site: site(&s.plan, second),
    };
    let paused = interrupt == Some(Event::Pause);
    if let Some(event) = interrupt {
        s.apply(&mut db.journal(), run, event, s.time())?;
        require!(
            s.apply(&mut db.journal(), run, late.clone(), s.time())
                .is_err()
        );
    }
    let mut restored = db.read(run)?;
    let mut next = Simulation::default();
    restored.execute(&mut next, &mut db.journal(), run, Event::Resume)?;
    if paused {
        check_turn(&restored, "left", 2, &[1, 2], usize::from(automatic))?;
    } else {
        check_turn(&restored, "left", 3, &[1, 3], usize::from(automatic))?;
        no_launch(&restored, &t2)?;
        require!(
            restored
                .apply(&mut db.journal(), run, late, restored.time())
                .is_err()
        );
    }
    require!(
        restored
            .history
            .iter()
            .filter(|r| matches!(r.event, Event::Retry { .. }))
            .count()
            == usize::from(!automatic)
            && restored
                .step("left")
                .attempts
                .iter()
                .filter(|a| a.action.retry.is_some())
                .count()
                == 1
            && restored.state.requests().is_empty()
    );
    restored.replay()
}

fn lost_before_admission(s: &Session) -> Result<(), Message> {
    use super::{BeforeAdmission, Memory, Simulation, Storage, site};
    use crate::app::{Error, Mode};

    let run = "lease";
    let mut db = Memory::snapshot(s);
    let mut driver = Simulation::default();
    db.before_admission = Some(BeforeAdmission::Failure);
    let mut prior = db.read(run)?;
    let result = prior.execute(&mut driver, &mut db.journal(), run, Event::Resume);
    require!(matches!(result, Err(Error::Storage(_))) && driver.submitted.is_empty());

    let mut restored = db.read(run)?;
    check_turn(&restored, "left", 2, &[1], 0)?;
    let second = action(&restored, "left")?;
    let id = second.attempt_id.clone();
    let late = Event::Admit {
        attempt_id: id.clone(),
        site: site(&restored.plan, second),
    };
    require!(restored.state.mode() == Mode::Normal && restored.state.pending(&id));

    let mut replacement = Simulation::default();
    restored.execute(&mut replacement, &mut db.journal(), run, Event::Resume)?;
    check_turn(&restored, "left", 3, &[1, 3], 0)?;
    no_launch(&restored, &id)?;
    let step = restored.step("left");
    let [question] = step.questions.as_slice() else {
        return Err("INV-021: expected a single question before recovery".into());
    };
    require!(matches!(
        question.resolution(&restored),
        Some((_, Some(Answer::Approve)))
    ));
    let third = action(&restored, "left")?;
    require!(replacement.submitted == [third.attempt_id.clone()]);
    let count = restored.history.len();
    let result = restored.apply(&mut db.journal(), run, late, restored.time());
    require!(matches!(result, Err(Error::Request(_))) && restored.history.len() == count);
    restored.replay()
}

fn release_before_retry(seed: u64) -> Result<(), Message> {
    use crate::app::{ProgramStart, Status};

    let mut s = Session::new(plan(1, 1)?);
    send(
        &mut s,
        Event::Begin {
            run_id: "lease".into(),
        },
    )?;
    let id = action(&s, "left")?.attempt_id.clone();
    let lost = Outcome::Unknown {
        message: "possible write".into(),
    };
    let mut evidence = Diagnostics {
        program_start: Some(ProgramStart::Unknown),
        group_stopped: seed.is_multiple_of(2).then_some(false),
        ..Default::default()
    };

    send(
        &mut s,
        Event::Finished {
            attempt_id: id.clone(),
            outcome: lost.clone(),
            diagnostics: evidence.clone(),
        },
    )?;
    restart(&mut s)?;
    resume(&mut s)?;
    require!(s.state.running().eq([&id]) && s.step("right").attempts.is_empty());
    let busy = serde_json::json!(s.summary("lease", true, s.time()));
    let detail = serde_json::json!(s.inspect_attempt(&s.attempt(&id)?, "lease", true, s.time()));
    require!(
        busy["counts"]["active"] == 1
            && busy["executors"][0]["attemptId"] == id
            && detail["state"] == "issued"
            && detail["resultKnown"] == false
            && detail["finishedAt"]["status"] == "pending"
    );
    require!(s.state.requests().is_empty());

    evidence.group_stopped = Some(true);
    let released = Event::Reconciled {
        attempt_id: id.clone(),
        outcome: lost,
        diagnostics: evidence.clone(),
    };
    send(&mut s, released.clone())?;
    let question = s.state.requests().keys().next().unwrap().clone();
    evidence.program_start = Some(ProgramStart::Confirmed);
    let updated = Event::Reconciled {
        attempt_id: id.clone(),
        outcome: Outcome::Unknown {
            message: "possible write".into(),
        },
        diagnostics: evidence.clone(),
    };
    send(&mut s, updated.clone())?;
    let count = s.history.len();
    send(&mut s, updated)?;
    require!(
        s.history.len() == count
            && s.show(&question).is_some()
            && serde_json::json!(s.inspect_attempt(&s.attempt(&id)?, "lease", true, s.time()))["programStart"]
                == "confirmed"
    );
    decide(&mut s, "left", Answer::Approve)?;
    restart(&mut s)?;
    resume(&mut s)?;
    require!(s.step("left").attempts.len() == 1 && s.state.verifying("left"));

    finish(&mut s, "right", json!({"notes":"independent"}))?;
    send(&mut s, released)?;
    lost_before_admission(&s)?;
    resume(&mut s)?;
    let repeated = action(&s, "left")?.attempt_id.clone();
    require!(id != repeated && s.state.retries().is_empty());
    require!(!s.state.withdrawn(&repeated));

    evidence.exit_code = Some(1);
    send(
        &mut s,
        Event::Finished {
            attempt_id: repeated.clone(),
            outcome: Outcome::Failed {
                message: "command refused".into(),
            },
            diagnostics: evidence,
        },
    )?;
    require!(
        matches!(s.state.status("left"),Some(Status::Failed{reason}) if reason.english()=="command refused")
    );
    require!(s.state.unknown().is_empty() && s.state.requests().is_empty());
    check_turn(&s, "left", 2, &[1, 2], 0)?;
    require!(s.step("right").attempts.len() == 1);
    let failure =
        serde_json::json!(s.inspect_attempt(&s.attempt(&repeated)?, "lease", true, s.time()));
    require!(failure["resultKnown"] == true && failure["programStart"] == "confirmed");
    s.replay()
}

fn stopped_repair() -> Result<(), Message> {
    use crate::app::ProgramStart;

    let mut s = submission(2, 1)?;
    finish(&mut s, "review", json!({"accepted":true}))?;
    finish(&mut s, "facts", json!({"accepted":false}))?;
    let attempt_id = action(&s, AUTHOR)?.attempt_id.clone();
    send(&mut s, Event::Stop)?;
    restart(&mut s)?;
    send(
        &mut s,
        Event::Reconciled {
            attempt_id: attempt_id.clone(),
            outcome: Outcome::Unstarted {
                message: "probe stopped".into(),
                temporary: false,
            },
            diagnostics: Diagnostics {
                program_start: Some(ProgramStart::NotStarted),
                ..super::stopped()
            },
        },
    )?;
    require!(
        s.state.repairs()[AUTHOR] == 0 && s.state.author_repairs(AUTHOR) == 0 && s.state.finished()
    );
    resume(&mut s)?;
    decide(&mut s, AUTHOR, Answer::Approve)?;
    resume(&mut s)?;

    let next = action(&s, AUTHOR)?;
    require!(
        next.attempt_id != attempt_id
            && next.session.is_some()
            && matches!(next.turn, Turn::Repair { .. })
    );
    require!(s.state.repairs()[AUTHOR] == 1 && s.state.author_repairs(AUTHOR) == 1);
    send(
        &mut s,
        Event::AttemptTimeout {
            attempt_id,
            elapsed_ms: 1000,
        },
    )?;
    require!(s.attempts().iter().all(|a| !a.expired));

    let mut lost = Session::restore(s.plan.clone(), s.history.clone())?;
    respond(
        &mut lost,
        AUTHOR,
        Outcome::Lost {
            message: "missing session".into(),
        },
    )?;
    require!(action(&lost, AUTHOR)?.session.is_none() && lost.state.retries().is_empty());
    respond(
        &mut lost,
        AUTHOR,
        Outcome::Unstarted {
            message: "probe failed".into(),
            temporary: false,
        },
    )?;
    require!(
        lost.state.repairs()[AUTHOR] == 0
            && lost.state.author_repairs(AUTHOR) == 0
            && lost.state.finished()
    );
    lost.replay()?;

    respond(
        &mut s,
        AUTHOR,
        Outcome::Blocked {
            message: "clarify".into(),
        },
    )?;
    decide(&mut s, AUTHOR, Answer::Text("context".into()))?;
    restart(&mut s)?;
    resume(&mut s)?;
    require!(
        matches!(action(&s, AUTHOR)?.turn, Turn::Answer { .. })
            && s.state.repairs()[AUTHOR] == 1
            && s.state.author_repairs(AUTHOR) == 1
    );
    respond(&mut s, AUTHOR, temporary())?;
    respond(&mut s, AUTHOR, temporary())?;
    require!(
        s.state.repairs()[AUTHOR] == 1
            && s.state.author_repairs(AUTHOR) == 1
            && s.state.retries()[AUTHOR] == 1
    );
    s.replay()
}

fn withdrawn_session(late: bool) -> Result<(), Message> {
    let mut s = Session::new(plan(1, 1)?);
    send(
        &mut s,
        Event::Begin {
            run_id: "withdrawn".into(),
        },
    )?;
    let attempt_id = action(&s, "left")?.attempt_id.clone();
    send(&mut s, Event::Stop)?;

    let diagnostics = Diagnostics {
        session: Some("retired".into()),
        program_start: Some(crate::app::ProgramStart::Confirmed),
        ..super::stopped()
    };
    let completed = || Outcome::Completed {
        message: "late".into(),
        outputs: Map::from([("notes".into(), json!("old"))]),
    };

    if late {
        respond(
            &mut s,
            "left",
            Outcome::Unknown {
                message: "stopped".into(),
            },
        )?;
        decide(&mut s, "left", Answer::Approve)?;
        send(
            &mut s,
            Event::Reconciled {
                attempt_id,
                outcome: completed(),
                diagnostics: diagnostics.clone(),
            },
        )?;
    } else {
        send(
            &mut s,
            Event::Finished {
                attempt_id,
                outcome: Outcome::Failed {
                    message: "refused".into(),
                },
                diagnostics: diagnostics.clone(),
            },
        )?;
    }
    restart(&mut s)?;
    resume(&mut s)?;
    if late {
        require!(action(&s, "left")?.session.is_none() && s.step("left").attempts.len() == 2);
        finish(&mut s, "left", json!({"notes":"new"}))?;
    }

    let attempt_id = action(&s, "right")?.attempt_id.clone();
    send(
        &mut s,
        Event::Finished {
            attempt_id,
            outcome: completed(),
            diagnostics,
        },
    )?;
    require!(
        matches!(s.state.status("right"),Some(crate::app::Status::Failed{reason}) if reason.english().contains("reused a session"))
    );
    let reused = &s.step("right").attempts[0];
    require!(
        json!(s.inspect_attempt(reused, "simulation", false, s.time()))["session"]["status"]
            == "unknown"
    );
    s.replay()
}

fn result_before_release(missing: bool) -> Result<(), Message> {
    let mut s = Session::new(plan(1, 1)?);
    send(
        &mut s,
        Event::Begin {
            run_id: "split".into(),
        },
    )?;
    let key = action(&s, "left")?.attempt_id.clone();
    send(
        &mut s,
        Event::Finished {
            attempt_id: key.clone(),
            outcome: Outcome::Completed {
                message: "original".into(),
                outputs: Map::from([("notes".into(), json!("saved"))]),
            },
            diagnostics: Diagnostics {
                program_start: Some(crate::app::ProgramStart::Confirmed),
                group_stopped: Some(false),
                ..Default::default()
            },
        },
    )?;
    restart(&mut s)?;
    require!(s.state.running().eq([&key]) && s.step("right").attempts.is_empty());
    send(
        &mut s,
        Event::Reconciled {
            attempt_id: key.clone(),
            outcome: if missing {
                Outcome::Unknown {
                    message: "no receipt".into(),
                }
            } else {
                Outcome::Completed {
                    message: "same result".into(),
                    outputs: Map::from([("notes".into(), json!("saved"))]),
                }
            },
            diagnostics: super::stopped(),
        },
    )?;
    resume(&mut s)?;
    let view = serde_json::json!(s.inspect_attempt(&s.attempt(&key)?, "split", true, s.time()));
    require!(
        view["resultKnown"] == true
            && view["groupStopped"] == true
            && view["programStart"] == "confirmed"
    );
    require!(s.state.requests().is_empty() && s.step("left").attempts.len() == 1);
    finish(&mut s, "right", json!({"notes":"other"}))?;
    require!(action(&s, AUTHOR)?.inputs["left"].value == "saved");
    s.replay()
}

pub(super) fn list_plan(workflow: &str, count: usize) -> Result<Plan, Message> {
    let workflows = Map::from([
        (
            "parallel-join".into(),
            include_str!("../../scenarios/foreach/workflows/parallel-join.toml").into(),
        ),
        (
            "nested-join".into(),
            include_str!("../../scenarios/foreach/workflows/nested-join.toml").into(),
        ),
        (
            "review".into(),
            include_str!("../../scenarios/foreach/workflows/review.toml").into(),
        ),
    ]);
    let items = json!((0..count).collect::<Vec<_>>());
    Catalog::read(
        include_str!("../../scenarios/foreach/autopilot.toml"),
        &workflows,
    )?
    .plan(
        "/simulation".into(),
        workflow,
        &[format!("documents={items}")],
    )
    .map_err(Message::from)
}

pub(super) fn list_join(workflow: &str, count: usize) -> Result<(), Message> {
    let nested = workflow == "nested-join";
    let mut s = Session::new(list_plan(workflow, count)?);
    send(
        &mut s,
        Event::Begin {
            run_id: "simulation".into(),
        },
    )?;
    for i in (0..count).rev() {
        let member = format!("read/{i}");
        let id = if nested {
            format!("{member}/extract")
        } else {
            member.clone()
        };
        require!(action(&s, &id)?.inputs["document"].value == i);
        if !nested && i == 6 {
            respond(
                &mut s,
                &id,
                Outcome::Failed {
                    message: "document seven".into(),
                },
            )?;
        } else {
            finish(&mut s, &id, json!({"text":i.to_string()}))?;
            if nested {
                let check = format!("{member}/verify");
                if i == 0 {
                    finish(&mut s, &check, json!({"accepted":false}))?;
                    require!(
                        s.state.material(&s.plan, "read.text").is_err()
                            && s.state.requests().is_empty()
                    );
                    finish(&mut s, &id, json!({"text":"0"}))?;
                }
                finish(&mut s, &check, json!({"accepted":true}))?;
            }
        }
        require!(s.state.latest("C").is_none());
    }
    restart(&mut s)?;
    if !nested {
        require!(s.exit_code() == 1 && s.state.material(&s.plan, "read.text").is_err());
        resume(&mut s)?;
        require!(s.state.requests().len() == 1 && s.state.running().next().is_none());
        decide(&mut s, "read/6", Answer::Approve)?;
        resume(&mut s)?;
        require!(s.state.running().count() == 1 && s.state.latest("C").is_none());
        finish(&mut s, "read/6", json!({"text":"6"}))?;
    }
    restart(&mut s)?;
    let group = s.state.material(&s.plan, "read.text")?;
    let members = &group.collection.as_ref().ok_or("missing members")?.members;
    require!(members.len() == count && group.attempt_id.is_none() && group.version > 0);
    require!(group.value == json!((0..count).map(|i| i.to_string()).collect::<Vec<_>>()));
    for (i, m) in members.iter().enumerate() {
        let id = if nested {
            format!("read/{i}/extract")
        } else {
            format!("read/{i}")
        };
        let attempts = s
            .history
            .iter()
            .flat_map(|r| &r.actions)
            .filter(|a| matches!(a,crate::app::Intent::Start(a) if a.node_id==id))
            .count();
        require!(attempts == 1 + usize::from(if nested { i == 0 } else { i == 6 }));
        let output = super::accepted(&s, s.state.latest(&id).ok_or("missing read")?, "text")?;
        require!(
            m.source == output.source
                && m.version == output.version
                && m.attempt_id == output.attempt_id
        );
    }
    if nested {
        let members = s.plan.nodes["read"]
            .foreach
            .as_ref()
            .and_then(|g| g.members.as_ref())
            .ok_or("missing static workflow members")?;
        let mc = s.member_counts(members);
        require!(mc.total == count && mc.succeeded == count && mc.ready() == count);
        let q = s
            .state
            .requests()
            .values()
            .next()
            .ok_or("no collection approval")?;
        require!(q.inputs["subject"] == group && q.node_id == "P");
        decide(&mut s, "P", Answer::Approve)?;
        restart(&mut s)?;
        require!(s.state.material(&s.plan, "P.subject")? == group);
        send(&mut s, Event::Wake)?;
    }
    require!(action(&s, "C")?.inputs["records"] == group);
    finish(&mut s, "C", json!({"report":"ready"}))?;
    restart(&mut s)?;
    require!(
        s.exit_code() == 0
            && s.history
                .iter()
                .flat_map(|r| &r.actions)
                .filter(|a| matches!(a,crate::app::Intent::Start(a) if a.node_id=="C"))
                .count()
                == 1
    );
    Ok(())
}

pub(super) fn dynamic_list_plan(max_parallel: usize) -> Result<Plan, Message> {
    let project = format!(
        r#"version = 2
[execution]
maxParallel = {max_parallel}

[operations."search@1"]
kind = "external"
argv = ["search"]
outputs.documents = {{ type = "array", items = {{ type = "integer" }}, maxItems = 20 }}

[operations."read@1"]
kind = "external"
argv = ["read-document"]
inputs.document = {{ type = "integer", minimum = 0 }}
outputs.text = {{ type = "string" }}

[operations."report@1"]
kind = "external"
argv = ["report"]
inputs.records = {{ type = "array", items = {{ type = "string" }} }}
outputs.report = {{ type = "string" }}
"#
    );
    let graph = r#"version = 1
[[nodes]]
id = "search"
uses = "search@1"

[[nodes]]
id = "read"
uses = "read@1"
foreach = { from = "search.documents", as = "document" }

[[nodes]]
id = "C"
uses = "report@1"
inputs.records = { from = "read.text" }

[outputs]
report = { from = "C.report" }
"#;
    Catalog::read(&project, &Map::from([("dynamic".into(), graph.into())]))?
        .plan("/simulation".into(), "dynamic", &[])
        .map_err(Message::from)
}

pub(super) fn dynamic_list_join() -> Result<(), Message> {
    // 1. 20 discovered items with duplicates, reverse completion, #7 fails, recovery + retry only #7.
    let mut s = Session::new(dynamic_list_plan(20)?);
    send(
        &mut s,
        Event::Begin {
            run_id: "simulation".into(),
        },
    )?;
    require!(
        s.history[0].actions.len() == 1
            && action(&s, "search")?.node_id == "search"
            && s.plan.nodes["read"]
                .foreach
                .as_ref()
                .unwrap()
                .members
                .is_none()
            && s.state.latest("C").is_none()
    );
    let mut values: Vec<i64> = (0..20).collect();
    values[19] = 6; // duplicate value at index 6 and index 19
    finish(&mut s, "search", json!({"documents": values}))?;
    let expected_members: Vec<_> = (0..20).map(|i| format!("read/{i}")).collect();
    require!(
        s.plan.nodes["read"]
            .foreach
            .as_ref()
            .unwrap()
            .members
            .as_ref()
            == Some(&expected_members)
            && s.pinned.nodes["read"]
                .foreach
                .as_ref()
                .unwrap()
                .members
                .is_none()
            && s.state.latest("C").is_none()
    );
    for i in (0..20).rev() {
        let id = format!("read/{i}");
        require!(action(&s, &id)?.inputs["document"].value == values[i]);
        if i == 6 {
            respond(
                &mut s,
                &id,
                Outcome::Failed {
                    message: "document seven".into(),
                },
            )?;
        } else {
            finish(&mut s, &id, json!({"text": format!("{i}:{}", values[i])}))?;
        }
        require!(s.state.latest("C").is_none());
    }
    restart(&mut s)?;
    require!(s.exit_code() == 1 && s.state.material(&s.plan, "read.text").is_err());
    resume(&mut s)?;
    require!(s.state.requests().len() == 1 && s.state.running().next().is_none());
    decide(&mut s, "read/6", Answer::Approve)?;
    resume(&mut s)?;
    require!(s.state.running().count() == 1 && s.state.latest("C").is_none());
    finish(&mut s, "read/6", json!({"text": "6:6"}))?;
    restart(&mut s)?;

    let group = s.state.material(&s.plan, "read.text")?;
    let members = &group.collection.as_ref().ok_or("missing members")?.members;
    let expected_texts: Vec<_> = (0..20).map(|i| format!("{i}:{}", values[i])).collect();
    require!(
        members.len() == 20
            && group.attempt_id.is_none()
            && group.version > 0
            && group.value == json!(expected_texts)
    );
    let starts_of = |session: &Session, node: &str| {
        session
            .history
            .iter()
            .flat_map(|r| &r.actions)
            .filter(|a| matches!(a, crate::app::Intent::Start(a) if a.node_id == node))
            .count()
    };
    require!(starts_of(&s, "search") == 1);
    for (i, m) in members.iter().enumerate() {
        let id = format!("read/{i}");
        require!(starts_of(&s, &id) == 1 + usize::from(i == 6));
        let output = super::accepted(&s, s.state.latest(&id).ok_or("missing read")?, "text")?;
        require!(
            m.source == output.source
                && m.version == output.version
                && m.attempt_id == output.attempt_id
        );
    }
    require!(action(&s, "C")?.inputs["records"] == group);
    finish(&mut s, "C", json!({"report": "ready"}))?;
    restart(&mut s)?;
    let inspected = serde_json::json!(s.inspect("read", "simulation", false)?);
    require!(
        s.exit_code() == 0
            && starts_of(&s, "C") == 1
            && inspected["nodes"]["read"]["planned"]["foreach"]["members"]
                == json!(expected_members)
    );

    // 2. Source failure vs last-element stricter-reader schema failure.
    let mut bad_source = Session::new(dynamic_list_plan(4)?);
    send(
        &mut bad_source,
        Event::Begin {
            run_id: "bad-source".into(),
        },
    )?;
    // 21 items violates search's maxItems = 20 -> source fails, read stays held, no members.
    finish(
        &mut bad_source,
        "search",
        json!({"documents": (0..21).collect::<Vec<_>>()}),
    )?;
    require!(
        matches!(
            bad_source.state.status("search"),
            Some(Status::Failed { .. })
        ) && matches!(bad_source.state.status("read"), Some(Status::Held { .. }))
            && bad_source.plan.nodes["read"]
                .foreach
                .as_ref()
                .unwrap()
                .members
                .is_none()
            && bad_source.history.iter().flat_map(|r| &r.actions).count() == 1
    );

    // Last element fails stricter reader minimum = 0 -> search succeeds, read fails with details, no members, resume doesn't retry search.
    let mut bad_elem = Session::new(dynamic_list_plan(4)?);
    send(
        &mut bad_elem,
        Event::Begin {
            run_id: "bad-elem".into(),
        },
    )?;
    finish(
        &mut bad_elem,
        "search",
        json!({"documents": [0, 1, 2, -999]}),
    )?;
    let Some(Status::Failed { reason }) = bad_elem.state.status("read") else {
        return Err("expected group failure on invalid last element".into());
    };
    let text = reason.english();
    require!(
        matches!(
            bad_elem.state.status("search"),
            Some(Status::Succeeded { .. })
        ) && text.contains("search.documents[3]")
            && text.contains("read")
            && text.contains("document")
            && text.contains("minimum = 0")
            && !text.contains("-999")
            && bad_elem.plan.nodes["read"]
                .foreach
                .as_ref()
                .unwrap()
                .members
                .is_none()
            && bad_elem.history.iter().flat_map(|r| &r.actions).count() == 1
    );
    resume(&mut bad_elem)?;
    require!(starts_of(&bad_elem, "search") == 1 && bad_elem.state.requests().is_empty());

    // 3. Oversized list (> 128 KiB) fails group before admitting any member.
    let big_project = r#"version = 2
[operations."search@1"]
kind = "external"
argv = ["search"]
outputs.items = { type = "array", items = { type = "string" } }
[operations."read@1"]
kind = "external"
argv = ["read"]
inputs.item = { type = "string" }
outputs.text = { type = "string" }
[operations."report@1"]
kind = "external"
argv = ["report"]
inputs.records = { type = "array", items = { type = "string" }, minItems = 1 }
outputs.report = { type = "string" }
"#;
    let big_graph = r#"version = 1
[[nodes]]
id = "search"
uses = "search@1"
[[nodes]]
id = "read"
uses = "read@1"
foreach = { from = "search.items", as = "item" }
[[nodes]]
id = "C"
uses = "report@1"
inputs.records = { from = "read.text" }
"#;
    let big_plan = Catalog::read(big_project, &Map::from([("big".into(), big_graph.into())]))?
        .plan("/simulation".into(), "big", &[])
        .map_err(Message::from)?;
    let mut big = Session::new(big_plan.clone());
    send(
        &mut big,
        Event::Begin {
            run_id: "big".into(),
        },
    )?;
    finish(&mut big, "search", json!({"items": ["a".repeat(131072)]}))?;
    require!(
        matches!(big.state.status("search"), Some(Status::Succeeded { .. }))
            && matches!(big.state.status("read"), Some(Status::Failed { reason }) if reason.english().contains("131072"))
            && big.plan.nodes["read"]
                .foreach
                .as_ref()
                .unwrap()
                .members
                .is_none()
            && big.history.iter().flat_map(|r| &r.actions).count() == 1
    );

    // 4. Empty list: rejected when consumer requires minItems = 1, accepted when allowed.
    let mut empty_reject = Session::new(big_plan);
    send(
        &mut empty_reject,
        Event::Begin {
            run_id: "empty-reject".into(),
        },
    )?;
    finish(&mut empty_reject, "search", json!({"items": []}))?;
    require!(
        matches!(empty_reject.state.status("read"), Some(Status::Succeeded { outputs }) if outputs["text"].value == json!([]))
            && empty_reject.plan.nodes["read"]
                .foreach
                .as_ref()
                .unwrap()
                .members
                == Some(vec![])
            && matches!(empty_reject.state.status("C"), Some(Status::Failed { reason }) if reason.english().contains("minItems = 1"))
            && starts_of(&empty_reject, "C") == 0
    );

    let mut empty_ok = Session::new(dynamic_list_plan(2)?);
    send(
        &mut empty_ok,
        Event::Begin {
            run_id: "empty-ok".into(),
        },
    )?;
    finish(&mut empty_ok, "search", json!({"documents": []}))?;
    require!(
        empty_ok.plan.nodes["read"]
            .foreach
            .as_ref()
            .unwrap()
            .members
            == Some(vec![])
            && action(&empty_ok, "C")?.inputs["records"].value == json!([])
    );
    finish(&mut empty_ok, "C", json!({"report": "empty"}))?;
    require!(
        empty_ok.exit_code() == 0 && empty_ok.history.iter().flat_map(|r| &r.actions).count() == 2
    );

    // 5. Skipped group (when = false) permits after, rejects required read; skipped source fails group.
    let skip_project = r#"version = 2
[operations."gate@1"]
kind = "external"
argv = ["gate"]
outputs.go = { type = "boolean" }
[operations."search@1"]
kind = "external"
argv = ["search"]
outputs.items = { type = "array", items = { type = "string" } }
[operations."read@1"]
kind = "external"
argv = ["read"]
inputs.item = { type = "string" }
outputs.text = { type = "string" }
[operations."after@1"]
kind = "external"
argv = ["after"]
outputs.done = { type = "string" }
[operations."report@1"]
kind = "external"
argv = ["report"]
inputs.records = { type = "array", items = { type = "string" } }
outputs.report = { type = "string" }
"#;
    let skip_group = r#"version = 1
[[nodes]]
id = "gate"
uses = "gate@1"
[[nodes]]
id = "search"
uses = "search@1"
[[nodes]]
id = "read"
uses = "read@1"
foreach = { from = "search.items", as = "item" }
when = { from = "gate.go", eq = true }
[[nodes]]
id = "next"
uses = "after@1"
after = ["read"]
[[nodes]]
id = "C"
uses = "report@1"
inputs.records = { from = "read.text" }
"#;
    let skip_plan = Catalog::read(
        skip_project,
        &Map::from([("skip".into(), skip_group.into())]),
    )?
    .plan("/simulation".into(), "skip", &[])
    .map_err(Message::from)?;
    let mut sk = Session::new(skip_plan);
    send(
        &mut sk,
        Event::Begin {
            run_id: "skip".into(),
        },
    )?;
    finish(&mut sk, "gate", json!({"go": false}))?;
    finish(&mut sk, "search", json!({"items": ["a", "b"]}))?;
    require!(
        matches!(sk.state.status("read"), Some(Status::Skipped { .. }))
            && sk.plan.nodes["read"]
                .foreach
                .as_ref()
                .unwrap()
                .members
                .is_none()
            && matches!(sk.state.status("C"), Some(Status::Failed { .. }))
            && starts_of(&sk, "C") == 0
    );
    finish(&mut sk, "next", json!({"done": "ok"}))?;
    require!(matches!(
        sk.state.status("next"),
        Some(Status::Succeeded { .. })
    ));

    let skip_src_graph = r#"version = 1
[[nodes]]
id = "gate"
uses = "gate@1"
[[nodes]]
id = "search"
uses = "search@1"
when = { from = "gate.go", eq = true }
[[nodes]]
id = "read"
uses = "read@1"
foreach = { from = "search.items", as = "item" }
[[nodes]]
id = "C"
uses = "report@1"
inputs.records = { from = "read.text" }
"#;
    let skip_src_plan = Catalog::read(
        skip_project,
        &Map::from([("skip-src".into(), skip_src_graph.into())]),
    )?
    .plan("/simulation".into(), "skip-src", &[])
    .map_err(Message::from)?;
    let mut ss = Session::new(skip_src_plan);
    send(
        &mut ss,
        Event::Begin {
            run_id: "skip-src".into(),
        },
    )?;
    finish(&mut ss, "gate", json!({"go": false}))?;
    require!(
        matches!(ss.state.status("search"), Some(Status::Skipped { .. }))
            && matches!(ss.state.status("read"), Some(Status::Failed { .. }))
            && ss.plan.nodes["read"]
                .foreach
                .as_ref()
                .unwrap()
                .members
                .is_none()
            && ss.history.iter().flat_map(|r| &r.actions).count() == 1
    );

    // 6. invalidResponse auto-retry on agent source retries ONLY invalid source responses, never binding errors.
    let agent_project = r#"version = 2
[agents.codex]
executor = "codex"
[operations."search@1"]
kind = "agent"
agent = "codex"
instruction = "list"
outputs.documents = { type = "array", items = { type = "integer" } }
[operations."read@1"]
kind = "external"
argv = ["read"]
inputs.document = { type = "integer", minimum = 0 }
outputs.text = { type = "string" }
[operations."report@1"]
kind = "external"
argv = ["report"]
inputs.records = { type = "array", items = { type = "string" } }
outputs.report = { type = "string" }
"#;
    let agent_graph = r#"version = 1
[[nodes]]
id = "search"
uses = "search@1"
retry = { limit = 1, delay = "1s", on = ["invalidResponse"] }
[[nodes]]
id = "read"
uses = "read@1"
foreach = { from = "search.documents", as = "document" }
[[nodes]]
id = "C"
uses = "report@1"
inputs.records = { from = "read.text" }
"#;
    let agent_plan = Catalog::read(
        agent_project,
        &Map::from([("agent-dyn".into(), agent_graph.into())]),
    )?
    .plan("/simulation".into(), "agent-dyn", &[])
    .map_err(Message::from)?;

    // 6a: Text instead of JSON (InvalidResponse) -> auto-retries search once, then succeeds.
    let mut retry_ok = Session::new(agent_plan.clone());
    send(
        &mut retry_ok,
        Event::Begin {
            run_id: "retry-ok".into(),
        },
    )?;
    let a1 = action(&retry_ok, "search")?.clone();
    {
        let mut db = super::Memory::snapshot(&retry_ok);
        retry_ok
            .apply(
                &mut db.journal(),
                "simulation",
                Event::Finished {
                    attempt_id: a1.attempt_id.clone(),
                    outcome: Outcome::Failed {
                        message: "plain text instead of JSON".into(),
                    },
                    diagnostics: Diagnostics {
                        agent_fact: Some(crate::app::AgentFact::InvalidResponse),
                        program_start: Some(ProgramStart::Confirmed),
                        group_stopped: Some(true),
                        exit_code: Some(0),
                        session: Some("sess-1".into()),
                        ..Default::default()
                    },
                },
                retry_ok.history.len() as u64,
            )
            .map_err(Message::from)?;
    }
    require!(
        retry_ok.state.automatic("search").is_some()
            && retry_ok.plan.nodes["read"]
                .foreach
                .as_ref()
                .unwrap()
                .members
                .is_none()
            && starts_of(&retry_ok, "read/0") == 0
    );
    let due = retry_ok.state.automatic("search").unwrap().due_at;
    {
        let mut db = super::Memory::snapshot(&retry_ok);
        let mut runtime = super::Simulation {
            run_id: "simulation".into(),
            now: due,
            ..Default::default()
        };
        retry_ok
            .execute(&mut runtime, &mut db.journal(), "simulation", Event::Wake)
            .map_err(Message::from)?;
    }
    require!(starts_of(&retry_ok, "search") == 2);
    let a2 = action(&retry_ok, "search")?.clone();
    send(
        &mut retry_ok,
        Event::Finished {
            attempt_id: a2.attempt_id,
            outcome: Outcome::Completed {
                message: "ok".into(),
                outputs: Map::from([("documents".into(), json!([7]))]),
            },
            diagnostics: Diagnostics {
                agent_fact: Some(crate::app::AgentFact::Response),
                program_start: Some(ProgramStart::Confirmed),
                group_stopped: Some(true),
                exit_code: Some(0),
                session: Some("sess-1".into()),
                ..Default::default()
            },
        },
    )?;
    finish(&mut retry_ok, "read/0", json!({"text": "seven"}))?;
    finish(&mut retry_ok, "C", json!({"report": "done"}))?;
    require!(retry_ok.exit_code() == 0 && starts_of(&retry_ok, "search") == 2);

    // 6b: Accepted search response with invalid reader element -> NO retry of search.
    let mut no_retry = Session::new(agent_plan);
    send(
        &mut no_retry,
        Event::Begin {
            run_id: "no-retry".into(),
        },
    )?;
    let a1 = action(&no_retry, "search")?.clone();
    send(
        &mut no_retry,
        Event::Finished {
            attempt_id: a1.attempt_id,
            outcome: Outcome::Completed {
                message: "ok".into(),
                outputs: Map::from([("documents".into(), json!([1, -5]))]),
            },
            diagnostics: Diagnostics {
                agent_fact: Some(crate::app::AgentFact::Response),
                program_start: Some(ProgramStart::Confirmed),
                group_stopped: Some(true),
                exit_code: Some(0),
                session: Some("sess-2".into()),
                ..Default::default()
            },
        },
    )?;
    require!(
        matches!(
            no_retry.state.status("search"),
            Some(Status::Succeeded { .. })
        ) && no_retry.state.automatic("search").is_none()
            && matches!(no_retry.state.status("read"), Some(Status::Failed { reason }) if reason.english().contains("[1]"))
            && starts_of(&no_retry, "search") == 1
            && starts_of(&no_retry, "read/0") == 0
    );

    // 7. Regression: skipped check revoking an expanded dynamic group inside advance() must not panic.
    let skip_rev_project = r#"version = 2
[execution]
maxParallel = 4
[operations."author@1"]
kind = "external"
argv = ["author"]
outputs.items = { type = "array", items = { type = "string" } }
[operations."check@1"]
kind = "external"
argv = ["check"]
inputs.subject = { type = "array", items = { type = "string" } }
outputs.accepted = { type = "boolean" }
[operations."recheck@1"]
kind = "external"
argv = ["recheck"]
inputs.subject = { type = "array", items = { type = "string" } }
inputs.issues = { type = "array" }
outputs.accepted = { type = "boolean" }
[operations."read@1"]
kind = "external"
argv = ["read"]
inputs.item = { type = "string" }
outputs.text = { type = "string" }
"#;
    let skip_rev_graph = r#"version = 1
[[nodes]]
id = "author"
uses = "author@1"
maxRepairs = 1
[[nodes]]
id = "c1"
uses = "check@1"
check = true
inputs.subject = { from = "author.items" }
[[nodes]]
id = "c3"
uses = "check@1"
check = true
inputs.subject = { from = "author.items" }
after = ["c1"]
[[nodes]]
id = "research"
uses = "read@1"
foreach = { from = "author.items", as = "item" }
after = ["c1"]
[[nodes]]
id = "c2"
uses = "recheck@1"
check = true
inputs.subject = { from = "author.items" }
inputs.issues = { rejections = ["c1"] }
when = { nonEmpty = "issues" }
after = ["research"]
"#;
    let skip_rev_plan = Catalog::read(
        skip_rev_project,
        &Map::from([("skip-rev".into(), skip_rev_graph.into())]),
    )?
    .plan("/simulation".into(), "skip-rev", &[])
    .map_err(Message::from)?;
    let mut sr = Session::new(skip_rev_plan);
    send(
        &mut sr,
        Event::Begin {
            run_id: "skip-rev".into(),
        },
    )?;
    finish(&mut sr, "author", json!({"items": ["a", "b"]}))?;
    finish(&mut sr, "c1", json!({"accepted": true}))?;
    finish(&mut sr, "c3", json!({"accepted": false}))?;
    finish(&mut sr, "research/0", json!({"text": "ra"}))?;
    // Finishing research/1 closes research -> c2 skips -> reviews() revokes research/0..1 inside advance().
    finish(&mut sr, "research/1", json!({"text": "rb"}))?;
    require!(
        sr.plan.nodes["research"]
            .foreach
            .as_ref()
            .unwrap()
            .members
            .is_none()
            && starts_of(&sr, "author") == 2
    );
    finish(&mut sr, "author", json!({"items": ["x"]}))?;
    finish(&mut sr, "c1", json!({"accepted": true}))?;
    finish(&mut sr, "c3", json!({"accepted": true}))?;
    finish(&mut sr, "research/0", json!({"text": "rx"}))?;
    require!(sr.exit_code() == 0);
    restart(&mut sr)?;

    // 8. Regression: retired dynamic member withdrawn by Stop (Unknown) can be reconciled and cleared
    //    without reopening unexpanded group E.
    {
        let mut s = Session::new(early_dynamic_list_plan()?);
        send(
            &mut s,
            Event::Begin {
                run_id: "ret-stop".into(),
            },
        )?;
        finish(
            &mut s,
            "A",
            json!({"text": "same", "items": ["one", "two"]}),
        )?;
        finish(&mut s, "I", json!({"text": "same"}))?;
        finish(&mut s, "Z", json!({"text": "same"}))?;
        finish(&mut s, "C", json!({"accepted": true}))?;
        decide(&mut s, "P", Answer::Approve)?;
        send(&mut s, Event::Wake)?;
        // E/0 is admitted and running alongside D; revoke via D- so E/0 moves to retired.
        let e0 = action(&s, "E/0")?.clone();
        finish(&mut s, "D", json!({"accepted": false}))?;
        // Stop withdraws live retired E/0; late Completed leaves unresolved unknown effect and opens retry question.
        send(&mut s, Event::Stop)?;
        {
            let mut db = super::Memory::snapshot(&s);
            s.apply(
                &mut db.journal(),
                "simulation",
                finished(
                    &e0,
                    Outcome::Completed {
                        message: "late".into(),
                        outputs: Map::from([("out".into(), json!("old"))]),
                    },
                ),
                s.history.len() as u64,
            )
            .map_err(Message::from)?;
        }
        require!(s.state.requests().values().any(|q| q.node_id == "E/0"));
        decide(&mut s, "E/0", Answer::Approve)?;
        // Group E must stay Waiting (never Active while members == None).
        require!(
            s.plan.nodes["E"]
                .foreach
                .as_ref()
                .unwrap()
                .members
                .is_none()
                && !matches!(
                    s.state.status("E"),
                    Some(Status::Active | Status::Failed { .. })
                )
        );
        // Reconcile confirms release -> retired E/0 is cleared cleanly.
        {
            let mut db = super::Memory::snapshot(&s);
            s.apply(
                &mut db.journal(),
                "simulation",
                Event::Reconciled {
                    attempt_id: e0.attempt_id,
                    outcome: Outcome::Unknown {
                        message: "released".into(),
                    },
                    diagnostics: super::stopped(),
                },
                s.history.len() as u64,
            )
            .map_err(Message::from)?;
        }
        require!(s.state.status("E/0").is_none());
        restart(&mut s)?;
    }

    // 9. Regression: failed dynamic member with Retry::Authorized is cleanly removed when group is revoked.
    {
        let mut s = Session::new(early_dynamic_list_plan()?);
        send(
            &mut s,
            Event::Begin {
                run_id: "ret-auth".into(),
            },
        )?;
        finish(
            &mut s,
            "A",
            json!({"text": "same", "items": ["one", "two"]}),
        )?;
        finish(&mut s, "I", json!({"text": "same"}))?;
        finish(&mut s, "Z", json!({"text": "same"}))?;
        finish(&mut s, "C", json!({"accepted": true}))?;
        decide(&mut s, "P", Answer::Approve)?;
        send(&mut s, Event::Wake)?;
        respond(
            &mut s,
            "E/0",
            Outcome::Failed {
                message: "boom".into(),
            },
        )?;
        resume(&mut s)?;
        send(&mut s, Event::Pause)?;
        decide(&mut s, "E/0", Answer::Approve)?;
        // E/0 is Waiting with Retry::Authorized; now D- revokes E while paused.
        {
            let mut db = super::Memory::snapshot(&s);
            let d = action(&s, "D")?.clone();
            s.apply(
                &mut db.journal(),
                "simulation",
                finished(
                    &d,
                    Outcome::Completed {
                        message: "no".into(),
                        outputs: Map::from([("accepted".into(), json!(false))]),
                    },
                ),
                s.history.len() as u64,
            )
            .map_err(Message::from)?;
        }
        require!(
            s.state.status("E/0").is_none()
                && s.plan.nodes["E"]
                    .foreach
                    .as_ref()
                    .unwrap()
                    .members
                    .is_none()
        );
        restart(&mut s)?;
    }

    Ok(())
}

pub(super) fn reuse_plan() -> Result<Plan, Message> {
    let mut plan = list_plan("nested-join", 1)?;
    plan.definitions.get_mut("read@1").unwrap().operation = crate::app::Operation::External {
        argv: vec!["./read".into()],
        reuse: true,
        program_sha256: Some("a".repeat(64)),
    };
    Ok(plan)
}
