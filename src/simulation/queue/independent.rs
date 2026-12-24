// Deliveries without an integration next to the common series. The graph of a
// job is the only thing that tells them apart.
use super::{
    Acceptance, Add, Catalog, Edit, HEAVY, Map, Memory, Names, PROJECT, Session, acceptances,
    actions, add, answer, audit_range, automatic, blocked, change, criteria, deliveries, develop,
    drive, empty, ensure, fact, failed, first, group, integrations, inventory, prepare,
    project_checks, remove, reply, restart, select, send, separately, settle, wait, with_approval,
    workflows,
};
use crate::app::delivery::Stage;
use crate::app::{Action, Answer, Event, Fact, Outcome, Phase, Phase::*, Proof, Status, Turn};
use crate::message::Message;
use serde_json::{Value, json};

const IMPLEMENT: &str = include_str!("../../development/implement.toml");
const DEVELOP: &str = include_str!("../../development/develop.toml");

// The same graph without its integration. Whoever reads the candidate gets
// the commit of the author.
pub(in crate::simulation) fn apart(graph: &str) -> String {
    let start = graph.find("[[nodes]]\nid = \"candidate\"").unwrap();
    let size = graph[start + 1..].find("[[nodes]]").unwrap() + 1;
    let rest = &graph[start + size..];
    format!("{}{rest}", &graph[..start]).replace("candidate.commit", "verify.commit")
}

// The built-in graphs take the limit of repairs from the project.
fn separate_workflows() -> Map<String> {
    let limited =
        |graph: &str| apart(graph).replace("id = \"impl\"", "id = \"impl\"\nmaxRepairs = 2");
    let mut files = workflows();
    files.insert("fix".into(), limited(IMPLEMENT));
    files.insert("patch".into(), limited(DEVELOP));
    files.insert("fix-heavy".into(), apart(HEAVY));
    files
}

fn project(extra: &[(&str, String)]) -> Result<Catalog, Message> {
    let mut files = separate_workflows();
    files.extend(extra.iter().map(|(k, v)| (k.to_string(), v.clone())));
    let extra = "[operations.'nested@1']\nkind='workflow'\nworkflow='nested'";
    let nested = "version=1\ninputs=['version']\n[[nodes]]\nid='read'\nuses='project.audit@1'\ninputs.commit={from='input.version'}";
    files.entry("nested".into()).or_insert(nested.into());
    Catalog::read(&format!("{PROJECT}\n{extra}"), &files).map_err(Message::from)
}

fn with(workflow: &str, job: Add) -> Add {
    Add {
        workflow: Some(workflow.into()),
        ..job
    }
}

fn patch(prompt: &str) -> Add {
    with("patch", develop(prompt))
}

fn after(job: &str, next: Add) -> Add {
    Add {
        after: Names::from([job.into()]),
        ..next
    }
}

fn start(c: &Catalog, jobs: &[Add]) -> Result<Session, Message> {
    let mut s = empty(c);
    for job in jobs {
        select(&mut s, c, job.clone())?;
    }
    let run_id = "run".into();
    send(&mut s, Event::Begin { run_id })?;
    Ok(s)
}

fn pair<'a>(s: &'a Session, job: &str) -> Result<Acceptance<'a>, Message> {
    acceptances(s)?
        .into_iter()
        .find(|a| a.job == job)
        .ok_or_else(|| format!("{job} was not accepted").into())
}

// Jobs that share nothing but the queue. A recorded time equals the length of
// the journal, as in the other models.
pub(in crate::simulation) fn neighbors(run: &str, workflows: &[&str]) -> Result<Session, Message> {
    let c = project(&[])?;
    let mut s = empty(&c);
    for (workflow, key) in workflows.iter().zip(["009a", "010", "abcd0001"]) {
        let edit = s.select(&c, &mut inventory(), with(workflow, add(&[key])))?;
        let proposal = s.plan.propose(&s.state, &c, edit.edit)?;
        let time = s.history.len() as u64;
        let mut db = Memory::snapshot(&s);
        s.revise(&mut db.journal(), run, proposal, time, || Ok(()))?;
    }
    Ok(s)
}

pub(in crate::simulation) fn graphs() -> Result<(), Message> {
    // One assignment can go either way.
    let c = project(&[])?;
    for (workflow, source) in [("implement-heavy", "candidate"), ("fix-heavy", "verify")] {
        let mut s = empty(&c);
        select(&mut s, &c, with(workflow, add(&["010"])))?;
        let plan = crate::simulation::public("plan", &s.plan)?;
        let chain = &plan["queue"]["chains"]["J1"];
        let integrated = source == "candidate";
        let resolve = |route: &Value| route.as_array().unwrap().contains(&json!("resolve"));
        ensure(
            plan["version"] == 3
                && plan["inputs"]["J1/spec"] == "spec/actual/010-inventory.md"
                && chain.get("candidate") == integrated.then(|| json!("J1/candidate")).as_ref()
                && chain["deliver"] == "J1/deliver"
                && plan["nodes"]["J1/deliver"]["inputs"]["candidate"]
                    == json!({"from": format!("J1/{source}.commit")})
                && plan["definitions"].get("project.resolve@1").is_some() == integrated
                && plan["queue"]["routes"]
                    .as_object()
                    .unwrap()
                    .values()
                    .any(resolve)
                    == integrated,
            &format!("{workflow}: the links did not choose the delivery: {chain}"),
        )?;
    }

    let fix = apart(HEAVY);
    let deliver = "inputs.candidate = { from = \"verify.commit\" }";
    let audit =
        "id = \"audit\"\nuses = \"project.audit@1\"\ninputs.commit = { from = \"verify.commit\" }";
    let call = "id = \"audit\"\nuses = \"nested@1\"\ninputs.version = { from = \"verify.commit\" }";
    let late = "after = [\"audit\"]";
    let condition = "id = \"audit\"\nwhen = { from = \"architecture.accepted\", eq = true }";
    let nested = fix.replace(audit, call);
    let approval = with_approval(HEAVY);
    let approval = apart(&approval).replace("after = [\"audit\",\"approve\"]", late);
    let review = "id = \"audit\"\nuses = \"project.arch-review@1\"\ncheck = true\ninputs.subject = { from = \"verify.commit\" }\n[[nodes]]\nid = \"note\"\nuses = \"project.report@1\"\ninputs.topic = { value = \"note\" }";
    let inner = |text: &str| format!("version=1\ninputs=['version']\n{text}");
    let skipped = inner(
        "[[nodes]]\nid='look'\nuses='project.arch-review@1'\ninputs.subject={value='text'}\n[[nodes]]\nid='read'\nuses='project.audit@1'\ninputs.commit={from='input.version'}\nwhen={from='look.accepted',eq=true}",
    );
    let plain = |graph: String| (graph, None);
    for ((graph, inside), words) in [
        (
            plain(HEAVY.replace(
                "inputs.candidate = { from = \"candidate.commit\" }",
                deliver,
            )),
            &["J1/deliver.candidate", "J1/candidate.commit"][..],
        ),
        (
            plain(fix.replace(deliver, "inputs.candidate = { value = \"sha\" }")),
            &["J1/deliver.candidate", "J1/verify.commit"],
        ),
        (
            plain(fix.replace(deliver, "inputs.candidate = { from = \"snapshot.tree\" }")),
            &["J1/deliver.candidate", "J1/verify.commit"],
        ),
        (
            plain(format!(
                "{fix}\n[[nodes]]\nid = \"other\"\nuses = \"git.verify@1\"\ninputs.subject = {{ from = \"snapshot.tree\" }}"
            )),
            &["J1", "exactly one Verify", "J1/other"],
        ),
        (
            plain(fix.replace(
                "commit = { from = \"deliver.commit\" }",
                "commit = { from = \"verify.commit\" }",
            )),
            &["J1", "outputs.commit", "J1/deliver.commit"],
        ),
        (
            plain(fix.replace(
                "id = \"deliver\"",
                "id = \"deliver\"\nwhen = { from = \"architecture.accepted\", eq = true }",
            )),
            &["J1/deliver", "conditional"],
        ),
        (
            plain(fix.replace(late, "")),
            &["J1/deliver must wait for J1/audit", "J1/verify.commit"],
        ),
        (
            plain(fix.replace("id = \"audit\"", condition)),
            &["J1/audit", "conditional"],
        ),
        (
            plain(nested.replace(late, "")),
            &["J1/deliver must wait for J1/audit/read"],
        ),
        (
            plain(nested.replace("id = \"audit\"", condition)),
            &["J1/audit/read", "conditional J1/audit.when"],
        ),
        (
            (nested.clone(), Some(skipped)),
            &["J1/audit/read", "conditional"],
        ),
        (plain(approval), &["J1/deliver must wait for J1/approve"]),
        // Only a snapshot can go back to its author.
        (
            plain(fix.replace(audit, review)),
            &["J1/audit.inputs.subject", "producer output"],
        ),
    ] {
        let mut extra = vec![("fix-heavy", graph.clone())];
        extra.extend(inside.map(|text| ("nested", text)));
        let c = project(&extra)?;
        let mut s = empty(&c);
        let error = select(&mut s, &c, with("fix-heavy", add(&["010"])))
            .expect_err("unsafe independent delivery accepted")
            .english();
        ensure(
            s.history.is_empty() && words.iter().all(|w| error.contains(w)),
            &format!("expected {words:?} in {error} for {graph}"),
        )?;
    }
    for graph in [fix, nested] {
        let c = project(&[("fix-heavy", graph)])?;
        select(&mut empty(&c), &c, with("fix-heavy", add(&["010"])))?;
    }
    Ok(())
}

// Without a merge both ways check the commit once and accept the same one.
pub(in crate::simulation) fn direct(seed: u64) -> Result<(), Message> {
    let c = project(&[])?;
    let mut commits = Vec::new();
    for (workflow, integrated) in [("implement", true), ("fix", false)] {
        let mut s = start(&c, &[with(workflow, add(&["010"]))])?;
        settle(&mut s, seed)?;
        let jobs: &[&str] = &["J1"];
        deliveries(&s, if integrated { jobs } else { &[] })?;
        separately(&s, if integrated { &[] } else { jobs })?;
        let accepted = pair(&s, "J1")?;
        let status = crate::simulation::public("status", s.summary("run", false, s.time()))?;
        let detail = crate::simulation::public("inspect", s.inspect("J1", "run", false)?)?;
        let row = &status["jobs"][0]["accepted"];
        let steps = if integrated {
            json!({"J1/verify":"succeeded","J1/candidate":"succeeded"})
        } else {
            json!({"J1/verify":"succeeded"})
        };
        ensure(
            s.exit_code() == 0
                && actions(&s, Verify).len() == 1
                && actions(&s, Recheck).is_empty()
                && project_checks(&s, "J1", accepted.commit).len() == 1
                && actions(&s, Integrate).len() == usize::from(integrated)
                && s.state.latest("J1/candidate").is_some() == integrated,
            &format!("{workflow}: expected the only check on the copy of the commit"),
        )?;
        ensure(
            *row == detail["delivery"]
                && row["stage"] == "included"
                && row["baseSha"] == "initial"
                && row["candidateSha"] == accepted.commit
                && row["filesChanged"] == 2
                && row["diff"].as_str().unwrap().contains(accepted.commit)
                && row["checks"] == steps
                && status["order"] == if integrated { json!(["J1"]) } else { json!([]) }
                && status.get("gitResult").is_some() == integrated,
            &format!("{workflow}: unexpected projection {status}"),
        )?;
        commits.push(accepted.commit.to_owned());
        s.replay()?;
    }
    ensure(commits[0] == commits[1], "the ways accepted other commits")
}

// J1 fails its check on the copy of its commit. Only J1 pays for it.
pub(in crate::simulation) fn repaired(seed: u64) -> Result<(), Message> {
    let c = project(&[(
        "fix",
        separate_workflows()["fix"].replace(
            "id = \"verify\"",
            "id = \"tree\"\nuses = \"project.approve@1\"\ninputs.subject = { from = \"snapshot.tree\" }\ninputs.question = { value = \"tree?\" }\n[[nodes]]\nid = \"verify\"\nafter = [\"tree\"]",
        ),
    )])?;
    let mut s = start(&c, &[with("fix", add(&["010"])), add(&["009a"])])?;
    let mut respond = |s: &Session, a: &Action, p: Phase| {
        let first = a.job_id == "J1" && project_attempts(s, "J1") == 1;
        Some(if p == Verify && first {
            failed()
        } else {
            automatic(s, a)
        })
    };
    drive(&mut s, seed, &mut respond)?;
    deliveries(&s, &["J2"])?;
    let consent = s.state.requests().values().next().unwrap().clone();
    reply(&mut s, "J1", Answer::Approve)?;
    prepare(&mut s, "J1", Some(Verify))?;
    let check = s.state.latest("J1/verify").unwrap().clone();
    let old = check.work.as_ref().unwrap().candidate.clone();
    let shown = s.inspect("J1", "run", true)?.delivery.ok_or("no version")?;
    ensure(
        shown.stage == Stage::Preparing
            && shown.candidate_sha.as_ref() == Some(&old)
            && shown
                .checks
                .get("J1/verify")
                .is_some_and(|v| v == "running"),
        "an unchecked commit looks ready",
    )?;
    drive(&mut s, seed, &mut respond)?;

    // The consent to the rejected version does not reach the next one.
    let again = s.state.requests().values().next().ok_or("no question")?;
    let past = s.inspect_attempt(&s.attempt(&check.attempt_id)?, "run", true, s.time());
    ensure(
        again.node_id == consent.node_id
            && again.request_id != consent.request_id
            && again.inputs["subject"].value != consent.inputs["subject"].value
            && s.show(&consent.request_id).is_none()
            && past.delivery.is_some_and(|v| {
                v.stage == Stage::Historical && v.candidate_sha.as_ref() == Some(&old)
            })
            && matches!(&actions(&s, Author).last().unwrap().turn, Turn::Repair { repair, .. }
                if repair[0].node_id == "J1/verify" && repair[0].message.contains(&old)),
        "a rejected commit kept its consent or stayed current",
    )?;
    reply(&mut s, "J1", Answer::Approve)?;
    settle(&mut s, seed)?;
    let accepted = pair(&s, "J1")?;
    ensure(
        s.closed()
            && accepted.commit != old
            && accepted.base == "initial"
            && s.state.repairs() == Map::from([("J1/impl".into(), 1)])
            && actions(&s, Recheck).is_empty(),
        "INV-027: the repaired commit was not checked again",
    )?;
    deliveries(&s, &["J2"])?;
    separately(&s, &["J1"])?;
    s.replay()?;

    // The limit of repairs is the same, and it does not reach the neighbour.
    let c = project(&[])?;
    let mut s = start(&c, &[with("fix", add(&["010"])), add(&["009a"])])?;
    drive(&mut s, seed, |s, a, p| {
        Some(if p == Verify && a.job_id == "J1" {
            failed()
        } else {
            automatic(s, a)
        })
    })?;
    let issue = json!(s.summary("run", false, s.time()))["attention"][0].clone();
    ensure(
        s.exit_code() == 1
            && issue["repairLimit"]["scope"] == "author"
            && issue["repairLimit"]["limit"] == 2
            && project_attempts(&s, "J1") == 3
            && s.inspect("J1", "run", false)?
                .delivery
                .is_some_and(|v| v.stage == Stage::Historical),
        &format!("an independent job ignored the repair limit: {issue}"),
    )?;
    deliveries(&s, &["J2"])?;
    separately(&s, &[])?;
    s.replay()
}

fn project_attempts(s: &Session, job: &str) -> usize {
    let checks = actions(s, Verify);
    checks.iter().filter(|a| a.job_id == job).count()
}

// The owner decides on one independent commit. Neither the question nor a
// refusal takes the integration.
pub(in crate::simulation) fn decisions(seed: u64) -> Result<(), Message> {
    let c = project(&[("fix-heavy", apart(&with_approval(HEAVY)))])?;
    let mut s = empty(&c);
    let edit = s.select(&c, &mut criteria(), with("fix-heavy", add(&["010"])))?;
    change(&mut s, &c, edit.edit)?;
    select(&mut s, &c, add(&["009a"]))?;
    let run_id = "run".into();
    send(&mut s, Event::Begin { run_id })?;
    settle(&mut s, seed)?;
    deliveries(&s, &["J2"])?;

    let graph = s.state.requests().values().next().unwrap().clone();
    let commit = graph.inputs["subject"].value.as_str().unwrap().to_owned();
    let view = s.show(&graph.request_id).unwrap().delivery;
    ensure(
        graph.node_id == "J1/approve"
            && graph.inputs["subject"].source == "J1/verify.commit"
            && view == s.inspect("J1", "run", false)?.delivery
            && view.is_some_and(|v| {
                v.stage == Stage::Waiting
                    && v.comparison.base_sha == "initial"
                    && v.candidate_sha.as_ref() == Some(&commit)
                    && v.comparison.files_changed == Some(2)
                    && v.checks.get("J1/audit").is_some_and(|v| v == "succeeded")
            })
            && actions(&s, CheckCriteria).is_empty(),
        "the question does not show the independent version",
    )?;
    answer(&mut s, Answer::Approve)?;
    settle(&mut s, seed)?;

    let revision = format!("J1/0/010,initial,{commit}");
    let asked = |s: &Session| {
        let q = s.state.requests().values().next().cloned();
        q.ok_or_else(|| Message::from("no question about the criteria"))
    };
    let request = asked(&s)?;
    ensure(
        request.node_id == "J1/deliver"
            && json!(request)["subject"] == "accept-criteria"
            && json!(request)["revision"] == revision
            && request.message.english().contains("[3, 7]")
            && actions(&s, CheckTarget).iter().all(|a| a.job_id == "J2"),
        "INV-027: an independent commit bypassed the criteria",
    )?;
    answer(&mut s, Answer::Reject)?;
    separately(&s, &[])?;
    restart(&mut s)?;
    settle(&mut s, seed)?;
    let renewed = asked(&s)?;
    ensure(
        renewed.request_id != request.request_id && json!(renewed)["revision"] == revision,
        "a refused version was not asked about again",
    )?;
    answer(&mut s, Answer::Approve)?;
    settle(&mut s, seed)?;
    separately(&s, &["J1"])?;
    deliveries(&s, &["J2"])?;
    ensure(
        s.closed() && pair(&s, "J1")?.commit == commit,
        "INV-027: accepted another commit than the approved one",
    )?;
    s.replay()
}

// Two integrations with independent jobs between them. A question of the
// series and the barrier of its audit stop only the series.
pub(in crate::simulation) fn interleaved(seed: u64) -> Result<(), Message> {
    let project = PROJECT.replace("every = 4", "every = 2");
    let c = Catalog::read(&project, &separate_workflows())?;
    let mut s = start(
        &c,
        &[
            add(&["009a"]),
            with("fix", add(&["010"])),
            add(&["abcd0001"]),
        ],
    )?;
    group(&s, "M1-1", &["J1", "J3"])?;
    let respond = |s: &Session, a: &Action, p: Phase| {
        Some(match p {
            Integrate if a.job_id == "J3" => fact(Fact::MergeConflict {
                paths: vec!["file".into()],
                message: "file".into(),
                dependency: false,
            }),
            Resolve if s.step("J3/candidate").questions.is_empty() => blocked("which side?"),
            Execute if a.job_id == "M1-1" && s.step("M1-1/audit").questions.is_empty() => {
                blocked("critical")
            }
            _ => automatic(s, a),
        })
    };
    // J3 is prepared once J1 is accepted, so it has to be merged.
    prepare(&mut s, "J1", None)?;
    deliveries(&s, &["J1"])?;
    select(&mut s, &c, patch("late"))?;
    select(&mut s, &c, add(&["abcd0002"]))?;
    send(&mut s, Event::Wake)?;
    drive(&mut s, seed, respond)?;

    let question = s.state.requests().values().next().unwrap().clone();
    let result = |s: &Session| s.summary("run", true, s.time()).git_result;
    let before = result(&s);
    deliveries(&s, &["J1"])?;
    ensure(
        question.job_id == "J3"
            && acceptances(&s)?.iter().filter(|a| !a.series).count() == 2
            && ["J2", "J4"].iter().all(|j| {
                pair(&s, j).is_ok_and(|p| p.base == "initial")
                    && matches!(s.state.status(j), Some(Status::Succeeded { .. }))
            })
            && s.plan.nodes["J4/@base"].needs.is_empty()
            && s.plan.nodes["J5/@base"].needs == Names::from(["M1-1".into()])
            && s.state.integration(&s.plan) == Some("J3/deliver"),
        "INV-028: a conflict of the series held or moved an independent job",
    )?;
    group(&s, "M1-1", &["J1", "J3"])?;

    s = Session::restore(s.plan.clone(), s.history.clone())?;
    reply(&mut s, "J3", Answer::Text("ours".into()))?;
    drive(&mut s, seed, respond)?;
    deliveries(&s, &["J1", "J3"])?;
    let audit = s.state.latest("M1-1/audit").ok_or("no audit")?.clone();
    audit_range(&s, &audit, "J1", "J3")?;
    ensure(
        before != result(&s) && wait(&s, "J5/@base")[0]["nodeId"] == "M1-1",
        "the audit does not hold the series",
    )?;

    // The barrier is closed. A new independent job goes through, whatever its
    // priority, and leaves the group and its bounds alone.
    let before = result(&s);
    select(&mut s, &c, patch("urgent"))?;
    change(&mut s, &c, first("J6"))?;
    select(&mut s, &c, patch("unneeded"))?;
    change(&mut s, &c, remove("J7"))?;
    group(&s, "M1-1", &["J1", "J3"])?;
    ensure(
        change(&mut s, &c, remove("J2")).is_err_and(|e| e.english().contains("already delivered")),
        "removed an accepted independent job",
    )?;
    send(&mut s, Event::Wake)?;
    settle(&mut s, seed)?;
    ensure(
        result(&s) == before && !s.state.issued("J5") && pair(&s, "J6")?.base == "initial",
        "INV-028: an independent acceptance changed the result of the series",
    )?;
    s = Session::restore(s.plan.clone(), s.history.clone())?;
    reply(&mut s, "M1-1", Answer::Text("fine".into()))?;
    settle(&mut s, seed)?;
    deliveries(&s, &["J1", "J3", "J5"])?;
    let opened = actions(&s, Checkout);
    let opened = opened.iter().find(|a| a.job_id == "J5").unwrap();
    let base = &opened.work.as_ref().unwrap().base;
    ensure(
        s.closed() && *base == pair(&s, "J3")?.commit,
        "INV-028: the series lost its head after independent acceptances",
    )?;
    s.replay()
}

// Waiting for a job, a proof in the base and a need for new code differ.
pub(in crate::simulation) fn dependencies(seed: u64) -> Result<(), Message> {
    let c = project(&[])?;
    let mut s = start(&c, &[add(&["009a"]), after("J1", patch("later"))])?;
    ensure(
        wait(&s, "J2/@base")[0]["nodeId"] == "J1" && !s.state.issued("J2"),
        "--after did not wait",
    )?;
    settle(&mut s, seed)?;
    let opened = actions(&s, Checkout);
    let opened = opened.iter().find(|a| a.job_id == "J2").unwrap();
    ensure(
        s.closed()
            && opened.work.as_ref().unwrap().base == "initial"
            && pair(&s, "J2")?.base == "initial",
        "--after moved the base of an independent job",
    )?;
    deliveries(&s, &["J1"])?;
    separately(&s, &["J2"])?;

    let needs = "git.candidate@1";
    let refuses =
        |s: &mut Session, items: &mut crate::app::sources::Inventory, job: Add, chain: &str| {
            let size = s.history.len();
            let error = s
                .select(&c, items, job)
                .and_then(|next| change(s, &c, next.edit))
                .expect_err("a dependency without its code")
                .english();
            ensure(
                error.contains(chain) && error.contains(needs) && s.history.len() == size,
                &format!("expected {chain} and {needs} in {error}"),
            )
        };
    let whole = || Add {
        with_deps: true,
        ..with("fix", add(&["012"]))
    };
    refuses(&mut empty(&c), &mut inventory(), whole(), "012 → 009a")?;
    let mut s = empty(&c);
    select(&mut s, &c, add(&["009a", "010"]))?;
    refuses(&mut s, &mut inventory(), whole(), "012 → 009a")?;
    let mut s = empty(&c);
    select(&mut s, &c, with("fix", add(&["009a", "010"])))?;
    refuses(&mut s, &mut inventory(), add(&["012"]), "012 → 009a")?;
    // The list says so before anyone chooses the record.
    let all = Add {
        all: true,
        ..with("fix", add(&[]))
    };
    let mut items = inventory();
    let mut s = empty(&c);
    let edit = s.select(&c, &mut items, all)?.edit;
    change(&mut s, &c, edit)?;
    let left = items.excluded(s.plan.queue.as_ref().unwrap(), "specs", "012");
    ensure(
        left.is_some_and(|why| why.english().contains(needs))
            && s.plan.queue.unwrap().jobs.len() == 4,
        "a batch took a job without the code it needs",
    )?;

    let proven = || {
        let mut items = inventory();
        for id in ["009a", "010"] {
            let record = items.items.remove(id).unwrap();
            let proof = Proof {
                revision: record.revision,
                ..Default::default()
            };
            items.accepted.insert(id.into(), proof);
        }
        items
    };
    let mut s = empty(&c);
    let edit = s
        .select(&c, &mut proven(), with("fix", add(&["012"])))?
        .edit;
    change(&mut s, &c, edit)?;
    let source = s.plan.queue.as_ref().unwrap().jobs[0]
        .source
        .clone()
        .unwrap();
    ensure(
        source.requires.is_empty() && source.proofs.len() == 2,
        "the evidence from the base was lost",
    )?;
    // A new assignment cannot hide behind the old evidence.
    refuses(&mut s, &mut inventory(), add(&["010"]), "012 → 010")?;
    send(
        &mut s,
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    settle(&mut s, seed)?;
    separately(&s, &["J1"])?;

    let mut s = empty(&c);
    let swap = |workflow: &str| Add {
        replace: true,
        ..with(workflow, add(&["abcd0002"]))
    };
    for job in [
        add(&["009a"]),
        add(&["010"]),
        after("J1", add(&["abcd0002"])),
    ] {
        select(&mut s, &c, job)?;
    }
    select(&mut s, &c, swap("fix"))?;
    select(&mut s, &c, swap("implement"))?;
    send(
        &mut s,
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    ensure(
        select(&mut s, &c, swap("fix"))
            .is_err_and(|e| e.english().contains("cannot change delivery after start"))
            && select(&mut s, &c, swap("implement-heavy")).is_ok(),
        "a replacement changed the way of delivery after the start",
    )?;
    let edit = Edit::Move {
        key: "J3".into(),
        before: None,
    };
    change(&mut s, &c, edit)?;
    settle(&mut s, seed)?;
    ensure(
        s.closed() && integrations(&s)?.len() == 3,
        "the replaced job left the series",
    )?;
    s.replay()
}

// The chain and its audits may live in nested graphs. The export after the
// acceptance reads the accepted commit and cannot take it back.
pub(in crate::simulation) fn nested(seed: u64) -> Result<(), Message> {
    let make = "version=1\n[[nodes]]\nid='snapshot'\nuses='git.snapshot@1'\n[[nodes]]\nid='verify'\nuses='git.verify@1'\ninputs.subject={from='snapshot.tree'}\n[outputs]\ncommit={from='verify.commit'}";
    let graph = "version=1\ninputs=['prompt']\n[[nodes]]\nid='impl'\nuses='prompt.author@1'\ninputs.prompt={from='input.prompt'}\n[[nodes]]\nid='make'\nuses='make@1'\nafter=['impl']\n[[nodes]]\nid='audit'\nuses='nested@1'\ninputs.version={from='make.commit'}\n[[nodes]]\nid='deliver'\nuses='git.deliver@1'\ninputs.candidate={from='make.commit'}\nafter=['audit']\n[[nodes]]\nid='export'\nuses='project.audit@1'\ninputs.commit={from='deliver.commit'}\n[outputs]\nbase={from='deliver.base'}\ncommit={from='deliver.commit'}";
    let mut files = workflows();
    files.insert("patch".into(), graph.into());
    files.insert("make".into(), make.into());
    files.insert("nested".into(), "version=1\ninputs=['version']\n[[nodes]]\nid='read'\nuses='project.audit@1'\ninputs.commit={from='input.version'}".into());
    let operations = "[operations.'make@1']\nkind='workflow'\nworkflow='make'\n[operations.'nested@1']\nkind='workflow'\nworkflow='nested'";
    let c = Catalog::read(&format!("{PROJECT}\n{operations}"), &files)?;
    let mut s = start(&c, &[patch("one"), after("J1", patch("two"))])?;
    drive(&mut s, seed, |s, a, p| {
        (p != Execute || a.node_id != "J1/audit/read").then(|| automatic(s, a))
    })?;
    ensure(
        s.inspect("J1", "run", false)?.delivery.is_some_and(|v| {
            let audit = v.checks.get("J1/audit/read");
            v.stage == Stage::Prepared && audit.is_some_and(|v| v == "running")
        }),
        "a checked independent commit is not shown as ready during its audit",
    )?;
    drive(&mut s, seed, |s, a, p| {
        Some(if p == Execute && a.node_id == "J1/export" {
            failed()
        } else {
            automatic(s, a)
        })
    })?;
    let chain = &s.plan.queue.as_ref().unwrap().chains["J1"];
    let accepted = pair(&s, "J1")?;
    let commit = accepted.commit.to_owned();
    let read = s.state.latest("J1/audit/read").unwrap();
    ensure(
        chain.candidate.is_none()
            && chain.version() == "J1/make/verify"
            && read.inputs["commit"].source == "J1/make/verify.commit"
            && read.work.as_ref().unwrap().base == commit
            && matches!(s.state.status("J1"), Some(Status::Failed { .. }))
            && !s.state.issued("J2"),
        "a nested independent chain lost its provenance",
    )?;
    separately(&s, &["J1"])?;
    deliveries(&s, &[])?;

    // A retry repeats the export alone, on the same accepted commit.
    s = Session::restore(s.plan.clone(), s.history.clone())?;
    restart(&mut s)?;
    answer(&mut s, Answer::Approve)?;
    let retry = s.state.latest("J1/export").unwrap();
    ensure(
        retry.inputs["commit"].value == commit
            && retry.inputs["commit"].source == "J1/deliver.commit"
            && pair(&s, "J1")?.commit == commit
            && actions(&s, CheckTarget).len() == 1,
        "INV-027: a failed export took the accepted commit back",
    )?;
    settle(&mut s, seed)?;
    separately(&s, &["J1", "J2"])?;
    ensure(
        s.closed() && pair(&s, "J2")?.base == "initial",
        "the consumer did not wait for the whole job",
    )?;
    s.replay()?;

    // A cancellation keeps what is accepted and rules out a late acceptance.
    let mut s = start(&c, &[patch("one"), patch("two")])?;
    drive(&mut s, seed, |s, a, p| {
        (p != CheckTarget || a.job_id == "J1").then(|| automatic(s, a))
    })?;
    prepare(&mut s, "J1", None)?;
    prepare(&mut s, "J2", Some(CheckTarget))?;
    send(&mut s, Event::Cancel)?;
    let late = s.state.latest("J2/deliver").unwrap().clone();
    super::finish(&mut s, &late, super::ok())?;
    separately(&s, &["J1"])?;
    ensure(
        s.closed() && s.exit_code() == 4 && s.summary("run", false, s.time()).git_result.is_none(),
        "INV-027: a cancelled run accepted a late result",
    )?;
    s.replay()
}

// The step repeats a stopped copy, but never takes the commit for its check.
pub(in crate::simulation) fn recovered(seed: u64) -> Result<(), Message> {
    let c = project(&[])?;
    for phase in [Copy, Verify, AcceptCopy] {
        let mut s = start(&c, &[with("fix", add(&["010"]))])?;
        prepare(&mut s, "J1", Some(phase))?;
        let stopped = s.state.latest("J1/verify").unwrap().clone();
        send(&mut s, Event::Stop)?;
        let outcome = automatic(&s, &stopped);
        super::finish(&mut s, &stopped, outcome)?;
        s = Session::restore(s.plan.clone(), s.history.clone())?;
        restart(&mut s)?;
        answer(&mut s, Answer::Approve)?;
        separately(&s, &[])?;
        let Event::Finished {
            attempt_id,
            outcome,
            diagnostics,
        } = super::finished(
            &stopped,
            Outcome::Unknown {
                message: "stopped".into(),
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
        settle(&mut s, seed)?;
        let again: Vec<_> = actions(&s, phase)
            .into_iter()
            .filter(|a| a.node_id == "J1/verify")
            .collect();
        separately(&s, &["J1"])?;
        ensure(
            s.closed()
                && again.len() == 2
                && again[0].work.as_ref().unwrap().slot == again[1].work.as_ref().unwrap().slot
                && actions(&s, Commit).len() == 1
                && actions(&s, Author).len() == 1,
            &format!("a stop during {phase:?} lost the confirmed stage"),
        )?;
        s.replay()?;
    }
    Ok(())
}
