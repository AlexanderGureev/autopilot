use serde_json::{Value, json};

use super::model_checking::{
    admission, cancel, delivery, replacement, resources, retry, review, timeout,
};
use super::queue::{self, independent};
use super::{Event, Map, Reply, Session, Simulation, agents, documents, jobs};
use crate::app::{Catalog, Intent, Status};
use crate::message::Message;

use Scenario::{Check, Graph};

enum Scenario {
    Check(fn(u64) -> Result<Session, Message>),
    Graph(&'static str),
}

const SCENARIOS: &[(&str, Scenario)] = &[
    ("queue", Check(queue::parallel)),
    (
        "queue-base-name",
        Check(|seed| queue::reserved("base", seed)),
    ),
    (
        "queue-cleanup-name",
        Check(|seed| queue::reserved("cleanup", seed)),
    ),
    ("queue-artifact", Check(queue::artifact)),
    (
        "queue-invalid-graphs",
        Check(|_| {
            independent::graphs()?;
            queue::invalid_graphs()
        }),
    ),
    ("queue-review-budget", Check(queue::review_budget)),
    (
        "queue-direct-delivery",
        Check(|seed| {
            independent::direct(seed)?;
            queue::direct_delivery(seed)
        }),
    ),
    ("queue-project-check", Check(queue::project_check)),
    (
        "queue-owner-criteria",
        Check(|seed| {
            independent::decisions(seed)?;
            queue::owner_criteria(&queue::catalog()?, seed)
        }),
    ),
    (
        "queue-edits",
        Check(|seed| {
            independent::dependencies(seed)?;
            queue::edits(&queue::catalog()?, seed)
        }),
    ),
    (
        "queue-blocking-question",
        Check(|seed| queue::question(&queue::catalog()?, seed, true)),
    ),
    (
        "queue-parallel-question",
        Check(|seed| queue::question(&queue::catalog()?, seed, false)),
    ),
    (
        "queue-obstacles",
        Check(|seed| queue::obstacles(&queue::catalog()?, seed)),
    ),
    ("queue-notifications", Check(queue::notifications)),
    (
        "queue-control",
        Check(|seed| queue::control(&queue::catalog()?, seed)),
    ),
    ("queue-review", Check(queue::reviews)),
    ("queue-delivery", Check(queue::delivery::run)),
    ("queue-specs", Check(queue::format::run)),
    ("queue-editions", Check(queue::nested_editions)),
    (
        "queue-audit",
        Check(|seed| {
            independent::interleaved(seed)?;
            queue::barriers(seed)
        }),
    ),
    (
        "queue-candidate",
        Check(|seed| {
            independent::repaired(seed)?;
            independent::recovered(seed)?;
            queue::candidates(seed)
        }),
    ),
    ("queue-jobs", Check(|_| jobs::run())),
    ("documents", Check(documents::run)),
    (
        "engine-state",
        Check(|seed| {
            let (sim, initial) = graph("engine-state", "protocol", seed)?;
            retry::after_approval(sim, initial)?;
            agents::lifecycle(seed)
        }),
    ),
    ("operator", Check(|_| agents::switching::operator())),
    ("material", Check(agents::material)),
    ("external-repair", Check(agents::external)),
    ("parallel-review", Check(agents::reviews)),
    ("blocked-and-resume", Check(|_| agents::blocked())),
    ("recovery", Check(agents::switching::recovery)),
    ("review-interruption", Check(agents::interruptions)),
    ("checks", Graph("checks")),
    (cancel::NAME, Check(cancel::run)),
    ("parallel-join", Graph("parallel-join")),
    (
        admission::NAME,
        Check(|seed| {
            graph(admission::NAME, "parallel-join", seed)
                .map_err(|_| "expected parallel-join plan and replies, got fixture error".into())
                .and_then(|(sim, session)| admission::run(sim, session))
                .map_err(admission::mismatch)
        }),
    ),
    (
        retry::NAME,
        Check(|seed| {
            graph(retry::NAME, "protocol", seed)
                .map_err(|_| "expected protocol plan and replies, got fixture error".into())
                .and_then(|(sim, session)| retry::run(sim, session))
                .map_err(retry::mismatch)
        }),
    ),
    (
        resources::NAME,
        Check(|seed| {
            graph(resources::NAME, "resources", seed)
                .map_err(|_| "expected resources plan, got fixture error".into())
                .and_then(|(sim, session)| resources::run(&sim.run_id, session))
                .map_err(resources::mismatch)
        }),
    ),
    (
        timeout::NAME,
        Check(|seed| {
            graph(timeout::NAME, "protocol", seed)
                .map_err(|_| "expected protocol plan and replies, got fixture error".into())
                .and_then(|(sim, session)| timeout::run(sim, session))
        }),
    ),
    (review::NAME, Check(review::run)),
    (replacement::NAME, Check(replacement::run)),
    (delivery::NAME, Check(delivery::run)),
    ("parallel-failure", Graph("parallel-join")),
    ("nested-join", Graph("nested-join")),
    ("nested-failure", Graph("nested-join")),
    ("invalid-resource", Graph("invalid-resource")),
    ("precision", Graph("numeric-chain")),
    ("large-decimal", Graph("numeric-chain")),
    ("numeric-chain", Graph("numeric-chain")),
    ("resources", Graph("resources")),
    ("cancel", Graph("parallel-join")),
    ("conditions", Graph("conditions")),
    ("missing-input", Graph("conditions")),
    ("missing-condition", Graph("conditions")),
    ("missing-output", Graph("conditions")),
    ("skip-call", Graph("nested-join")),
    ("bindings", Graph("bindings")),
    ("enum", Graph("parallel-join")),
    ("protocol", Graph("protocol")),
    ("blocked", Graph("protocol")),
    ("missing-response", Graph("protocol")),
    ("foreign-attempt", Graph("protocol")),
    ("deadline", Graph("protocol")),
    ("attempt-timeout", Check(|_| agents::attempt_timeout())),
];

pub(crate) fn names() -> Vec<&'static str> {
    SCENARIOS.iter().map(|(name, _)| *name).collect()
}

pub(crate) fn named(name: &str, seed: u64) -> Option<Result<Value, Message>> {
    let (_, scenario) = SCENARIOS.iter().find(|(key, _)| *key == name)?;
    let result = match scenario {
        Check(run) => run(seed),
        Graph(workflow) => simulate(name, workflow, seed),
    };
    let report = result.and_then(|session| {
        session.replay()?;
        let mut report = session.report();
        report["scenario"] = json!(name);
        report["seed"] = json!(seed);
        Ok(report)
    });

    Some(report.map_err(|e| {
        format!("{name} seed {seed}: {}. Repeat: autopilot simulate --scenario {name} --seed {seed} --json", e.english()).into()
    }))
}

fn graph(name: &str, workflow: &str, seed: u64) -> Result<(Simulation, Session), Message> {
    let mut simulation = Simulation {
        run_id: format!("{name}-{seed}"),
        ..Default::default()
    };
    let plan = fixture(name, workflow, seed, &mut simulation)?;
    Ok((simulation, Session::new(plan)))
}

fn simulate(name: &str, workflow: &str, seed: u64) -> Result<Session, Message> {
    match name {
        "parallel-join" => {
            agents::list_join(workflow, 20)?;
            agents::dynamic_list_join()?;
        }
        "nested-join" => {
            agents::list_join(workflow, 0)?;
            agents::list_join(workflow, 2)?;
        }
        _ => {}
    }
    let (mut simulation, mut session) = graph(name, workflow, seed)?;
    let result = simulation
        .begin(&mut session)
        .map_err(Message::from)
        .and_then(|()| {
            if simulation.missing.is_some() {
                return Err("expected reply, got no fixture".into());
            }

            verify(name, &session)
        });

    if let Err(reason) = result {
        let events: Vec<_> = session
            .history
            .iter()
            .map(|r| {
                let event = json!(r.event);
                let actions:Vec<_> = r.actions.iter().map(|a| match a {
                    Intent::Start(a) => json!({"nodeId":a.node_id,"attemptId":a.attempt_id}),
                    Intent::Stop{attempt_id} => json!({"attemptId":attempt_id}),
                }).collect();
                json!({"time":r.time,"event":{"type":event["type"],"attemptId":event["attemptId"]},"actions":actions})
            })
            .collect();

        return Err(format!(
            "first mismatch: expected scenario contract, got {}. Events: {}",
            reason.english(),
            json!(events)
        )
        .into());
    }

    Ok(session)
}

fn fixture(
    name: &str,
    workflow: &str,
    seed: u64,
    sim: &mut Simulation,
) -> Result<super::Plan, Message> {
    let mut answers: Map<Map<Reply>> =
        toml::from_str(include_str!("../../scenarios/answers.toml")).map_err(|e| format!("{e}"))?;
    sim.replies = answers.remove(workflow).ok_or("missing scenario data")?;
    if workflow == "checks" {
        return super::checks()?
            .plan("/simulation".into(), workflow, &[])
            .map_err(Message::from);
    }

    let mut files: Map<String> = Map::from([
        (
            "parallel-join".into(),
            include_str!("../../scenarios/workflows/parallel-join.toml").into(),
        ),
        (
            "nested-join".into(),
            include_str!("../../scenarios/workflows/nested-join.toml").into(),
        ),
        (
            "review".into(),
            include_str!("../../scenarios/workflows/review.toml").into(),
        ),
        (
            "conditions".into(),
            include_str!("../../scenarios/workflows/conditions.toml").into(),
        ),
        (
            "resources".into(),
            include_str!("../../scenarios/workflows/resources.toml").into(),
        ),
        (
            "protocol".into(),
            include_str!("../../scenarios/workflows/protocol.toml").into(),
        ),
        (
            "bindings".into(),
            include_str!("../../scenarios/workflows/bindings.toml").into(),
        ),
        (
            "pair".into(),
            include_str!("../../scenarios/workflows/pair.toml").into(),
        ),
    ]);

    files.insert(
        "numeric-chain".into(),
        include_str!("../../scenarios/workflows/numeric-chain.toml").into(),
    );

    files.insert(
        "invalid-resource".into(),
        include_str!("../../scenarios/workflows/invalid-resource.toml").into(),
    );

    let project = include_str!("../../scenarios/autopilot.toml");

    if workflow == "parallel-join" && seed % 2 == 1 {
        sim.replies.get_mut("A").unwrap().delay = 7;
    }

    if workflow == "nested-join" && seed % 2 == 1 {
        let review = files.get_mut("review").unwrap();
        *review = review.replace("draft", "renamed");

        for call in ["A", "B"] {
            let reply = sim.replies.remove(&format!("{call}/draft")).unwrap();
            sim.replies.insert(format!("{call}/renamed"), reply);
        }
    }

    if let Some(overrides) = answers.remove(name) {
        sim.replies.extend(overrides);
    }

    let graph = files.get_mut(workflow).unwrap();

    match name {
        timeout::NAME => graph.push_str("\ntimeout = '1s'\n"),
        "numeric-chain" => {
            let mut predecessor = "first".to_owned();

            for i in 1..=16 {
                graph.push_str(&format!(
                    "\n[[nodes]]\nid='n{i}'\nuses='check@1'\nafter=['{predecessor}']\n"
                ));
                predecessor = format!("n{i}");
            }
        }
        "parallel-failure" => {
            let a = sim.replies.get_mut("A").unwrap();

            if seed.is_multiple_of(3) {
                a.error = Some("start failure".into());
            } else {
                a.exit = 1;
            }
        }
        "nested-failure" => {
            // Let both drafts finish before A's independent verification fails.
            *graph = graph.replace("resources = [\"gpu\"]", "");
            sim.replies.get_mut("A/verify").unwrap().exit = 1;
        }
        "skip-call" => {
            *graph = graph.replace(
                "id = \"A\"",
                "id = \"A\"\nwhen = { from = \"B.text\", eq = \"never\" }",
            );
        }
        "cancel" => {
            sim.pending.insert((1, String::new()), Event::Cancel);
        }
        "missing-input" | "missing-condition" => {
            let mut source = toml::from_str::<toml::Table>(graph).map_err(|e| e.to_string())?;
            let node = source["nodes"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|n| n["id"].as_str() == Some("B"))
                .unwrap()
                .as_table_mut()
                .unwrap();

            if name == "missing-input" {
                node.remove("when");
            } else {
                // Only the condition may fail on the skipped output.
                node["inputs"]["left"]["from"] = "gate.text".into();
                node["when"]["from"] = "A.text".into();
            }

            *graph = toml::to_string(&source).map_err(|e| e.to_string())?;
        }
        "missing-output" => graph.push_str("\n[outputs]\nrequired = { from = \"A.text\" }\n"),
        "protocol" => {
            let data: Map<Vec<String>> =
                toml::from_str(include_str!("../../scenarios/invalid.toml"))
                    .map_err(|e| e.to_string())?;
            let cases = &data["responses"];
            sim.replies.get_mut("one").unwrap().stdout =
                cases[(seed as usize) % cases.len()].clone();
        }
        "foreign-attempt" => sim.replies.get_mut("one").unwrap().foreign = true,
        "missing-response" => sim.replies.clear(),
        "deadline" => sim.replies.get_mut("one").unwrap().delay = 60_001,
        _ => {}
    }

    Catalog::read(project, &files)?
        .plan("/simulation".into(), workflow, &[])
        .map_err(Message::from)
}

fn verify(name: &str, session: &Session) -> Result<(), Message> {
    let mut starts = Map::new();
    let mut accepted = Map::new();
    let mut stops = Vec::new();

    for (i, record) in session.history.iter().enumerate() {
        for (id, status) in &record.changes {
            if matches!(status, Status::Succeeded { .. }) {
                accepted.insert(id.clone(), i);
            }
        }

        for action in &record.actions {
            match action {
                Intent::Start(a) => {
                    if starts.insert(a.node_id.clone(), (i, a)).is_some() {
                        return Err(
                            format!("expected one start of {}, got duplicate", a.node_id).into(),
                        );
                    }
                }
                Intent::Stop { attempt_id } => stops.push(attempt_id),
            }
        }
    }

    let draft = if session.plan.nodes.contains_key("A/draft") {
        "draft"
    } else {
        "renamed"
    };
    let a = format!("A/{draft}");
    let b = format!("B/{draft}");
    let (code, expected): (u8, Vec<&str>) = match name {
        "precision" | "large-decimal" => (1, vec!["count"]),
        "numeric-chain" => (1, vec!["count", "first"]),
        "invalid-resource" => (1, vec!["P", "B", "C"]),
        "checks" => (0, vec!["format", "test"]),
        "parallel-join" => (0, vec!["A", "B", "C"]),
        "parallel-failure" | "enum" => (1, vec!["A", "B"]),
        "nested-join" => (0, vec![&a, "A/verify", &b, "B/verify", "C"]),
        "nested-failure" => (1, vec![&a, "A/verify", &b, "B/verify"]),
        "skip-call" => (1, vec![&b, "B/verify"]),
        "cancel" => (4, vec!["A", "B"]),
        "resources" => (4, vec!["A", "B", "C", "D", "E", "F"]),
        "conditions" => (0, vec!["gate", "C"]),
        "missing-output" => (1, vec!["gate", "C"]),
        "missing-input" | "missing-condition" => (1, vec!["gate"]),
        "bindings" => (0, vec!["001", "verify", "combine/inner"]),
        "protocol" => (1, vec!["one"]),
        "blocked" => (3, vec!["one"]),
        _ => return Err("expected rejection, got successful execution".into()),
    };

    if expected.len() != starts.len() || expected.iter().any(|id| !starts.contains_key(*id)) {
        return Err(format!("expected starts {expected:?}, got {:?}", starts.keys()).into());
    }

    if matches!(
        name,
        "resources" | "parallel-join" | "nested-join" | "skip-call"
    ) {
        let live = Session::restore(session.plan.clone(), session.history[..1].to_vec())?;
        let summary = serde_json::json!(live.summary("r", true, 3));
        let pending = &summary["waits"];
        if name == "resources" {
            let limits = &pending["B"];
            if limits[0]["kind"] != "maxParallel"
                || limits[0]["attemptIds"].as_array().map(Vec::len) != Some(2)
                || limits[1]["name"] != "gpu"
                || limits[1]["attemptIds"] != json!(["1:A:1"])
            {
                return Err(format!("missing capacity holders: {limits}").into());
            }
        }
        if name == "nested-join"
            && !pending["C"]
                .as_array()
                .unwrap()
                .iter()
                .any(|w| w["state"] == "active")
        {
            return Err(format!("missing active call: {pending}").into());
        }
        if name == "parallel-join" {
            let details = serde_json::json!(live.inspect("C", "r", true)?);
            if details["nodes"]["C"]["waits"] != pending["C"]
                || pending["C"][0]["attemptId"] != "1:A:1"
                || pending["C"][1]["attemptId"] != "1:B:1"
                || details["nodes"]["C"]["attemptIds"] != json!([])
            {
                return Err(format!("incomplete join: {details}").into());
            }
            let (index, c) = starts["C"];
            let Event::Finished {
                attempt_id: previous,
                ..
            } = &session.history[index].event
            else {
                return Err("join not triggered by predecessor".into());
            };
            for a in [previous, &c.attempt_id] {
                let mut rows = Vec::new();
                session.events(Some(a), 0, None, |v| {
                    let v = serde_json::json!(v);
                    rows.push(v);
                    true
                });
                if rows.len() != 3
                    || !rows
                        .iter()
                        .any(|v| v["event"]["type"] == "admit" && v["event"]["attemptId"] == *a)
                    || !rows.iter().any(|v| {
                        v["cursor"] == index + 1
                            && v["actions"][0]["attemptId"] == c.attempt_id
                            && v["event"]["attemptId"] == *previous
                    })
                {
                    return Err(format!("split engine record: {rows:?}").into());
                }
            }
            let output = || crate::app::events::Timeline {
                run: "r",
                live: false,
                open: |_, a, _| {
                    let time = a.start;
                    Ok(Box::new(move |_| crate::app::activity::Batch {
                        entries: vec![crate::app::activity::Entry {
                            time: Some(time),
                            activity: crate::app::activity::Activity::Stdout("issued".into()),
                        }],
                        ..Default::default()
                    }))
                },
            };
            let logs = session
                .logs("1", 1, output())?
                .into_iter()
                .map(|line| serde_json::json!(line))
                .collect::<Vec<_>>();
            if logs.len() != 1
                || logs[0]["attemptId"] != c.attempt_id
                || logs[0]["kind"] != "stdout"
            {
                return Err(format!("unexpected shared tail: {logs:?}").into());
            }
            let mut timeline = Vec::new();
            session.events(None, 0, Some(output()), |v| {
                let v = serde_json::json!(v);
                timeline.push(v);
                true
            });
            if timeline[1]["attemptId"] != "1:A:1"
                || timeline[2]["attemptId"] != "1:B:1"
                || timeline[index + 2]["cursor"] != index + 1
                || timeline[index + 3]["attemptId"] != c.attempt_id
                || timeline[index + 4]["cursor"] != index + 2
            {
                return Err(format!("unexpected timeline {timeline:?}").into());
            }
            let attempt = session.attempt(&c.attempt_id)?;
            let view = serde_json::json!(session.inspect_attempt(&attempt, "r", false, 100));
            if view.get("phase").is_some()
                || view["executor"]["kind"] != "external"
                || !view["reason"].as_str().unwrap().contains("first dispatch")
                || view["inputs"] != json!(c.inputs)
                || view["decision"]["status"] != "succeeded"
                || view["needs"]["A"]["status"] != "succeeded"
            {
                return Err(format!("unknown join version: {view}").into());
            }
        }
    }
    if name == "conditions" {
        let summary = super::public("status", session.summary("r", false, session.time()))?;
        if summary["state"] != "succeeded"
            || summary["counts"]["steps"] != json!({"total":4, "succeeded":2, "skipped":2})
        {
            return Err("skipped steps must count toward completion".into());
        }
    }
    let skipped = |id: &str| matches!(session.state.status(id), Some(Status::Skipped { .. }));
    if matches!(name, "conditions" | "missing-output") {
        let index = session
            .history
            .iter()
            .position(|r| matches!(r.changes.get("B"), Some(Status::Skipped { .. })));
        if !skipped("B") || index.is_none_or(|i| i > starts["C"].0) || !accepted.contains_key("C") {
            return Err(
                "INV-022: expected C after skipped B, got inconsistent order or result".into(),
            );
        }
    }
    if matches!(
        name,
        "conditions" | "missing-input" | "missing-condition" | "missing-output"
    ) {
        if super::accepted(session, starts["gate"].1, "text")?.value != "no" {
            return Err("INV-022: expected negative gate, got different condition".into());
        }
        let nodes = serde_json::json!(session.inspect("A", "simulation", true)?);
        let state = &nodes["nodes"]["A"]["state"];
        if state["status"] != "skipped"
            || state["reason"] != "gate.text != \"yes\""
            || nodes["nodes"]["A"]["attemptIds"] != json!([])
            || nodes["nodes"]["A"].get("lastAttempt").is_some()
        {
            return Err("missing skipped condition".into());
        }
    }
    if session.exit_code() != code {
        return Err(format!("expected exit {code}, got {}", session.exit_code()).into());
    }

    let after = |id: &str, producer: &str| -> Result<(), Message> {
        if accepted.get(producer).is_none_or(|&i| i > starts[id].0) {
            return Err(format!(
                "expected {id} after {producer} success, got start at {}",
                starts[id].0
            )
            .into());
        }
        Ok(())
    };

    let report = session.report();
    let state = &report["state"];
    let reason = |id: &str| state["nodes"][id]["reason"].as_str().unwrap_or_default();

    match name {
        "nested-failure" => {
            if accepted.contains_key("A")
                || !matches!(session.state.status("A"), Some(Status::Failed { .. }))
            {
                return Err(
                    "INV-018: call A succeeded or stayed open despite failed verification".into(),
                );
            }
            let failed = session
                .history
                .iter()
                .position(|r| matches!(r.changes.get("A/verify"), Some(Status::Failed { .. })))
                .ok_or("expected late A/verify failure")?;

            for id in [a.as_str(), b.as_str(), "B"] {
                if accepted.get(id).is_none_or(|i| *i >= failed) {
                    return Err(format!(
                        "expected {id} success before failure at event {failed}, got {accepted:?}"
                    )
                    .into());
                }
            }
        }
        "skip-call"
            if !skipped("A")
                || !skipped(&a)
                || !skipped("A/verify")
                || !accepted.contains_key("B")
                || !reason("C").contains(&format!("{a}.text")) =>
        {
            return Err(
                "INV-022: expected skipped A, successful B and unavailable A output at C".into(),
            );
        }
        "enum"
            if !reason("C").contains("enum")
                || !reason("C").contains("B.text")
                || !accepted.contains_key("A")
                || super::accepted(session, starts["B"].1, "text")?.value != "wrong" =>
        {
            return Err("expected producer success and C enum rejection".into());
        }
        "blocked"
            if reason("one") != "1. Decide?\n\n| A | B |\n|---|---|\n| x | y |\n\nChoose A." =>
        {
            return Err(format!("expected complete Markdown, got {}", reason("one")).into());
        }
        "missing-input" | "missing-condition"
            if !matches!(session.state.status("B"), Some(Status::Failed { .. }))
                || !reason("B").contains("A.text") =>
        {
            return Err(format!("expected missing A.text, got {}", reason("B")).into());
        }
        "missing-output"
            if !state["result"]["reason"]
                .as_str()
                .is_some_and(|r| r.contains("required output") && r.contains("A.text")) =>
        {
            return Err("expected unavailable required output".into());
        }
        "precision" | "large-decimal" => {
            let attempt = session.attempt(&starts["count"].1.attempt_id)?;
            let number = matches!(attempt.result.map(|r| r.outcome),
                Some(crate::app::Outcome::Completed {outputs,..}) if outputs.get("n").is_some_and(Value::is_number));
            if !number || !reason("count").contains("integer") {
                return Err("expected rejection of fractional value at count.outputs.n".into());
            }
        }
        "numeric-chain" => {
            let reason = state["nodes"]["n16"]["reason"].as_str().unwrap_or_default();

            if reason.matches("first").count() != 1
                || !reason.contains("start failure")
                || reason.contains('\\')
            {
                return Err(
                    format!("expected unescaped root cause, got {} bytes", reason.len()).into(),
                );
            }
        }
        "invalid-resource" => after("C", "B")?,
        "checks" => {
            after("test", "format")?;
            let counts = &serde_json::json!(session.summary("r", false, 100))["counts"];
            let step = serde_json::json!(session.inspect("format", "r", false)?);
            let key = step["nodes"]["format"]["attemptIds"][0]
                .as_str()
                .ok_or("format ID")?;
            let view =
                serde_json::json!(session.inspect_attempt(&session.attempt(key)?, "r", false, 100));

            if counts["nodes"] != 2
                || counts["attempts"] != 2
                || view["executor"]["kind"] != "command"
                || view.get("phase").is_some()
            {
                return Err(format!("command counts or phase: {view}, {counts}").into());
            }
        }
        "parallel-join" | "nested-join" => {
            let result = super::accepted(session, starts["C"].1, "report")?;
            if result.value != "ready"
                || !matches!(session.state.result(), Status::Succeeded { outputs } if outputs.get("report") == Some(result))
            {
                return Err("INV-022: expected accepted C.report at workflow output".into());
            }

            after("C", "A")?;
            after("C", "B")?;

            let inputs = &starts["C"].1.inputs;
            let (left, right) = if name == "parallel-join" {
                ("A", "B")
            } else {
                (a.as_str(), b.as_str())
            };

            for (port, call, source) in [("left", "A", left), ("right", "B", right)] {
                let text = super::accepted(session, starts[source].1, "text")?;
                if text.value != "ok"
                    || inputs.get(port) != Some(text)
                    || !matches!(session.state.status(call), Some(Status::Succeeded { outputs }) if outputs.get("text") == Some(text))
                {
                    return Err(format!(
                        "INV-022: expected {source}.text through {call} at C.{port}, got different material"
                    ).into());
                }
            }
        }
        "parallel-failure"
            if !accepted.contains_key("B")
                || !matches!(session.state.status("A"), Some(Status::Failed { .. })) =>
        {
            return Err("INV-022: expected A failure and independent B success".into());
        }
        "resources" => {
            let times: Vec<_> = ["A", "B", "C", "D", "E", "F"]
                .map(|id| session.history[starts[id].0].time)
                .into();

            if times != [0, 0, 1, 3, 0, 4] || starts["B"].0 == 0 || !accepted.contains_key("D") {
                return Err(format!(
                    "expected GPU handoffs at [0,0,1,3] and slots at [0,4], got {times:?}"
                )
                .into());
            }
        }
        "cancel" if stops.len() != 2 => {
            return Err(format!("expected two stop actions, got {stops:?}").into());
        }
        "bindings" => {
            after("combine/inner", "001")?;
            after("combine/inner", "verify")?;

            let inputs = &starts["combine/inner"].1.inputs;

            if inputs
                .get("left")
                .is_none_or(|v| v.value != json!({"id":"001"}))
                || inputs.get("right").is_none_or(|v| {
                    v.source != "combine.inputs.b"
                        || v.attempt_id.is_some()
                        || v.version != 0
                        || v.artifact.is_some()
                        || v.value != json!({"from":"draft.text"})
                })
                || state["result"]["outputs"]["result"]["value"] != json!({"id":"001"})
            {
                return Err("expected both objects and exported result".into());
            }
        }
        _ => {}
    }

    if matches!(name, "parallel-join" | "parallel-failure")
        && (starts["A"].0 != 0 || starts["B"].0 != 0)
    {
        return Err("expected overlapping A and B".into());
    }

    Ok(())
}
