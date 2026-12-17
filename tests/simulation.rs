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
        for topic in [
            "commands", "get", "update", "history", "clean", "plan", "run", "events", "simulate",
        ] {
            dir.cli(&["get", topic], 0);
        }

        let guide = dir.start(&["get"]).wait(0);
        assert!(guide.contains(concat!("Autopilot ", env!("CARGO_PKG_VERSION"))));
        assert!(guide.contains("plan --workflow checks") && guide.contains("after"));
        dir.cli(&["get"], 0);

        for topic in ["run", "plan"] {
            let help = dir.start(&["get", topic]).wait(0);
            assert!(help.contains(&format!("autopilot get {topic} --json")));
            assert!(help.lines().count() < 15 && !help.contains("$defs"));
            if topic == "run" {
                assert!(help.contains("Ctrl+C") && help.contains("get watch"));
            }
        }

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

    let text = dir.start(&["plan", "--workflow", "checks"]).wait(0);
    assert!(text.contains("/bin/echo format") && text.contains("format → test"));
    assert!(!text.contains("{}") && !text.contains("waits for"));

    let preview = dir.start(&["simulate", "--workflow", "checks"]).wait(3);
    assert!(preview.contains("format") && preview.contains("stdout"));
    assert!(preview.contains("не запускались") && !preview.contains("history"));

    let scenario = dir
        .start(&["simulate", "--scenario", "checks", "--seed", "42"])
        .wait(0);
    assert!(scenario.contains("checks") && scenario.contains("seed 42"));
    assert!(!scenario.contains("history"));

    let status = dir.start(&["status", "--workflow", "checks"]).wait(0);
    assert!(status.contains("Сохранённых запусков нет"));

    let project = include_str!("../examples/checks/autopilot.toml")
        .replace("/bin/echo", "tool-not-installed");
    dir.write("autopilot.toml", &project);
    dir.cli(&["plan", "--workflow", "checks"], 0);

    let missing = dir.cli(&["run", "--workflow", "checks"], 1);
    assert_eq!(missing["error"]["code"], "missing_tool");
    assert!(missing.get("runId").is_none());
    assert_eq!(dir.cli(&["status"], 0)["data"]["state"], "absent");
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

fn examples() {
    let list = Sandbox::new().cli(&["get", "examples"], 0);

    for name in ["report", "implement", "implement-heavy", "conditions"] {
        let dir = Sandbox::new();
        let guide = dir.start(&["get"]).wait(0);
        assert!(guide.contains(concat!("Autopilot ", env!("CARGO_PKG_VERSION"))));
        assert!(guide.contains("get watch") && guide.contains(&format!("get examples {name} ")));
        assert!(list["data"].as_array().unwrap().contains(&json!(name)));

        let sample = dir.cli(&["get", "examples", name], 0);
        let files = sample["data"]["files"].as_object().unwrap();

        if name == "implement" {
            assert_eq!(files.len(), 1);
            let source = files["autopilot.toml"].as_str().unwrap();
            let text = dir.start(&["get", "examples", name]).wait(0);
            assert!(text.contains(&format!("\n{source}")));

            let config: toml::Value = toml::from_str(source).unwrap();
            assert_eq!(config["execution"]["workflow"].as_str(), Some(name));
            assert_eq!(config["git"]["autoMerge"].as_bool(), Some(false));
        }

        for (path, text) in files {
            dir.write(path, text.as_str().unwrap());
        }

        let entry = dir.cli(&["get", "workflows", name], 0);
        assert_eq!(entry["data"]["name"], name);
        if entry["data"]["direct"] == true {
            let plan = dir.cli(&["plan", "--workflow", name], 0);
            if name == "report" {
                assert_eq!(plan["data"]["reviews"]["article/write"]["maxRepairs"], 1);
                assert_eq!(
                    plan["data"]["nodes"]["review"]["inputs"]["subject"]["from"],
                    "article/write.draft"
                );
            }
        } else {
            let prepare = dir.cli(&["get", "operations", "git.candidate@1"], 0);
            let delivery = dir.cli(&["get", "operations", "git.deliver@1"], 0);
            assert!(
                prepare["data"]["permissions"]
                    .as_str()
                    .unwrap()
                    .contains("Цель не меняется")
            );
            assert!(
                delivery["data"]["permissions"]
                    .as_str()
                    .unwrap()
                    .contains("fast-forward")
            );
            assert!(!delivery.to_string().contains("project.report"));
        }
        assert!(!dir.home.path().join(".local").exists());
    }
    let dir = Sandbox::new();
    dir.copy("examples/checks");
    let project =
        include_str!("../examples/checks/autopilot.toml").to_owned() + "\n[notifications]\n";
    for bad in [
        "channels=['terminal','terminal']",
        "channels=['none']",
        "channels=['desktop']\nlongRunningAfter='0m'",
        "channels=['terminal']\nlongRunningAfter='18446744073709551615h'",
        "channels=['terminal']\nlongRunningAfter='3'",
    ] {
        dir.write("autopilot.toml", &format!("{project}{bad}"));
        assert!(
            dir.cli(&["plan", "--workflow", "checks"], 2)["error"]["message"]
                .as_str()
                .unwrap()
                .contains("notifications")
        );
    }
    let source = format!("{project}channels=['terminal']\nlongRunningAfter='45m'");
    dir.write("autopilot.toml", &source);
    let schemas = dir.cli(&["get", "plan"], 0);
    validate(
        &schemas["data"]["schemas"]["project"],
        &json!(toml::from_str::<toml::Value>(&source).unwrap()),
    );
    let plan = dir.cli(&["plan", "--workflow", "checks"], 0);
    assert_eq!(plan["data"]["notifications"]["longRunningMs"], 2_700_000);
    validate(&schemas["data"]["schemas"]["plan"], &plan["data"]);
}

fn queue_guide() {
    let dir = Sandbox::new();
    dir.copy("examples/development");
    let get = |topic: &str, name: &str| dir.cli(&["get", topic, name], 0)["data"].clone();
    assert_eq!(
        get("workflows", "implement")["example"],
        "autopilot add <спека> --workflow implement --dry-run"
    );
    assert_eq!(get("workflows", "audit")["example"], "autopilot plan");
    let verify = get("operations", "verification@1");
    assert_eq!(verify["inputs"]["subject"]["type"], "string");
    assert!(verify["example"].as_str().unwrap().contains("impl.tree"));
    for op in ["git.candidate@1", "git.deliver@1"] {
        assert!(
            get("operations", op)["permissions"]
                .as_str()
                .unwrap()
                .contains("назначение")
        );
    }
    let help = dir.cli(&["get", "plan"], 0);
    let project: toml::Value =
        toml::from_str(include_str!("../examples/development/autopilot.toml")).unwrap();
    validate(&help["data"]["schemas"]["project"], &json!(project));
    let scenario = dir.cli(
        &["simulate", "--scenario", "queue-audit", "--seed", "43"],
        0,
    );
    validate(&help["data"]["schemas"]["plan"], &scenario["data"]["plan"]);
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
                    if name == "nested-failure" {
                        let reason = report["data"]["state"]["nodes"]["A/verify"]["reason"]
                            .as_str()
                            .unwrap();
                        assert!(reason.contains("кодом 1") && !reason.contains("Some("));
                    }

                    scenario(name, 43, 0);
                    scenario(name, 44, 0);
                }
                "material"
                | "external-repair"
                | "parallel-review"
                | "review-interruption"
                | "recovery" => {
                    for seed in 0..12 {
                        scenario(name, seed, 0);
                    }
                }
                "blocked-and-resume" => assert_eq!(report, scenario(name, 42, 0)),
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
        "queue",
        "queue-notifications",
        "queue-control",
        "queue-review",
        "queue-audit",
        "queue-candidate",
        "operator",
        "material",
        "external-repair",
        "parallel-review",
        "review-interruption",
        "blocked-and-resume",
        "recovery",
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
        "Simulation OK ({} scenarios, seeds 0..11, 42, 43, 44)",
        ran.len()
    );
}

fn main() {
    guide();
    schemas();
    examples();
    queue_guide();
    queue_scope();
    compilation();
    independent_roots();
    generated_toml();
    catalog();
    review_plans();
    scenarios();
}

fn review_plans() {
    let dir = Sandbox::new();
    dir.copy("examples/article");
    let project = include_str!("../examples/article/autopilot.toml");
    let graph = include_str!("../examples/article/workflows/article.toml");
    let plan = ["plan", "--workflow", "article"];
    let schemas = dir.cli(&["get", "plan"], 0);
    let checked = dir.cli(&plan, 0);
    validate(&schemas["data"]["schemas"]["plan"], &checked["data"]);
    let review = dir.cli(&["get", "operations", "project.review@1"], 0);
    assert_eq!(review["data"]["executor"], "claude");
    assert_eq!(review["data"]["inputs"]["subject"]["format"], "artifact");
    let test = |source: &str, code| {
        dir.write("workflows/article.toml", source);
        dir.cli(&plan, code)
    };
    for invalid in [
        graph.replace("check = true", "check = {maxRepairs=1}"),
        graph.replace("check = true", "check = true\nmaxRepairs=0"),
        graph.replace("maxRepairs = 2", "maxRepairs=-1"),
        graph.replace("from = \"write.draft\"", "value = \"draft\""),
        graph.replace("after = [\"review\", \"facts\"]", "after = [\"review\"]"),
        graph.replace(
            "check = true",
            "check = true\nwhen={from='review.accepted',eq=true}",
        ),
        graph.replace(
            "inputs.question = { value = \"Разрешить экспорт этой редакции?\" }",
            "",
        ),
        graph.replace(
            "inputs.subject = { from = \"write.draft\" }\ninputs.question",
            "inputs.question",
        ),
        graph.replace(
            "inputs.subject = { from = \"write.draft\" }\ninputs.question",
            "inputs.subject={value='x'}\ninputs.question",
        ),
        graph.replace("maxRepairs = 2", "after=['review']"),
    ] {
        test(&invalid, 2);
    }

    test(
        &format!("{graph}\nwhen={{from='approve.subject',eq=123}}"),
        2,
    );

    let conditional = graph.replace(
        "after = [\"review\", \"facts\"]",
        "when={from='review.accepted',eq=true}",
    );
    test(&conditional, 2);
    test(&conditional.replace("id = \"facts\"\nuses = \"project.facts@1\"\ninputs.subject = { from = \"write.draft\" }\ncheck = true\n\n[[nodes]]\n",""),0);

    let series = graph.replace("id = \"facts\"", "id='facts'\nafter=['review']");
    assert_eq!(
        test(&series, 0)["data"]["reviews"]["write"]["groups"],
        json!([{"review":"draft"},{"facts":"draft"}])
    );

    for bad in [
        project.replace("executor = \"codex\"", "executor = 'codex'\nskill='x'"),
        project.replace("type = \"boolean\"", "type = 'string'"),
        project.replace("type = \"string\", format", "type = 'object', format"),
        project.replace(
            "inputs.document = { type = \"string\", format = \"artifact\" }",
            "inputs.document={type='string'}",
        ),
    ] {
        dir.write("autopilot.toml", &bad);
        test(graph, 2);
    }

    dir.write(
        "autopilot.toml",
        &project.replace(
            "outputs.draft =",
            "outputs.summary={type='string',format='artifact'}\noutputs.draft =",
        ),
    );
    let early = graph.replace("approve.subject", "write.summary");
    test(&early, 2);
    test(&format!("{early}\nafter=['approve']"), 0);
    let pair = graph.replace(
        "id = \"facts\"\nuses = \"project.facts@1\"\ninputs.subject = { from = \"write.draft\" }",
        "id='facts'\nuses='project.facts@1'\ninputs.subject={from='write.summary'}",
    );
    assert_eq!(
        test(&pair, 0)["data"]["reviews"]["write"]["groups"][0]["facts"],
        "summary"
    );

    dir.write(
        "autopilot.toml",
        &format!("{project}\n[operations.'inner@1']\nkind='workflow'\nworkflow='inner'"),
    );
    dir.write("workflows/inner.toml","version=1\ninputs=['item']\n[[nodes]]\nid='check'\nuses='project.review@1'\ninputs.subject={from='input.item'}\ncheck=true");
    let nested = "version=1\n[[nodes]]\nid='a'\nuses='project.write@1'\n[[nodes]]\nid='b'\nuses='project.write@1'\n[[nodes]]\nid='first'\nuses='inner@1'\ninputs.item={from='a.draft'}\n[[nodes]]\nid='second'\nuses='inner@1'\ninputs.item={from='b.draft'}";
    dir.write(
        "workflows/publish.toml",
        "version=1\n[[nodes]]\nid='copy'\nuses='project.write@1'",
    );
    dir.write("autopilot.toml",&format!("{project}\n[operations.'inner@1']\nkind='workflow'\nworkflow='inner'\n[operations.'publish@1']\nkind='workflow'\nworkflow='publish'"));
    test(
        &format!(
            "{nested}\n[[nodes]]\nid='publish'\nuses='publish@1'\nwhen={{from='a.draft',eq='ok'}}"
        ),
        2,
    );
    let cyclic = r#"version=1
[[nodes]]
id="one"
uses="project.write@1"
[[nodes]]
id="two"
uses="project.write@1"
[[nodes]]
id="a"
uses="project.review@1"
inputs.subject={from="one.draft"}
check=true
after=["c"]
[[nodes]]
id="b"
uses="project.review@1"
inputs.subject={from="one.draft"}
check=true
[[nodes]]
id="c"
uses="project.review@1"
inputs.subject={from="two.draft"}
check=true
[[nodes]]
id="d"
uses="project.review@1"
inputs.subject={from="two.draft"}
check=true
after=["b"]
"#;
    assert!(
        test(cyclic, 2)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("cyclic review wait")
    );
    let reviews = &test(nested, 0)["data"]["reviews"];
    assert_eq!(reviews["a"]["groups"][0]["first/check"], "draft");
    assert_eq!(reviews["b"]["groups"][0]["second/check"], "draft");
    test(&format!("{nested}\nwhen={{from='b.draft',eq='never'}}"), 2);
}

// Feed the CLI branch facts and catalog changes without creating a repository
// or granting a process the right to execute the preview.
fn queue_scope() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Sandbox::new();
    dir.copy("examples/development");
    fs::create_dir(dir.root.path().join("no-tools")).unwrap();
    dir.write(
        "no-tools/git",
        r##"#!/usr/bin/perl
use Cwd qw(getcwd);
my $args=join(' ',@ARGV);
if($args=~/--show-toplevel/){print getcwd()}
elsif($args=~/--git-common-dir/){print 'sandbox'}
elsif($args=~/symbolic-ref/){
    open my $f,'<','branch' or die;
    my $b=<$f>;
    exit 1 if $b eq "detached";
    print "refs/heads/$b";
}elsif($args=~/ls-tree/){
    for my $i (1..4){print "100644 blob 00$i\tspec/actual/00$i-task$i.md\0";}
}elsif($args=~/cat-file --batch/){
    while (<STDIN>) {
        chomp;
        my $text = "# $_. task\n";
        print "$_ blob ",length($text),"\n",$text,"\n";
    }
}
elsif($args!~/diff|ls-files/){die $args}
"##,
    );
    fs::set_permissions(
        dir.root.path().join("no-tools/git"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    dir.write(".git", "virtual checkout");
    dir.write("branch", "main");
    let preview = dir.cli(&["add", "--all", "--dry-run"], 0);
    assert!(!dir.home.path().join(".local").exists());
    let added = dir.cli(&["add", "--all"], 0);
    let id = added["runId"].as_str().unwrap();
    let status = dir.cli(&["status"], 0);
    assert_eq!(
        status["data"]["build"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(dir.cli(&["get", "status"], 0)["data"]["storageVersion"], 5);
    assert_eq!(status["data"]["storageVersion"], 5);
    let cursor = status["data"]["cursor"].to_string();
    assert_eq!(dir.cli(&["watch"], 0)["data"], status["data"]);
    assert_eq!(dir.cli(&["queue"], 0)["data"], status["data"]);
    let text = dir.start(&["status"]).wait(0);
    assert!(text.contains("○ Waiting") && text.contains("J4"));
    assert!(text.contains(concat!("v", env!("CARGO_PKG_VERSION"))));
    for command in ["watch", "queue"] {
        assert_eq!(dir.start(&[command]).wait(0), text);
    }
    for command in ["events", "watch"] {
        assert!(
            dir.start(&[command, "--since", &cursor, "--json"])
                .wait(0)
                .is_empty()
        );
    }
    let records = dir.start(&["events", "--json"]).wait(0);
    let lines: Vec<serde_json::Value> = records
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines[0]["data"]["cursor"], 1);
    assert_eq!(dir.cli(&["status"], 0), status);
    let plan = dir.cli(&["plan"], 0);
    assert_eq!(preview["data"]["plan"], plan["data"]);
    assert_eq!(
        plan["data"]["queue"]["audits"]["M1-1"]["group"],
        json!(["J1", "J2", "J3", "J4"])
    );
    assert_eq!(dir.cli(&["simulate"], 3)["data"]["plan"], plan["data"]);
    assert!(
        dir.start(&["plan", "--graph"])
            .wait(0)
            .contains("M1-1/audit")
    );
    assert!(
        dir.cli(&["plan", "--workflow", "report", "--input", "text"], 0)["data"]["queue"].is_null()
    );
    for name in ["AIS-20", "AIS-21"] {
        dir.write("branch", name);
        assert_eq!(dir.cli(&["queue"], 0)["data"]["jobs"], json!([]));
        assert_ne!(dir.cli(&["add", "001"], 0)["runId"], id);
        assert_eq!(
            dir.cli(&["status", "--run", id], 0)["data"]["target"]["branch"],
            "refs/heads/main"
        );
    }
    dir.write("branch", "detached");
    dir.cli(&["add", "001"], 2);
    for command in ["status", "pause", "resume", "stop"] {
        let err = dir.cli(&[command], 2);
        assert!(err["error"]["message"].as_str().unwrap().contains("--run"));
    }
    assert_eq!(dir.cli(&["status", "--run", id], 0), status);
    dir.write("branch", "main");
    let path = dir.root.path().join("workflows/report.toml");
    let source = fs::read_to_string(&path).unwrap();
    dir.write("workflows/report.toml", &format!("{source}\n# changed"));
    dir.cli(&["plan"], 2);
    fs::remove_file(&path).unwrap();
    dir.cli(&["run"], 2);
    dir.write("workflows/report.toml", &source);
    assert_eq!(dir.cli(&["plan"], 0), plan);
}
