use super::{action, decide, finish, respond, restart, send};
use crate::app::{
    AgentFact, Answer, Catalog, Diagnostics, Edit, Event, Map, ModelSettings, Outcome, Plan,
    ProgramStart, Session, Status, SwitchScope, control::SwitchRequest,
};
use crate::message::Message;
use crate::simulation::{Memory, clients::switch, queue, site, stopped, switch_to};
use serde_json::json;

const PROJECT: &str = r#"version=2
[execution]
queueWorkspace="local"
maxParallel=3
[agents.agy]
executor="agy"
model="M"
effort="low"
args=["--first"]
[agents.codex]
executor="codex"
[agents.reader]
executor="codex"
[agents.claude]
executor="claude"
effort="medium"
[agents.opencode2]
executor="opencode2"
[operations.'write@1']
kind="agent"
agent="agy"
instruction="write"
[operations.'review@1']
kind="agent"
agent="codex"
instruction="review"
[operations.'read@1']
kind="agent"
agent="reader"
instruction="read"
[operations.'other@1']
kind="agent"
agent="opencode2"
instruction="other"
"#;

const WORK: &str = r#"version=1
[[nodes]]
id="author"
uses="write@1"
model="N"
effort="low"
[[nodes]]
id="another"
uses="write@1"
[[nodes]]
id="review"
uses="review@1"
[[nodes]]
id="reader"
uses="read@1"
"#;

fn job(workflow: &str) -> Edit {
    Edit::Manual {
        workflow: workflow.into(),
        input: vec![],
        after: Default::default(),
    }
}

fn from(name: &str, target: &str) -> SwitchRequest {
    SwitchRequest {
        agent: Some(target.into()),
        scope: SwitchScope {
            from: Some(name.into()),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn step(id: &str) -> SwitchScope {
    SwitchScope {
        step: Some(id.into()),
        ..Default::default()
    }
}

fn effort(scope: SwitchScope) -> SwitchRequest {
    SwitchRequest {
        scope,
        settings: ModelSettings {
            model: None,
            effort: Some("max".into()),
        },
        ..Default::default()
    }
}

fn reset(name: &str) -> SwitchRequest {
    SwitchRequest {
        reset: true,
        scope: SwitchScope {
            from: Some(name.into()),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn record(s: &mut Session, event: Event) -> Result<(), Message> {
    s.apply(
        &mut Memory::snapshot(s).journal(),
        "simulation",
        event,
        s.time(),
    )
    .map_err(Into::into)
}

fn agent(s: &Session, id: &str) -> serde_json::Value {
    json!(s.plan.agent(id).unwrap())
}

pub(in crate::simulation) fn operator() -> Result<Session, Message> {
    switched_retry()?;
    let other = "version=1\n[[nodes]]\nid='other'\nuses='other@1'";
    let catalog = Catalog::read(
        PROJECT,
        &Map::from([
            ("work".into(), WORK.into()),
            ("missing".into(), other.into()),
            ("complete".into(), format!("{other}\nmodel='v'")),
            ("second".into(), WORK.replace("review@1", "read@1")),
        ]),
    )?;
    let mut s = Session::new(Plan::empty("/simulation".into(), None, &catalog));
    queue::change(&mut s, &catalog, job("work"))?;
    let original = s.clone();
    let author = "J1/author";
    let refused = switch(&mut s, None, effort(step("J1")))
        .unwrap_err()
        .english();
    require!(
        refused.contains("--from")
            && ["agy", "codex", "reader"]
                .iter()
                .all(|name| refused.contains(name))
    );
    switch(&mut s, None, from("agy", "codex"))?;
    require!(agent(&s, author)["name"] == "codex" && agent(&s, "J1/review")["name"] == "codex");
    switch(&mut s, None, reset("codex"))?;
    require!(
        agent(&s, author) == agent(&original, author) && agent(&s, "J1/review")["name"] == "codex"
    );
    let tuning = effort(SwitchScope {
        operation: Some("review@1".into()),
        ..Default::default()
    });
    switch(&mut s, None, tuning)?;
    queue::change(&mut s, &catalog, job("work"))?;
    queue::change(&mut s, &catalog, job("work"))?;
    switch(
        &mut s,
        None,
        SwitchRequest {
            scope: step("J3"),
            agent: Some("claude".into()),
            ..Default::default()
        },
    )?;
    require!(
        agent(&s, "J3/review")["effort"] == "medium" && agent(&s, "J2/review")["effort"] == "max"
    );
    switch(
        &mut s,
        None,
        SwitchRequest {
            scope: SwitchScope {
                from: Some("codex".into()),
                ..step("J1")
            },
            agent: Some("agy".into()),
            ..Default::default()
        },
    )?;
    require!(agent(&s, "J1/reader")["name"] == "reader" && agent(&s, "J1/review")["name"] == "agy");

    let mut s = original.clone();
    let new = PROJECT
        .replace("effort=\"low\"", "effort=\"high\"")
        .replace("model=\"M\"", "model=\"V\"");
    switch(&mut s, Some(&new), from("agy", "agy"))?;
    require!(
        agent(&s, author)["model"] == "N"
            && agent(&s, author)["effort"] == "low"
            && agent(&s, "J1/another")["effort"] == "high"
            && agent(&s, "J1/another")["model"] == "V"
    );
    switch(&mut s, None, from("agy", "agy"))?;
    restart(&mut s)?;
    queue::change(&mut s, &catalog, job("work"))?;
    require!(agent(&s, author)["model"] == "N" && agent(&s, "J2/author")["model"] == "N");
    let mut named = from("agy", "agy");
    named.settings.model = Some("M".into());
    let result = switch(&mut s, None, named.clone())?;
    require!(result["recorded"] == true && result["change"]["overrides"] == json!({"model":"M"}));
    require!(switch(&mut s, None, named)?["recorded"] == false);
    restart(&mut s)?;
    queue::change(&mut s, &catalog, job("work"))?;
    require!(agent(&s, author)["model"] == "M" && agent(&s, "J3/author")["model"] == "M");
    switch(&mut s, None, effort(step(author)))?;
    switch(
        &mut s,
        None,
        SwitchRequest {
            scope: step(author),
            agent: Some("claude".into()),
            ..Default::default()
        },
    )?;
    require!(agent(&s, author).get("model").is_none() && agent(&s, author)["effort"] == "medium");
    switch(&mut s, None, reset("claude"))?;
    require!(agent(&s, author) == agent(&original, author));

    let mut s = original.clone();
    let tune = effort(SwitchScope {
        from: Some("opencode2".into()),
        ..Default::default()
    });
    require!(switch(&mut s, None, tune.clone())?["steps"] == json!([]));
    queue::change(&mut s, &catalog, job("complete"))?;
    require!(agent(&s, "J2/other")["effort"] == "max");
    let before = s.history.len();
    require!(queue::change(&mut s, &catalog, job("missing")).is_err() && s.history.len() == before);
    let mut wrong = original;
    queue::change(&mut wrong, &catalog, job("missing"))?;
    require!(switch(&mut wrong, None, tune).is_err());
    switch(
        &mut wrong,
        None,
        effort(SwitchScope {
            from: Some("codex".into()),
            ..Default::default()
        }),
    )?;
    queue::change(&mut wrong, &catalog, job("second"))?;
    require!(agent(&wrong, "J3/review").get("effort").is_none());
    dynamic()?;
    super::operator()
}

fn switched_retry() -> Result<(), Message> {
    let mut s = one("retry={limit=0}", "'unstarted'")?;
    admit(&mut s)?;
    super::refused_turn(&mut s, "go")?;
    let original = s.retry_proposal("simulation", "go")?;
    record(&mut s, original.event(0))?;
    record(&mut s, Event::Wake)?;
    restart(&mut s)?;
    let mut compatible = s.clone();
    switch(&mut compatible, Some(PROJECT), effort(step("go")))?;
    record(&mut compatible, Event::Wake)?;
    let replacement = action(&compatible, "go")?;
    require!(
        replacement.attempt_id == "1:go:3"
            && replacement.session.as_deref() == Some("session-1:go:1")
            && replacement.retry.is_none()
    );
    admit(&mut compatible)?;
    let active = switch(&mut compatible, Some(PROJECT), from("agy", "claude"))?;
    require!(
        active["steps"][0]["active"] == true
            && active["steps"][0].get("continuationRevoked").is_none()
    );
    respond(
        &mut compatible,
        "go",
        Outcome::Lost {
            message: "gone".into(),
        },
    )?;
    require!(
        compatible.state.attempts()["go"] == 3
            && matches!(compatible.state.status("go"), Some(Status::Failed { .. }))
    );
    restart(&mut compatible)?;

    let decision = switch(&mut s, Some(PROJECT), from("agy", "claude"))?;
    let next = json!(["retry", "go", "--run", "simulation", "--json"]);
    require!(
        decision["steps"][0]["continuationRevoked"] == true
            && decision["steps"][0]["nextStep"] == next
            && decision["nextStep"] == next
    );
    restart(&mut s)?;
    let closed = json!(s.inspect_attempt(&s.attempt("1:go:2")?, "simulation", false, s.time()));
    let step = json!(s.inspect("go", "simulation", false)?);
    let summary = json!(s.summary("simulation", false, s.time()));
    require!(
        closed["stopReason"] == "switch"
            && closed["programStart"] == "notStarted"
            && summary["attention"][0]["attemptId"] == "1:go:1"
            && step["nextRead"] == next
    );
    let p = s.retry_proposal("simulation", "go")?;
    require!(
        p.attempt_id == "1:go:1"
            && p.next_read.contains(&p.attempt_id)
            && p.session_choices.len() == 1
            && p.confirmation != original.session_choices[1].confirmation
    );
    send(&mut s, p.event(0))?;
    let retried = action(&s, "go")?;
    require!(
        retried.session.is_none()
            && retried.assignment.provider() == Some("claude")
            && json!(retried.retry)["attemptId"] == "1:go:1"
    );
    s.replay()
}

fn dynamic() -> Result<(), Message> {
    let project = super::EARLY_PROJECT.replace(
        "[operations.\"publish@1\"]\nkind = \"external\"\nargv = [\"/usr/bin/perl\", \"approval.pl\"]",
        "[agents.agy]\nexecutor='agy'\n[agents.claude]\nexecutor='claude'\n[agents.opencode2]\nexecutor='opencode2'\n[operations.'publish@1']\nkind='agent'\nagent='agy'\ninstruction='publish'");
    let catalog = super::dynamic_approval(&project)?;
    let mut s = Session::new(Plan::empty("/simulation".into(), None, &catalog));
    queue::change(&mut s, &catalog, job("early"))?;
    let target = |id: &str, name: &str| SwitchRequest {
        agent: Some(name.into()),
        scope: step(id),
        ..Default::default()
    };
    let member = target("J1/E/0", "claude");
    require!(switch(&mut s, None, member.clone()).is_err());
    switch(&mut s, None, target("J1/E", "opencode2"))?;
    send(
        &mut s,
        Event::Begin {
            run_id: "simulation".into(),
        },
    )?;
    finish(&mut s, "J1/A", json!({"text":"same","items":["a","b"]}))?;
    for id in ["J1/I", "J1/Z"] {
        finish(&mut s, id, json!({"text":"same"}))?;
    }
    finish(&mut s, "J1/C", json!({"accepted":true}))?;
    decide(&mut s, "J1/P", Answer::Approve)?;
    send(&mut s, Event::Wake)?;
    require!(action(&s, "J1/E/0")?.assignment.provider() == Some("opencode2"));
    switch(&mut s, None, member.clone())?;
    require!(agent(&s, "J1/E/1")["name"] == "opencode2");
    let mut all = s.clone();
    switch(&mut all, None, target("J1/E/1", "claude"))?;
    require!(
        switch(
            &mut all,
            None,
            effort(SwitchScope {
                from: Some("opencode2".into()),
                ..Default::default()
            })
        )
        .is_err()
    );
    let visible = json!(s.inspect("J1/E/0", "simulation", true)?);
    require!(visible["nodes"]["J1/E/0"]["nextAgent"]["name"] == "claude");
    let plan = s.state.project(s.pinned.clone());
    let preview = s.pinned.propose(&s.state, &catalog, job("early"))?;
    for view in [plan, s.state.project(preview.plan)] {
        require!(
            !view.nodes.contains_key("J1/E/0") && view.agent("J1/E").unwrap().name == "opencode2"
        );
    }
    respond(&mut s, "J1/E/0", queue::failed())?;
    finish(&mut s, "J1/E/1", json!({"out":"second"}))?;
    let p = s.retry_proposal("simulation", "J1/E/0")?;
    send(&mut s, p.event(0))?;
    require!(action(&s, "J1/E/0")?.assignment.provider() == Some("claude"));
    finish(&mut s, "J1/E/0", json!({"out":"first"}))?;
    finish(&mut s, "J1/F", json!({}))?;
    finish(&mut s, "J1/D", json!({"accepted":false}))?;
    require!(switch(&mut s, None, member.clone()).is_err());
    finish(&mut s, "J1/Z", json!({"text":"same"}))?;
    finish(&mut s, "J1/C", json!({"accepted":false}))?;
    finish(&mut s, "J1/A", json!({"text":"new","items":["z"]}))?;
    finish(&mut s, "J1/C", json!({"accepted":true}))?;
    decide(&mut s, "J1/P", Answer::Approve)?;
    send(&mut s, Event::Wake)?;
    require!(action(&s, "J1/E/0")?.assignment.provider() == Some("opencode2"));
    require!(switch(&mut s, None, member)?["recorded"] == true);
    restart(&mut s)
}

fn one(override_retry: &str, causes: &str) -> Result<Session, Message> {
    let project = PROJECT.replace(
        "maxParallel=3",
        &format!("retry={{limit=2,delay='2s',on=[{causes}]}}"),
    );
    let graph =
        format!("version=1\n[[nodes]]\nid='go'\nuses='write@1'\ntimeout='1s'\n{override_retry}");
    let c = Catalog::read(&project, &Map::from([("work".into(), graph)]))?;
    super::reserved(c.plan("/simulation".into(), "work", &[])?)
}

fn admit(s: &mut Session) -> Result<(), Message> {
    let a = action(s, "go")?;
    let event = Event::Admit {
        attempt_id: a.attempt_id.clone(),
        site: site(&s.plan, a),
    };
    record(s, event)
}

fn change(s: &mut Session, name: &str) -> Result<(), Message> {
    let event = switch_to(s, "go", name);
    record(s, event)
}

fn transient(s: &mut Session) -> Result<(), Message> {
    let event = Event::Finished {
        attempt_id: action(s, "go")?.attempt_id.clone(),
        outcome: queue::failed(),
        diagnostics: Diagnostics {
            agent_fact: Some(AgentFact::Transient { status: 429 }),
            program_start: Some(ProgramStart::Confirmed),
            exit_code: Some(1),
            ..stopped()
        },
    };
    record(s, event)
}

pub(in crate::simulation) fn recovery(seed: u64) -> Result<Session, Message> {
    for policy in ["", "retry={limit=0}"] {
        let mut s = one(policy, "'transient'")?;
        restart(&mut s)?;
        require!(s.plan.nodes["go"].retry.as_ref().unwrap().limit == 0);
        change(&mut s, "claude")?;
        record(&mut s, Event::Wake)?;
        admit(&mut s)?;
        restart(&mut s)?;
        transient(&mut s)?;
        require!(s.state.automatic("go").is_some() == policy.is_empty());
    }
    let mut s = one("", "'transient','unstarted'")?;
    change(&mut s, "claude")?;
    record(&mut s, Event::Wake)?;
    admit(&mut s)?;
    let mut active = s.clone();
    change(&mut active, "agy")?;
    transient(&mut active)?;
    require!(active.state.automatic("go").is_some());
    transient(&mut s)?;
    let automatic = s.state.automatic("go").unwrap();
    change(&mut s, "agy")?;
    require!(
        s.state.automatic("go") == Some(automatic)
            && automatic.due_at == 2000
            && automatic.number == 1
            && automatic.limit == 2
    );
    require!(json!(s.plan.agent_retry("go", "agy"))["on"] == json!(["unstarted"]));
    for now in [1999, 2000] {
        s.apply(
            &mut Memory::snapshot(&s).journal(),
            "simulation",
            Event::Wake,
            now,
        )?;
        require!(s.state.reservation().is_some() == (now == 2000));
    }
    admit(&mut s)?;
    transient(&mut s)?;
    require!(
        matches!(s.state.status("go"), Some(Status::Failed { .. })) && s.state.retries()["go"] == 1
    );
    let mut restoring = one("", "'transient'")?;
    let mut store = Memory::snapshot(&restoring);
    let mut peer = restoring.clone();
    let event = switch_to(&peer, "go", "claude");
    peer.apply(&mut store.journal(), "simulation", event, 0)?;
    let mut runtime = crate::simulation::Simulation::default();
    restoring.execute(
        &mut runtime,
        &mut store.journal(),
        "simulation",
        Event::Resume,
    )?;
    require!(runtime.submitted == ["1:go:2"] && store.conflicts == 1);

    // The peer wins the CAS between reservation and admission in the same drive loop.
    let mut driver = Session::new(s.initial.clone());
    let mut db = Memory::snapshot(&driver);
    db.before_admission = Some(crate::simulation::BeforeAdmission::Switch);
    let mut runtime = crate::simulation::Simulation::default();
    driver.execute(
        &mut runtime,
        &mut db.journal(),
        "simulation",
        Event::Begin {
            run_id: "simulation".into(),
        },
    )?;
    require!(
        db.conflicts == 1
            && runtime.submitted == ["1:go:2"]
            && action(&driver, "go")?.assignment.provider() == Some("claude")
    );
    let withdrawn =
        json!(driver.inspect_attempt(&driver.attempt("1:go:1")?, "simulation", false, 0));
    let issued = json!(driver.inspect_attempt(&driver.attempt("1:go:2")?, "simulation", true, 0));
    require!(
        withdrawn["programStart"] == "notStarted"
            && withdrawn["outcome"]["status"] == "unstarted"
            && withdrawn["decision"]["status"] == "waiting"
            && withdrawn["stopReason"] == "switch"
            && issued["previousOutcome"] == withdrawn["outcome"]
    );
    conversation()?;
    super::recovery(seed)
}

fn conversation() -> Result<(), Message> {
    let mut s = one("retry={limit=0}", "'unstarted'")?;
    admit(&mut s)?;
    respond(
        &mut s,
        "go",
        Outcome::Blocked {
            message: "question".into(),
        },
    )?;
    let session = "session-1:go:1";
    let mut tuned = s.clone();
    switch(&mut tuned, None, effort(step("go")))?;
    decide(&mut tuned, "go", Answer::Text("yes".into()))?;
    record(&mut tuned, Event::Wake)?;
    let a = action(&tuned, "go")?;
    require!(
        a.session.as_deref() == Some(session) && json!(a.assignment.operation)["effort"] == "max"
    );
    change(&mut s, "claude")?;
    decide(&mut s, "go", Answer::Text("yes".into()))?;
    record(&mut s, Event::Wake)?;
    let a = action(&s, "go")?;
    require!(
        a.session.is_none()
            && json!(a.recovery)[1] == json!({"question":"question","answer":"yes"})
    );
    for mode in ["reservation", "unstarted", "started", "stop", "timeout"] {
        let mut branch = s.clone();
        if mode != "reservation" {
            admit(&mut branch)?;
            let attempt_id = action(&branch, "go")?.attempt_id.clone();
            if mode == "stop" {
                record(&mut branch, Event::Stop)?;
            }
            if mode == "timeout" {
                record(
                    &mut branch,
                    Event::AttemptTimeout {
                        attempt_id: attempt_id.clone(),
                        elapsed_ms: 1000,
                    },
                )?;
            }
            let (outcome, start) = if mode == "unstarted" {
                (
                    Outcome::Unstarted {
                        message: "refused".into(),
                        temporary: false,
                    },
                    ProgramStart::NotStarted,
                )
            } else {
                (queue::failed(), ProgramStart::Confirmed)
            };
            record(
                &mut branch,
                Event::Finished {
                    attempt_id,
                    outcome,
                    diagnostics: Diagnostics {
                        program_start: Some(start),
                        stderr: "private".into(),
                        directory: Some("logs".into()),
                        ..stopped()
                    },
                },
            )?;
            record(&mut branch, Event::Resume)?;
            decide(&mut branch, "go", Answer::Approve)?;
        }
        let reset = reset("claude");
        switch(&mut branch, None, reset)?;
        restart(&mut branch)?;
        record(&mut branch, Event::Wake)?;
        let next = action(&branch, "go")?;
        let preserve = matches!(mode, "reservation" | "unstarted");
        require!(next.session.as_deref() == preserve.then_some(session));
        let history = json!(next.recovery).to_string();
        require!(
            !history.contains("private") && !history.contains("logs") && !history.contains(session)
        );
        if !preserve {
            require!(history.contains("question") && history.contains("yes"));
        }
        if matches!(mode, "stop" | "timeout") {
            require!(history.contains("withdrawn"));
        }
    }
    Ok(())
}
