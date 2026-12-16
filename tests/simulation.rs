mod common;

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use serde_json::json;

use common::{Sandbox, validate};

const PLAN: &[&str] = &["plan", "--workflow", "graph"];

fn guide() {
    let dir = Sandbox::new();
    assert!(
        dir.start(&["--help"])
            .wait(0)
            .starts_with("Агенту — сначала autopilot get")
    );

    for _ in 0..2 {
        for topic in ["commands", "get", "plan", "run", "events", "simulate"] {
            dir.cli(&["get", topic], 0);
        }

        let guide = dir.start(&["get"]).wait(0);
        assert!(guide.contains("plan --workflow checks") && guide.contains("after"));
        dir.cli(&["get"], 0);

        dir.write("autopilot.toml", "invalid TOML");
    }

    dir.copy("examples/checks");
    let plan = dir.cli(&["plan", "--workflow", "checks"], 0);
    let preview = dir.cli(&["simulate", "--workflow", "checks"], 3);

    assert_eq!(preview["data"]["plan"], plan["data"]);
    assert_eq!(preview["data"]["waitingFor"]["action"]["nodeId"], "format");
    assert_eq!(
        preview["data"]["state"]["nodes"]["test"]["status"],
        "waiting"
    );

    let project = include_str!("../examples/checks/autopilot.toml")
        .replace("/bin/echo", "tool-not-installed");
    dir.write("autopilot.toml", &project);
    dir.cli(&["plan", "--workflow", "checks"], 0);

    let missing = dir.cli(&["run", "--workflow", "checks"], 1);
    assert_eq!(missing["error"]["code"], "missing_tool");
    assert_eq!(fs::read_dir(dir.root.path()).unwrap().count(), 2);

    for args in [
        &["simulate", "--scenario", "unknown"][..],
        &["simulate", "--scenario", "checks", "--input", "ignored"],
        &["simulate", "--scenario", "checks", "--workflow", "checks"],
        &["simulate", "--workflow", "checks", "--seed", "3"],
        &["plan", "--workflow", "checks", "--graph"],
        &["plan", "--workflow", "checks", "--input", "unexpected"],
        &["get", "unknown"],
    ] {
        dir.cli(args, 2);
    }
}

fn schemas() {
    let dir = Sandbox::new();
    let help = dir.cli(&["get", "plan"], 0);
    let schemas = &help["data"]["schemas"];
    assert_eq!(schemas["version"], 1);

    for project in ["examples/checks", "scenarios"] {
        let dir = Sandbox::new();
        dir.copy(project);

        let parsed = |path: &Path| {
            let source = fs::read_to_string(path).unwrap();
            serde_json::to_value(toml::from_str::<toml::Value>(&source).unwrap()).unwrap()
        };

        validate(
            &schemas["project"],
            &parsed(&dir.root.path().join("autopilot.toml")),
        );

        for entry in fs::read_dir(dir.root.path().join("workflows")).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_stem().unwrap().to_str().unwrap();

            validate(&schemas["workflow"], &parsed(&path));

            if name != "pair" {
                let plan = dir.cli(&["plan", "--workflow", name], 0);
                validate(&schemas["plan"], &plan["data"]);
            }
        }
    }
}

const PROJECT: &str = r#"version = 1
[operations."probe@1"]
kind = "external"
argv = ["/bin/sh", "-c", "/usr/bin/touch executed"]
inputs.arg = { type = "string", enum = ["ok"] }
outputs.out = { type = "integer" }
"#;

const GRAPH: &str = r#"version = 1
[[nodes]]
id = "001"
uses = "probe@1"
inputs.arg = { value = "ok" }
[outputs]
out = { from = "001.out" }
"#;

fn compilation() {
    let dir = Sandbox::new();
    dir.write("autopilot.toml", PROJECT);
    let check = |graph: &str, port: &str| {
        dir.write("workflows/graph.toml", graph);

        let error = dir.cli(PLAN, 2);
        let message = error["error"]["message"].as_str().unwrap();
        assert!(
            message.contains(port) && message.contains("workflows/graph.toml"),
            "{message} expected {port} for {graph}"
        );
    };

    dir.write("workflows/graph.toml", GRAPH);
    let valid = dir.cli(PLAN, 0);
    assert_eq!(valid["data"]["nodes"]["001"]["uses"], "probe@1");
    check(&valid["data"].to_string(), "TOML");
    let mut exported = valid["data"].clone();
    exported["nodes"]["001"]
        .as_object_mut()
        .unwrap()
        .retain(|_, v| !v.is_null());
    check(&toml::to_string(&exported).unwrap(), "workflows/graph.toml");

    for (from, to, port) in [
        ("version = 1", "version = 2", "version"),
        ("version = 1", "version = 1\nversion = 1", "TOML"),
        ("001", "input", "input"),
        ("probe@1", "probe@9", "probe@9"),
        ("probe@1", "missing@1", "missing@1"),
        ("inputs.arg", "inputs.other", "other"),
        ("inputs.arg", "arg", "arg"),
        ("001.out", "001.missing", "out"),
        ("001.out", "other/001.out", "out"),
        ("001.out", "input.arg", "out"),
        ("from = \"001.out\"", "value = 4", "out"),
        (
            "[outputs]",
            "when = { from = \"001.out\", eq = \"text\" }\n[outputs]",
            "when",
        ),
        ("[outputs]", "after = [\"001\"]\n[outputs]", "cycle"),
        ("[outputs]", "resources = [\"gpu\"]\n[outputs]", "gpu"),
        (
            "[outputs]",
            "[[nodes]]\nid = \"001\"\nuses = \"probe@1\"\n[outputs]",
            "001",
        ),
        ("[outputs]", "mystery = 1\n[outputs]", "mystery"),
    ] {
        check(&GRAPH.replace(from, to), port);
    }

    for bad in [
        "{}",
        "'ok'",
        "{from='001.out', value='ok'}",
        "{value='ok',extra=1}",
        "{from='unknown.out'}",
        "{value='bad'}",
        "{value=13}",
        "{value=2026-12-16}",
        "{value=inf}",
    ] {
        check(&GRAPH.replace("{ value = \"ok\" }", bad), "arg");
    }

    let invalid = dir.cli(PLAN, 2);
    for argv in [PLAN, &["plan", "--workflow", "graph", "--graph"]] {
        let (stdout, stderr) = dir.start(argv).streams(2);
        assert!(stdout.is_empty());
        assert_eq!(stderr.trim(), invalid["error"]["message"].as_str().unwrap());
    }
    dir.write("workflows/graph.toml", GRAPH);
    for project in [
        PROJECT.replace("version = 1", "version = 0"),
        PROJECT.replace("version = 1", "version = 1\n[execution]\nmaxParallel = 0"),
        PROJECT.replace("version = 1", "version = 1\n[resources]\ngpu = -1"),
        PROJECT.replace("version = 1", "version = 1\n[resources]\ngpu = 0"),
        PROJECT.replace("integer", "bad-type"),
        PROJECT.replace("type = \"integer\"", "type = ['string','integer']"),
        PROJECT.replace("argv =", "unexpected ="),
        format!("{PROJECT}\n[operations.\"probe@1\"]\nkind='command'"),
        "version=1\n[operations.'probe@1']\nkind='workflow'\nworkflow='graph'".into(),
        PROJECT.replace(
            "type = \"integer\"",
            "type = \"integer\", '$ref' = 'file:///unavailable'",
        ),
    ] {
        dir.write("autopilot.toml", &project);
        dir.cli(PLAN, 2);
    }

    dir.write("autopilot.toml", PROJECT);
    let direct = GRAPH
        .replace("version = 1", "version=1\ninputs=['arg']")
        .replace("value = \"ok\"", "from = \"input.arg\"");
    dir.write("workflows/graph.toml", &direct);
    dir.cli(&["run", "--workflow", "graph", "--input"], 2);
    assert!(
        dir.start(&[
            "--json",
            "plan",
            "--workflow",
            "graph",
            "--input",
            "ok",
            "--graph"
        ])
        .wait(2)
        .contains("error")
    );
    dir.cli(PLAN, 2);

    for (value, code) in [("ok", 0), ("bad", 2)] {
        dir.cli(&["plan", "--workflow", "graph", "--input", value], code);
    }

    let reference = PROJECT.replace(
        "enum = [\"ok\"]",
        "'$defs'={a={type='string', pattern='^ok$'}}, '$ref'='#/$defs/a'",
    );
    dir.write("autopilot.toml", &reference);
    let help = dir.cli(&["get", "workflows", "graph"], 0);
    assert_eq!(
        help["data"]["example"],
        "autopilot plan --workflow graph --input='ok'"
    );

    dir.write("autopilot.toml",&format!("{reference}\n[operations.'also@1']\nkind='external'\nargv=['noop']\ninputs.v={{type='string',enum=['ok']}}"));
    dir.write(
        "workflows/graph.toml",
        &format!("{direct}\n[[nodes]]\nid='second'\nuses='also@1'\ninputs.v={{from='input.arg'}}"),
    );
    dir.cli(&["plan", "--workflow", "graph", "--input=ok"], 0);
    dir.cli(&["plan", "--workflow", "graph", "--input=bad"], 2);

    let second = r#"
[operations."number@1"]
kind="external"
argv=["consume"]
inputs.number={type="number"}
"#;
    let consumer = "\n[[nodes]]\nid='consume'\nuses='number@1'\ninputs.number={from='001.out'}\n";
    dir.write("autopilot.toml", &format!("{PROJECT}{second}"));
    dir.write("workflows/graph.toml", &format!("{GRAPH}{consumer}"));
    dir.cli(PLAN, 0);
    check(
        &format!("{direct}{}", consumer.replace("001.out", "input.arg")),
        "number",
    );

    assert!(!dir.root.path().join("executed").exists());
}

fn independent_roots() {
    let dir = Sandbox::new();
    dir.write(
        "autopilot.toml",
        r##"
version=1
[operations."check@1"]
kind="external"
argv=["check"]
inputs.a={type="string", "$id"="right/", "$defs"={x={pattern="^ok$"}}, "$ref"="#/$defs/x"}
inputs.b={type="string", "$defs"={x={pattern="^o.*$"}}, "$ref"="#/$defs/x"}
"##,
    );
    dir.write(
        "workflows/graph.toml",
        r##"
version=1
inputs=["s"]
[[nodes]]
id="one"
uses="check@1"
inputs.a={from="input.s"}
inputs.b={from="input.s"}
"##,
    );

    dir.cli(&["plan", "--workflow", "graph", "--input", "ok"], 0);
    dir.cli(&["simulate", "--workflow", "graph", "--input", "oo"], 2);
}

fn generated_toml() {
    let dir = Sandbox::new();
    dir.write(
        "autopilot.toml",
        &PROJECT.replace("inputs.arg", "inputs.'тема'"),
    );
    let operation = dir.cli(&["get", "operations", "probe@1"], 0);
    let example = operation["data"]["example"].as_str().unwrap();

    dir.write("workflows/-graph.toml", &format!("version=1\n{example}"));

    let sample = dir
        .start(&["--json", "get", "workflows", "--", "-graph"])
        .wait(0);
    let doc: serde_json::Value = serde_json::from_str(&sample).unwrap();
    assert_eq!(doc["data"]["example"], "autopilot plan --workflow=-graph");
    dir.cli(&["plan", "--workflow=-graph"], 0);

    let project = "version=1\n[operations.'project.caller@1']\nkind='command'\nargv=['unused']";
    dir.write("autopilot.toml", project);
    fs::remove_file(dir.root.path().join("workflows/-graph.toml")).unwrap();
    dir.write(
        "workflows/caller.toml",
        "version=1\ninputs=['a','b']\nnodes=[]",
    );
    let help = dir.cli(&["get", "workflows", "caller"], 0);
    let data = &help["data"];
    dir.write(
        "autopilot.toml",
        &format!("{project}\n{}", data["autopilot.toml"].as_str().unwrap()),
    );
    dir.write(
        "workflows/caller2.toml",
        data["workflows/caller2.toml"].as_str().unwrap(),
    );
    dir.cli(&["plan", "--workflow", "caller2"], 0);
}

fn catalog() {
    let dir = Sandbox::new();
    dir.copy("scenarios");

    for (topic, key) in [("operations", "objects@1"), ("workflows", "pair")] {
        let list = dir.start(&["get", topic]).wait(0);
        assert!(list.contains(key));
        assert!(
            dir.cli(&["get", topic], 0)["data"]
                .to_string()
                .contains(key)
        );

        let error = dir.cli(&["get", topic, "missing"], 2);
        assert!(
            error["error"]["message"]
                .as_str()
                .unwrap()
                .contains(&format!("autopilot get {topic}"))
        );

        let details = dir.start(&["get", topic, key]).wait(0);
        assert!(details.contains("object") && !details.contains("plan --workflow pair"));
    }

    let pair = dir.cli(&["get", "workflows", "pair"], 0);
    let op = dir.cli(&["get", "operations", "objects@1"], 0);
    let plan = dir.cli(&["plan", "--workflow", "bindings"], 0);

    assert_eq!(pair["data"]["direct"], false);
    assert_eq!(pair["data"]["version"], 1);
    assert_eq!(pair["data"]["example"], "autopilot plan --workflow caller");
    assert_eq!(op["data"]["uses"], "objects@1");
    assert_eq!(op["data"]["executor"], "combine");
    assert!(op["data"]["permissions"].is_string());

    for key in ["inputs", "outputs"] {
        assert_eq!(
            op["data"][key],
            plan["data"]["definitions"]["objects@1"][key]
        );
        assert_eq!(
            pair["data"][key],
            plan["data"]["definitions"]["pair@1"][key]
        );
    }

    dir.cli(&["plan", "--workflow", "pair"], 2);
    dir.write(
        "workflows/caller.toml",
        pair["data"]["workflows/caller.toml"].as_str().unwrap(),
    );
    dir.cli(&["plan", "--workflow", "caller"], 0);

    let nodes = &plan["data"]["nodes"];
    assert_eq!(nodes["combine"]["needs"], json!(["001", "verify"]));
    assert_eq!(nodes["combine/inner"]["inputs"]["left"]["from"], "001.data");
    assert_eq!(plan["data"]["outputs"]["result"], "combine/inner.result");

    for flags in [
        &["plan", "--workflow", "bindings"][..],
        &["plan", "--workflow", "bindings", "--graph"],
    ] {
        let text = dir.start(flags).wait(0);
        assert!(
            text.contains("001.data → combine/inner.left")
                && text.contains("verify → combine (after)")
        );

        if flags.contains(&"--graph") {
            assert!(text.contains("<details>"));
        }
    }

    let nested = include_str!("../scenarios/workflows/nested-join.toml");
    dir.write(
        "workflows/nested-join.toml",
        &nested.replace("A.text", "A/draft.text"),
    );
    dir.cli(&["plan", "--workflow", "nested-join"], 2);
    assert_eq!(fs::read_dir(dir.root.path()).unwrap().count(), 2);
}

fn scenarios() {
    let dir = Sandbox::new();
    dir.write("autopilot.toml", "this file must never be opened");
    let names = dir.cli(&["get", "simulate"], 0);
    let mut ran = BTreeSet::new();
    let scenario = |name: &str, seed: u64, code: i32| {
        dir.cli(
            &["simulate", "--scenario", name, "--seed", &seed.to_string()],
            code,
        )
    };

    for item in names["data"]["scenarios"].as_array().unwrap() {
        let name = item.as_str().unwrap();

        if matches!(name, "foreign-attempt" | "deadline" | "missing-response") {
            let fail = scenario(name, 42, 1);
            let message = fail["error"]["message"].as_str().unwrap();

            let cause = match name {
                "foreign-attempt" => "unknown or closed attempt foreign",
                "deadline" => "expected result by virtual 60000 ms, got 60001",
                "missing-response" => "got no fixture",
                _ => unreachable!(),
            };

            assert!(message.contains(cause), "{message}");
            let events = message
                .split_once("Events: ")
                .unwrap()
                .1
                .split_once(". Repeat:")
                .unwrap()
                .0;
            let trace: serde_json::Value = serde_json::from_str(events).unwrap();
            assert_eq!(trace.as_array().unwrap().len(), 1);
            assert_eq!(trace[0]["actions"].as_array().unwrap().len(), 1);
            assert_eq!(trace[0]["actions"][0]["nodeId"], "one");

            for word in [
                name,
                "seed 42",
                "expected",
                "got",
                "Events",
                "autopilot simulate --scenario",
            ] {
                assert!(message.contains(word), "{message}");
            }
        } else {
            let report = scenario(name, 42, 0);
            assert_eq!(report["data"]["scenario"], name);

            match name {
                "parallel-join" => {
                    let other = scenario(name, 43, 0);

                    assert_eq!(report, scenario(name, 42, 0));
                    assert_ne!(
                        other["data"]["history"][1]["event"]["attemptId"],
                        report["data"]["history"][1]["event"]["attemptId"]
                    );
                }
                "nested-join" | "nested-failure" | "parallel-failure" => {
                    scenario(name, 43, 0);
                    scenario(name, 44, 0);
                }
                "protocol" => {
                    for seed in 0..11 {
                        scenario(name, seed, 0);
                    }
                }
                _ => {}
            }
        }

        assert!(ran.insert(name));
    }

    for required in [
        "parallel-join",
        "parallel-failure",
        "nested-join",
        "nested-failure",
        "resources",
        "invalid-resource",
        "precision",
        "large-decimal",
        "numeric-chain",
        "conditions",
        "missing-input",
        "missing-condition",
        "missing-output",
        "skip-call",
        "bindings",
        "enum",
        "protocol",
        "cancel",
        "blocked",
        "checks",
        "foreign-attempt",
        "deadline",
        "missing-response",
    ] {
        assert!(
            ran.contains(required),
            "missing required scenario {required}"
        );
    }

    println!(
        "Simulation OK ({} scenarios, seeds 0..10, 42, 43, 44)",
        ran.len()
    );
}

fn main() {
    guide();
    schemas();
    compilation();
    independent_roots();
    generated_toml();
    catalog();
    scenarios();
}
