use super::{
    Add, Catalog, HEAVY, Map, Names, PROJECT, Session, actions, answer, automatic, begin, drive,
    empty, ensure, failed, heavy, out, restart, select, send, settle, workflows,
};
use crate::app::delivery::Stage;
use crate::app::{Answer, Event, Outcome, Phase::*, Status, Turn};
use crate::message::Message;
use serde_json::{Value, json};

const PROJECT_EDIT: &str = include_str!("../../../examples/generate/autopilot.toml");
const GENERATE: &str = include_str!("../../../examples/generate/workflows/generate.toml");
const REVIEW: &str = include_str!("../../../examples/generate/workflows/review.toml");

fn manual() -> Add {
    Add {
        workflow: Some("generate".into()),
        ..Default::default()
    }
}
fn catalog(project: &str, body: &str, extra: &[(&str, &str)]) -> Result<Catalog, Message> {
    let mut files = Map::from([("generate".into(), body.into())]);
    files.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    Catalog::read(project, &files).map_err(Message::from)
}
fn rejects(c: &Catalog, parts: &[&str]) -> Result<(), Message> {
    let mut s = empty(c);
    let err = select(&mut s, c, manual()).expect_err("invalid chain accepted");
    ensure(
        s.history.is_empty() && parts.iter().all(|word| err.english().contains(word)),
        &format!("expected {parts:?} in {}", err.english()),
    )
}

fn compilation(seed: u64) -> Result<(), Message> {
    let missing = catalog(
        &format!("{PROJECT_EDIT}\n[[milestones]]\nevery=1\nworkflow='absent'"),
        GENERATE,
        &[],
    )?;
    rejects(&missing, &["absent"])?;
    for value in ["true", "false", "'x'"] {
        let project = PROJECT_EDIT.replace("[git]", &format!("[git]\nautoMerge={value}"));
        ensure(
            matches!(catalog(&project,GENERATE,&[]),Err(e) if e.english().contains("approval")),
            "obsolete key accepted",
        )?;
    }
    let own = "version=2\n[operations.'git.snapshot@1']\nkind='command'\nargv=['echo']";
    let graph = "version=1\n[[nodes]]\nid='note'\nuses='git.snapshot@1'";
    let c = catalog(own, graph, &[])?;
    ensure(
        c.plan("/".into(), "generate", &[])?.nodes.len() == 1,
        "local operation masked",
    )?;
    ensure(
        catalog(&format!("{own}\n[git]\nverify=['echo']"), graph, &[]).is_err(),
        "duplicate definition",
    )?;
    ensure(
        catalog(PROJECT_EDIT, GENERATE, &[("git-delivery", graph)]).is_err(),
        "duplicate graph",
    )?;
    let mut s = begin(&catalog(PROJECT_EDIT, GENERATE, &[])?, manual())?;
    settle(&mut s, seed)?;
    super::deliveries(&s, &["J1"])?;
    let q = s.plan.queue.as_ref().unwrap();
    ensure(
        s.exit_code() == 0
            && q.chains["J1"].writers == Names::from(["J1/edit".into()])
            && actions(&s, Verify).len() == 1
            && actions(&s, Recheck).is_empty(),
        "nested delivery",
    )?;
    let explicit = REVIEW.replace("after = [\"approve\"]", "").replace(
        &REVIEW[REVIEW.find("[[nodes]]\nid = \"approve\"").unwrap()
            ..REVIEW.find("[[nodes]]\nid = \"ship\"").unwrap()],
        "",
    );
    let mut other = begin(&catalog(PROJECT_EDIT, &explicit, &[])?, manual())?;
    settle(&mut other, seed)?;
    ensure(
        matches!((s.state.status("J1"),other.state.status("J1")),(Some(Status::Succeeded{outputs:a}),Some(Status::Succeeded{outputs:b})) if a["commit"].value==b["commit"].value)
            && s.state.requests().is_empty(),
        "nested and direct result differ",
    )?;

    let actor = "\n[operations.'nested@1']\nkind='workflow'\nworkflow='inside'";
    let nested = "version=1\n[[nodes]]\nid='write'\nuses='project.edit@1'";
    for project in [
        format!("{PROJECT_EDIT}{actor}"),
        PROJECT_EDIT.replace("kind = \"command\"", "kind='external'"),
        PROJECT_EDIT.replace(
            "kind = \"command\"\nargv = [\"./tools/generate\"]",
            "kind='agent'\nexecutor='codex'\ninstruction='edit'",
        ),
    ] {
        let body = if project.contains("inside") {
            GENERATE.replace("project.edit@1", "nested@1")
        } else {
            GENERATE.into()
        };
        let c = catalog(&project, &body, &[("inside", nested)])?;
        let mut s = begin(&c, manual())?;
        settle(&mut s, seed)?;
        ensure(
            s.closed() && actions(&s, Author).len() == 1 && actions(&s, Capture).len() == 1,
            "author-specific capture",
        )?;
    }
    let extra = r#"version=1
inputs=['v']
[[nodes]]
id='independent'
uses='project.report@1'
inputs.topic={value='fixed'}
[[nodes]]
id='check'
uses='project.arch-review@1'
after=['independent']
inputs.subject={from='input.v'}
check=true"#;
    let mut files = workflows();
    files.insert("inside".into(), extra.into());
    files.insert("implement-heavy".into(),HEAVY.replace("id = \"architecture\"","id='audit_check'").replace("id = \"performance\"\nuses = \"project.perf-review@1\"\ninputs.subject = { from = \"snapshot.tree\" }\ncheck = true","id='group'\nuses='nested@1'\ninputs.v={from='snapshot.tree'}").replace("audit_check","group_check").replace("after = [\"architecture\", \"performance\"]","after=['group_check','group']"));
    let mut branches = begin(
        &Catalog::read(&format!("{PROJECT}{actor}"), &files)?,
        heavy(),
    )?;
    drive(&mut branches, seed, |s, a, phase| {
        Some(
            if phase == Execute && a.node_id == "J1/group/check" && actions(s, Capture).len() == 1 {
                out("accepted", json!(false))
            } else {
                automatic(s, a)
            },
        )
    })?;
    let calls = actions(&branches, Execute);
    let count = |node: &str| calls.iter().filter(|a| a.node_id == node).count();
    ensure(
        count("J1/group/independent") == 1 && count("J1/group/check") == 2,
        &format!(
            "INV-024: expected one independent execution and two checks, got {:?}",
            calls.iter().map(|a| &a.attempt_id).collect::<Vec<_>>()
        ),
    )?;
    let mut slots = Map::<Names>::new();
    for a in actions(&branches, Copy) {
        if branches.plan.nodes[&a.node_id].check {
            slots
                .entry(
                    a.inputs["subject"]
                        .attempt_id
                        .clone()
                        .ok_or("missing tree attempt")?,
                )
                .or_default()
                .insert(a.work.as_ref().unwrap().slot.clone());
        }
    }
    ensure(
        slots.len() == 2 && slots.values().all(|pair| pair.len() == 2) && branches.closed(),
        &format!("review workspace collision: expected two slots per tree, got {slots:?}"),
    )?;
    for condition in ["true", "false"] {
        let mut files = workflows();
        files.insert("implement-heavy".into(),format!("{HEAVY}\n[[nodes]]\nid='optional'\nuses='project.report@1'\ninputs.topic={{value='note'}}\nwhen={{from='architecture.accepted',eq={condition}}}"));
        let mut s = begin(&Catalog::read(PROJECT, &files)?, heavy())?;
        settle(&mut s, seed)?;
        ensure(
            s.exit_code() == 0 && s.state.latest("J1/optional").is_some() == (condition == "true"),
            "conditional message",
        )?;
    }
    let audit = "version=1\ninputs=['version']\n[[nodes]]\nid='read'\nuses='read@1'\ninputs.version={from='input.version'}";
    let project = format!(
        "{PROJECT_EDIT}{actor}\n[operations.'read@1']\nkind='external'\nargv=['read']\ninputs.version={{type='string'}}"
    );
    let reviewed=REVIEW.replace("after = [\"approve\"]","after=['audit']\n[[nodes]]\nid='audit'\nuses='nested@1'\ninputs.version={from='approve.subject'}");
    let c = catalog(&project, &reviewed, &[("inside", audit)])?;
    let mut s = begin(&c, manual())?;
    settle(&mut s, seed)?;
    answer(&mut s, Answer::Approve)?;
    let audit_status = |s: &Session, stage, status: &str| {
        ensure(
            s.inspect("J1", "run", false)?.delivery.is_some_and(|d| {
                d.stage == stage && d.checks.get("J1/audit/read").is_some_and(|v| v == status)
            }),
            "nested candidate audit missing from delivery",
        )
    };
    audit_status(&s, Stage::Prepared, "running")?;
    drive(&mut s, seed, |s, a, phase| {
        Some(if phase == Execute {
            failed()
        } else {
            automatic(s, a)
        })
    })?;
    audit_status(&s, Stage::Rejected, "failed")?;
    restart(&mut s)?;
    let key = s.state.requests().keys().next().ok_or("missing retry")?;
    ensure(
        s.show(key).unwrap().delivery == s.inspect("J1", "run", false)?.delivery,
        "retry lacks candidate comparison",
    )?;
    audit_status(&s, Stage::Waiting, "blocked")?;
    answer(&mut s, Answer::Approve)?;
    settle(&mut s, seed)?;
    audit_status(&s, Stage::Included, "succeeded")?;
    let read = s.state.latest("J1/audit/read").unwrap();
    ensure(
        s.exit_code() == 0
            && read.work.as_ref().unwrap().base == read.inputs["version"].value
            && read.inputs["version"].source == "J1/candidate.commit",
        "approval lost provenance",
    )?;
    rejects(
        &catalog(
            &project,
            &reviewed.replace("after=['audit']", "after=['approve']"),
            &[("inside", audit)],
        )?,
        &["audit/read", "ship"],
    )?;
    rejects(
        &catalog(
            &project,
            &reviewed.replace(
                "id='audit'",
                "id='audit'\nwhen={from='candidate.commit',eq='x'}",
            ),
            &[("inside", audit)],
        )?,
        &["audit", "when"],
    )?;
    rejects(
        &catalog(
            PROJECT_EDIT,
            &REVIEW.replace("after = [\"approve\"]", ""),
            &[],
        )?,
        &["approve", "ship"],
    )?;
    rejects(
        &catalog(
            PROJECT_EDIT,
            &REVIEW.replace(
                "id = \"ship\"",
                "id='ship'\nwhen={from='candidate.commit',eq='x'}",
            ),
            &[],
        )?,
        &["ship", "when"],
    )?;
    let ambiguous = format!(
        "{PROJECT_EDIT}\n[operations.'compare@1']\nkind='external'\nargv=['test']\ninputs.a={{type='string'}}\ninputs.b={{type='string'}}"
    );
    let graph=format!("{REVIEW}\n[[nodes]]\nid='compare'\nuses='compare@1'\ninputs.a={{from='candidate.commit'}}\ninputs.b={{from='verify.commit'}}").replace("after = [\"approve\"]","after=['approve','compare']");
    rejects(
        &catalog(&ambiguous, &graph, &[])?,
        &["ambiguous", "compare", "a", "b"],
    )?;
    Ok(())
}

const AUTHOR_PROJECT: &str = r#"version=2
[execution]
queueWorkspace="git"
[git]
verify=["check"]
maxRepairs=2
[resources]
single=1
[operations."author@1"]
kind="external"
argv=["write"]
outputs.tree={type="string"}
outputs.v={type="string"}
[operations."build@1"]
kind="command"
argv=["copy"]
[operations."review@1"]
kind="external"
argv=["look"]
inputs.subject={type="string"}
outputs.accepted={type="boolean"}
[operations."nested@1"]
kind="workflow"
workflow="inside"
[operations."ship@1"]
kind="workflow"
workflow="git-delivery"
"#;

fn writers(seed: u64) -> Result<(), Message> {
    let nested = "version=1\ninputs=['v']\n[[nodes]]\nid='check'\nuses='review@1'\ninputs.subject={from='input.v'}\ncheck=true";
    let first =
        "version=1\n[[nodes]]\nid='one'\nuses='author@1'\nmaxRepairs=1\nresources=['single']";
    let second = "\n[[nodes]]\nid='two'\nuses='build@1'\nresources=['single']";
    let ship = "\n[[nodes]]\nid='ship'\nuses='ship@1'";
    let make = |body: &str| catalog(AUTHOR_PROJECT, body, &[("inside", nested)]);
    rejects(
        &make(&format!("{first}{second}{ship}\nafter=['one','two']"))?,
        &["one", "two", "unordered"],
    )?;
    let assigned = format!("{first}{second}\nafter=['one']{ship}\nafter=['one','two']");
    rejects(&make(&assigned)?, &["one", "two", "last writer"])?;
    rejects(
        &make(&assigned.replace("uses='build@1'", "uses='author@1'\nmaxRepairs=0"))?,
        &["one", "two", "ambiguous"],
    )?;
    let slow = format!(
        "{first}{ship}\nafter=['one']\n[[nodes]]\nid='slow'\nuses='review@1'\ninputs.subject={{from='one.v'}}"
    );
    let rejected = select(&mut empty(&make(&slow)?), &make(&slow)?, manual()).is_err();
    let mut exhausted = false;
    for check in [
        "uses='nested@1'\ninputs.v={from='one.v'}",
        "uses='review@1'\ninputs.subject={from='one.v'}\ncheck=true",
    ] {
        let test = format!("\n[[nodes]]\nid='review'\n{check}");
        let late =
            format!("{first}{second}\nafter=['one']{test}\nafter=['two']{ship}\nafter=['review']");
        for max in [0, 1] {
            rejects(
                &make(&late.replace("maxRepairs=1", &format!("maxRepairs={max}")))?,
                &["one", "two", "review"],
            )?;
        }
        let flow = format!("{first}{test}{second}\nafter=['review']{ship}\nafter=['two']");
        let c = make(&flow)?;
        let mut s = begin(&c, manual())?;
        let reply = |s: &Session, a: &crate::app::Action, p| match p {
            Author if a.node_id == "J1/one" => Outcome::Completed {
                message: "written".into(),
                outputs: Map::from([
                    ("tree".into(), json!("user")),
                    ("v".into(), json!(actions(s, Author).len().to_string())),
                ]),
            },
            Execute => out("accepted", json!(a.inputs["subject"].value == "2")),
            _ => automatic(s, a),
        };
        drive(&mut s, seed, |s, a, p| Some(reply(s, a, p)))?;
        let writers = actions(&s, Author);
        ensure(
            s.exit_code() == 0
                && writers
                    .iter()
                    .map(|a| a.node_id.as_str())
                    .eq(["J1/one", "J1/one", "J1/two"])
                && matches!(&writers[1].turn,Turn::Repair{repair,..} if repair[0].output=="v"),
            "builder saw rejected edition",
        )?;
        s.replay()?;
        let cfg=AUTHOR_PROJECT.replace("maxRepairs=2","maxRepairs=1").replace("[resources]","[integration]\nresolve='fix@1'\n[operations.'fix@1']\nkind='agent'\nexecutor='codex'\ninstruction='fix'\n[resources]");
        let mut limited = begin(&catalog(&cfg, &flow, &[("inside", nested)])?, manual())?;
        drive(&mut limited, seed, |s, a, p| {
            Some(if p == Integrate {
                super::fact(crate::app::Fact::Conflict("shared".into()))
            } else {
                reply(s, a, p)
            })
        })?;
        exhausted = actions(&limited, Resolve).is_empty() && limited.exit_code() == 1;
        if !exhausted {
            break;
        }
        limited.replay()?;

        // The second author has a repair of its own, the job has none left.
        // The details of the step name the limit which has stopped it.
        let second = second.replace(
            "uses='build@1'",
            "uses='author@1'\nmaxRepairs=1\nafter=['review']",
        );
        let last =
            "\n[[nodes]]\nid='last'\nuses='review@1'\ninputs.subject={from='two.v'}\ncheck=true";
        let flow = format!("{first}{test}{second}{last}{ship}\nafter=['last']");
        let mut spent = begin(&catalog(&cfg, &flow, &[("inside", nested)])?, manual())?;
        drive(&mut spent, seed, |s, a, p| Some(reply(s, a, p)))?;
        let view = serde_json::json!(spent.inspect("J1/two", "run", false)?);
        let review = &view["nodes"]["J1/two"]["review"];
        ensure(
            spent.exit_code() == 1
                && spent.state.author_repairs("J1/two") == 0
                && review["used"] == 1
                && review["remaining"] == 0,
            &format!("budget of the job hidden from its author {review}"),
        )?;
    }
    ensure(
        rejected && exhausted,
        &format!("parallel consumer rejected={rejected}, shared budget exhausted={exhausted}"),
    )
}

pub(in crate::simulation) fn run(seed: u64) -> Result<Session, Message> {
    compilation(seed)?;
    writers(seed)?;
    returns(seed)?;
    verdicts(seed)?;
    after_acceptance(seed)?;
    super::independent::nested(seed)?;
    let mut s = begin(&catalog(PROJECT_EDIT, GENERATE, &[])?, manual())?;
    settle(&mut s, seed)?;
    Ok(s)
}

fn returns(seed: u64) -> Result<(), Message> {
    for multiple in [false, true] {
        let mut project = AUTHOR_PROJECT.replace(
            "[operations.\"nested@1\"]\nkind=\"workflow\"\nworkflow=\"inside\"",
            "",
        );
        project = project.replace("[execution]", "[execution]\nmaxParallel=2");
        if !multiple {
            project = project.replace(
                "outputs.tree={type=\"string\"}\noutputs.v={type=\"string\"}",
                "",
            );
        }
        let body = GENERATE
            .replace("uses = \"project.edit@1\"", "uses='author@1'\nmaxRepairs=1")
            .replace("project.ship@1", "ship@1");
        let mut s = begin(&catalog(&project, &body, &[])?, manual())?;
        drive(&mut s, seed, |s, a, p| {
            Some(match p {
                Author if multiple => Outcome::Completed {
                    message: "ok".into(),
                    outputs: Map::from([
                        ("tree".into(), json!("custom")),
                        ("v".into(), json!("one")),
                    ]),
                },
                Verify if actions(s, Verify).len() == 1 => failed(),
                _ => automatic(s, a),
            })
        })?;
        ensure(
            !s.history.iter().any(|record| record.actions.len() > 1),
            "concurrent resnapshot during repair",
        )?;
        let edits = actions(&s, Author);
        ensure(
            s.exit_code() == 0 && edits.len() == 2 && actions(&s, Capture).len() == 2,
            "external not repaired",
        )?;
        let data: Value = serde_json::to_value(
            crate::app::protocol::request("/virtual", "run", edits[1]).unwrap(),
        )
        .unwrap();
        let f = &data["repair"][0];
        ensure(
            f["attemptId"] == edits[0].attempt_id
                && f["attemptId"] != data["attemptId"]
                && f["nodeId"] == "J1/ship/verify"
                && f["output"] == "J1/ship/snapshot.tree"
                && if multiple {
                    data["previousOutputs"]["tree"]["value"] == "custom"
                        && data["previousOutputs"]["v"]["revision"].is_number()
                        && data["previousOutputs"].as_object().unwrap().len() == 2
                } else {
                    data["previousOutputs"] == json!({})
                },
            "external contract and provenance",
        )?;
        s.replay()?;
    }
    let project=format!("{PROJECT_EDIT}\n[operations.'write@1']\nkind='external'\nargv=['write']\noutputs.v={{type='string'}}").replace("[git]","[git]\nmaxRepairs=1");
    let body=GENERATE.replace("uses = \"project.edit@1\"","uses='write@1'\nmaxRepairs=1\n[[nodes]]\nid='ok'\nuses='project.approve@1'\ninputs.question={value='again?'}\ninputs.subject={from='edit.v'}").replace("after = [\"edit\"]","after=['edit','ok']");
    let mut check = begin(&catalog(&project, &body, &[])?, manual())?;
    let run = |s: &Session, a: &crate::app::Action, p| {
        Some(match p {
            Author => out("v", json!("draft")),
            Verify if actions(s, Verify).len() == 1 => failed(),
            _ => automatic(s, a),
        })
    };
    drive(&mut check, seed, run)?;
    answer(&mut check, Answer::Approve)?;
    drive(&mut check, seed, run)?;
    ensure(
        actions(&check, Capture).len() == 1 && check.state.requests().len() == 1,
        "nested call bypassed renewed approval",
    )?;
    answer(&mut check, Answer::Approve)?;
    settle(&mut check, seed)?;
    ensure(
        check.exit_code() == 0,
        "nested call did not wait for approval",
    )?;
    let mut s = begin(&catalog(PROJECT_EDIT, GENERATE, &[])?, manual())?;
    drive(&mut s, seed, |s, a, p| {
        Some(if p == Verify {
            failed()
        } else {
            automatic(s, a)
        })
    })?;
    ensure(
        s.exit_code() == 3
            && s.state
                .requests()
                .values()
                .next()
                .unwrap()
                .workspace
                .contains("author"),
        "manual snapshot missing",
    )?;
    answer(&mut s, Answer::Reject)?;
    restart(&mut s)?;
    ensure(
        actions(&s, Capture).len() == 1 && s.state.requests().len() == 1,
        "rejected resnapshot ran",
    )?;
    answer(&mut s, Answer::Approve)?;
    settle(&mut s, seed)?;
    ensure(
        s.closed() && actions(&s, Author).len() == 1 && actions(&s, Capture).len() == 2,
        "manual correction reran command",
    )?;
    s.replay()
}

fn verdicts(seed: u64) -> Result<(), Message> {
    let chain = REVIEW.replace(
        r#"after = ["approve"]"#,
        r#"after = ["again"]

[[nodes]]
id = "again"
uses = "project.approve@1"
inputs.subject = { from = "approve.subject" }
inputs.question = { value = "Confirm?" }"#,
    );
    let project = catalog(PROJECT_EDIT, &chain, &[])?;
    let mut approvals = begin(&project, manual())?;
    settle(&mut approvals, seed)?;
    answer(&mut approvals, Answer::Approve)?;
    settle(&mut approvals, seed)?;
    let key = approvals
        .state
        .requests()
        .keys()
        .next()
        .ok_or("missing second approval")?;
    let shown = approvals
        .show(key)
        .unwrap()
        .delivery
        .ok_or("no delivery from forwarded input")?;
    ensure(
        shown.stage == Stage::Waiting,
        "forwarded approval not waiting",
    )?;
    answer(&mut approvals, Answer::Reject)?;
    ensure(
        approvals
            .inspect("J1", "run", false)?
            .delivery
            .is_some_and(|d| d.stage == Stage::Rejected),
        "forwarded rejection lost",
    )?;
    let key = shown.attempt_id.ok_or("missing confirmed attempt")?;
    send(&mut approvals, Event::Stop)?;
    super::change(
        &mut approvals,
        &project,
        crate::app::Edit::Remove {
            key: "J1".into(),
            abandon: true,
        },
    )?;
    let past = approvals.inspect_attempt(&approvals.attempt(&key)?, "run", false, approvals.time());
    ensure(
        past.delivery.is_some_and(|v| {
            v.stage == Stage::Historical
                && v.comparison == shown.comparison
                && v.candidate_sha == shown.candidate_sha
        }),
        "removed candidate lost its comparison",
    )?;

    let c = catalog(PROJECT_EDIT, GENERATE, &[("review", REVIEW)])?;
    let mut held = begin(
        &c,
        Add {
            workflow: Some("review".into()),
            ..Default::default()
        },
    )?;
    settle(&mut held, seed)?;
    select(&mut held, &c, manual())?;
    send(&mut held, Event::Wake)?;
    settle(&mut held, seed)?;
    let question = held
        .state
        .requests()
        .values()
        .next()
        .ok_or("missing question")?;
    let summary = crate::simulation::public("status", held.summary("run", false, held.time()))?;
    ensure(
        !summary.to_string().contains(&question.message.english())
            && !json!(held.inbox())
                .to_string()
                .contains(&question.message.english()),
        "dependent wait disclosed owner question",
    )?;
    // The nested call around the candidate is held as well, but only the
    // candidate can name the job which holds the integration.
    let progress = &summary["jobs"][1]["progress"];
    ensure(
        progress["nodeId"] == "J2/ship/candidate"
            && progress["reason"] == "the integration of J1 has stopped",
        &format!("a nested call hid the reason to wait: {progress}"),
    )?;

    let project=format!("{PROJECT_EDIT}\n[integration]\nresolve='fix@1'\n[operations.'fix@1']\nkind='agent'\nexecutor='codex'\ninstruction='fix'\n[operations.'audit@1']\nkind='external'\nargv=['audit']\ninputs.subject={{type='string'}}\noutputs.accepted={{type='boolean'}}").replace("[git]","[git]\nmaxRepairs=1");
    let body=REVIEW.replace("id = \"verify\"","id='treeApproval'\nuses='project.approve@1'\ninputs.subject={from='snapshot.tree'}\ninputs.question={value='tree?'}\n[[nodes]]\nid='verify'\nafter=['treeApproval']").replace("after = [\"approve\"]","after=['audit']\n[[nodes]]\nid='audit'\nuses='audit@1'\ninputs.subject={from='approve.subject'}\ncheck=true");
    for mode in ["failed", "message", "negative"] {
        let graph = if mode == "negative" {
            body.clone()
        } else {
            body.replace("check=true", "")
        };
        let c = catalog(&project, &graph, &[])?;
        let mut s = begin(&c, manual())?;
        settle(&mut s, seed)?;
        let tree = s
            .state
            .requests()
            .values()
            .next()
            .ok_or("missing tree approval")?
            .clone();
        answer(&mut s, Answer::Approve)?;
        settle(&mut s, seed)?;
        let first = s.state.requests().values().next().unwrap().clone();
        let old = first.inputs["subject"].clone();
        let pair = s.show(&first.request_id).unwrap().delivery;
        ensure(
            pair == s.inspect("J1", "run", false)?.delivery
                && pair
                    .as_ref()
                    .is_some_and(|p| p.comparison.files_changed == Some(2)),
            "approval projection",
        )?;
        ensure(
            old.source == "J1/candidate.commit",
            "wrong candidate approval",
        )?;
        if mode == "negative" {
            select(&mut s, &c, manual())?;
            ensure(
                s.plan.queue.as_ref().unwrap().chains.len() == 2
                    && s.show(&first.request_id).is_some(),
                "addition changed decision",
            )?;
        }
        answer(&mut s, Answer::Approve)?;
        drive(&mut s, seed, |s, a, p| {
            Some(if p == Execute && a.node_id == "J1/audit" {
                if mode == "failed" {
                    failed()
                } else {
                    Outcome::Completed {
                        message: "reject this".into(),
                        outputs: Map::from([("accepted".into(), json!(false))]),
                    }
                }
            } else {
                automatic(s, a)
            })
        })?;
        if mode == "failed" {
            ensure(
                s.exit_code() == 1
                    && actions(&s, CheckTarget).is_empty()
                    && actions(&s, Resolve).is_empty(),
                "failed audit accepted or repaired",
            )?;
        } else if mode == "message" {
            ensure(
                s.exit_code() == 0
                    && actions(&s, Resolve).is_empty()
                    && s.inspect("J1", "run", false)?.delivery.is_some_and(|d| {
                        d.checks.get("J1/audit").is_some_and(|v| v == "succeeded")
                    }),
                "text interpreted as verdict",
            )?;
        } else {
            restart(&mut s)?;
            let new = s
                .state
                .requests()
                .values()
                .find(|q| q.job_id == "J1")
                .unwrap();
            let before = s.inspect_attempt(
                &s.attempt(&actions(&s, InspectCandidate)[0].attempt_id)?,
                "run",
                false,
                s.time(),
            );
            ensure(
                before.delivery.is_some_and(|d| {
                    d.stage == Stage::Historical && d.candidate_sha.as_deref() == old.value.as_str()
                }) && s.show(&first.request_id).is_none()
                    && s.show(&new.request_id).unwrap().delivery != pair,
                "historical version or stale question",
            )?;
            ensure(
                new.node_id == "J1/approve"
                    && new.inputs["subject"].source == old.source
                    && new.inputs["subject"].attempt_id != old.attempt_id
                    && new.inputs["subject"].version > old.version
                    && new.inputs["subject"].value != old.value
                    && new.request_id != first.request_id
                    && actions(&s, CheckTarget).is_empty()
                    && actions(&s, Integrate).len() == 1
                    && actions(&s, Resolve).len() == 1
                    && [&old, &new.inputs["subject"]].into_iter().all(|m| {
                        super::project_checks(&s, "J1", m.value.as_str().unwrap()).len() == 1
                    })
                    && actions(&s, Verify).len() + actions(&s, Recheck).len() == 2
                    && s.step("J1/treeApproval").questions.len() == 1
                    && matches!(s.state.status("J1/treeApproval"), Some(Status::Succeeded { outputs })
                        if outputs.get("subject") == tree.inputs.get("subject")),
                "INV-027: wrong decision scope or recheck after repair",
            )?;
            ensure(
                s.state.repairs() == Map::from([("J1/snapshot".into(), 1)])
                    && s.state.author_repairs("J1/candidate") == 0
                    && s.state.author_repairs("J1/edit") == 0,
                &format!(
                    "INV-024: expected only shared integration charge, got {:?}",
                    s.state.repairs()
                ),
            )?;
            let request_id = new.request_id.clone();
            let current = new.clone();
            let prior = s.history.len();
            send(
                &mut s,
                Event::Answer {
                    request_id: first.request_id.clone(),
                    answer: Answer::Approve,
                },
            )?;
            ensure(
                s.history.len() == prior,
                "INV-023: repeated approval recorded",
            )?;
            send(&mut s, Event::Wake)?;
            ensure(
                s.state.requests().get(&request_id) == Some(&current)
                    && actions(&s, CheckTarget).is_empty()
                    && actions(&s, Execute)
                        .iter()
                        .filter(|a| a.node_id == "J1/audit")
                        .count()
                        == 1,
                "INV-023: old consent released the new candidate",
            )?;
            send(
                &mut s,
                Event::Answer {
                    request_id,
                    answer: Answer::Approve,
                },
            )?;
            restart(&mut s)?;
            settle(&mut s, seed)?;
            ensure(
                actions(&s, CheckTarget).len() == 1
                    && actions(&s, CheckTarget)[0].inputs["candidate"] == current.inputs["subject"]
                    && actions(&s, Author)
                        .iter()
                        .filter(|a| a.job_id == "J1")
                        .count()
                        == 1
                    && actions(&s, Author)
                        .iter()
                        .filter(|a| a.job_id == "J2")
                        .count()
                        == 1
                    && actions(&s, Execute)
                        .iter()
                        .filter(|a| a.node_id == "J1/audit")
                        .map(|a| &a.inputs["subject"])
                        .eq([&old, &current.inputs["subject"]]),
                "INV-023: repeated independent work or audit on wrong candidate",
            )?;
            answer(&mut s, Answer::Approve)?;
            settle(&mut s, seed)?;
            let first = s.summary("run", false, s.time());
            ensure(
                first
                    .git_result
                    .as_ref()
                    .and_then(|r| r.result_sha.as_ref())
                    .is_some(),
                "missing intermediate result",
            )?;
            answer(&mut s, Answer::Reject)?;
            let refused = crate::simulation::public("status", s.summary("run", false, s.time()))?;
            ensure(
                refused["gitResult"]["partial"] == true
                    && refused["attention"][0]["reason"]
                        .as_str()
                        .is_some_and(|s| s.contains("rejected"))
                    && refused["counts"]["requests"] == 0,
                "rejected candidate still waiting for an answer",
            )?;
        }
        s.replay()?;
    }
    let mut s = begin(&catalog(&project, &body, &[])?, manual())?;
    settle(&mut s, seed)?;
    let first = s.state.requests().values().next().unwrap().clone();
    answer(&mut s, Answer::Approve)?;
    drive(&mut s, seed, |s, a, p| {
        Some(if p == Verify {
            failed()
        } else {
            automatic(s, a)
        })
    })?;
    answer(&mut s, Answer::Approve)?;
    settle(&mut s, seed)?;
    let again = s.state.requests().values().next().unwrap();
    ensure(
        first.node_id == again.node_id
            && first.inputs["subject"] != again.inputs["subject"]
            && actions(&s, Commit).len() == 1
            && s.state.latest("J1/candidate").is_none(),
        "old snapshot decision reused",
    )?;
    s.replay()
}

fn after_acceptance(seed: u64) -> Result<(), Message> {
    let project = format!(
        "{PROJECT_EDIT}\n[operations.'publish@1']\nkind='external'\nargv=['publish']\ninputs.subject={{type='string'}}"
    );
    let graph = format!(
        "{GENERATE}\n[[nodes]]\nid='publish'\nuses='publish@1'\ninputs.subject={{from='ship.commit'}}"
    );
    let c = catalog(&project, &graph, &[])?;
    let mut s = begin(&c, manual())?;
    select(&mut s, &c, manual())?;
    drive(&mut s, seed, |s, a, p| {
        Some(if p == Execute && a.job_id == "J1" {
            failed()
        } else {
            automatic(s, a)
        })
    })?;
    super::deliveries(&s, &["J1", "J2"])?;
    ensure(
        s.exit_code() == 1
            && matches!(s.state.status("J1"), Some(Status::Failed { .. }))
            && matches!(s.state.status("J2"), Some(Status::Succeeded { .. })),
        "INV-028: a failed export held an independent integration",
    )?;

    let mut s = empty(&c);
    select(&mut s, &c, manual())?;
    select(
        &mut s,
        &c,
        Add {
            after: Names::from(["J1".into()]),
            ..manual()
        },
    )?;
    send(
        &mut s,
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    drive(&mut s, seed, |s, a, p| {
        Some(if p == Execute {
            failed()
        } else {
            automatic(s, a)
        })
    })?;
    let published = actions(&s, Execute)[0];
    let status = s.summary("run", false, s.time());
    ensure(
        status
            .advice
            .next_read
            .as_ref()
            .is_some_and(|args| args[0] == "inspect" && args[1] == "J1/publish")
            && status.git_result.is_some_and(|g| {
                !g.complete && g.result_sha.as_deref() == published.inputs["subject"].value.as_str()
            })
            && s.inspect("J1/publish", "run", false)?.delivery.is_none(),
        "accepted SHA lost on export failure",
    )?;
    ensure(
        s.exit_code() == 1
            && published.work.as_ref().unwrap().base == published.inputs["subject"].value
            && matches!(
                s.state.status("J1/ship/deliver"),
                Some(Status::Succeeded { .. })
            ),
        "failed publication rewound result",
    )?;
    let accepted = published.inputs["subject"].clone();
    super::deliveries(&s, &["J1"])?;
    restart(&mut s)?;
    ensure(
        !s.state.issued("J2"),
        "INV-028: dependent checkout on failed export",
    )?;
    answer(&mut s, Answer::Approve)?;
    super::deliveries(&s, &["J1"])?;
    let retry = s
        .state
        .latest("J1/publish")
        .ok_or("missing export retry")?
        .clone();
    ensure(
        !s.state.issued("J2")
            && retry.inputs.get("subject") == Some(&accepted)
            && actions(&s, Execute).len() == 2,
        "INV-028: expected retry of the same export before any J2 assignment",
    )?;
    super::finish(&mut s, &retry, super::ok())?;
    super::deliveries(&s, &["J1"])?;
    settle(&mut s, seed)?;
    ensure(
        s.exit_code() == 0
            && actions(&s, Integrate)
                .iter()
                .map(|a| a.job_id.as_str())
                .eq(["J1", "J2"])
            && actions(&s, Execute)
                .iter()
                .map(|a| a.job_id.as_str())
                .eq(["J1", "J1", "J2"])
            && actions(&s, Checkout)
                .iter()
                .any(|a| a.job_id == "J2" && a.work.as_ref().unwrap().base == accepted.value),
        "INV-028: post-acceptance reintegration or wrong dependent base",
    )?;
    super::deliveries(&s, &["J1", "J2"])?;
    s.replay()
}
