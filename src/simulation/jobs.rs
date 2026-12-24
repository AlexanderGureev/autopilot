use super::{
    Memory,
    queue::{ensure, failed, ok, out, select, send},
};
use crate::app::{
    Catalog, Event, Map, Outcome, Plan, Session, Status, queue::Add, sources::Inventory,
};
use crate::message::Message;

const PROJECT: &str = r#"version=2
[execution]
maxParallel=3
[resources]
shared=1
[operations."copy@1"]
kind="external"
argv=["copy"]
inputs.text={type="string"}
inputs.second={type="string", minLength=1}
inputs.n={type="number"}
inputs.obj={type="object",required=["exact"]}
inputs.doc={type="string",format="artifact"}
outputs.value={type="object"}
[operations."child@1"]
kind="workflow"
workflow="child"
[operations."step@1"]
kind="command"
argv=["step"]
"#;

const CHILD: &str = r#"version=1
inputs=["text","n","obj","doc"]
outputs.value={from="copy.value"}
[[nodes]]
id="copy"
uses="copy@1"
inputs.text={from="input.text"}
inputs.second={from="input.text"}
inputs.n={from="input.n"}
inputs.obj={from="input.obj"}
inputs.doc={from="input.doc"}
"#;

fn manual(name: &str, input: Vec<String>) -> Add {
    Add {
        workflow: Some(name.into()),
        input,
        ..Default::default()
    }
}

fn local(c: &Catalog) -> Session {
    Session::new(Plan::empty("/virtual".into(), None, c))
}

fn start(s: &mut Session) -> Result<(), Message> {
    send(
        s,
        Event::Begin {
            run_id: "run".into(),
        },
    )
}

fn done(s: &mut Session, id: &str, outcome: Outcome) -> Result<(), Message> {
    let action = s.state.latest(id).ok_or_else(|| format!("missing {id}"))?;
    send(
        s,
        Event::Finished {
            attempt_id: action.attempt_id.clone(),
            outcome,
            diagnostics: crate::simulation::stopped(),
        },
    )
}

fn inputs() -> Result<(), Message> {
    let nested = CHILD
        .replace("copy@1", "child@1")
        .replace("inputs.second={from=\"input.text\"}\n", "");
    let c = Catalog::read(
        PROJECT,
        &Map::from([("child".into(), CHILD.into()), ("outer".into(), nested)]),
    )?;
    let text = "  sampl\u{e9} = test\n ";
    let number = "12345678901234567890.1234567890123456789";
    let object = r#"{"exact":123456789012345678901234567890}"#;
    let args = vec![
        format!("text={text}"),
        format!("n={number}"),
        format!("obj={object}"),
        "doc=paper.pdf".into(),
    ];

    for bad in [
        "text=",
        "n=\"secret\"",
        "obj={\"exact\":1,\"exact\":2}",
        "obj={}",
        "extra=secret",
        "n=1 2",
    ] {
        let mut input = args.clone();
        let key = bad.split_once('=').unwrap().0;
        input.retain(|v| !v.starts_with(&format!("{key}=")));
        input.push(bad.into());
        let error = c.plan("/virtual".into(), "outer", &input).unwrap_err();
        let error = Message::from(error).english();
        ensure(
            error.contains(key) && !error.contains("secret"),
            "wrong input error",
        )?;
    }
    let twice = [args.clone(), args.clone()].concat();
    ensure(
        c.plan("/virtual".into(), "child", &twice).is_err()
            && c.plan("/virtual".into(), "outer", &args[1..]).is_err(),
        "invalid names accepted",
    )?;

    for (name, queued, id) in [
        ("child", false, "copy"),
        ("outer", false, "copy/copy"),
        ("outer", true, "J1/copy/copy"),
    ] {
        let mut s = if queued {
            let mut s = local(&c);
            let edit = s
                .select(&c, &mut Inventory::default(), manual(name, args.clone()))?
                .edit;
            let mut proposal = s.plan.propose(&s.state, &c, edit)?;
            ensure(
                s.history.is_empty() && s.plan.nodes.is_empty(),
                "preview mutated queue",
            )?;
            proposal
                .plan
                .input_artifacts
                .insert("J1/doc".into(), "digest".into());
            s.revise(
                &mut Memory::snapshot(&s).journal(),
                "run",
                proposal,
                0,
                || Ok(()),
            )?;
            s
        } else {
            let mut plan = c.plan("/virtual".into(), name, &args)?;
            plan.input_artifacts.insert("doc".into(), "digest".into());
            Session::new(plan)
        };
        start(&mut s)?;
        let a = s.state.latest(id).ok_or("missing nested call")?;
        ensure(
            s.plan.inputs.len() == 4
                && a.inputs["text"].value == text
                && a.inputs["second"] == a.inputs["text"]
                && serde_json::to_string(&a.inputs["n"].value).unwrap() == number
                && serde_json::to_string(&a.inputs["obj"].value).unwrap() == object
                && a.inputs["doc"].artifact.as_deref() == Some("digest")
                && a.work.is_none()
                && s.state.running().count() == 1,
            "job lost input contract",
        )?;
        for (port, material) in &a.inputs {
            let key = if port == "second" { "text" } else { port };
            let key = if queued {
                format!("J1/{key}")
            } else {
                key.to_owned()
            };
            ensure(
                material.source == format!("input.{key}")
                    && material.attempt_id.is_none()
                    && material.version == 0
                    && s.plan.inputs.get(&key) == Some(&material.value)
                    && s.plan.input_artifacts.get(&key) == material.artifact.as_ref(),
                "INV-022: input acquired an attempt or changed material",
            )?;
        }
        let output = a.inputs["obj"].value.clone();
        done(&mut s, id, out("value", output.clone()))?;
        let result = if queued {
            s.state.status("J1").unwrap()
        } else {
            s.state.result()
        };
        ensure(
            matches!(result,Status::Succeeded{outputs} if outputs["value"].value==output),
            "missing job output",
        )?;
        s.replay()?;
    }
    Ok(())
}

fn limits() -> Result<(), Message> {
    let names = (0..64).map(|i| format!("port{i:02}")).collect::<Vec<_>>();
    let ports = names
        .iter()
        .map(|k| format!("inputs.{k}={{type='string'}}\n"))
        .collect::<String>();
    let bindings = names
        .iter()
        .map(|k| format!("inputs.{k}={{from='input.{k}'}}\n"))
        .collect::<String>();
    let project = format!(
        r#"version=2
[operations."many@1"]
kind="external"
argv=["many"]
{ports}
inputs.again={{type="string"}}
[operations."one@1"]
kind="external"
argv=["one"]
inputs.text={{type="string"}}
"#
    );
    let many = format!(
        "version=1\ninputs={names:?}\n[[nodes]]\nid='a'\nuses='many@1'\n{bindings}inputs.again={{from='input.port00'}}"
    );
    let one = "version=1\ninputs=['text']\n[[nodes]]\nid='a'\nuses='one@1'\ninputs.text={from='input.text'}";
    let c = Catalog::read(
        &project,
        &Map::from([("many".into(), many), ("one".into(), one.into())]),
    )?;
    let exact = "\u{44f}".repeat(65536);
    let error = Message::from(
        c.plan("/virtual".into(), "one", &[format!("text={exact}x")])
            .unwrap_err(),
    )
    .english();
    ensure(
        error.contains("text")
            && error.contains("131072")
            && error.contains("artifact")
            && !error.contains('\u{44f}'),
        "single input limit",
    )?;
    let mut s = local(&c);
    let input = names.iter().map(|k| format!("{k}={exact}")).collect();
    select(&mut s, &c, manual("many", input))?;
    ensure(
        s.plan.inputs.len() == 64 && s.plan.inputs["J1/port00"] == exact,
        "counted two consumers",
    )?;
    let problem = select(&mut s, &c, manual("one", vec!["text=x".into()])).unwrap_err();
    ensure(
        problem.english().contains("J2")
            && problem.english().contains("text")
            && problem.english().contains("8388608")
            && problem.english().contains("artifact")
            && !problem.english().contains('\u{44f}')
            && s.history.len() == 1
            && s.plan.inputs.len() == 64,
        "plan limit failed",
    )?;
    select(&mut s, &c, manual("one", vec!["text=".into()]))?;
    ensure(s.plan.inputs["J2/text"] == "", "empty string rejected")
}

pub(super) fn run() -> Result<Session, Message> {
    inputs()?;
    limits()?;
    let graph = r#"version=1
[[nodes]]
id="a"
uses="step@1"
[[nodes]]
id="b"
uses="step@1"
resources=["shared"]
[[nodes]]
id="join"
uses="step@1"
after=["a","b"]
"#;
    let c = Catalog::read(
        PROJECT,
        &Map::from([
            ("child".into(), CHILD.into()),
            ("pair".into(), graph.into()),
        ]),
    )?;
    for dependent in [true, false] {
        let mut s = local(&c);
        select(&mut s, &c, manual("pair", vec![]))?;
        let mut second = manual("pair", vec![]);
        if dependent {
            second.after.insert("J1".into());
        }
        select(&mut s, &c, second)?;
        start(&mut s)?;
        if dependent {
            done(&mut s, "J1/a", ok())?;
            done(&mut s, "J1/b", ok())?;
            ensure(!s.state.issued("J2"), "started before join")?;
            let mut failure = Session::restore(s.plan.clone(), s.history.clone())?;
            done(&mut failure, "J1/join", failed())?;
            ensure(
                !failure.state.issued("J2"),
                "failed join unlocked successor",
            )?;
            done(&mut s, "J1/join", ok())?;
            ensure(s.state.issued("J2"), "successor not released")?;
            continue;
        }

        ensure(
            s.state.running().count() == 3 && s.state.issued("J2"),
            "unused third slot",
        )?;
        done(&mut s, "J2/a", ok())?;
        ensure(
            serde_json::json!(s.summary("run", true, 1))["waits"]["J2/b"][0]["name"] == "shared"
                && s.state.latest("J2/b").is_none(),
            "lost resource lease",
        )?;
        done(&mut s, "J1/b", ok())?;
        done(&mut s, "J2/b", ok())?;
        done(&mut s, "J2/join", ok())?;
        ensure(
            matches!(s.state.status("J2"), Some(Status::Succeeded { .. }))
                && s.state.latest("J1/join").is_none(),
            "priority serialized jobs",
        )?;
        done(&mut s, "J1/a", ok())?;
        done(&mut s, "J1/join", ok())?;
        ensure(
            s.closed() && s.attempts().len() == 6,
            "unexpected local actions",
        )?;
        return Ok(s);
    }
    unreachable!()
}
