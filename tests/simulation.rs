mod common;

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use serde_json::json;

use common::{Sandbox, russian, validate};

const PLAN: &[&str] = &["plan", "--workflow", "graph"];
const PLAN_CHECKS: &[&str] = &["plan", "--workflow", "checks"];

fn requests() {
    let dir = Sandbox::new();
    let rejected = |args: &[&str], code: &str, hint: &str| {
        let (stdout, stderr) = dir.start(args).streams(2);
        assert!(
            stdout.is_empty() && stderr.contains(hint),
            "{args:?} {stderr}"
        );

        let (out, err) = dir.start(&[args, &["--json"]].concat()).streams(2);
        assert!(err.is_empty(), "{err}");
        let doc: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(doc["error"]["code"], code, "{args:?}");
        assert_eq!(doc["error"]["message"], stderr.trim_end());
    };

    for args in [
        &["answer", "Q", "--text", "--private-017"][..],
        &["plan", "--workflow", "checks", "--input", "--private-017"],
    ] {
        let result = dir.cli(args, 2);
        assert_eq!(result["error"]["code"], "invalid_request");
        assert!(!result.to_string().contains("private-017"));
    }

    for invalid in [
        "0s",
        "01s",
        "-1m",
        "0.5m",
        "1",
        "1ms",
        "1d",
        "18446744073709551615h",
    ] {
        rejected(
            &["wait", "--run", "unknown", &format!("--timeout={invalid}")],
            "invalid_request",
            "--timeout",
        );
    }

    for _ in 0..2 {
        for (args, hint) in [
            (
                &["get", "workflow", "implement"][..],
                "ap get workflows implement",
            ),
            (
                &["get", "operation", "spec.author@1"],
                "ap get operations spec.author@1",
            ),
            (&["get", "plan", "extra"], "ap get plan"),
            (&["get", "unknown"], "get commands"),
            (&["unknown"], "get commands"),
            (&["plan", "--wrong"], "--wrong"),
            (&["show"], "autopilot show <REQUEST>"),
            (&["plan", "--workflow"], "autopilot plan"),
            (&["plan", "--input", "x"], "--workflow"),
            (&["add", "--replace"], "\nUsage: autopilot add --replace"),
            (&["add", "--replace", "a", "b"], "--replace"),
            (
                &["add", "--workflow", "checks", "--with-deps"],
                "--with-deps",
            ),
            (
                &["add", "one", "--workflow", "checks", "--input", "x"],
                "--input",
            ),
            (&["simulate", "--seed", "42"], "--scenario"),
            (&["simulate", "--answers", "a"], "--workflow"),
            (
                &["simulate", "--scenario", "checks", "--answers", "a"],
                "--answers",
            ),
            (
                &[
                    "simulate",
                    "--workflow",
                    "checks",
                    "--answers",
                    "a",
                    "--seed",
                    "1",
                ],
                "--seed",
            ),
            (
                &[
                    "simulate",
                    "--workflow",
                    "checks",
                    "--answers",
                    "a",
                    "--answers",
                    "b",
                ],
                "--answers",
            ),
            (&["plan", "--answers", "a"], "--answers"),
            (&["run", "--answers", "a"], "--answers"),
            (&["resume", "--answers", "a"], "--answers"),
            (&["simulate", "--input", "x", "--seed", "42"], "--input"),
            (
                &[
                    "simulate",
                    "--scenario",
                    "blocked-and-resume",
                    "--seed",
                    "42",
                    "--input",
                    "x",
                ],
                "--input",
            ),
            (
                &["simulate", "--workflow", "checks", "--seed", "42"],
                "--seed",
            ),
            (&["logs", "--follow"], "--attempt"),
            (&["get", "examples", "missing"], "get examples"),
        ] {
            rejected(args, "invalid_request", hint);
        }

        let (_, hint) = dir.start(&["logs", "--follow"]).streams(2);
        assert!(!hint.contains("<ID>"));
        let (text, error) = dir.start(&["get", "workflow", "--", "--json"]).streams(2);
        assert!(text.is_empty() && error.contains("ap get workflows -- --json"));
        let error = dir.start(&["--json", "plan", "--graph"]).wait(2);
        assert!(error.contains("invalid_request") && error.contains("--graph"));
        assert!(!dir.home.path().join(".local").exists());
        dir.write("autopilot.toml", "invalid TOML");
    }

    rejected(
        &["get", "workflows", "missing"],
        "invalid_project",
        "autopilot.toml",
    );
    dir.copy("examples/checks");
    for topic in ["workflows", "operations"] {
        rejected(
            &["get", topic, "missing"],
            "invalid_request",
            &format!("get {topic}"),
        );
        let list = dir.start(&["get", topic]).wait(0);
        let hint = list.split("Card → ap ").nth(1).unwrap();
        dir.start(&hint.split_whitespace().collect::<Vec<_>>())
            .wait(0);
    }
    for command in ["plan", "run", "simulate", "add"] {
        rejected(
            &[command, "--workflow", "missing"],
            "invalid_request",
            "get workflows",
        );
    }
    assert_eq!(dir.cli(&["history"], 0)["data"]["runs"], json!([]));
    dir.write(
        "workflows/checks.toml",
        &include_str!("../examples/checks/workflows/checks.toml")
            .replace("project.test@1", "missing@1"),
    );
    rejected(
        &["plan", "--workflow", "missing"],
        "invalid_project",
        "workflows/checks.toml",
    );
}

// A second language may change only the words for a person.
fn languages() {
    let mut dir = Sandbox::new();
    dir.copy("examples/checks");
    let requests = [
        (PLAN_CHECKS, 0),
        (&["simulate", "--workflow", "checks"], 3),
        (&["get", "commands"], 0),
        (&["get", "examples", "checks"], 0),
        (&["run", "--help"], 0),
        (&["get", "unknown"], 2),
        (&["plan", "--wrong"], 2),
    ];
    let replies = |dir: &Sandbox, json: &[&str]| {
        requests.map(|(args, code)| dir.start(&[args, json].concat()).streams(code))
    };
    let (text, json) = (replies(&dir, &[]), replies(&dir, &["--json"]));

    dir.language = Some("ru");
    assert_eq!(replies(&dir, &["--json"]), json);
    for (english, russian) in text.iter().zip(replies(&dir, &[])) {
        assert_ne!(*english, russian);
    }
    let (plan, _) = dir.start(PLAN_CHECKS).streams(0);
    let warning = "Programs may change project files and use system resources.";
    assert!(plan.contains(&russian(warning)), "{plan}");
    let keys: String = dir
        .start(&["get", "watch"])
        .wait(0)
        .split_inclusive('\n')
        .filter(|line| line.starts_with('|'))
        .collect();
    assert!(
        include_str!("../docs/guide.ru.md").contains(&keys) && !keys.is_empty(),
        "update the key table of the Russian guide"
    );

    dir.language = Some("de");
    let (_, refusal) = dir.start(PLAN_CHECKS).streams(2);
    assert!(refusal.contains("AUTOPILOT_LANG") && refusal.contains("en or ru"));
}

fn guide() {
    let dir = Sandbox::new();
    assert!(
        dir.start(&["--help"])
            .wait(0)
            .starts_with("Agents, start with autopilot get")
    );

    let commands = dir.cli(&["get", "commands"], 0);
    let root = dir.start(&["--help"]).wait(0);
    let mut listed = root
        .lines()
        .skip_while(|l| !l.starts_with("Commands:"))
        .skip(1)
        .take_while(|l| !l.is_empty())
        .map(|line| line.split_whitespace().next().unwrap())
        .collect::<Vec<_>>();
    listed.sort_unstable();
    assert_eq!(
        listed,
        commands["data"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>()
    );
    for (name, about) in commands["data"].as_object().unwrap() {
        let page = dir.start(&[name, "--help"]).wait(0);
        assert_eq!(page, dir.start(&["get", name]).wait(0));
        assert_eq!(page, dir.start(&["help", name]).wait(0));
        let purpose = about.as_str().unwrap();
        assert!(!purpose.is_empty() && root.contains(purpose) && page.contains(purpose));
        assert!(!page.contains("$defs") && page.contains("Example"));
        let detail = dir.cli(&["get", name], 0);
        if matches!(name.as_str(), "watch" | "run" | "resume") {
            let keys = detail["data"]["keys"].as_str().unwrap();
            assert!(
                include_str!("../docs/guide.md").contains(keys),
                "update guide key table"
            );
        }
        let sample = detail["data"]["example"].as_str().unwrap();
        assert!(page.contains(sample));
        let mut args = sample.split_whitespace().skip(1).collect::<Vec<_>>();
        args.push("--help");
        dir.start(&args).wait(0);
    }

    for hidden in [
        "internal-exec",
        "internal-guard",
        "internal-install",
        "internal-transfer",
    ] {
        assert!(!root.contains(hidden), "{hidden} leaked into --help");
        assert!(
            commands["data"].get(hidden).is_none(),
            "{hidden} leaked into get commands"
        );
        dir.cli(&["help", hidden], 2);
        dir.cli(&["get", hidden], 2);
        dir.cli(&[hidden, "--help"], 2);
    }

    for _ in 0..2 {
        for topic in [
            "commands", "get", "update", "history", "clean", "cancel", "plan", "run", "events",
            "simulate",
        ] {
            dir.cli(&["get", topic], 0);
        }

        let guide = dir.start(&["get"]).wait(0);
        assert!(guide.contains(concat!("Autopilot ", env!("CARGO_PKG_VERSION"))));
        assert!(guide.contains("plan --workflow checks") && guide.contains("after"));
        dir.cli(&["get"], 0);
        for key in [
            "data.files",
            "data.nodes",
            "get agents",
            "[agents.NAME]",
            "--settings",
            "get operations",
            "get workflows",
            "get simulate",
            "--dry-run",
        ] {
            assert!(guide.contains(key), "{key}");
        }
        for line in guide
            .lines()
            .filter_map(|line| line.strip_prefix("  ap get "))
            .filter(|arg| !matches!(*arg, "operations" | "workflows" | "agents"))
        {
            let mut args = vec!["get"];
            let (command, pipe) = line.split_once(" | ").unzip();
            args.extend(command.unwrap_or(line).split_whitespace());
            let output = dir.start(&args).wait(0);

            if let Some(filter) = pipe {
                assert_eq!(
                    filter,
                    r#"jq -erj '.data.files["autopilot.toml"]' > autopilot.toml"#
                );
                let example: serde_json::Value = serde_json::from_str(&output).unwrap();
                assert_eq!(
                    example["data"]["files"]["autopilot.toml"],
                    include_str!("../examples/implement/autopilot.toml")
                );
            }
        }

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
    assert!(!plan["data"].to_string().contains("reuse"));
    assert_eq!(preview["data"]["waitingFor"]["action"]["nodeId"], "format");
    assert_eq!(
        preview["data"]["state"]["nodes"]["test"]["status"],
        "waiting"
    );

    assert_eq!(plan["data"]["nodes"]["test"]["after"], json!(["format"]));
    for view in [
        &["plan", "--workflow", "checks"][..],
        &["plan", "--workflow", "checks", "--graph"],
    ] {
        let text = dir.start(view).wait(0);
        assert!(text.contains("/bin/echo format") && text.contains("format → test"));
        assert!(!text.contains("{}") && !text.contains("waits for"));
        assert_eq!(text.contains("<details>"), view.contains(&"--graph"));
    }

    let preview = dir.start(&["simulate", "--workflow", "checks"]).wait(3);
    assert!(preview.contains("format") && preview.contains("stdout"));
    assert!(preview.contains("no programs were started") && !preview.contains("history"));

    let scenario = dir
        .start(&["simulate", "--scenario", "checks", "--seed", "42"])
        .wait(0);
    assert!(scenario.contains("checks") && scenario.contains("seed 42"));
    assert!(!scenario.contains("history"));

    let status = dir.start(&["status", "--workflow", "checks"]).wait(0);
    assert!(status.contains("There are no saved runs"));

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

fn workflow_answers(dir: &Sandbox, workflow: &str) {
    let help = dir.cli(&["get", "simulate"], 0);
    let schema = &help["data"]["schemas"]["answers"];
    let example = &help["data"]["examples"][workflow];
    validate(schema, example);
    let args = [
        "simulate",
        "--workflow",
        workflow,
        "--answers",
        "answers.json",
    ];
    let plan = dir.cli(&["plan", "--workflow", workflow], 0);
    let run = |file: &serde_json::Value, code| {
        dir.write("answers.json", &file.to_string());
        dir.cli(&args, code)
    };
    let invalid = |source: &str, hint: &str| {
        dir.write("answers.json", source);
        let error = dir.cli(&args, 2);
        assert_eq!(error["error"]["code"], "invalid_request");
        let message = error["error"]["message"].as_str().unwrap();
        assert!(
            message.contains(hint) && !message.contains("PRIVATE"),
            "{message}"
        );
    };

    let missing = dir.cli(&args, 2);
    assert_eq!(missing["error"]["code"], "invalid_request");
    let full = run(example, 0);
    assert_eq!(full["runId"], "preview");
    assert_eq!(full["data"]["plan"], plan["data"]);
    assert_eq!(full["data"]["state"]["result"]["status"], "succeeded");
    assert!(full["data"]["waitingFor"].is_null());

    if workflow == "checks" {
        let preview = dir.cli(&args[..3], 3);
        assert_eq!(preview["data"]["waitingFor"]["action"]["nodeId"], "format");
        let mut file = example.clone();
        file["nodes"]["test"] = json!([]);
        let partial = run(&file, 3);
        let waiting = &partial["data"]["waitingFor"];
        assert_eq!(waiting["action"]["nodeId"], "test");
        assert_eq!(waiting["outputs"], json!({}));
        let text = dir.start(&args).wait(3);
        assert!(text.contains("test") && text.contains("exit"));
        file["nodes"]["test"] = json!([waiting["expected"]]);
        validate(schema, &file);
        run(&file, 0);

        file["nodes"]["format"] = json!([{"exit":7,"stdout":"trouble"}]);
        let failed = run(&file, 1);
        assert_eq!(
            failed["data"]["state"]["nodes"]["format"]["status"],
            "failed"
        );
        assert_eq!(failed["data"]["state"]["attempts"], json!({"format":1}));
        let history = failed["data"]["history"].as_array().unwrap();
        assert!(
            history
                .iter()
                .any(|r| r["event"]["diagnostics"]["stdout"] == "trouble")
        );

        for (source, hint) in [
            ("PRIVATE", "JSON"),
            (r#"{"format":2,"nodes":{}}"#, "format"),
            (r#"{"format":1,"nodes":{},"extra":"PRIVATE"}"#, "format"),
            (r#"{"format":1,"nodes":{"typo":[]}}"#, "typo"),
            (
                r#"{"format":1,"nodes":{"test":[{"exit":0,"\u0065xit":"PRIVATE"}]}}"#,
                "duplicate",
            ),
            (
                r#"{"format":1,"nodes":{"test":[{"exit":0,"stdout":null}]}}"#,
                "test[0]",
            ),
            (
                r#"{"format":1,"nodes":{"format":[{"exit":1}],"test":[{"exit":0,"answer":"PRIVATE"}]}}"#,
                "test[0]",
            ),
            (
                r#"{"format":1,"nodes":{"format":[{"exit":0},{"exit":0}],"test":[{"exit":0},{"exit":0}]}}"#,
                "format[1]",
            ),
        ] {
            invalid(source, hint);
        }
        for entry in [
            json!({"exit":2147483648_i64}),
            json!({"exit":0,"delayMs":-1}),
            json!({"exit":0,"delayMs":0.5}),
        ] {
            let file = json!({"format":1,"nodes":{"test":[entry]}});
            assert!(!jsonschema::is_valid(schema, &file));
            invalid(&file.to_string(), "test[0]");
        }

        let project = include_str!("../examples/checks/autopilot.toml")
            .replace("/bin/echo", "/usr/bin/touch");
        dir.write("autopilot.toml", &project);
        run(example, 0);
        for file in ["format", "test"] {
            assert!(!dir.root.path().join(file).exists());
        }
        dir.write(
            "autopilot.toml",
            include_str!("../examples/checks/autopilot.toml"),
        );
    } else {
        let state = &full["data"]["state"];
        assert_eq!(state["attempts"]["article/write"], 2);
        assert_eq!(state["attempts"]["recheck"], 1);
        assert_eq!(state["attempts"]["export"], 1);
        for file in ["article.txt", "report.md"] {
            assert!(!dir.root.path().join(file).exists());
        }

        let mut bad_path = example.clone();
        bad_path["nodes"]["article/write"][0]["response"]["outputs"]["draft"] =
            json!("../article.txt");
        let failed = run(&bad_path, 1);
        let nodes = &failed["data"]["state"]["nodes"];
        assert!(
            nodes["article/write"]["reason"]
                .as_str()
                .unwrap()
                .contains("capture artifact draft")
        );
        assert!(failed["data"]["state"]["attempts"].get("review").is_none());

        invalid(r#"{"format":1,"nodes":{"article":[]}}"#, "article");
        invalid(
            r#"{"format":1,"nodes":{"left":[{"answer":{"text":"PRIVATE"}}]}}"#,
            "left[0]",
        );
        invalid(
            r#"{"format":1,"nodes":{"right":[{"response":{"status":"failed","message":"PRIVATE","outputs":{}}}]}}"#,
            "right[0]",
        );
        invalid(
            r#"{"format":1,"nodes":{"right":[{"response":{"status":"completed","message":"OK","outputs":{"notes":{"PRIVATE":1,"PRIVATE":2}}}}]}}"#,
            "right",
        );
        invalid(
            r#"{"format":1,"nodes":{"approve":[{"answer":"approve","delayMs":0}]}}"#,
            "approve[0]",
        );

        let mut file = example.clone();
        file["nodes"]["left"] =
            json!([{"response":{"status":"blocked","message":"Which option?"}}]);
        let question = run(&file, 3);
        assert!(question["data"]["waitingFor"].is_null());
        assert_eq!(
            question["data"]["state"]["requests"]
                .as_object()
                .unwrap()
                .len(),
            1
        );
        file["nodes"]["left"]
            .as_array_mut()
            .unwrap()
            .push(example["nodes"]["left"][0].clone());
        invalid(&file.to_string(), "left[1]");
        file["nodes"]["left"][1] = json!({"answer":{"text":"B"}});
        let resumed = run(&file, 3);
        let waiting = &resumed["data"]["waitingFor"];
        assert_eq!(waiting["action"]["turn"]["answer"], "B");
        file["nodes"]["left"]
            .as_array_mut()
            .unwrap()
            .push(waiting["expected"].clone());
        validate(schema, &file);
        file["nodes"]["left"][2] = example["nodes"]["left"][0].clone();
        run(&file, 0);
    }

    assert_eq!(dir.cli(&["history"], 0)["data"]["runs"], json!([]));
}

fn research(files: &serde_json::Map<String, serde_json::Value>) {
    let dir = Sandbox::new();
    let path = "workflows/research.toml";
    let source = files[path].as_str().unwrap();
    dir.write("autopilot.toml", files["autopilot.toml"].as_str().unwrap());
    dir.write(path, source);
    assert_eq!(dir.cli(&["history"], 0)["data"]["runs"], json!([]));

    let schema = |name| dir.cli(&["get", name], 0)["data"]["resultSchema"].clone();
    let workflows = dir.cli(&["get", "workflows"], 0);
    let name = workflows["data"][0]["name"].as_str().unwrap();
    let card = dir.cli(&["get", "workflows", name], 0);
    validate(&schema("get"), &card);
    let uses = card["data"]["nodes"]["words"].as_str().unwrap();
    let operation = dir.cli(&["get", "operations", uses], 0);
    assert_eq!(operation["data"]["outputs"]["count"]["type"], "integer");

    let plan = ["plan", "--workflow", name, "--input", "text=Notes"];
    let simulate = ["simulate", "--workflow", name, "--input", "text=Notes"];
    dir.write(
        path,
        &source.replace("input.text", r"input.bad\nnext\u001b[31m"),
    );
    let (out, err) = dir.start(&plan).streams(2);
    assert!(
        out.is_empty()
            && err.contains(r"input.bad\nnext")
            && !err.trim().contains(char::is_control)
    );

    let broken = source
        .replace("words.count", "words.coutn")
        .replace("Export this version of the report?", "private-neighbour");
    dir.write(path, &broken);
    let error = dir.cli(&plan, 2);
    let diagnostic = &error["error"]["diagnostic"];
    assert_eq!(
        diagnostic,
        &json!({
            "kind":"unknown_output","file":path,"node":"combine","field":"inputs.words",
            "received":"words.coutn","available":["words.count"]
        })
    );
    assert_eq!(error["error"]["code"], "invalid_project");
    let message = error["error"]["message"].as_str().unwrap();
    for fact in [path, "combine.inputs.words", "words.coutn", "words.count"] {
        assert!(message.contains(fact));
    }
    let (out, err) = dir.start(&plan).streams(2);
    assert!(out.is_empty());
    assert_eq!(err.trim(), message);
    validate(&schema("plan"), &error);
    for args in [
        &simulate[..],
        &["get", "workflows", name],
        &["get", "operations"],
        &[
            "add",
            "--workflow",
            name,
            "--input",
            "text=Notes",
            "--dry-run",
        ],
        &["run", "--workflow", name, "--input", "text=Notes"],
    ] {
        let rejected = dir.cli(args, 2);
        assert_eq!(rejected["error"], error["error"]);
        assert!(rejected.get("runId").is_none());
        assert!(!rejected.to_string().contains("private-neighbour"));
        validate(&schema(args[0]), &rejected);
    }
    let fixed = broken.replace(
        diagnostic["received"].as_str().unwrap(),
        diagnostic["available"][0].as_str().unwrap(),
    );
    dir.write(diagnostic["file"].as_str().unwrap(), &fixed);
    let checked = dir.cli(&plan, 0);
    let preview = dir.cli(&simulate, 3);
    validate(&schema("simulate"), &preview);
    assert_eq!(checked["data"], preview["data"]["plan"]);
    assert_eq!(preview["data"]["waitingFor"]["action"]["nodeId"], "lines");
    let graph = dir
        .start(&[
            "plan",
            "--workflow",
            name,
            "--input",
            "text=</pre>&\u{1b}[31m",
            "--graph",
        ])
        .wait(0);
    assert!(graph.contains("&lt;/pre&gt;&amp;") && !graph.contains('\u{1b}'));
    assert_eq!(dir.cli(&["history"], 0)["data"]["runs"], json!([]));

    fs::create_dir_all(dir.root.path().join("inbox")).unwrap();
    let empty = dir.start(&["available"]).wait(0);
    assert!(
        empty.contains("notes")
            && empty.contains("the list is empty")
            && empty.contains("nothing to add")
            && !empty.contains("ap add"),
        "{empty}"
    );
    let key = "-day 'one'.txt";
    dir.write(&format!("inbox/{key}"), "");
    let excluded = dir.start(&["add", "--all", "--dry-run"]).wait(0);
    assert!(
        excluded.contains(key)
            && excluded.contains("Excluded")
            && excluded.contains("ap add")
            && !excluded.contains("ap run"),
        "{excluded}"
    );
    dir.write(&format!("inbox/{key}"), "first");
    let choices = dir.start(&["available"]).wait(0);
    let command = choices
        .lines()
        .find_map(|l| l.split_once("ap add "))
        .unwrap()
        .1;
    let args = shlex::split(&format!("add {command}")).unwrap();
    let preview = dir
        .start(&args.iter().map(String::as_str).collect::<Vec<_>>())
        .wait(0);
    assert!(
        preview.contains(key)
            && preview.contains("ap run")
            && preview.contains("revisions again")
            && preview.contains("starts before the write")
    );
    let added = dir.start(&["add", "--", key]).wait(0);
    assert!(
        added.contains("The changes are written")
            && added.contains("notes/-day")
            && !added.contains("Acceptance into the run result")
    );
    let removed = dir.start(&["remove", "J1"]).wait(0);
    assert!(
        removed.contains("Removed  J1")
            && removed.contains(key)
            && removed.contains("ap add")
            && !removed.contains("ap run"),
        "{removed}"
    );
    for key in ["   ", "foo", "foo ", "a\nb", r"a\nb", "a\u{2028}b"] {
        dir.write(&format!("inbox/{key}"), "data");
    }
    for args in [&["available"][..], &["add", "--all", "--dry-run"]] {
        let output = dir.start(args).wait(0);
        for key in [
            r#""   ""#,
            r#""foo ""#,
            r#""a\nb""#,
            r#""a\\nb""#,
            r#""a\u{2028}b""#,
        ] {
            assert!(output.contains(key), "{output}");
        }
    }

    let specs = Sandbox::new();
    specs.write(path, source);
    specs.write(
        "autopilot.toml",
        &files["autopilot.toml"]
            .as_str()
            .unwrap()
            .replace("adapter = \"files\"", "adapter = \"specs\"")
            .replace("inbox", "spec/actual")
            .replace("sources.notes", r#"sources."te\u0000st""#),
    );
    let folder = specs.root.path().join("spec/actual");
    fs::create_dir_all(&folder).unwrap();
    specs.write(
        "spec/actual/001-first.md",
        "+++\nformat=1\ndepends=[]\nownerCriteria=[]\n+++\ntext",
    );
    let selection = specs.start(&["available"]).wait(0);
    assert!(selection.contains("ap add --dry-run -- 001") && !selection.contains("--source"));
    specs.cli(&["add", "001"], 0);
    let renamed = folder.join("001-second.md");
    fs::rename(folder.join("001-first.md"), &renamed).unwrap();
    fs::set_permissions(renamed, fs::Permissions::from_mode(0o755)).unwrap();
    let replacement = specs
        .start(&["add", "001", "--replace", "--dry-run"])
        .wait(0);
    assert!(
        replacement.contains("001-first.md")
            && replacement.contains("001-second.md")
            && replacement.contains("regular → executable"),
        "{replacement}"
    );
}

// The guide shows this example. Its settings, reply and listing have to be real.
fn issues(dir: &Sandbox) {
    let guide = include_str!("../docs/guide.md");
    let (_, guide) = guide.split_once("### A program as a source").unwrap();
    let block = |kind: &str| {
        let (_, text) = guide.split_once(&format!("```{kind}\n")).unwrap();
        text.split_once("```").unwrap().0
    };
    let config = fs::read_to_string(dir.root.path().join("autopilot.toml")).unwrap();
    let records = fs::read_to_string(dir.root.path().join("ready.json")).unwrap();
    assert!(config.contains(block("toml")));
    assert_eq!(records.trim(), block("json").trim());
    for name in ["bin/read-issues", "bin/write-note"] {
        let path = dir.root.path().join(name);
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let listing = dir.cli(&["available"], 0);
    let text = dir.start(&["available"]).wait(0);
    let shown = block("text").strip_prefix("$ ap available\n").unwrap();
    assert!(text.starts_with(shown), "{text}");
    let preview = dir.cli(&["add", "--all", "--dry-run"], 0);
    let schema = |name: &str| dir.cli(&["get", name], 0)["data"].clone();
    validate(&schema("available")["resultSchema"], &listing);
    validate(&schema("add")["resultSchema"], &preview);
    let help = schema("plan");
    let project: serde_json::Value = toml::from_str(&config).unwrap();
    validate(&help["schemas"]["project"], &project);
    assert_eq!(
        help["sourceAdapters"]["external"],
        json!({"fields":{"key":"string","text":"string"},"requires":"argv","requiresGit":false})
    );

    let reply: serde_json::Value = serde_json::from_str(block("json")).unwrap();
    let plan = &preview["data"]["plan"];
    let rows = listing["data"]["items"].as_array().unwrap();
    let jobs = plan["queue"]["jobs"].as_array().unwrap();
    assert_eq!(listing["data"]["provenance"], "external:jira");
    assert_eq!((rows.len(), jobs.len()), (5, 5));
    assert_eq!(reply["items"].as_array().unwrap().len(), jobs.len());
    for (i, item) in reply["items"].as_array().unwrap().iter().enumerate() {
        use sha2::{Digest, Sha256};
        let text = item["text"].as_str().unwrap();
        assert!(!listing.to_string().contains(text));
        let revision: String = Sha256::digest(text)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(
            rows[i],
            json!({"key":item["key"],"revision":revision,"references":[],"changed":false})
        );
        let source = &jobs[i]["source"];
        assert_eq!(source["key"], item["key"]);
        assert_eq!(source["revision"], revision);
        assert_eq!(source["provenance"], "external:jira");
        assert_eq!(plan["inputs"][format!("J{}/prompt", i + 1)], text);
    }
    let text = dir.start(&["add", "--all", "--dry-run"]).wait(0);
    assert!(
        text.find("jira/Z-101").unwrap() < text.find("jira/A-20").unwrap(),
        "{text}"
    );

    // Wrong settings are refused with the field, before the program can run.
    let started = "[ -e started ] && exit 9\n: > started\n";
    dir.write("bin/read-issues", &format!("#!/bin/sh\n{started}"));
    let argv = r#"argv = ["./bin/read-issues", "ready"]"#;
    for (from, to, field) in [
        (argv, "", "argv"),
        (argv, "directory = \"inbox\"", "argv"),
        (argv, "directory = \"inbox\"\nargv = [\"x\"]", "directory"),
        (argv, "argv = []", "argv"),
        (argv, "argv = [\"\"]", "argv"),
        (argv, r#"argv = ["x", "a\u0000b"]"#, "argv"),
        (argv, "argv = \"./bin/read-issues\"", "argv"),
        (argv, "argv = [\"x\", 1]", "argv[1]"),
        (argv, "argv = [\"x\"]\nshell = true", "shell"),
        ("adapter = \"external\"", "adapter = \"files\"", "directory"),
        ("adapter = \"external\"", "adapter = \"specs\"", "directory"),
        ("from = \"key\"", "from = \"path\"", "input.issue"),
        ("from = \"text\"", "from = \"file\"", "input.prompt"),
        ("{ from = \"key\" }", "{ value = 1 }", "input.issue"),
        ("inputs.issue = { from = \"key\" }\n", "", "issue"),
    ] {
        let source = config.replacen(from, to, 1);
        dir.write("autopilot.toml", &source);
        let error = dir.cli(&["available"], 2);
        let message = error["error"]["message"].as_str().unwrap();
        assert_eq!(error["error"]["code"], "invalid_project", "{to}: {message}");
        assert!(
            message.contains("sources.jira") && message.contains(field),
            "{to}: {message}"
        );
        // Only the graph knows the ports and the types of its inputs.
        let known = matches!(
            from,
            "{ from = \"key\" }" | "inputs.issue = { from = \"key\" }\n"
        );
        let value: serde_json::Value = toml::from_str(&source).unwrap();
        assert_eq!(
            jsonschema::is_valid(&help["schemas"]["project"], &value),
            known,
            "{to}"
        );
    }
    dir.write("autopilot.toml", &config);
    dir.write(
        "workflows/other.toml",
        "version=1\ninputs=['subject']\n[[nodes]]\nid='note'\nuses='note@1'\ninputs.issue={from='input.subject'}\ninputs.prompt={from='input.subject'}",
    );
    for args in [
        &["available", "--source", "other"][..],
        &["add", "--all", "--source", "other", "--dry-run"],
        &["add", "--all", "--workflow", "other", "--dry-run"],
        &["add", "Z-101", "A-20", "--replace", "--dry-run"],
        &["add", "--all", "--input", "issue=x", "--dry-run"],
    ] {
        let error = dir.cli(args, 2);
        assert_eq!(error["error"]["code"], "invalid_request", "{error}");
    }
    assert!(!dir.root.path().join("started").exists());
    dir.write("autopilot.toml", &config.replace("read-issues", "missing"));
    let missing = dir.cli(&["available"], 1);
    assert_eq!(missing["error"]["code"], "missing_tool");
    assert!(
        missing["error"]["message"]
            .as_str()
            .unwrap()
            .contains("jira")
    );
    assert!(!dir.home.path().join(".local").exists());
}

// The guide replaces the mocks with these two operations and keeps the graph.
fn agents(dir: &Sandbox) {
    let guide = include_str!("../docs/guide.md");
    let (_, section) = guide.split_once("### Connect Codex and Claude").unwrap();
    let (_, block) = section.split_once("```toml\n").unwrap();
    let block = block.split_once("```").unwrap().0;

    let mocks = fs::read_to_string(dir.root.path().join("autopilot.toml")).unwrap();
    let start = mocks.find("[operations.\"implement@1\"]").unwrap();
    let end = mocks.find("[operations.\"test@1\"]").unwrap();
    let project = format!("{}{block}\n{}", &mocks[..start], &mocks[end..]);
    dir.write("autopilot.toml", &project);
    let plan = dir
        .start(&["plan", "--workflow", "feature", "--input", "task=Test"])
        .wait(0);
    for step in [
        "implement  codex",
        "review-json  claude",
        "review-text  claude",
    ] {
        assert!(plan.contains(step), "{plan}");
    }
    dir.write("autopilot.toml", &mocks);
}

fn examples() {
    let dir = Sandbox::new();
    let article = dir.cli(&["get", "examples", "article"], 2);
    assert_eq!(article["error"]["code"], "invalid_request");
    assert!(
        article["error"]["message"]
            .as_str()
            .unwrap()
            .contains("ap get examples report")
    );
    let report = dir.cli(&["get", "examples", "report"], 0);
    let needed = "workflows/submission.toml";
    assert!(
        report["data"]["instructions"]
            .as_str()
            .unwrap()
            .contains(needed)
    );
    dir.write(
        "autopilot.toml",
        report["data"]["files"]["autopilot.toml"].as_str().unwrap(),
    );
    let missing = dir.cli(&["get", "operations", "project.collect@1"], 2);
    assert!(
        missing["error"]["message"]
            .as_str()
            .unwrap()
            .contains(needed)
    );
    dir.write(needed, report["data"]["files"][needed].as_str().unwrap());
    dir.cli(&["get", "operations", "project.collect@1"], 0);
    let list = dir.cli(&["get", "examples"], 0);

    let names = list["data"].as_array().unwrap();
    let dir = Sandbox::new();
    let help = dir.start(&["demo", "feature", "--help"]).wait(0);
    let reference = dir.cli(&["get", "demo"], 0);
    assert_eq!(reference["data"]["help"], help.trim_end());
    let demos = reference["data"]["demos"].as_object().unwrap();
    let expected_order = [
        "feature",
        "agents",
        "issues",
        "team",
        "competitors",
        "newsroom",
        "invoices",
        "recovery",
        "git",
        "conflict",
    ];
    assert_eq!(demos.len(), expected_order.len());
    assert!(
        help.contains(&expected_order.join(", ")),
        "expected demo order in help: {help}"
    );
    assert!(demos.contains_key("feature") && demos.contains_key("issues"));
    assert_eq!(demos["competitors"]["inputs"], json!(["topic=cli"]));
    assert_eq!(demos["newsroom"]["inputs"], json!([]));
    assert_eq!(demos["newsroom"]["approval"], true);
    assert_eq!(demos["invoices"]["jobs"].as_array().unwrap().len(), 3);
    assert_eq!(demos["recovery"]["approval"], true);
    assert_eq!(demos["recovery"]["jobs"].as_array().unwrap().len(), 1);
    assert_eq!(demos["recovery"]["jobs"][0]["key"], "2.4.txt");
    assert_eq!(demos["git"]["tools"], json!(["python3", "git"]));
    assert_eq!(demos["git"]["jobs"].as_array().unwrap().len(), 3);
    assert_eq!(demos["agents"]["approval"], false);
    assert_eq!(demos["agents"]["answer"], true);
    assert_eq!(demos["agents"]["clients"], json!(["claude"]));
    assert_eq!(demos["agents"]["jobs"].as_array().unwrap().len(), 1);
    assert_eq!(demos["agents"]["jobs"][0]["key"], "workshop.txt");
    assert_eq!(demos["team"]["approval"], true);
    assert_eq!(demos["team"]["tools"], json!(["python3"]));
    let team_jobs = demos["team"]["jobs"].as_array().unwrap();
    assert_eq!(team_jobs.len(), 4);
    assert_eq!(team_jobs[0]["key"], "start.txt");
    assert_eq!(team_jobs[0]["workflow"], "start");
    assert_eq!(team_jobs[1]["key"], "login.txt");
    assert_eq!(team_jobs[1]["after"], "start.txt");
    assert_eq!(team_jobs[2]["key"], "cart.txt");
    assert_eq!(team_jobs[2]["after"], "start.txt");
    assert_eq!(team_jobs[3]["key"], "manual.txt");
    assert_eq!(team_jobs[3]["workflow"], "manual");
    assert_eq!(team_jobs[3]["after"], "start.txt");
    assert_eq!(demos["conflict"]["tools"], json!(["python3", "git"]));
    assert_eq!(demos["conflict"]["clients"], json!(["claude"]));
    assert_eq!(demos["conflict"]["approval"], false);
    assert!(demos["conflict"].get("answer").is_none());
    assert_eq!(demos["conflict"]["jobs"].as_array().unwrap().len(), 2);
    assert_eq!(demos["conflict"]["jobs"][0]["key"], "push.txt");
    assert_eq!(demos["conflict"]["jobs"][0]["after"], json!(null));
    assert_eq!(demos["conflict"]["jobs"][1]["key"], "sms.txt");
    assert_eq!(demos["conflict"]["jobs"][1]["after"], json!(null));
    for name in demos.keys() {
        assert!(help.contains(name) && names.contains(&json!(name)));
    }
    assert!(dir.home.path().read_dir().unwrap().next().is_none());
    assert_eq!(dir.root.path().read_dir().unwrap().count(), 1);
    for name in ["implement", "missing", "Feature"] {
        assert_eq!(
            dir.cli(&["demo", name], 2)["error"]["code"],
            "invalid_request"
        );
    }
    for name in ["feature", "git", "conflict"] {
        assert_eq!(dir.cli(&["demo", name], 1)["error"]["code"], "missing_tool");
    }
    assert!(!dir.home.path().join(".local").exists());
    for name in [
        "checks",
        "feature",
        "developer",
        "research",
        "drawings",
        "documents",
        "competitors",
        "issues",
        "git",
        "agents",
        "team",
        "conflict",
        "report",
        "implement",
        "publish",
        "page",
        "implement-heavy",
        "generate",
        "analyze",
        "conditions",
        "packages",
    ] {
        assert!(names.contains(&json!(name)));
    }
    for name in names {
        let name = name.as_str().unwrap();
        let dir = Sandbox::new();
        let guide = dir.start(&["get"]).wait(0);
        assert!(guide.contains(concat!("Autopilot ", env!("CARGO_PKG_VERSION"))));
        assert!(guide.contains("get watch") && guide.contains(&format!("get examples {name}")));

        let sample = dir.cli(&["get", "examples", name], 0);
        let files = sample["data"]["files"].as_object().unwrap();

        if name == "implement" {
            assert_eq!(files.len(), 1);
            let source = files["autopilot.toml"].as_str().unwrap();
            let text = dir.start(&["get", "examples", name]).wait(0);
            assert!(text.contains(&format!("\n{source}")));

            let config: toml::Value = toml::from_str(source).unwrap();
            assert_eq!(config["sources"]["specs"]["workflow"].as_str(), Some(name));
            assert_eq!(config["git"]["verify"][0].as_str(), Some("./tools/check"));
        }

        let directory = sample["data"]["directory"].as_str().unwrap();
        let page = dir.start(&["get", "examples", name]).wait(0);
        assert!(page.contains(directory));
        for (path, text) in files {
            let shipped = Path::new(directory).join(path);
            let body = fs::read_to_string(shipped).unwrap();
            assert_eq!(text, &body);
            assert!(page.contains(&format!("--- File {path} ---\n{body}")));
            fs::create_dir_all(dir.root.path().join(path).parent().unwrap()).unwrap();
            dir.write(path, &body);
        }

        match name {
            "issues" => {
                issues(&dir);
                continue;
            }
            "packages" => continue,
            "invoices" => {
                let program = dir.root.path().join("bin/invoices");
                fs::set_permissions(program, fs::Permissions::from_mode(0o755)).unwrap();
                let preview = dir.cli(&["add", "--all", "--dry-run"], 0);
                let plan = &preview["data"]["plan"];
                assert_eq!(plan["execution"]["maxParallel"], 2);
                assert_eq!(plan["nodes"]["J1/export"]["after"], json!(["J1/flag"]));
                continue;
            }
            "recovery" => {
                let program = dir.root.path().join("bin/recovery");
                fs::set_permissions(program, fs::Permissions::from_mode(0o755)).unwrap();
                let preview = dir.cli(&["add", "2.4.txt", "--dry-run"], 0);
                let plan = &preview["data"]["plan"];
                let nodes = plan["nodes"].as_object().unwrap();
                assert_eq!(
                    nodes.keys().collect::<Vec<_>>(),
                    vec!["J1", "J1/build", "J1/check", "J1/publish", "J1/verify"]
                );
                assert_eq!(
                    nodes["J1/publish"]["needs"],
                    json!(["J1/build", "J1/check"])
                );
                assert_eq!(
                    nodes["J1/verify"]["needs"],
                    json!(["J1/build", "J1/check", "J1/publish"])
                );
                assert!(plan["execution"].get("retry").is_none());
                assert!(nodes["J1/publish"].get("retry").is_none());
                continue;
            }
            "git" => {
                let main = dir.cli(&["get", "workflows", "git"], 0);
                assert_eq!(main["data"]["direct"], false);
                let indep = dir.cli(&["get", "workflows", "independent"], 0);
                assert_eq!(indep["data"]["direct"], false);
                let audit = dir.cli(&["get", "workflows", "audit"], 0);
                assert!(
                    audit["data"]["assignment"]
                        .as_str()
                        .unwrap()
                        .contains("milestones")
                );
                continue;
            }
            "agents" => {
                for script in ["bin/claude", "bin/demo-env", "bin/publish"] {
                    let program = dir.root.path().join(script);
                    fs::set_permissions(program, fs::Permissions::from_mode(0o755)).unwrap();
                }
                let preview = dir.cli(&["add", "workshop.txt", "--dry-run"], 0);
                let plan = &preview["data"]["plan"];
                let nodes = plan["nodes"].as_object().unwrap();
                assert_eq!(
                    nodes.keys().collect::<Vec<_>>(),
                    vec!["J1", "J1/author", "J1/publish", "J1/review"]
                );
                assert_eq!(plan["definitions"]["author@1"]["executor"], "claude");
                assert_eq!(plan["definitions"]["review@1"]["executor"], "claude");
                assert_eq!(nodes["J1/review"]["check"], true);
                assert_eq!(
                    nodes["J1/review"]["retry"],
                    json!({"limit": 1, "delayMs": 3000, "on": ["transient"]})
                );
                assert_eq!(plan["reviews"]["J1/author"]["maxRepairs"], 0);
                assert_eq!(
                    nodes["J1/publish"]["needs"],
                    json!(["J1/author", "J1/review"])
                );
                assert!(plan["execution"].get("retry").is_none());
                assert!(nodes["J1/author"].get("retry").is_none());
                assert!(nodes["J1/publish"].get("retry").is_none());
                continue;
            }
            "team" => {
                let program = dir.root.path().join("bin/team");
                fs::set_permissions(program, fs::Permissions::from_mode(0o755)).unwrap();
                let available = dir.cli(&["available"], 0);
                let keys: Vec<_> = available["data"]["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|item| item["key"].as_str().unwrap())
                    .collect();
                assert_eq!(
                    keys,
                    vec![
                        "cart.txt",
                        "login.txt",
                        "manual.txt",
                        "start.txt",
                        "urgent.txt"
                    ]
                );
                dir.cli(&["add", "start.txt", "--workflow", "start"], 0);
                dir.cli(&["add", "login.txt", "cart.txt", "--after", "J1"], 0);
                dir.cli(
                    &["add", "manual.txt", "--workflow", "manual", "--after", "J1"],
                    0,
                );
                let plan = dir.cli(&["plan"], 0)["data"].take();
                assert_eq!(plan["execution"]["maxParallel"], 2);
                assert_eq!(plan["resources"], json!({"phone": 1}));
                let jobs = plan["queue"]["jobs"].as_array().unwrap();
                assert_eq!(jobs.len(), 4);
                assert_eq!(
                    jobs.iter()
                        .map(|j| (
                            j["source"]["key"].as_str().unwrap(),
                            j["workflow"].as_str().unwrap()
                        ))
                        .collect::<Vec<_>>(),
                    vec![
                        ("start.txt", "start"),
                        ("login.txt", "team"),
                        ("cart.txt", "team"),
                        ("manual.txt", "manual"),
                    ]
                );
                assert_eq!(jobs[0]["after"], json!([]));
                assert_eq!(jobs[1]["after"], json!(["J1"]));
                assert_eq!(jobs[2]["after"], json!(["J1"]));
                assert_eq!(jobs[3]["after"], json!(["J1"]));
                assert_eq!(plan["nodes"]["J1/request"]["resources"], json!([]));
                assert_eq!(plan["nodes"]["J1/approve"]["resources"], json!([]));
                assert_eq!(plan["nodes"]["J2/check"]["resources"], json!(["phone"]));
                assert_eq!(plan["nodes"]["J3/check"]["resources"], json!(["phone"]));
                assert_eq!(plan["nodes"]["J4/check"]["resources"], json!([]));
                let text = dir.start(&["plan"]).wait(0);
                assert!(
                    text.contains("maxParallel = 2")
                        && text.contains("Resource phone  ·  limit 1")
                        && text.contains("resources phone"),
                    "{text}"
                );
                continue;
            }
            "conflict" => {
                // Shared local Claude protocol and demo-env scripts stay byte-identical with agents.
                for shared in ["bin/claude", "bin/demo-env"] {
                    assert_eq!(
                        fs::read(Path::new("examples/agents").join(shared)).unwrap(),
                        fs::read(Path::new("examples/conflict").join(shared)).unwrap(),
                        "shared demo script diverged: {shared}"
                    );
                }
                let wf = dir.cli(&["get", "workflows", "conflict"], 0);
                assert_eq!(wf["data"]["direct"], false);
                let resolve = dir.cli(&["get", "operations", "resolve@1"], 0);
                assert_eq!(resolve["data"]["kind"], "agent");
                assert_eq!(resolve["data"]["executor"], "claude");
                assert_eq!(resolve["data"]["inputs"], json!({}));
                assert_eq!(resolve["data"]["outputs"], json!({}));
                continue;
            }
            "research" => research(files),
            "feature" => agents(&dir),
            "checks" => workflow_answers(&dir, "checks"),
            "report" => workflow_answers(&dir, "report-recheck"),
            _ => (),
        }
        if name == "documents" {
            reuse(&dir, files["autopilot.toml"].as_str().unwrap());
            let items = dir.cli(&["available"], 0);
            assert_eq!(items["data"]["items"][0]["key"], "sample.txt");
            let preview = dir.cli(&["add", "--all", "--dry-run"], 0);
            let schemas = dir.cli(&["get", "plan"], 0);
            validate(
                &schemas["data"]["schemas"]["plan"],
                &preview["data"]["plan"],
            );
            assert!(!dir.home.path().join(".local").exists());
            continue;
        }
        let entry = dir.cli(&["get", "workflows", name], 0);
        assert_eq!(entry["data"]["name"], name);
        if entry["data"]["direct"] == true {
            let mut args = vec!["plan", "--workflow", name];
            match name {
                "research" => args.extend(["--input", "text=Notes"]),
                "drawings" => args.extend([
                    "--input",
                    "drawing=inbox/plan.svg",
                    "--input",
                    "name=plan.svg",
                ]),
                "feature" => args.extend(["--input", "task=Add --json"]),
                "developer" => args.extend(["--input", "prompt=Test"]),
                "competitors" => args.extend(["--input", "topic=cli"]),
                _ => {}
            }
            let plan = dir.cli(&args, 0);
            for graph in [false, true] {
                let mut args = args.clone();
                if graph {
                    args.push("--graph");
                }
                let text = dir.start(&args).wait(0);
                assert!(text.contains("maxParallel") && !text.contains("instruction"));

                if name == "report" {
                    let pos = |key: &str| text.find(key).unwrap();
                    assert!(pos("left  codex") < pos("article/write  codex"));
                    assert!(pos("right  codex") < pos("article/write  codex"));
                    assert!(pos("article/write  codex") < pos("facts  codex"));
                    assert!(pos("review  claude") < pos("approve  the owner approves"));
                    assert!(pos("approve  the owner approves") < pos("export  external"));
                    for fact in [
                        "∥ right",
                        "join",
                        "article/write.draft → facts.subject",
                        "maxRepairs = 1",
                        "↩ article/write",
                        "facts ∥ review",
                        "approve.subject → export.document",
                    ] {
                        assert!(text.contains(fact), "{text}");
                    }
                    assert_eq!(text.matches("join").count(), 2, "{text}");
                    assert!(!text.contains("Collect material"));
                } else if name == "conditions" {
                    assert!(
                        text.find("gate  external").unwrap() < text.find("A  external").unwrap()
                    );
                    assert!(
                        text.contains("gate.text → A (when == “yes”)")
                            && text.contains("B → C (after)")
                    );
                }
            }
            if name == "conditions" {
                let source = files["workflows/conditions.toml"].as_str().unwrap();
                dir.write(
                    "workflows/conditions.toml",
                    &format!("{source}\n[outputs]\nrequired = {{ from = 'A.text' }}\n"),
                );
                let answers = json!({"format":1,"nodes":{
                    "gate":[{"response":{"status":"completed","message":"OK","outputs":{"text":"PRIVATE"}}}],
                    "C":[{"exit":0}]
                }});
                dir.write("answers.json", &answers.to_string());
                let text = dir
                    .start(&["simulate", "--workflow", name, "--answers", "answers.json"])
                    .wait(1);
                assert!(
                    text.contains("required")
                        && text.contains("A.text")
                        && !text.contains("PRIVATE")
                );
            }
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
                    .contains("verify the commit again if it is new")
            );
            assert!(
                delivery["data"]["permissions"]
                    .as_str()
                    .unwrap()
                    .contains("run journal")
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
    dir.write("autopilot.toml", &format!("{project}channels=['desktop']"));
    let desktop = dir.cli(&["plan", "--workflow", "checks"], 0);
    assert_eq!(
        desktop["data"]["notifications"]["channels"],
        json!(["desktop"])
    );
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

fn development_project() -> String {
    include_str!("../examples/development/autopilot.toml")
        .replace(
            "[implementation]\nagent = \"codex\"",
            "[agents.writer]\nexecutor = \"codex\"\nargs=['--writer']\nmodel='writer'\n[implementation]\nagent='writer'\neffort='medium'",
        )
        .replace(
            "[operations.\"project.resolve@1\"]\nkind = \"agent\"\nagent = \"codex\"",
            "[agents.resolver]\nexecutor = \"codex\"\nargs=['--resolve']\n[operations.'project.resolve@1']\nkind='agent'\nagent='resolver'\nmodel='resolver'\neffort='deep'",
        )
}

fn queue_guide() {
    let dir = Sandbox::new();
    dir.copy("examples/development");
    let project = development_project();
    dir.write("autopilot.toml", &project);
    let get = |topic: &str, name: &str| dir.cli(&["get", topic, name], 0)["data"].clone();
    for op in ["spec.author@1", "prompt.author@1"] {
        let card = get("operations", op);
        settings(&card, Some("writer"), Some("medium"));
        assert_eq!(card["args"], json!(["--writer"]));
    }
    assert_eq!(
        get("workflows", "implement")["example"],
        "autopilot add SPEC --workflow implement --dry-run"
    );
    assert!(
        get("workflows", "develop")["example"]
            .as_str()
            .unwrap()
            .contains("prompt=")
    );
    let audit = get("workflows", "audit");
    assert_eq!(audit["direct"], true);
    assert!(audit["assignment"].as_str().unwrap().contains("head"));
    assert_eq!(audit["example"], "autopilot plan");
    dir.write(
        "autopilot.toml",
        &format!(
            "{}\n[operations.'wrapped@1']\nkind='workflow'\nworkflow='implement'",
            project
        ),
    );
    dir.write("workflows/wrap.toml","version=1\ninputs=['spec']\noutputs.commit={from='inner.commit'}\n[[nodes]]\nid='inner'\nuses='wrapped@1'\ninputs.spec={from='input.spec'}");
    assert_eq!(
        get("workflows", "wrap")["example"],
        "autopilot add SPEC --workflow wrap --dry-run"
    );
    let source = fs::read_to_string(dir.root.path().join("autopilot.toml")).unwrap();
    dir.write(
        "autopilot.toml",
        &format!("{source}\n[operations.'nested@1']\nkind='workflow'\nworkflow='nested'"),
    );
    dir.write("workflows/nested.toml","version=1\ninputs=['subject']\noutputs.accepted={from='inner.accepted'}\n[[nodes]]\nid='inner'\nuses='project.arch-review@1'\ninputs.subject={from='input.subject'}");
    assert!(get("operations", "nested@1")["checks"].is_null());
    let check = get("operations", "project.arch-review@1");
    let rule = check["checks"].as_str().unwrap();
    assert!(
        rule.contains("check = true")
            && !rule.contains("maxRepairs =")
            && !rule.contains("write.draft")
    );
    assert!(check["usage"].as_str().unwrap().contains("ap plan"));

    for operation in ["project.arch-review@1", "spec.author@1"] {
        let card = get("operations", operation);
        let continuation = card["continuation"].as_str().unwrap();
        for key in [
            "request.inputs",
            "repair",
            "previousOutputs.draft.value",
            "requestId",
            "answer",
        ] {
            assert!(continuation.contains(key));
        }
    }
    let verify = get("operations", "git.verify@1");
    assert_eq!(verify["inputs"]["subject"]["type"], "string");
    assert!(
        verify["example"]
            .as_str()
            .unwrap()
            .contains("snapshot.tree")
    );
    let permissions = |op: &str| get("operations", op)["permissions"].clone();
    for (op, rule) in [
        ("git.verify@1", "clean copy of the author commit"),
        ("git.candidate@1", "if it is new"),
        ("git.deliver@1", "pair of SHAs"),
    ] {
        assert!(permissions(op).as_str().unwrap().contains(rule), "{op}");
    }
    // Both ways to deliver start from the card of one operation.
    let usage = get("operations", "git.deliver@1")["usage"].clone();
    for port in ["candidate.commit", "verify.commit"] {
        assert!(usage.as_str().unwrap().contains(port));
    }
    let help = dir.cli(&["get", "plan"], 0);
    let project: toml::Value = toml::from_str(&project).unwrap();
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
    assert_eq!(schemas["version"], 2);

    let guide = include_str!("../docs/guide.md");
    let toml_blocks = |guide: &'static str| {
        guide
            .split("```toml\n")
            .skip(1)
            .map(|block| block.split_once("\n```").unwrap().0)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        toml_blocks(guide),
        toml_blocks(include_str!("../docs/guide.ru.md"))
    );
    let example = |heading: &str, name: &str| {
        let dir = Sandbox::new();
        let guide = guide.split_once(heading).unwrap().1;
        for (file, schema) in [
            ("autopilot.toml", "project"),
            (&*format!("workflows/{name}.toml"), "workflow"),
        ] {
            let marker = format!("```toml\n# {file}\n");
            let (_, block) = guide.split_once(&marker).unwrap();
            let (source, _) = block.split_once("\n```").unwrap();
            validate(
                &schemas[schema],
                &toml::from_str::<serde_json::Value>(source).unwrap(),
            );
            dir.write(file, source);
        }
        dir
    };
    let review = example("#### Extra agent arguments", "review");
    let card = review.cli(&["get", "operations", "review@1"], 0);
    validate(
        &review.cli(&["get", "get"], 0)["data"]["resultSchema"],
        &card,
    );
    let expected = json!([
        "--settings",
        r#"{"permissions":{"allow":["read_file(/tmp/report data)"]}}"#
    ]);
    assert_eq!(card["data"]["args"], expected);
    let plan = review.cli(&["plan", "--workflow", "review"], 0);
    validate(&help["data"]["resultSchema"], &plan);
    let data = &plan["data"];
    assert_eq!(data["definitions"]["review@1"]["args"], expected);
    assert_eq!(data["nodes"]["withAccess"]["args"], expected);
    assert_eq!(data["nodes"]["plain"]["args"], json!([]));
    let simulated = review.cli(&["simulate", "--workflow", "review"], 3);
    assert_eq!(simulated["data"]["plan"], *data);
    let action = &simulated["data"]["waitingFor"]["action"];
    assert_eq!(
        action["assignment"]["operation"]["args"],
        data["nodes"][action["nodeId"].as_str().unwrap()]["args"]
    );

    for (heading, name, executor, model) in [
        (
            "#### Model and reasoning effort",
            "reviews",
            "codex",
            "gpt-5.4",
        ),
        (
            "#### OpenCode 2",
            "opencode-review",
            "opencode2",
            "acme/review",
        ),
    ] {
        let dir = example(heading, name);
        let card = ["get", "operations", "review@1"];
        settings(&dir.cli(&card, 0)["data"], Some(model), Some("medium"));
        let text = dir.start(&card).wait(0);
        assert!(text.contains(model) && text.contains("medium"));
        let args = ["plan", "--workflow", name];
        let plan = dir.cli(&args, 0);
        validate(&help["data"]["resultSchema"], &plan);
        for (id, effort) in [("docs", "medium"), ("logic", "high")] {
            settings(&plan["data"]["nodes"][id], Some(model), Some(effort));
        }
        for view in [&args[..], &["plan", "--workflow", name, "--graph"]] {
            let text = dir.start(view).wait(0);
            for (id, effort) in [("docs", "medium"), ("logic", "high")] {
                assert!(
                    text.lines()
                        .any(|line| line.contains(&format!("{id}  {executor}"))
                            && line.contains(&format!("model = {model}"))
                            && line.contains(&format!("effort = {effort}"))),
                    "{text}"
                );
            }
        }
        let definition = &plan["data"]["definitions"]["review@1"];
        assert_eq!(definition["executor"], executor);
        settings(definition, Some(model), Some("medium"));
        let simulated = dir.cli(&["simulate", "--workflow", name], 3);
        assert_eq!(simulated["data"]["plan"], plan["data"]);
        let action = &simulated["data"]["waitingFor"]["action"];
        assert_eq!(action["assignment"]["operation"]["executor"], executor);
        let step = &plan["data"]["nodes"][action["nodeId"].as_str().unwrap()];
        for field in ["model", "effort"] {
            assert_eq!(action["assignment"]["operation"][field], step[field]);
        }
    }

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

const PROJECT: &str = r#"version = 2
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

#[track_caller]
fn settings(item: &serde_json::Value, model: Option<&str>, effort: Option<&str>) {
    assert!(item.is_object(), "{item}");
    for (name, value) in [("model", model), ("effort", effort)] {
        assert_eq!(
            item.get(name),
            value.map(|v| json!(v)).as_ref(),
            "{name} in {item}"
        );
    }
}

fn agent_settings() {
    let dir = Sandbox::new();
    let mut project = r#"version=2
[agents.claude]
executor='claude'
[agents.reviewer]
executor='claude'
model='gpt-5.4'
effort='medium'
args=['--first','value']
[agents.second]
executor='claude'
args=['--new']
[git]
verify=['check']
[implementation]
agent='reviewer'
effort='author'
"#
    .to_owned();
    let mut workflow = "version=1\n".to_owned();
    for (op, agent, defaults) in [
        ("both", "reviewer", ""),
        ("other", "reviewer", "model='own'"),
        ("bare", "claude", ""),
        ("model", "claude", "model='MiXeD'"),
        ("effort", "claude", "effort='Level'"),
    ] {
        project.push_str(&format!(
            "[operations.'{op}@1']\nkind='agent'\nagent='{agent}'\nskill='ask'\n{defaults}\n"
        ));
    }
    let calls = [
        ("both", "", Some("gpt-5.4"), Some("medium")),
        ("both", "effort='high'", Some("gpt-5.4"), Some("high")),
        ("both", "model='other'", Some("other"), Some("medium")),
        (
            "both",
            "model='other'\neffort='low'",
            Some("other"),
            Some("low"),
        ),
        ("bare", "", None, None),
        ("bare", "model='future-model'", Some("future-model"), None),
        ("bare", "effort='future-level'", None, Some("future-level")),
        ("bare", "model='A\u{feff}B'", Some("A\u{feff}B"), None),
        ("model", "", Some("MiXeD"), None),
        ("effort", "", None, Some("Level")),
        ("effort", "model='New'", Some("New"), Some("Level")),
        ("other", "", Some("own"), Some("medium")),
        ("other", "model='node'", Some("node"), Some("medium")),
        ("other", "effort='node'", Some("own"), Some("node")),
    ];
    for (i, (op, fields, ..)) in calls.iter().enumerate() {
        workflow.push_str(&format!("[[nodes]]\nid='n{i}'\nuses='{op}@1'\n{fields}\n"));
    }
    dir.write("autopilot.toml", &project);
    dir.write("workflows/graph.toml", &workflow);
    let plan = dir.cli(PLAN, 0);
    let help = dir.cli(&["get", "plan"], 0);
    let schemas = &help["data"]["schemas"];
    validate(&schemas["plan"], &plan["data"]);
    let mut example = toml::from_str::<serde_json::Value>(&workflow).unwrap();
    let validator = jsonschema::validator_for(&schemas["workflow"]).unwrap();
    assert!(validator.is_valid(&example));
    example["nodes"][0]["args"] = json!([]);
    assert!(!validator.is_valid(&example));
    example["nodes"][0].as_object_mut().unwrap().remove("args");
    example["nodes"][0]["model"] = json!("A\u{2005}B");
    assert!(!validator.is_valid(&example));

    let config = toml::from_str::<serde_json::Value>(&project).unwrap();
    let validator = jsonschema::validator_for(&schemas["project"]).unwrap();
    assert!(validator.is_valid(&config));
    for bad in [json!(false), json!([1]), json!(["x\0y"]), json!(null)] {
        let mut example = config.clone();
        example["agents"]["reviewer"]["args"] = bad;
        assert!(!validator.is_valid(&example));
    }
    for path in ["/implementation", "/operations/both@1"] {
        for (field, value) in [("executor", json!("claude")), ("args", json!([]))] {
            let mut example = config.clone();
            example.pointer_mut(path).unwrap()[field] = value;
            assert!(!validator.is_valid(&example), "{path}.{field}");
        }
    }
    for op in ["spec.author@1", "prompt.author@1"] {
        let author = dir.cli(&["get", "operations", op], 0);
        assert_eq!(author["data"]["agent"], "reviewer");
        settings(&author["data"], Some("gpt-5.4"), Some("author"));
        assert_eq!(author["data"]["args"], json!(["--first", "value"]));
    }
    for (i, (_, _, model, effort)) in calls.into_iter().enumerate() {
        settings(&plan["data"]["nodes"][format!("n{i}")], model, effort);
    }
    let defs = &plan["data"]["definitions"];
    assert_eq!(defs["both@1"]["agent"], "reviewer");
    assert_eq!(defs["both@1"]["executor"], "claude");
    settings(&defs["both@1"], Some("gpt-5.4"), Some("medium"));
    settings(&defs["bare@1"], None, None);
    assert_eq!(defs["both@1"]["args"], json!(["--first", "value"]));
    assert!(defs["bare@1"].get("args").is_none());

    dir.write(
        "autopilot.toml",
        &format!("{project}[operations.'nested@1']\nkind='workflow'\nworkflow='graph'"),
    );
    dir.write(
        "workflows/outer.toml",
        "version=1\n[[nodes]]\nid='call'\nuses='nested@1'",
    );
    let outer = dir.cli(&["plan", "--workflow", "outer"], 0);
    for (data, prefix) in [(&plan["data"], ""), (&outer["data"], "call/")] {
        let node = |id| &data["nodes"][format!("{prefix}n{id}")];
        assert_eq!(node(0)["args"], defs["both@1"]["args"]);
        for id in [1, 2, 3] {
            assert_eq!(node(id)["args"], defs["both@1"]["args"]);
        }
        assert!(node(4).get("args").is_none());
    }

    let changed = project
        .replace("effort='medium'", "effort='shared'")
        .replace("--first", "--changed");
    dir.write(
        "workflows/outer.toml",
        r#"version=1
inputs=["items"]
[[nodes]]
id="call"
uses="each@1"
foreach={from="input.items",as="topic"}
effort="deep"
"#,
    );
    let changed = format!(
        "{changed}[operations.'each@1']\nkind='agent'\nagent='reviewer'\nmodel='list'\ninstruction='read'\ninputs.topic={{type='string'}}"
    );
    dir.write("autopilot.toml", &changed);
    let nodes = &dir.cli(PLAN, 0)["data"]["nodes"];
    for id in ["n0", "n11"] {
        assert_eq!(nodes[id]["effort"], "shared");
        assert_eq!(nodes[id]["args"], json!(["--changed", "value"]));
    }
    let repeated = dir.cli(
        &[
            "plan",
            "--workflow",
            "outer",
            "--input",
            r#"items=["a","b"]"#,
        ],
        0,
    );
    for id in ["call/0", "call/1"] {
        let step = &repeated["data"]["nodes"][id];
        settings(step, Some("list"), Some("deep"));
        assert_eq!(step["args"], nodes["n0"]["args"]);
    }

    dir.write(
        "autopilot.toml",
        &changed.replace(
            "agent='reviewer'\nskill='ask'\nmodel='own'",
            "agent='second'\nskill='ask'\nmodel='own'",
        ),
    );
    let switched = dir.cli(PLAN, 0);
    assert_eq!(switched["data"]["nodes"]["n0"], nodes["n0"]);
    let other = &switched["data"]["nodes"]["n11"];
    settings(other, Some("own"), None);
    assert_eq!(other["args"], json!(["--new"]));
    assert_eq!(
        switched["data"]["definitions"]["other@1"]["agent"],
        "second"
    );

    let args = json!([
        "-print-timeout",
        "--opt=--model",
        r#"{"key":"--prompt"}"#,
        "zwei Wörter",
        "",
        "</summary>&\n\t\u{1b}\u{7f}\u{202e}"
    ]);
    let project = format!(
        "version=2\n[agents.writer]\nexecutor='agy'\nargs={args}\n[operations.'ask@1']\nkind='agent'\nagent='writer'\nskill='ask'"
    )
    .replace('\u{7f}', "\\u007f");
    let graph = "version=1\n[[nodes]]\nid='ask'\nuses='ask@1'";
    dir.write("autopilot.toml", &project);
    dir.write("workflows/graph.toml", graph);
    dir.write("workflows/outer.toml", graph);
    let card = ["get", "operations", "ask@1"];
    let operation = dir.cli(&card, 0);
    assert_eq!(operation["data"]["args"], args);
    assert_eq!(operation["data"]["agent"], "writer");
    assert_eq!(operation["data"]["executor"], "agy");
    let simulated = dir.cli(&["simulate", "--workflow", "graph"], 3);
    let issued = &simulated["data"]["waitingFor"]["action"]["assignment"]["operation"];
    assert_eq!(issued["agent"], "writer");
    assert_eq!(issued["executor"], "agy");
    assert_eq!(issued["args"], args);
    assert_eq!(dir.cli(PLAN, 0)["data"]["nodes"]["ask"]["args"], args);
    let graph_view = ["plan", "--workflow", "graph", "--graph"];
    for command in [&card[..], PLAN, &graph_view] {
        let text = dir.start(command).wait(0);
        assert!(text.contains("writer") && text.contains("agy"), "{text}");
        let line = text
            .lines()
            .find(|line| line.contains("[\"-print-timeout"))
            .unwrap();
        let list = &line[line.find('[').unwrap()..=line.find("\"]").unwrap() + 1];
        assert!(!list.contains(['<', '&', '\u{202e}']) && !list.contains(char::is_control));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(list).unwrap(),
            args
        );
        if command != card {
            assert!(text.contains("widen the agent's permissions"), "{text}");
        }
    }
    dir.write(
        "autopilot.toml",
        &project.replace(&args.to_string().replace('\u{7f}', "\\u007f"), "[]"),
    );
    for command in [PLAN, &graph_view] {
        let text = dir.start(command).wait(0);
        assert!(
            text.contains("args = []") && !text.contains("widen the agent's permissions"),
            "{text}"
        );
    }
}

fn retry_settings() {
    let dir = Sandbox::new();
    let project = r#"version=2
[execution]
retry={limit=2,delay='1m',on=['transient']}
[operations.'nest@1']
kind='workflow'
workflow='inner'
[operations.'cli@1']
kind='command'
argv=['tool']
[operations.'external@1']
kind='external'
argv=['tool']
[operations.'approve@1']
kind='approval'
"#;
    let mut project = project.to_owned();
    let mut inner = "version=1\n".to_owned();
    for op in ["codex", "agy", "opencode2", "claude", "cli", "external"] {
        if !matches!(op, "cli" | "external") {
            project.push_str(&format!(
                "[agents.{op}]\nexecutor='{op}'\n[operations.'{op}@1']\nkind='agent'\nagent='{op}'\ninstruction='ask'\n"
            ));
        }
        inner.push_str(&format!("[[nodes]]\nid='{op}'\nuses='{op}@1'\n"));
    }
    dir.write("autopilot.toml", &project);
    dir.write("workflows/inner.toml", &inner);
    dir.write(
        "workflows/graph.toml",
        "version=1\n[[nodes]]\nid='call'\nuses='nest@1'",
    );
    let plan = dir.cli(PLAN, 0);
    let nodes = &plan["data"]["nodes"];
    let rule = json!({"limit":2,"on":["transient"],"delayMs":60000});
    assert_eq!(plan["data"]["execution"]["retry"], rule);
    assert_eq!(nodes["call/claude"]["retry"], rule);
    assert!(nodes["call"].get("retry").is_none());
    for op in ["codex", "agy", "opencode2", "cli", "external"] {
        assert_eq!(nodes[format!("call/{op}")]["retry"], json!({"limit":0}));
    }
    let schemas = &dir.cli(&["get", "plan"], 0)["data"]["schemas"];
    validate(&schemas["plan"], &plan["data"]);
    validate(
        &schemas["project"],
        &toml::from_str::<serde_json::Value>(&project).unwrap(),
    );
    for view in [PLAN, &["plan", "--workflow", "graph", "--graph"]] {
        let text = dir.start(view).wait(0);
        for word in ["retry is off", "transient", "60 s", "external effects"] {
            assert!(text.contains(word), "{text}");
        }
    }
    let simulated = dir.cli(&["simulate", "--workflow", "graph"], 3);
    assert_eq!(simulated["data"]["plan"], plan["data"]);
    for (op, config, field) in [
        (
            "codex",
            "{limit=1,on=['unstarted','transient'],delay='1m'}",
            "on[1]",
        ),
        ("agy", "{limit=1,on=['transient'],delay='1m'}", "on[0]"),
        (
            "external",
            "{limit=1,on=['invalidResponse'],delay='1m'}",
            "on[0]",
        ),
        ("cli", "{limit=1,on=['unstarted','unstarted']}", "on[1]"),
        ("approve", "{limit=0}", "retry"),
        ("nest", "{limit=0}", "retry"),
        ("claude", "{limit=1,on=[0]}", "on[0]"),
        ("claude", "{limit=1,on=['Transient']}", "on[0]"),
        ("claude", "{limit=1,on=['transient']}", "delay"),
        (
            "claude",
            "{limit=1,on=['transient'],delay='18446744073709551615h'}",
            "delay",
        ),
        ("claude", "{limit=1,on=['transient'],delay='0s'}", "delay"),
        ("claude", "{limit=1,on=[]}", "on"),
        ("claude", "{limit=0,on=[]}", "on"),
        ("claude", "{limit=0,delay='1s'}", "delay"),
        ("claude", "{limit=1}", "on"),
        ("claude", "{limit=9223372036854775808}", "limit"),
        ("claude", "{limit=-1}", "limit"),
        ("claude", "{limit=true}", "limit"),
        ("claude", "{bad=1}", "bad"),
        ("claude", "{}", "limit"),
    ] {
        dir.write(
            "workflows/unused.toml",
            &format!("version=1\n[[nodes]]\nid='badNode'\nuses='{op}@1'\nretry={config}"),
        );
        let error = dir.cli(PLAN, 2);
        assert_eq!(error["error"]["code"], "invalid_project");
        let msg = error["error"]["message"].as_str().unwrap();
        for part in ["unused.toml", "badNode", "retry", field] {
            assert!(msg.contains(part), "{op} {config}: {msg}");
        }
    }
    for (limit, hint) in [
        (0, "remove the field"),
        (7, r#"retry = { limit = 7, on = ["unstarted"] }"#),
    ] {
        dir.write(
            "autopilot.toml",
            &format!("version=2\n[execution]\nmaxRetries={limit}"),
        );
        let error = dir.cli(PLAN, 2);
        assert_eq!(error["error"]["code"], "invalid_project");
        assert!(error["error"]["message"].as_str().unwrap().contains(hint));
    }
}

fn project_agents() {
    let dir = Sandbox::new();
    let list = ["get", "agents"];
    let card = ["get", "agents", "reviewer"];
    dir.write("autopilot.toml", "version=2");
    assert_eq!(dir.cli(&list, 0)["data"], json!([]));
    assert!(dir.start(&list).wait(0).contains("empty"));
    dir.cli(&card, 2);

    let project = r#"version=2
[agents.claude]
executor="claude"
[agents.reviewer]
executor="opencode2"
model="sample"
effort="low"
args=["--extra","word pair"]
[operations.'local@1']
kind="command"
argv=["/bin/echo","done"]"#;
    let expected = json!({"name":"reviewer","executor":"opencode2","model":"sample","effort":"low","args":["--extra","word pair"]});
    let check = || {
        assert_eq!(
            dir.cli(&list, 0)["data"],
            json!([{"name":"claude","executor":"claude"},expected])
        );
        assert_eq!(dir.cli(&card, 0)["data"], expected);
        for command in [&list[..], &card] {
            let text = dir.start(command).wait(0);
            for field in [
                "reviewer",
                "opencode2",
                "sample",
                "low",
                r#"["--extra","word pair"]"#,
            ] {
                assert!(text.contains(field), "{text}");
            }
        }
        assert_eq!(dir.start(&list).wait(0).matches("claude").count(), 1);
    };
    dir.write("autopilot.toml", project);
    dir.write(
        "workflows/graph.toml",
        "version=1\n[[nodes]]\nid='local'\nuses='local@1'",
    );
    check();
    let run = dir.cli(&["run", "--workflow", "graph"], 0);
    assert_eq!(
        run["data"]["plan"]["definitions"]
            .as_object()
            .unwrap()
            .len(),
        1
    );
    assert!(!run["data"]["plan"].to_string().contains("reviewer"));

    dir.write("workflows/graph.toml", "bad workflow");
    let missing = format!("{project}\n[packages.missing]\ngit='file:///missing'");
    dir.write("autopilot.toml", &missing);
    check();
    dir.write("autopilot.toml", &format!("{missing}\nrev='bad ref'"));
    check();
    assert!(
        dir.cli(PLAN, 2)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("packages.missing.rev")
    );
}

fn agent_migration() {
    let dir = Sandbox::new();
    dir.write(
        "workflows/graph.toml",
        "version=1\n[[nodes]]\nid='ask'\nuses='one@1'",
    );
    let old = "executor='codex'\nmodel='m'\neffort='high'\nargs=['--sandbox','read-only']";
    for (initial, name) in [
        ("", "codex"),
        (
            "[agents.codex]\nexecutor='codex'\nargs=['--different']",
            "codex-2",
        ),
    ] {
        let mut project = format!("version=2\n{initial}\n[git]\nverify=['check']");
        for op in ["one", "two"] {
            project.push_str(&format!(
                "\n[operations.'{op}@1']\nkind='agent'\nskill='ask'\n{old}"
            ));
        }
        project.push_str(&format!("\n[implementation]\n{old}"));
        for (index, location) in ["implementation", "one@1", "two@1"].iter().enumerate() {
            dir.write("autopilot.toml", &project);
            let error = dir.cli(PLAN, 2);
            let message = error["error"]["message"].as_str().unwrap();
            for field in ["autopilot.toml", location, "executor", "args"] {
                assert!(message.contains(field), "{message}");
            }
            let reference = message
                .lines()
                .find(|line| line.starts_with("agent = "))
                .unwrap();
            assert_eq!(reference, format!("agent = {name:?}"));
            let offset = project.find(location).unwrap();
            let start = offset + project[offset..].find(old).unwrap();
            project.replace_range(start..start + old.len(), reference);
            if index == 0 {
                let section = &message[message.find("[agents.codex").unwrap()..];
                project.push_str(&format!("\n{section}"));
            } else {
                assert!(
                    !message.lines().any(|line| line.starts_with("[agents.")),
                    "{message}"
                );
            }
        }
        dir.write("autopilot.toml", &project);
        let plan = dir.cli(PLAN, 0);
        let step = &plan["data"]["nodes"]["ask"];
        settings(step, Some("m"), Some("high"));
        assert_eq!(step["args"], json!(["--sandbox", "read-only"]));
        for op in ["one@1", "two@1", "spec.author@1"] {
            assert_eq!(
                dir.cli(&["get", "operations", op], 0)["data"]["agent"],
                name
            );
        }
    }
}

fn invalid_agent_settings() {
    let dir = Sandbox::new();
    let project = r#"version=2
[git]
verify=["verify"]
[agents.worker]
executor="codex"
[operations."ask@1"]
kind="agent"
agent="worker"
skill="ask"
"#;
    let graph = "version=1\n[[nodes]]\nid='request'\nuses='ask@1'\nmodel='override'";
    let reject = |project: &str, graph: &str, location: &str, field: &str, reason: &str| {
        dir.write("autopilot.toml", project);
        dir.write("workflows/graph.toml", graph);
        let error = dir.cli(PLAN, 2);
        assert_eq!(error["error"]["code"], "invalid_project");
        let message = error["error"]["message"].as_str().unwrap();
        let file = if location == "request" {
            "workflows/graph.toml"
        } else {
            "autopilot.toml"
        };
        assert!(!message.contains("private"), "{message}");
        for part in [file, location, field, reason] {
            assert!(message.contains(part), "expected {part} in {message}");
        }
    };
    let unused = |fields: &str| format!("{project}[agents.unused]\nexecutor='codex'\n{fields}");
    reject(
        &unused("args=false"),
        graph,
        "agents.unused",
        "args",
        "sequence",
    );
    reject(
        &unused("model='bad model'"),
        graph,
        "agents.unused",
        "model",
        "whitespace",
    );
    reject(
        &unused("").replace("unused", "'0.bad'"),
        graph,
        "0.bad",
        "agents",
        "name",
    );
    reject(
        &format!("{project}[agents.unused]\nexecutor='absent'"),
        graph,
        "agents.unused",
        "executor",
        "unknown",
    );
    reject(
        &format!("{project}[agents.unused]\nmodel='test'"),
        graph,
        "agents.unused",
        "executor",
        "missing",
    );
    reject(
        &unused("").replace("agent=\"worker\"", "agent='missing'"),
        graph,
        "ask@1",
        "agent",
        r#"["unused", "worker"]"#,
    );
    reject(
        &format!("{project}[implementation]\nagent='no'"),
        graph,
        "implementation",
        "agent",
        "worker",
    );
    reject(
        &project.replace("agent=\"worker\"", ""),
        graph,
        "ask@1",
        "agent",
        "missing",
    );
    for (config, place) in [
        (format!("{project}args=[]"), "ask@1"),
        (
            format!("{project}[implementation]\nagent='worker'\nargs=[]"),
            "implementation",
        ),
    ] {
        reject(&config, graph, place, "args", "agent declaration");
    }
    reject(
        &project.replace("agent=\"worker\"", "agent=1"),
        graph,
        "ask@1",
        "agent",
        "string",
    );
    for key in ["agent", "executor"] {
        reject(
            project,
            &format!("{graph}\n{key}='worker'"),
            "request",
            key,
            "unknown field",
        );
    }
    // Without the Git module the project can use this name for an ordinary agent.
    reject(
        &project
            .replace("[git]\nverify=[\"verify\"]", "")
            .replace("ask@1", "git.candidate@1"),
        &format!("{}\nargs=[]", graph.replace("ask@1", "git.candidate@1")),
        "request",
        "args",
        "separate agent and operation",
    );
    for args in ["[]", "['--custom']"] {
        let old = format!("{graph}\nargs={args}");
        reject(
            project,
            &old,
            "request",
            "args",
            "separate agent and operation",
        );
        reject(
            project,
            &old.replace("ask@1", "git.candidate@1"),
            "request",
            "args",
            "integration.resolve",
        );
        let message = dir.cli(PLAN, 2)["error"]["message"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(
            message.contains("no per-candidate args")
                && !message.contains("separate agent")
                && !message.contains("uses")
        );
    }
    for (bad, reason) in [
        ("1", "string"),
        (r#""a\u0000b""#, "NUL"),
        ("'-'", "reserved"),
        ("'--'", "reserved"),
        ("'--help'", "reserved"),
        ("'-V'", "reserved"),
    ] {
        reject(
            &unused(&format!("args=['private',{bad}]")),
            graph,
            "agents.unused",
            "args[1]",
            reason,
        );
    }
    for (executor, flags) in [
        (
            "codex",
            &[
                "resume",
                "--experimental-json",
                "--ephemeral",
                "--trust",
                "--json=true",
                "-mVALUE",
                "-cKEY=VALUE",
                "-hVALUE",
            ][..],
        ),
        (
            "claude",
            &[
                "--output-format=json",
                "-rID",
                "--no-session-persistence",
                "-Vx",
            ],
        ),
        ("agy", &["-prompt=question", "--conversation", "-c", "--p"]),
        (
            "opencode2",
            &["--server=url", "-sID", "--standalone", "-vVALUE"],
        ),
    ] {
        for flag in flags {
            let declaration =
                unused(&format!("args=['private','{flag}']")).replace("codex", executor);
            reject(&declaration, graph, "agents.unused", "args[1]", "reserved");
        }
    }
    reject(
        &unused("args=['--all']"),
        graph,
        "agents.unused",
        "args[0]",
        "reserved",
    );
    reject(
        &unused("args=['-p']").replace("codex", "claude"),
        graph,
        "agents.unused",
        "args[0]",
        "reserved",
    );

    for (value, reason) in [
        ("''", "nonempty"),
        ("'-flag'", "leading"),
        ("'two words'", "whitespace"),
        ("'a\u{2003}b'", "whitespace"),
        (r#""a\u007fb""#, "control"),
        ("5", "string"),
    ] {
        reject(
            &format!("{project}model={value}"),
            graph,
            "ask@1",
            "model",
            reason,
        );
    }
    for (value, reason) in [("false", "string"), ("'bad value'", "whitespace")] {
        reject(
            &format!("{project}[implementation]\nagent='worker'\neffort={value}"),
            graph,
            "implementation",
            "effort",
            reason,
        );
    }
    for (value, reason) in [("[]", "string"), ("''", "nonempty"), ("2026-12-20", "date")] {
        reject(
            project,
            &format!("{graph}\neffort={value}"),
            "request",
            "effort",
            reason,
        );
    }

    dir.write("workflows/child.toml", graph);
    for (kind, extra) in [
        ("command", "argv=['cmd']"),
        ("external", "argv=['tool']"),
        ("approval", ""),
        ("workflow", "workflow='child'"),
    ] {
        let other = format!("{project}[operations.'other@1']\nkind='{kind}'\n{extra}");
        reject(
            &format!("{other}\nagent='worker'"),
            graph,
            "other@1",
            "agent",
            "unknown field",
        );
        reject(
            &format!("{other}\nargs=[]"),
            graph,
            "other@1",
            "args",
            "unknown field",
        );
        reject(
            &other,
            &graph
                .replace("ask@1", "other@1")
                .replace("model='override'", "args=[]"),
            "request",
            "args",
            "agent",
        );
        reject(
            &format!("{other}\neffort='high'"),
            graph,
            "other@1",
            "effort",
            "unknown field",
        );
        reject(
            &other,
            &graph.replace("ask@1", "other@1"),
            "request",
            "model",
            "agent",
        );
    }
    for uses in [
        "git.snapshot@1",
        "git.verify@1",
        "git.candidate@1",
        "git.deliver@1",
    ] {
        reject(
            project,
            &graph
                .replace("ask@1", uses)
                .replace("model='override'", "args=[]"),
            "request",
            "args",
            "agent",
        );
        reject(
            project,
            &graph.replace("ask@1", uses),
            "request",
            "model",
            "agent",
        );
    }
}

fn opencode_settings() {
    let dir = Sandbox::new();
    let project = r#"version=2
[git]
verify=["verify"]
[operations."nested@1"]
kind="workflow"
workflow="child"
[agents.claude]
executor="claude"
[agents.opencode2]
executor="opencode2"
[operations."other@1"]
kind="agent"
agent="claude"
instruction="review"
effort="Level"
[operations."ask@1"]
kind="agent"
agent="opencode2"
skill="ask"
"#;
    let graph = "version=1\n[[nodes]]\nid='request'\nuses='ask@1'";
    let outer = "version=1\n[[nodes]]\nid='call'\nuses='nested@1'";
    dir.write("workflows/child.toml", graph);
    dir.write("workflows/graph.toml", outer);
    dir.write("autopilot.toml", &format!("{project}effort='Custom'"));
    let reject = |args: &[&str], parts: &[&str]| {
        let error = dir.cli(args, 2);
        assert_eq!(error["error"]["code"], "invalid_project");
        let message = error["error"]["message"].as_str().unwrap();
        for part in parts.iter().chain([&"opencode2"]) {
            assert!(message.contains(part), "expected {part} in {message}");
        }
    };
    for command in ["plan", "simulate", "run"] {
        reject(
            &[command, "--workflow", "graph"],
            &[
                "workflows/child.toml",
                "call/request",
                "ask@1",
                "effort",
                "model",
            ],
        );
    }
    dir.write("workflows/other.toml", &graph.replace("ask@1", "other@1"));
    let other = dir.cli(&["plan", "--workflow", "other"], 0);
    settings(&other["data"]["nodes"]["request"], None, Some("Level"));
    dir.write(
        "workflows/child.toml",
        &format!("{graph}\nmodel='Provider/Unknown'"),
    );
    let plan = dir.cli(PLAN, 0);
    settings(
        &plan["data"]["nodes"]["call/request"],
        Some("Provider/Unknown"),
        Some("Custom"),
    );

    dir.write(
        "autopilot.toml",
        &format!("{project}model='acme/review#high'"),
    );
    let hint = [
        "autopilot.toml",
        "ask@1",
        "model = \"acme/review\"",
        "effort = \"high\"",
    ];
    reject(PLAN, &hint);
    dir.write("workflows/child.toml", graph);
    reject(PLAN, &hint);
    dir.write(
        "autopilot.toml",
        &format!("{project}[implementation]\nagent='opencode2'\neffort='x#y'"),
    );
    reject(PLAN, &["autopilot.toml", "implementation", "effort", "#"]);
    dir.write("autopilot.toml", project);
    for field in ["model", "effort"] {
        dir.write("workflows/child.toml", &format!("{graph}\n{field}='x#y'"));
        reject(PLAN, &["child.toml", "request", field, "#"]);
    }
}

fn foreach() {
    let dir = Sandbox::new();
    dir.copy("examples/documents");
    dir.write("a", "1\n");
    dir.write("b", "10\n");
    let help = dir.cli(&["get", "plan"], 0);
    let example = include_str!("../examples/documents/workflows/summary.toml");
    validate(
        &help["data"]["schemas"]["workflow"],
        &toml::from_str(example).unwrap(),
    );
    let sim = dir.cli(&["get", "simulate"], 0);
    let answers = &sim["data"]["examples"]["summary"];
    validate(&sim["data"]["schemas"]["answers"], answers);
    dir.write("answers.json", &answers.to_string());

    for count in [0, 3, 20] {
        let paths: Vec<_> = (0..count)
            .map(|i| if i % 2 == 0 { "a" } else { "b" })
            .collect();
        let input = format!("documents={}", json!(paths));
        let args = ["--workflow", "summary", "--input", &input];
        let plan = dir.cli(&[&["plan"][..], &args].concat(), 0);
        validate(&help["data"]["resultSchema"], &plan);
        let nodes = &plan["data"]["nodes"];
        let expected: Vec<_> = (0..count).map(|i| format!("read/{i}")).collect();
        assert_eq!(
            nodes["read"]["foreach"],
            json!({"from":"input.documents","as":"document","members":expected})
        );
        assert_eq!(nodes.as_object().unwrap().len(), count + 2);
        for (i, path) in expected.iter().enumerate() {
            assert_eq!(
                nodes[path]["inputs"]["document"]["from"],
                format!("input.documents/{i}")
            );
        }
        for mode in [vec!["plan"], vec!["plan", "--graph"]] {
            let text = dir.start(&[&mode[..], &args].concat()).wait(0);
            assert!(text.contains(&format!(
                "foreach input.documents as document [{}]",
                expected.join(", ")
            )));
            assert!(text.contains("read.record") && text.contains("report.records"));
        }
        let add = dir.cli(&[&["add", "--dry-run"][..], &args].concat(), 0);
        let members = &add["data"]["plan"]["nodes"]["J1/read"]["foreach"]["members"];
        assert_eq!(
            members,
            &json!(
                expected
                    .iter()
                    .map(|id| format!("J1/{id}"))
                    .collect::<Vec<_>>()
            )
        );
        if count == 3 {
            let result = dir.cli(
                &[&["simulate", "--answers", "answers.json"][..], &args].concat(),
                0,
            );
            validate(&sim["data"]["resultSchema"], &result);
            assert_eq!(result["data"]["plan"], plan["data"]);
            let group = &result["data"]["state"]["nodes"]["read"]["outputs"]["record"];
            assert_eq!(group["value"], json!(["bytes: 2", "bytes: 3", "bytes: 2"]));
            assert!(group["members"][0].get("value").is_none());
            assert_eq!(
                result["data"]["history"][0]["actions"][0]["inputs"]["label"]["value"],
                "bytes"
            );
        }
    }
    assert!(!dir.home.path().join(".local").exists());

    let config = include_str!("../examples/documents/autopilot.toml");
    let path = "workflows/summary.toml";
    for graph in [
        example.replace("as = \"document\"", "as = \"missing\""),
        example.replace("inputs.label", "inputs.document={value='a'}\ninputs.label"),
        example.replace("input.documents", "report.report"),
        example.replace("inputs.label", "after=['report']\ninputs.label"),
        example.replace("inputs.label", "check=true\ninputs.label"),
        example.replace("inputs.label", "maxRepairs=1\ninputs.label"),
        example.replace("read.record", "read/0.record"),
    ] {
        dir.write(path, &graph);
        dir.cli(&["get", "workflows"], 2);
    }
    dir.write(path, example);
    dir.write(
        "autopilot.toml",
        &config.replace(
            "items = { type = \"string\" }",
            "items={type=['integer','null']}",
        ),
    );
    dir.cli(&["get", "workflows"], 2);
    for items in ["integer", "string',format='artifact"] {
        dir.write(
            "autopilot.toml",
            &config.replace(
                "items = { type = \"string\" }",
                &format!("items={{type='{items}'}}"),
            ),
        );
        dir.cli(&["get", "workflows"], 2);
    }
    dir.write(
        "autopilot.toml",
        &format!("{config}\n[operations.'call@1']\nkind='workflow'\nworkflow='summary'"),
    );
    let outer = "version=1\ninputs=['docs']\n[[nodes]]\nid='call'\nuses='call@1'\ninputs.documents={from='input.docs'}";
    dir.write("workflows/outer.toml", outer);
    for cmd in [vec!["plan"], vec!["add", "--dry-run"], vec!["simulate"]] {
        let error = dir.cli(
            &[
                &cmd[..],
                &["--workflow", "outer", "--input", r#"docs=["PRIVATE",7]"#],
            ]
            .concat(),
            2,
        );
        let message = error["error"]["message"].as_str().unwrap();
        assert!(
            message.contains("summary.toml read.foreach.from[1]") && !message.contains("PRIVATE"),
            "{message}"
        );
    }
    let nested = dir.cli(
        &["plan", "--workflow", "outer", "--input", r#"docs=["a"]"#],
        0,
    );
    assert_eq!(
        nested["data"]["nodes"]["call/read"]["foreach"]["members"],
        json!(["call/read/0"])
    );
    dir.write(
        "workflows/outer.toml",
        &outer.replace(
            "inputs.documents={from='input.docs'}",
            "foreach={from='input.docs',as='documents'}",
        ),
    );
    dir.cli(&["get", "workflows"], 2);
    dir.write(
        "workflows/outer.toml",
        &outer
            .replace("inputs=['docs']\n", "")
            .replace("input.docs", "call.report"),
    );
    let error = dir.cli(&["get", "workflows"], 2);
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("cycle"),
        "{error}"
    );

    // A second reader of the pinned input array can ask a question without
    // losing the per-file identities used at dispatch.
    dir.write("workflows/outer.toml", "version=1\nnodes=[]");
    let files = config.replace(
        "items = { type = \"string\" }",
        "items={type='string',format='artifact'}",
    );
    dir.write("autopilot.toml", &files);
    dir.write(path, &example.replace("read.record", "input.documents"));
    let hint = dir.cli(&["get", "operations", "summary@1"], 0);
    assert!(
        hint["data"]["example"]
            .as_str()
            .unwrap()
            .contains("source.port")
    );
    let mut blocked = answers.clone();
    blocked["nodes"]["report"] = json!([{"response":{"status":"blocked","message":"Proceed?"}}]);
    dir.write("answers.json", &blocked.to_string());
    let result = dir.cli(
        &[
            "simulate",
            "--workflow",
            "summary",
            "--input",
            r#"documents=["a","b","a"]"#,
            "--answers",
            "answers.json",
        ],
        3,
    );
    let questions = result["data"]["state"]["requests"].as_object().unwrap();
    assert_eq!(questions.len(), 1);
    assert_eq!(
        questions.values().next().unwrap()["inputs"]["records"]["members"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    // An approval inside the repeated graph forwards a common file. The
    // declared type of its output must not degrade to an ordinary string.
    dir.write("autopilot.toml",&format!("{files}\n[operations.'pass@1']\nkind='workflow'\nworkflow='pass'\n[operations.'approve@1']\nkind='approval'"));
    dir.write(
        "workflows/pass.toml",
        r#"version=1
inputs=["doc","label"]
[[nodes]]
id="consume"
uses="read@1"
inputs.document={from="input.doc"}
inputs.label={from="input.label"}
[[nodes]]
id="P"
uses="approve@1"
inputs.subject={from="input.doc"}
inputs.question={value="One shared question"}
[outputs]
echo={from="P.subject"}
"#,
    );
    dir.write(
        path,
        r#"version=1
inputs=["labels","file"]
[[nodes]]
id="s"
uses="copy@1"
inputs.document={from="input.file"}
inputs.label={value="original"}
[[nodes]]
id="group"
uses="pass@1"
foreach={from="input.labels",as="label"}
inputs.doc={from="s.copy"}
[[nodes]]
id="out"
uses="summary@1"
inputs.records={from="group.echo"}
"#,
    );
    let forwarded = dir.cli(
        &[
            "plan",
            "--workflow",
            "summary",
            "--input",
            r#"labels=["x","y"]"#,
            "--input",
            "file=a",
        ],
        0,
    );
    assert_eq!(
        forwarded.to_string().matches("One shared question").count(),
        1
    );

    let dir = Sandbox::new();
    dir.copy("scenarios/foreach");
    let graph = include_str!("../scenarios/foreach/workflows/parallel-join.toml");
    let path = "workflows/parallel-join.toml";
    let config = include_str!("../scenarios/foreach/autopilot.toml");
    dir.write(
        "autopilot.toml",
        &format!("{config}\n[operations.'call@1']\nkind='workflow'\nworkflow='parallel-join'"),
    );
    dir.write(
        "workflows/outer.toml",
        &format!(
            "version=1\n[[nodes]]\nid='call'\nuses='call@1'\ninputs.documents={{value=[{}]}}",
            "1,".repeat(65536)
        ),
    );
    let error = dir.cli(&["add", "--workflow", "outer", "--dry-run"], 2);
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("131072"),
        "{error}"
    );
    dir.write("workflows/outer.toml", "version=1\nnodes=[]");
    let gated = graph.replace(
        "[[nodes]]\nid = \"read\"",
        r#"[[nodes]]
id="gate"
uses="read@1"
inputs.document={value=1}
[[nodes]]
id="read"
after=["gate"]
when={from="gate.text",eq="yes"}"#,
    );
    dir.write(path, &gated);
    dir.write("skip.json",r#"{"format":1,"nodes":{"gate":[{"response":{"status":"completed","message":"ok","outputs":{"text":"no"}}}]}}"#);
    let args = [
        "simulate",
        "--workflow",
        "parallel-join",
        "--input",
        "documents=[2,3]",
        "--answers",
        "skip.json",
    ];
    let skipped = dir.cli(&args, 1);
    let nodes = &skipped["data"]["state"]["nodes"];
    for name in ["read", "read/0", "read/1"] {
        assert_eq!(nodes[name]["status"], "skipped");
    }
    assert_eq!(nodes["C"]["status"], "failed");

    // A check still needs one producer when the collection crosses both boundaries.
    dir.write(path, &graph.replace("C.report", "read.text"));
    dir.write(
        "workflows/outer.toml",
        r#"version=1
inputs=["docs"]
[[nodes]]
id="call"
uses="call@1"
inputs.documents={from="input.docs"}
[[nodes]]
id="P"
uses="approve@1"
inputs.subject={from="call.report"}
inputs.question={value="Proceed?"}
[[nodes]]
id="check"
uses="verify@1"
check=true
inputs.subject={from="P.subject"}
"#,
    );
    let error = dir.cli(&["get", "workflows"], 2);
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("single producer"),
        "{error}"
    );

    dir.write("workflows/outer.toml", "version=1\nnodes=[]");
    dir.write(
        "workflows/review.toml",
        &include_str!("../scenarios/foreach/workflows/review.toml").replace(
            "extract.text\" }\n\n[outputs]",
            "input.document\" }\n\n[outputs]",
        ),
    );
    dir.write(
        "autopilot.toml",
        &config.replace(
            "inputs.subject = { type = \"string\" }",
            "inputs.subject = { type = \"integer\" }",
        ),
    );
    let error = dir.cli(
        &[
            "plan",
            "--workflow",
            "nested-join",
            "--input",
            "documents=[]",
        ],
        2,
    );
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("foreach.as"),
        "{error}"
    );

    let ordinary = Sandbox::new();
    ordinary.write(
        "autopilot.toml",
        r#"version=2
[operations."left@1"]
kind="external"
argv=["left"]
inputs.docs={type="array",items={type="integer"}}
[operations."right@1"]
kind="external"
argv=["right"]
inputs.docs={type="array",items={type="string"}}
"#,
    );
    ordinary.write(
        "workflows/ordinary.toml",
        r#"version=1
inputs=["docs"]
[[nodes]]
id="x"
uses="left@1"
inputs.docs={from="input.docs"}
[[nodes]]
id="y"
uses="right@1"
inputs.docs={from="input.docs"}
"#,
    );
    ordinary.cli(&["plan", "--workflow", "ordinary", "--input", "docs=[]"], 0);

    // Dynamic foreach: three plan views, queue preview, catalogue, schemas and negative checks.
    let dyn_dir = Sandbox::new();
    dyn_dir.copy("examples/competitors");
    let help = dyn_dir.cli(&["get", "plan"], 0);
    let comp_workflow = include_str!("../examples/competitors/workflows/competitors.toml");
    validate(
        &help["data"]["schemas"]["workflow"],
        &toml::from_str(comp_workflow).unwrap(),
    );
    let sim_help = dyn_dir.cli(&["get", "simulate"], 0);
    let comp_answers = &sim_help["data"]["examples"]["competitors"];
    validate(&sim_help["data"]["schemas"]["answers"], comp_answers);
    dyn_dir.write("answers.json", &comp_answers.to_string());

    let args = ["--workflow", "competitors", "--input", "topic=cli"];
    let plan = dyn_dir.cli(&[&["plan"][..], &args].concat(), 0);
    validate(&help["data"]["resultSchema"], &plan);
    let nodes = &plan["data"]["nodes"];
    assert_eq!(plan["data"]["execution"]["maxParallel"], 2);
    assert_eq!(nodes.as_object().unwrap().len(), 3);
    assert_eq!(
        nodes["research"]["foreach"],
        json!({"from":"search.competitors","as":"company"})
    );
    assert!(nodes["research"]["foreach"].get("members").is_none());
    assert!(nodes.get("research/0").is_none());
    assert_eq!(
        nodes["research"]["inputs"]["topic"],
        json!({"from":"input.topic"})
    );
    assert_eq!(
        nodes["combine"]["inputs"]["reports"],
        json!({"from":"research.report"})
    );
    for mode in [vec!["plan"], vec!["plan", "--graph"]] {
        let text = dyn_dir.start(&[&mode[..], &args].concat()).wait(0);
        assert!(
            text.contains("research × N")
                && text.contains("foreach search.competitors as company")
                && text.contains("bin/competitors")
                && text.contains("input.topic → research.topic")
                && text.contains("research.report → combine.reports"),
            "{text}"
        );
    }
    let add = dyn_dir.cli(&[&["add", "--dry-run"][..], &args].concat(), 0);
    assert_eq!(
        add["data"]["plan"]["nodes"]["J1/research"]["foreach"],
        json!({"from":"J1/search.competitors","as":"company"})
    );
    assert!(
        add["data"]["plan"]["nodes"]["J1/research"]["foreach"]
            .get("members")
            .is_none()
    );
    assert!(add["data"]["plan"]["nodes"].get("J1/research/0").is_none());
    let card = dyn_dir.cli(&["get", "workflows", "competitors"], 0);
    assert_eq!(card["data"]["nodes"]["research"], "research@1");
    assert!(!dyn_dir.home.path().join(".local").exists());

    // Simulate dynamic workflow: with full answers, without answers, and with a missing member answer.
    let sim_ok = dyn_dir.cli(
        &[&["simulate", "--answers", "answers.json"][..], &args].concat(),
        0,
    );
    validate(&sim_help["data"]["resultSchema"], &sim_ok);
    assert_eq!(
        sim_ok["data"]["plan"]["nodes"]["research"]["foreach"]["members"],
        json!(["research/0", "research/1", "research/2"])
    );
    for i in 0..3 {
        assert!(
            sim_ok["data"]["plan"]["nodes"]
                .get(format!("research/{i}"))
                .is_some()
        );
    }
    assert_eq!(
        sim_ok["data"]["state"]["result"]["outputs"]["summary"]["value"],
        concat!(
            "cli-alpha | 60 USD/month | 5 x 12\n",
            "cli-beta | 54 USD/month | 39 + 5 x 3\n",
            "cli-gamma | 49 USD/month | 49 for 5 seats\n",
            "Best price: cli-gamma. Save 11 USD/month vs the highest price."
        )
    );
    let wait_search = dyn_dir.cli(&[&["simulate"][..], &args].concat(), 3);
    assert_eq!(
        wait_search["data"]["waitingFor"]["action"]["nodeId"],
        "search"
    );
    let mut partial = comp_answers.clone();
    partial["nodes"]
        .as_object_mut()
        .unwrap()
        .remove("research/1");
    dyn_dir.write("partial.json", &partial.to_string());
    let wait_member = dyn_dir.cli(
        &[&["simulate", "--answers", "partial.json"][..], &args].concat(),
        3,
    );
    assert_eq!(
        wait_member["data"]["waitingFor"]["action"]["nodeId"],
        "research/1"
    );

    // Dynamic list through an ordinary workflow call.
    let comp_config = include_str!("../examples/competitors/autopilot.toml");
    dyn_dir.write(
        "autopilot.toml",
        &format!(
            "{comp_config}\n[operations.'inner@1']\nkind='workflow'\nworkflow='inner'\n[operations.'file-read@1']\nkind='external'\nargv=['read']\ninputs.doc={{type='string',format='artifact'}}\noutputs.out={{type='string',format='artifact'}}\n[operations.'scalar@1']\nkind='external'\nargv=['scalar']\noutputs.one={{type='string'}}\noutputs.file={{type='string',format='artifact'}}\noutputs.untyped={{type='array'}}\noutputs.nums={{type='array',items={{type='integer'}}}}\n[agents.opencode2]\nexecutor='opencode2'\n[operations.'agent-item@1']\nkind='agent'\nagent='opencode2'\ninstruction='one'\ninputs.company={{type='string'}}\noutputs.report={{type='string'}}\n"
        ),
    );
    dyn_dir.write(
        "workflows/inner.toml",
        r#"version=1
inputs=["companies","topic"]
[[nodes]]
id="research"
uses="research@1"
foreach={from="input.companies",as="company"}
inputs.topic={from="input.topic"}
[outputs]
reports={from="research.report"}
"#,
    );
    dyn_dir.write(
        "workflows/via-call.toml",
        r#"version=1
inputs=["topic"]
[[nodes]]
id="search"
uses="search@1"
inputs.topic={from="input.topic"}
[[nodes]]
id="call"
uses="inner@1"
inputs.companies={from="search.competitors"}
inputs.topic={from="input.topic"}
[[nodes]]
id="combine"
uses="combine@1"
inputs.reports={from="call.reports"}
[outputs]
summary={from="combine.summary"}
"#,
    );
    let via_plan = dyn_dir.cli(
        &["plan", "--workflow", "via-call", "--input", "topic=cli"],
        0,
    );
    assert_eq!(
        via_plan["data"]["nodes"]["call/research"]["foreach"],
        json!({"from":"search.competitors","as":"company"})
    );
    assert!(
        via_plan["data"]["nodes"]["call/research"]["foreach"]
            .get("members")
            .is_none()
    );
    dyn_dir.write(
        "via-answers.json",
        &json!({"format":1,"nodes":{
            "search":[{"response":{"status":"completed","message":"ok","outputs":{"competitors":["x","y"]}}}],
            "call/research/0":[{"response":{"status":"completed","message":"ok","outputs":{"report":"rx"}}}],
            "call/research/1":[{"response":{"status":"completed","message":"ok","outputs":{"report":"ry"}}}],
            "combine":[{"response":{"status":"completed","message":"ok","outputs":{"summary":"rx | ry"}}}]
        }})
        .to_string(),
    );
    let via_sim = dyn_dir.cli(
        &[
            "simulate",
            "--workflow",
            "via-call",
            "--input",
            "topic=cli",
            "--answers",
            "via-answers.json",
        ],
        0,
    );
    assert_eq!(
        via_sim["data"]["plan"]["nodes"]["call/research"]["foreach"]["members"],
        json!(["call/research/0", "call/research/1"])
    );
    assert_eq!(
        via_sim["data"]["state"]["result"]["outputs"]["summary"]["value"],
        "rx | ry"
    );

    // Chained artifact foreach (group -> group) is allowed; plain strings into artifact are rejected.
    dyn_dir.write(
        "workflows/chained-files.toml",
        r#"version=1
inputs=["docs"]
[[nodes]]
id="first"
uses="file-read@1"
foreach={from="input.docs",as="doc"}
[[nodes]]
id="second"
uses="file-read@1"
foreach={from="first.out",as="doc"}
[outputs]
files={from="second.out"}
"#,
    );
    dyn_dir.write("f.txt", "hello");
    let chained = dyn_dir.cli(
        &[
            "plan",
            "--workflow",
            "chained-files",
            "--input",
            r#"docs=["f.txt"]"#,
        ],
        0,
    );
    assert_eq!(
        chained["data"]["nodes"]["first"]["foreach"]["members"],
        json!(["first/0"])
    );
    assert_eq!(
        chained["data"]["nodes"]["second"]["foreach"],
        json!({"from":"first.out","as":"doc"})
    );
    // Agent settings, resources, timeout, and retry on dynamic template are checked and shown.
    dyn_dir.write(
        "workflows/agent-template.toml",
        r#"version=1
inputs=["topic"]
[[nodes]]
id="search"
uses="search@1"
inputs.topic={from="input.topic"}
[[nodes]]
id="research"
uses="agent-item@1"
model="openai/gpt-5"
effort="high"
timeout="30s"
retry={limit=1,delay="5s",on=["invalidResponse"]}
foreach={from="search.competitors",as="company"}
"#,
    );
    let agent_plan = dyn_dir
        .start(&[
            "plan",
            "--workflow",
            "agent-template",
            "--input",
            "topic=cli",
        ])
        .wait(0);
    assert!(
        agent_plan.contains("research × N")
            && agent_plan.contains("model = openai/gpt-5")
            && agent_plan.contains("effort = high")
            && agent_plan.contains("timeout = 30s")
            && agent_plan.contains("invalidResponse"),
        "{agent_plan}"
    );
    // Invalid agent call settings (opencode2 effort without model) on dynamic template rejected at plan time.
    dyn_dir.write(
        "workflows/agent-template.toml",
        r#"version=1
inputs=["topic"]
[[nodes]]
id="search"
uses="search@1"
inputs.topic={from="input.topic"}
[[nodes]]
id="research"
uses="agent-item@1"
effort="high"
foreach={from="search.competitors",as="company"}
"#,
    );
    let agent_err = dyn_dir.cli(
        &[
            "plan",
            "--workflow",
            "agent-template",
            "--input",
            "topic=cli",
        ],
        2,
    );
    assert!(
        agent_err["error"]["message"]
            .as_str()
            .unwrap()
            .contains("research"),
        "{agent_err}"
    );
    dyn_dir.write("workflows/agent-template.toml", "version=1\nnodes=[]");

    // Negative cases: unknown output, scalar, JSON file path, untyped array, incompatible item type,
    // false file list, artifact array into plain string, self-ref, cycle through call input, repeated workflow.
    let bad_cases = [
        // Unknown output
        r#"version=1
inputs=["topic"]
[[nodes]]
id="search"
uses="search@1"
inputs.topic={from="input.topic"}
[[nodes]]
id="research"
uses="research@1"
foreach={from="search.missing",as="company"}
inputs.topic={from="input.topic"}"#,
        // Scalar string
        r#"version=1
[[nodes]]
id="s"
uses="scalar@1"
[[nodes]]
id="research"
uses="research@1"
foreach={from="s.one",as="company"}
inputs.topic={value="t"}"#,
        // JSON file path (artifact scalar, must not be expanded)
        r#"version=1
[[nodes]]
id="s"
uses="scalar@1"
[[nodes]]
id="research"
uses="research@1"
foreach={from="s.file",as="company"}
inputs.topic={value="t"}"#,
        // Untyped array (unknown items type)
        r#"version=1
[[nodes]]
id="s"
uses="scalar@1"
[[nodes]]
id="research"
uses="research@1"
foreach={from="s.untyped",as="company"}
inputs.topic={value="t"}"#,
        // Incompatible item type (integer -> string)
        r#"version=1
[[nodes]]
id="s"
uses="scalar@1"
[[nodes]]
id="research"
uses="research@1"
foreach={from="s.nums",as="company"}
inputs.topic={value="t"}"#,
        // False file list (plain string array -> artifact input)
        r#"version=1
inputs=["topic"]
[[nodes]]
id="search"
uses="search@1"
inputs.topic={from="input.topic"}
[[nodes]]
id="read"
uses="file-read@1"
foreach={from="search.competitors",as="doc"}"#,
        // Artifact array into plain string input
        r#"version=1
inputs=["docs"]
[[nodes]]
id="first"
uses="file-read@1"
foreach={from="input.docs",as="doc"}
[[nodes]]
id="research"
uses="research@1"
foreach={from="first.out",as="company"}
inputs.topic={value="t"}"#,
        // Direct self-reference
        r#"version=1
[[nodes]]
id="research"
uses="research@1"
foreach={from="research.report",as="company"}
inputs.topic={value="t"}"#,
        // Cycle through ordinary call input
        r#"version=1
[[nodes]]
id="call"
uses="inner@1"
inputs.companies={from="after.competitors"}
inputs.topic={value="t"}
[[nodes]]
id="after"
uses="search@1"
inputs.topic={value="t"}
after=["call"]"#,
        // Repeated workflow with dynamic list (not allowed; only external/agent)
        r#"version=1
inputs=["topic"]
[[nodes]]
id="search"
uses="search@1"
inputs.topic={from="input.topic"}
[[nodes]]
id="rep"
uses="inner@1"
foreach={from="search.competitors",as="topic"}
inputs.companies={value=["a"]}"#,
    ];
    for (i, graph) in bad_cases.iter().enumerate() {
        dyn_dir.write("workflows/bad.toml", graph);
        let err = dyn_dir.cli(&["get", "workflows"], 2);
        assert!(err["error"]["code"] == "invalid_project", "case {i}: {err}");
    }
    dyn_dir.write("workflows/bad.toml", "version=1\nnodes=[]");
}

fn compilation() {
    foreach();
    opencode_settings();
    agent_settings();
    project_agents();
    agent_migration();
    invalid_agent_settings();
    retry_settings();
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

    dir.write(
        "autopilot.toml",
        &format!(
            r#"{PROJECT}
[operations."owner@1"]
kind="approval"
[operations."nested@1"]
kind="workflow"
workflow="child"
[git]
verify=["verify"]
"#
        ),
    );
    dir.write("workflows/child.toml", GRAPH);
    for uses in ["owner@1", "nested@1", "git.snapshot@1", "git.deliver@1"] {
        check(
            &format!("version=1\n[[nodes]]\nid='a'\nuses='{uses}'\ntimeout='1h'"),
            "a.timeout",
        );
    }
    fs::remove_file(dir.root.path().join("workflows/child.toml")).unwrap();
    let versions = PROJECT.replace("probe@1", "probe@2")
        + &PROJECT
            .replace("probe@1", "probe@10")
            .replace("version = 2", "");
    dir.write("autopilot.toml", &versions);
    dir.write("workflows/graph.toml", GRAPH);
    let error = dir.cli(PLAN, 2);
    assert_eq!(
        error["error"]["diagnostic"],
        json!({
            "file":"workflows/graph.toml","node":"001","field":"uses",
            "kind":"unknown_operation","received":"probe@1","available":["probe@10","probe@2"]
        })
    );
    for bad in ["missing@1", "bad\\u001b[31m\\nname@1"] {
        dir.write("workflows/graph.toml", &GRAPH.replace("probe@1", bad));
        let error = dir.cli(PLAN, 2);
        let diagnostic = &error["error"]["diagnostic"];
        assert_eq!(diagnostic["available"], json!([]));
        if bad.starts_with("bad") {
            assert_eq!(diagnostic["received"], "bad\u{1b}[31m\nname@1");
        }
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains("[operations]") && message.contains("autopilot.toml"));
        assert!(!message.contains("get operations"));
        let (stdout, stderr) = dir.start(PLAN).streams(2);
        assert!(stdout.is_empty() && !stderr.trim().contains(char::is_control));
        assert_eq!(stderr.trim(), message);
    }

    dir.write("autopilot.toml", PROJECT);
    let timed = GRAPH.replace("[[nodes]]", "[[nodes]]\ntimeout='10m'");
    dir.write("workflows/graph.toml", &timed);
    let timed_plan = dir.cli(PLAN, 0);
    assert_eq!(timed_plan["data"]["nodes"]["001"]["timeoutMs"], 600_000);
    assert!(dir.start(PLAN).wait(0).contains("timeout = 600s"));
    let schemas = dir.cli(&["get", "plan"], 0);
    validate(&schemas["data"]["schemas"]["plan"], &timed_plan["data"]);
    validate(
        &schemas["data"]["schemas"]["workflow"],
        &toml::from_str::<serde_json::Value>(&timed).unwrap(),
    );

    dir.write("workflows/graph.toml", GRAPH);
    let valid = dir.cli(PLAN, 0);
    assert_eq!(valid["data"]["nodes"]["001"]["uses"], "probe@1");
    check(&valid["data"].to_string(), "TOML");
    check(
        &toml::to_string(&valid["data"]).unwrap(),
        "workflows/graph.toml",
    );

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
        PROJECT.replace("version = 2", "version = 0"),
        PROJECT.replace("version = 2", "version = 2\n[execution]\nmaxParallel = 0"),
        PROJECT.replace("version = 2", "version = 2\n[resources]\ngpu = -1"),
        PROJECT.replace("version = 2", "version = 2\n[resources]\ngpu = 0"),
        PROJECT.replace("integer", "bad-type"),
        PROJECT.replace("type = \"integer\"", "type = ['string','integer']"),
        PROJECT.replace("argv =", "unexpected ="),
        format!("{PROJECT}\n[operations.\"probe@1\"]\nkind='command'"),
        "version=2\n[operations.'probe@1']\nkind='workflow'\nworkflow='graph'".into(),
        PROJECT.replace(
            "type = \"integer\"",
            "type = \"integer\", '$ref' = 'file:///unavailable'",
        ),
    ] {
        dir.write("autopilot.toml", &project);
        dir.cli(PLAN, 2);
    }
    // A value written next to the name by mistake must not reach a log.
    for (name, reason) in [
        ("TOKEN=never-repeat", "without its value"),
        ("AUTOPILOT_ROLE", "reserved"),
    ] {
        let list = format!("version = 2\n[execution]\nenv = ['HOME', '{name}']");
        dir.write("autopilot.toml", &PROJECT.replace("version = 2", &list));
        let error = dir.cli(PLAN, 2)["error"].to_string();
        assert!(
            error.contains("execution.env[1]") && error.contains(reason),
            "{error}"
        );
        assert!(!error.contains("never-repeat"), "{error}");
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
            "arg=ok",
            "--graph"
        ])
        .wait(2)
        .contains("error")
    );
    dir.cli(PLAN, 2);

    for (value, code) in [("arg=ok", 0), ("arg=bad", 2)] {
        dir.cli(&["plan", "--workflow", "graph", "--input", value], code);
    }

    dir.write(
        "autopilot.toml",
        &PROJECT.replace(r#"type = "string", enum = ["ok"]"#, "type = 'object'"),
    );
    let object = json!({"parent":null,"when":null,"nodes":{"step":{"when":null}}});
    let input = format!("--input=arg={object}");
    let plan = dir.cli(&["plan", "--workflow", "graph", &input], 0);
    assert_eq!(plan["data"]["inputs"]["arg"], object);
    assert_eq!(
        dir.cli(&["simulate", "--workflow", "graph", &input], 3)["data"]["plan"],
        plan["data"]
    );

    let marker = "private-017";
    let schema = PROJECT.replace("enum = [\"ok\"]", "minLength = 40");
    for (project, code, kind, rule) in [
        (schema.clone(), "invalid_request", "string", "minLength"),
        (
            PROJECT.replace("type = \"string\", enum = [\"ok\"]", "type = \"integer\""),
            "invalid_request",
            "integer",
            "type",
        ),
        (
            schema.replace("40", &format!("'{marker}'")),
            "invalid_project",
            "string",
            "minLength",
        ),
    ] {
        dir.write("autopilot.toml", &project);
        let args = [
            "plan",
            "--workflow",
            "graph",
            "--input",
            &format!("arg={marker}"),
        ];
        let error = dir.cli(&args, 2);
        let (stdout, message) = dir.start(&args).streams(2);
        assert_eq!(error["error"]["code"], code);
        assert_eq!(message.trim_end(), error["error"]["message"]);
        assert!(stdout.is_empty() && !error.to_string().contains(marker));
        for hint in ["arg", kind, rule] {
            assert!(message.contains(hint), "{message}");
        }
    }

    let reference = PROJECT.replace(
        "enum = [\"ok\"]",
        "'$defs'={a={type='string', pattern='^ok$'}}, '$ref'='#/$defs/a'",
    );
    dir.write("autopilot.toml", &reference);
    let help = dir.cli(&["get", "workflows", "graph"], 0);
    assert_eq!(
        help["data"]["example"],
        "autopilot plan --workflow graph --input='arg=ok'"
    );

    dir.write("autopilot.toml",&format!("{reference}\n[operations.'also@1']\nkind='external'\nargv=['noop']\ninputs.v={{type='string',enum=['ok']}}"));
    dir.write(
        "workflows/graph.toml",
        &format!("{direct}\n[[nodes]]\nid='second'\nuses='also@1'\ninputs.v={{from='input.arg'}}"),
    );
    dir.cli(&["plan", "--workflow", "graph", "--input=arg=ok"], 0);
    dir.cli(&["plan", "--workflow", "graph", "--input=arg=bad"], 2);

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
version=2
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

    dir.cli(&["plan", "--workflow", "graph", "--input", "s=ok"], 0);
    dir.cli(&["simulate", "--workflow", "graph", "--input", "s=oo"], 2);
}

fn generated_toml() {
    let dir = Sandbox::new();
    dir.write(
        "autopilot.toml",
        &PROJECT.replace("inputs.arg", "inputs.'thème'"),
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

    let project = "version=2\n[operations.'project.caller@1']\nkind='command'\nargv=['unused']";
    dir.write("autopilot.toml", project);
    fs::remove_file(dir.root.path().join("workflows/-graph.toml")).unwrap();
    dir.write(
        "workflows/caller.toml",
        "version=1\ninputs=['spec']\nnodes=[]",
    );
    let error = dir.cli(&["get", "workflows", "caller"], 2);
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("typed port")
    );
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
        assert!(details.contains("object"));
    }

    let pair = dir.cli(&["get", "workflows", "pair"], 0);
    let op = dir.cli(&["get", "operations", "objects@1"], 0);
    let plan = dir.cli(&["plan", "--workflow", "bindings"], 0);

    assert_eq!(pair["data"]["direct"], true);
    assert_eq!(pair["data"]["version"], 1);
    let sample = shlex::split(pair["data"]["example"].as_str().unwrap()).unwrap();
    let args: Vec<_> = sample.iter().skip(1).map(String::as_str).collect();
    assert_eq!(&args[..3], ["plan", "--workflow", "pair"]);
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
    let called = dir.cli(&args, 0);
    assert!(
        called["data"]["inputs"]["a"].is_object()
            && called["data"]["inputs"]["b"]["from"].is_string()
    );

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

const ADMISSION: &str = "model-check-admission";
const RETRY: &str = "model-check-retry";
const RESOURCES: &str = "model-check-resources";
const CANCEL: &str = "model-check-cancel";
const TIMEOUT: &str = "model-check-timeout";
const REVIEW: &str = "model-check-review";
const REPLACEMENT: &str = "model-check-replacement";
const DELIVERY: &str = "model-check-delivery";

fn invariants(scenarios: &[serde_json::Value]) {
    let registry = include_str!("../docs/invariants.md");
    let rows: Vec<_> = registry
        .lines()
        .skip_while(|line| !line.starts_with('|'))
        .take_while(|line| line.starts_with('|'))
        .skip(2)
        .map(|row| {
            let mut cells = row.split('|');
            let id = cells.nth(1).unwrap().trim().trim_matches('`');
            (id, cells.nth(2).unwrap().trim())
        })
        .collect();
    for (first, last, model, simulation) in [
        (1, 5, Some(ADMISSION), &[][..]),
        (6, 10, Some(RETRY), &[]),
        (11, 15, Some(RESOURCES), &[]),
        (16, 16, Some(RETRY), &["engine-state"]),
        (17, 17, Some(CANCEL), &["queue-control", "documents"]),
        (
            18,
            18,
            None,
            &[
                "queue-control",
                "documents",
                "queue-edits",
                "nested-failure",
                "missing-output",
                "conditions",
                "operator",
                "parallel-review",
            ],
        ),
        (19, 20, Some(TIMEOUT), &[]),
        (21, 21, Some(RETRY), &["recovery", "engine-state"]),
        (
            22,
            22,
            None,
            &[
                "conditions",
                "missing-input",
                "missing-condition",
                "missing-output",
                "parallel-failure",
                "enum",
                "nested-failure",
                "skip-call",
                "nested-join",
                "parallel-join",
                "bindings",
                "queue-jobs",
                "material",
                "external-repair",
            ],
        ),
        (23, 23, Some(REVIEW), &["queue-delivery"]),
        (
            24,
            24,
            Some(REVIEW),
            &[
                "parallel-review",
                "review-interruption",
                "engine-state",
                "queue-review-budget",
                "queue-delivery",
                "queue-editions",
            ],
        ),
        (
            25,
            25,
            None,
            &["recovery", "operator", "queue-edits", "documents"],
        ),
        (
            26,
            26,
            Some(REPLACEMENT),
            &["documents", "engine-state", "queue-edits"],
        ),
        (
            27,
            27,
            Some(DELIVERY),
            &[
                "queue-candidate",
                "queue-delivery",
                "queue-owner-criteria",
                "queue-review",
                "queue-direct-delivery",
                "queue-audit",
            ],
        ),
        (
            28,
            28,
            Some(DELIVERY),
            &[
                "queue",
                "queue-parallel-question",
                "queue-candidate",
                "queue-owner-criteria",
                "queue-delivery",
                "queue-audit",
                "queue-edits",
                "queue-control",
            ],
        ),
        (
            30,
            30,
            Some(DELIVERY),
            &["queue-delivery", "queue-invalid-graphs", "queue-specs"],
        ),
    ] {
        let coverage = match (model, simulation) {
            (Some(_), []) => "Model Checked",
            (Some(_), _) => "Model Checked + Simulation",
            (None, _) => "Simulation",
        };
        for number in first..=last {
            let id = format!("INV-{number:03}");
            let levels: Vec<_> = rows
                .iter()
                .filter(|(cell, _)| *cell == id)
                .map(|(_, level)| *level)
                .collect();
            assert_eq!(levels, [coverage], "{id} in docs/invariants.md");
        }

        let heading = if first == last {
            format!("INV-{first:03}.")
        } else {
            format!("INV-{first:03}–INV-{last:03}.")
        };
        let mut sections = registry
            .split("\n## ")
            .filter(|section| section.starts_with(&heading));
        let section = sections
            .next()
            .unwrap_or_else(|| panic!("missing {heading}"));
        assert!(sections.next().is_none(), "duplicate {heading}");
        let (checked, examples) = section
            .split_once("\n**Simulation**\n")
            .unwrap_or((section, ""));
        for (part, names) in [(checked, model.as_slice()), (examples, simulation)] {
            let commands: Vec<_> = part
                .lines()
                .filter(|line| line.starts_with("autopilot simulate "))
                .collect();
            let expected: Vec<_> = names
                .iter()
                .map(|name| {
                    assert!(
                        scenarios.iter().any(|item| item == name),
                        "{name} missing from CLI"
                    );
                    format!("autopilot simulate --scenario {name} --seed 42 --json")
                })
                .collect();
            assert_eq!(commands, expected, "{heading} in docs/invariants.md");
        }
    }
}

fn model_history<'a>(
    data: &'a serde_json::Value,
    tick_ms: usize,
    events: &[&str],
) -> &'a [serde_json::Value] {
    let history = data["history"].as_array().unwrap();
    assert_eq!(history.len(), events.len());
    for (time, event) in events.iter().enumerate() {
        assert_eq!(history[time]["time"], time * tick_ms);
        assert_eq!(history[time]["event"]["type"], *event);
    }
    history
}

fn admission_report(data: &serde_json::Value) {
    assert_eq!(data["plan"]["workflow"], "parallel-join");
    let history = model_history(
        data,
        1,
        &[
            "begin", "pause", "resume", "admit", "admit", "finished", "finished",
        ],
    );
    let starts = history[0]["actions"].as_array().unwrap();
    assert_eq!(starts.len(), 2);
    assert!(history[1..6].iter().all(|r| r["actions"] == json!([])));
    let [join] = history[6]["actions"].as_array().unwrap().as_slice() else {
        panic!("expected one assignment after both results");
    };
    assert_eq!(join["nodeId"], "C");
    assert_eq!(data["state"]["nodes"]["C"]["attemptId"], join["attemptId"]);
    let left = &history[5]["changes"]["A"]["outputs"]["text"];
    let right = &history[6]["changes"]["B"]["outputs"]["text"];
    assert_ne!(left["value"], right["value"]);
    assert_ne!(left["version"], right["version"]);
    for (i, node, port) in [(0, "A", "left"), (1, "B", "right")] {
        let start = starts.iter().find(|a| a["nodeId"] == node).unwrap();
        let id = start["attemptId"].as_str().unwrap();
        assert_eq!(history[3 + i]["event"]["attemptId"], id);
        let finished = &history[5 + i];
        assert_eq!(finished["event"]["attemptId"], id);
        assert_eq!(finished["event"]["diagnostics"]["groupStopped"], true);
        assert_eq!(finished["changes"][node]["status"], "succeeded");
        let accepted = &finished["changes"][node]["outputs"]["text"];
        assert!(accepted["value"].is_string());
        assert!(accepted["version"].is_u64());
        assert_eq!(
            accepted["value"],
            finished["event"]["outcome"]["outputs"]["text"]
        );
        let input = &join["inputs"][port];
        assert_eq!(input["value"], accepted["value"]);
        assert_eq!(input["version"], accepted["version"]);
        assert_eq!(input["source"], format!("{node}.text"));
        assert_eq!(input["attemptId"], id);
    }
}

fn retry_report(data: &serde_json::Value) {
    assert_eq!(data["plan"]["workflow"], "protocol");
    let history = model_history(
        data,
        1,
        &[
            "begin",
            "admit",
            "reconciled",
            "answer",
            "reconciled",
            "wake",
            "admit",
            "reconciled",
        ],
    );
    for (i, record) in history.iter().enumerate() {
        if i != 0 && i != 5 {
            assert_eq!(record["actions"], json!([]));
        }
    }

    let mut ids = BTreeSet::new();
    for start in [0, 5] {
        let [action] = history[start]["actions"].as_array().unwrap().as_slice() else {
            panic!("expected one assignment at {start} ms");
        };
        assert_eq!(action["nodeId"], "one");
        let id = action["attemptId"].as_str().unwrap();
        assert!(ids.insert(id));
        let admit = &history[start + 1]["event"];
        assert_eq!(admit["attemptId"], id);
        assert_eq!(admit["site"]["workspace"], "/simulation");
        let fact = &history[start + 2]["event"];
        assert_eq!(fact["attemptId"], id);
        assert_eq!(fact["diagnostics"]["programStart"], "confirmed");
        assert_eq!(fact["diagnostics"]["groupStopped"], true);
    }

    assert_eq!(history[2]["event"]["outcome"]["status"], "unknown");
    assert_eq!(history[2]["changes"]["one"]["status"], "blocked");
    assert_eq!(history[3]["event"]["answer"], "approve");
    assert!(history[3]["event"]["requestId"].is_string());
    assert_eq!(history[4]["event"], history[2]["event"]);

    protocol_result(data, &history[7]);
}

fn protocol_result(data: &serde_json::Value, last: &serde_json::Value) {
    assert_eq!(last["event"]["outcome"]["status"], "completed");
    let node = &last["changes"]["one"];
    assert_eq!(node["status"], "succeeded");
    let text = &node["outputs"]["text"];
    assert_eq!(text["attemptId"], last["event"]["attemptId"]);
    assert_eq!(text["source"], "one.text");
    assert_eq!(text["value"], last["event"]["outcome"]["outputs"]["text"]);
    assert_eq!(data["state"]["nodes"]["one"], *node);
    assert_eq!(data["state"]["requests"], json!({}));
    assert_eq!(data["state"]["result"]["status"], "succeeded");
}

fn resources_report(data: &serde_json::Value) {
    let plan = &data["plan"];
    assert_eq!(plan["workflow"], "resources");
    assert_eq!(plan["execution"]["maxParallel"], 2);
    assert_eq!(plan["resources"]["gpu"], 1);
    let history = model_history(
        data,
        1,
        &[
            "begin",
            "admit",
            "admit",
            "finished",
            "finished",
            "reconciled",
            "wake",
        ],
    );

    let mut ids = BTreeSet::new();
    for (time, nodes) in [(0, &["A", "E"][..]), (4, &["F"]), (6, &["B"])] {
        let actions = history[time]["actions"].as_array().unwrap();
        assert_eq!(actions.len(), nodes.len());
        for &node in nodes {
            let start = actions.iter().find(|a| a["nodeId"] == node).unwrap();
            let id = start["attemptId"].as_str().unwrap();
            assert!(ids.insert(id));
            assert_eq!(start["type"], "start");
            assert_eq!(history[time]["changes"][node]["attemptId"], id);
            let resources = if matches!(node, "A" | "B") {
                json!(["gpu"])
            } else {
                json!([])
            };
            assert_eq!(plan["nodes"][node]["resources"], resources);
            if time != 0 {
                assert_eq!(data["state"]["nodes"][node]["status"], "running");
                assert_eq!(data["state"]["nodes"][node]["attemptId"], id);
            }
        }
    }
    for time in [1, 2, 3, 5] {
        assert_eq!(history[time]["actions"], json!([]));
    }

    let a = &history[0]["changes"]["A"]["attemptId"];
    let e = &history[0]["changes"]["E"]["attemptId"];
    for (time, id) in [(1, a), (2, e)] {
        let admit = &history[time]["event"];
        assert_eq!(admit["attemptId"], *id);
        assert_eq!(admit["site"]["workspace"], "/simulation");
    }
    for (time, id, status, stopped) in [
        (3, a, "unknown", false),
        (4, e, "completed", true),
        (5, a, "unknown", true),
    ] {
        let fact = &history[time]["event"];
        assert_eq!(fact["attemptId"], *id);
        assert_eq!(fact["outcome"]["status"], status);
        assert_eq!(fact["diagnostics"]["groupStopped"], stopped);
        assert_eq!(fact["diagnostics"]["programStart"], "confirmed");
    }
    assert_eq!(history[4]["event"]["diagnostics"]["exitCode"], 0);
    assert_eq!(history[4]["changes"]["E"]["status"], "succeeded");
    assert_eq!(history[5]["changes"]["A"]["status"], "blocked");
    let state = &data["state"];
    assert_eq!(state["nodes"]["A"], history[5]["changes"]["A"]);
    assert_eq!(state["attempts"]["A"], 1);
    let questions = state["requests"].as_object().unwrap();
    assert_eq!(questions.len(), 1);
    let q = questions.values().next().unwrap();
    assert_eq!(q["nodeId"], "A");
    assert_eq!(q["attemptId"], *a);
    assert_eq!(q["kind"], "approval");
    assert_eq!(q["retry"], true);
}

fn cancel_report(data: &serde_json::Value) {
    let history = model_history(data, 1, &["revise", "begin", "admit", "cancel", "finished"]);
    let plan = &data["plan"];
    assert_eq!(plan["execution"]["queueWorkspace"], "local");
    assert_eq!(plan["queue"]["revision"], 1);
    assert_eq!(plan["queue"]["jobs"][0]["workflow"], "checks");
    assert_eq!(history[0]["event"]["plan"], *plan);
    let start = &history[1]["actions"][0];
    assert_eq!(start["nodeId"], "J1/format");
    let id = &start["attemptId"];
    assert_eq!(history[2]["event"]["attemptId"], *id);
    assert_eq!(
        history[3]["actions"],
        json!([{"type":"stop", "attemptId":id}])
    );
    let fact = &history[4]["event"];
    assert_eq!(fact["attemptId"], *id);
    assert_eq!(fact["diagnostics"]["programStart"], "confirmed");
    assert_eq!(fact["diagnostics"]["exitCode"], 1);
    assert_eq!(fact["diagnostics"]["groupStopped"], true);
    assert_eq!(data["state"]["attempts"], json!({"J1/format":1}));
    assert_eq!(data["state"]["result"]["status"], "cancelled");
}

fn timeout_report(data: &serde_json::Value) {
    let plan = &data["plan"];
    assert_eq!(plan["workflow"], "protocol");
    assert!(plan["execution"].get("retry").is_none());
    let history = model_history(
        data,
        1000,
        &[
            "begin",
            "admit",
            "attempt_timeout",
            "reconciled",
            "resume",
            "reconciled",
            "answer",
            "reconciled",
            "wake",
            "admit",
            "reconciled",
        ],
    );
    for (i, r) in history.iter().enumerate() {
        if !matches!(i, 0 | 2 | 8) {
            assert_eq!(r["actions"], json!([]));
        }
    }
    for index in [0, 8] {
        let [start] = history[index]["actions"].as_array().unwrap().as_slice() else {
            panic!("expected one assignment at record {index}");
        };
        assert_eq!(start["nodeId"], "one");
        assert_eq!(start["timeoutMs"], 1000);
        let id = &start["attemptId"];
        assert!(id.is_string());
        assert_eq!(history[index + 1]["event"]["attemptId"], *id);
    }
    let first = &history[0]["actions"][0]["attemptId"];
    let second = &history[8]["actions"][0]["attemptId"];
    assert_ne!(first, second);
    assert_eq!(history[2]["event"]["attemptId"], *first);
    assert_eq!(history[2]["event"]["elapsedMs"], 1000);
    assert_eq!(
        history[2]["actions"],
        json!([{"type":"stop", "attemptId":first}])
    );
    for i in [3, 5, 7, 10] {
        let fact = &history[i]["event"];
        assert_eq!(&fact["attemptId"], if i == 10 { second } else { first });
        assert_eq!(fact["diagnostics"]["programStart"], "confirmed");
        assert_eq!(fact["diagnostics"]["groupStopped"], i != 3);
        if i != 10 {
            assert_eq!(fact["outcome"]["status"], "unknown");
        }
    }
    assert!(
        history[1..5]
            .iter()
            .all(|r| r["changes"].get("one").is_none())
    );
    assert_eq!(history[5]["changes"]["one"]["status"], "blocked");
    assert_eq!(history[6]["event"]["answer"], "approve");
    assert!(history[6]["event"]["requestId"].is_string());
    assert_eq!(data["state"]["attempts"], json!({"one": 2}));
    assert_eq!(data["state"]["retries"], json!({}));
    protocol_result(data, &history[10]);
}

fn review_report(data: &serde_json::Value) {
    assert_eq!(data["plan"]["workflow"], "report");
    assert_eq!(data["plan"]["execution"]["maxParallel"], 2);
    let h = model_history(
        data,
        1,
        &[
            "begin", "admit", "admit", "finished", "finished", "admit", "finished", "admit",
            "admit", "finished", "finished", "admit", "finished", "admit", "admit", "finished",
            "finished", "answer", "resume", "wake", "answer", "wake",
        ],
    );
    let draft = |i: usize| &h[i]["changes"]["article"]["outputs"]["draft"];
    let (first, second) = (draft(6), draft(12));
    assert_eq!(first["value"], "article.txt");
    assert_eq!(first["value"], second["value"]);
    for field in ["artifact", "attemptId", "version"] {
        assert_ne!(first[field], second[field]);
    }
    for (i, yes) in [(9, false), (10, true), (15, true), (16, true)] {
        assert_eq!(h[i]["event"]["outcome"]["outputs"]["accepted"], yes);
    }
    assert_eq!(
        h[10]["actions"][0]["turn"]["previousOutputs"]["draft"],
        *first
    );
    assert_eq!(h[17]["event"]["answer"], "reject");
    assert_eq!(h[20]["event"]["answer"], "approve");
    let run = h[0]["event"]["runId"].as_str().unwrap();
    for (i, q) in [(17, "Q1"), (20, "Q2")] {
        assert_eq!(h[i]["event"]["requestId"], format!("{q}-{run}"));
    }
    assert_eq!(h[20]["changes"]["approve"]["outputs"]["subject"], *second);
    let [export] = h[21]["actions"].as_array().unwrap().as_slice() else {
        panic!("expected one export reservation");
    };
    assert_eq!(export["nodeId"], "export");
    assert_eq!(export["inputs"]["document"], *second);
    assert_eq!(data["state"]["attempts"]["export"], 1);
}

fn replacement_report(data: &serde_json::Value) {
    let history = data["history"].as_array().unwrap();
    let tail = ["reviewReplacement", "answer", "revise", "resume", "wake"];
    let split = history.len() - tail.len();
    for (i, kind) in tail.into_iter().enumerate() {
        let record = &history[split + i];
        assert_eq!(record["event"]["type"], kind);
        assert_eq!(record["time"], split + i);
        if kind != "wake" {
            assert_eq!(record["actions"], json!([]));
        }
    }
    let first = &history[2]["actions"][0];
    let review = &history[split]["event"];
    assert_eq!(review["revision"], split);
    assert_eq!(review["review"]["generation"], 0);
    assert_eq!(review["review"]["jobId"], "J1");
    assert_eq!(review["review"]["attempts"], json!([first["attemptId"]]));
    assert_eq!(history[split + 1]["event"]["answer"], "approve");
    let revision = &history[split + 2]["event"];
    assert_eq!(revision["revision"], split + 2);
    assert_eq!(revision["plan"], data["plan"]);
    assert_eq!(data["plan"]["queue"]["revision"], 3);
    let job = &data["plan"]["queue"]["jobs"][0];
    assert_eq!(job["generation"], 1);
    assert_eq!(job["source"]["name"], "first");
    assert_eq!(job["source"]["key"], "A");
    let [new] = history.last().unwrap()["actions"]
        .as_array()
        .unwrap()
        .as_slice()
    else {
        panic!("expected one replacement reservation");
    };
    assert_eq!(first["attemptId"], "J1:J1/step:1");
    assert_eq!(new["attemptId"], "J1:J1/step:2");
    assert_eq!(first["inputs"]["prompt"]["value"], "original");
    assert_eq!(new["inputs"]["prompt"]["value"], "fixed");
    assert_eq!(data["state"]["attempts"], json!({"J1/step":2, "J2/step":1}));
    assert_eq!(
        data["state"]["nodes"]["J1/step"]["attemptId"],
        new["attemptId"]
    );
    assert_eq!(data["state"]["nodes"]["J2"]["status"], "succeeded");
    assert_eq!(data["state"]["nodes"]["J3"]["status"], "waiting");
}

fn delivery_report(data: &serde_json::Value) {
    let history = data["history"].as_array().unwrap();
    for (time, record) in history.iter().enumerate() {
        assert_eq!(record["time"], time);
    }
    let [admit, unknown, success, wake] = history.last_chunk::<4>().unwrap();
    let id = &admit["event"]["attemptId"];
    assert_eq!(admit["event"]["type"], "admit");
    for (record, status) in [(unknown, "unknown"), (success, "completed")] {
        assert_eq!(record["event"]["type"], "reconciled");
        assert_eq!(record["event"]["attemptId"], *id);
        assert_eq!(record["event"]["outcome"]["status"], status);
        assert_eq!(record["actions"], json!([]));
    }
    let pair = &success["changes"]["J1/deliver"]["outputs"];
    assert_eq!(pair["base"]["attemptId"], *id);
    assert_eq!(pair["commit"]["attemptId"], *id);
    assert_eq!(pair["base"]["value"], "initial");
    assert_eq!(
        pair["commit"]["value"],
        data["state"]["nodes"]["J1/candidate"]["outputs"]["commit"]["value"]
    );
    assert_eq!(wake["event"]["type"], "wake");
    let neighbor = wake["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["nodeId"] == "J2/candidate")
        .unwrap();
    assert_eq!(neighbor["work"]["phase"], "integrate");
    assert_eq!(neighbor["work"]["base"], pair["base"]["value"]);
    assert_eq!(neighbor["work"]["target"], pair["commit"]["value"]);
    assert_ne!(neighbor["work"]["base"], neighbor["work"]["target"]);
}

fn scenarios() {
    use sha2::{Digest, Sha256};
    let hashes = include_str!("specs/SHA256SUMS");
    assert_eq!(hashes.lines().count(), 9);
    for entry in hashes.lines() {
        let (expected, path) = entry.split_once("  ").unwrap();
        let bytes = fs::read(Path::new("tests/specs").join(path)).unwrap();
        let mut actual = String::new();
        for b in Sha256::digest(bytes) {
            use std::fmt::Write;
            write!(actual, "{b:02x}").unwrap();
        }
        assert_eq!(actual, expected, "{path}");
    }

    let dir = Sandbox::new();
    dir.write("autopilot.toml", "this file must never be opened");
    let names = dir.cli(&["get", "simulate"], 0);
    let scenarios = names["data"]["scenarios"].as_array().unwrap();
    invariants(scenarios);
    let page = dir.start(&["simulate", "--help"]).wait(0);
    let listed: Vec<_> = page
        .split_once("Scenarios (--scenario)")
        .unwrap()
        .1
        .split_once("More — ")
        .unwrap()
        .0
        .split_whitespace()
        .collect();
    assert_eq!(json!(listed), names["data"]["scenarios"]);
    assert_eq!(
        names["data"]["help"].as_str().unwrap().trim_end(),
        page.trim_end()
    );
    let mut ran = BTreeSet::new();
    let scenario = |name: &str, seed: u64, code: i32| {
        dir.cli(
            &["simulate", "--scenario", name, "--seed", &seed.to_string()],
            code,
        )
    };

    for item in scenarios {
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
            assert_eq!(trace.as_array().unwrap().len(), 2);
            assert_eq!(trace[1]["event"]["type"], "admit");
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
            assert_eq!(report["data"]["seed"], 42);

            match name {
                "checks" => {
                    assert_eq!(report["data"]["state"]["result"]["status"], "succeeded");
                    assert_eq!(
                        report["data"]["state"]["attempts"],
                        json!({"format":1, "test":1})
                    );
                }
                ADMISSION => admission_report(&report["data"]),
                RETRY => retry_report(&report["data"]),
                RESOURCES => resources_report(&report["data"]),
                CANCEL => cancel_report(&report["data"]),
                TIMEOUT => timeout_report(&report["data"]),
                REVIEW => review_report(&report["data"]),
                REPLACEMENT => replacement_report(&report["data"]),
                DELIVERY => delivery_report(&report["data"]),
                "queue-edits" => {
                    scenario(name, 1, 0);
                }
                "queue-review" => {
                    assert_eq!(scenario(name, u64::MAX, 0)["data"]["seed"], u64::MAX);
                }
                "parallel-join" => {
                    let other = scenario(name, 43, 0);

                    assert_eq!(report, scenario(name, 42, 0));
                    let first = |v: &serde_json::Value| {
                        v["data"]["history"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .find(|r| r["event"]["type"] == "finished")
                            .unwrap()["event"]["attemptId"]
                            .clone()
                    };
                    assert_ne!(first(&other), first(&report));
                }
                "engine-state" | "queue-editions" | "queue-specs" | "documents" => {
                    for seed in 43..=45 {
                        scenario(name, seed, 0);
                    }
                }
                "nested-join" | "nested-failure" | "parallel-failure" => {
                    if name == "nested-failure" {
                        let reason = report["data"]["state"]["nodes"]["A/verify"]["reason"]
                            .as_str()
                            .unwrap();
                        assert!(reason.contains("code 1") && !reason.contains("Some("));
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

    // The public matrix contains the original 43 cases and 12 separately
    // addressable parts of queue. Exercise every listed case above.
    assert!(ran.len() >= 55, "missing scenario coverage");
    println!(
        "Simulation OK ({} scenarios, seeds 0..11, 42..45)",
        ran.len()
    );
}

fn main() {
    requests();
    guide();
    languages();
    schemas();
    examples();
    packages();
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
    let card = ["get", "workflows", "report"];
    let report = dir.cli(&card, 0);
    validate(
        &dir.cli(&["get", "get"], 0)["data"]["resultSchema"],
        &report,
    );
    let local = &report["data"]["nodes"];
    assert_eq!(local.as_object().unwrap().len(), 7);
    assert_eq!(local["left"], "project.collect@1");
    assert_eq!(local["right"], local["left"]);
    assert_eq!(report["data"]["uses"], json!([]));
    let text = dir.start(&card).wait(0);
    for (id, op) in local.as_object().unwrap() {
        assert!(text.lines().any(|line| {
            line.split_whitespace()
                .eq([id.as_str(), op.as_str().unwrap()])
        }));
    }

    let call = local["article"].as_str().unwrap();
    let operation = dir.cli(&["get", "operations", call], 0);
    let workflow = operation["data"]["workflow"].as_str().unwrap();
    let nested = dir.cli(&["get", "workflows", workflow], 0);
    assert_eq!(nested["data"]["uses"], json!([call]));
    assert_eq!(
        nested["data"]["nodes"],
        json!({"write":"project.compose@1"})
    );

    let source = include_str!("../examples/article/workflows/report.toml");
    dir.write(
        "workflows/report.toml",
        &source.replace("after = [\"review\", \"facts\"]", ""),
    );
    for cmd in ["plan", "run", "simulate"] {
        let error = dir.cli(&[cmd, "--workflow", "report"], 2);
        assert_eq!(error["error"]["code"], "invalid_project");
        assert!(
            error["error"]["message"]
                .as_str()
                .unwrap()
                .contains("workflows/report.toml")
        );
    }
    let submission = include_str!("../examples/article/workflows/submission.toml");
    let path = "workflows/submission.toml";
    dir.write(path, &submission.replace("input.left", "input.unknown"));
    let error = dir.cli(&["plan", "--workflow", "report"], 2);
    assert_eq!(
        error["error"]["diagnostic"],
        json!({
            "file":path,"node":"write","field":"inputs.left","kind":"unknown_input",
            "received":"input.unknown","available":["input.left","input.right"]
        })
    );
    dir.write(path, submission);

    let report_path = "workflows/report.toml";
    for (bad, kind, node, field, received, options) in [
        (
            source.replace("left.notes", "absent.notes"),
            "unknown_node",
            "article",
            "inputs.left",
            "absent.notes",
            json!(["left.notes", "right.notes"]),
        ),
        (
            source.replace("article.draft", "article.typo"),
            "unknown_output",
            "review",
            "inputs.subject",
            "article.typo",
            json!(["article.draft"]),
        ),
        (
            source.replace("after = [\"review\"", "after = [\"typo\""),
            "unknown_node",
            "approve",
            "after[0]",
            "typo",
            json!(["article", "export", "facts", "left", "review", "right"]),
        ),
        (
            format!("{source}\nwhen={{from='missing.notes',eq='ok'}}"),
            "unknown_node",
            "export",
            "when.from",
            "missing.notes",
            json!(["left.notes", "right.notes"]),
        ),
        (
            format!("{source}\nwhen={{from='article.missing',eq='ok'}}"),
            "unknown_output",
            "export",
            "when.from",
            "article.missing",
            json!(["article.draft"]),
        ),
    ] {
        dir.write(report_path, &bad);
        let error = dir.cli(&["get", "workflows", "report"], 2);
        assert_eq!(
            error["error"]["diagnostic"],
            json!({
                "file":report_path, "kind":kind, "node":node, "field":field, "received":received, "available":options
            })
        );
    }
    for bad in [
        "left.",
        ".notes",
        "left.no.tes",
        "miss/ing.notes",
        "left.no tes",
    ] {
        dir.write(report_path, &source.replace("left.notes", bad));
        let error = dir.cli(&["get", "workflows"], 2);
        assert!(error["error"].get("diagnostic").is_none(), "{error}");
    }
    dir.write(report_path, source);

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
            "inputs.question = { value = \"Allow this version to be exported?\" }",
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
        project.replace("agent = \"codex\"", "agent = 'codex'\nskill='x'"),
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
    let extended = include_str!("../examples/article/workflows/report-recheck.toml");
    let direct = format!(
        "{}{}",
        graph.split_once("id = \"review\"").unwrap().0,
        extended[extended.find("id = \"review\"").unwrap()..]
            .replace("article.draft", "write.draft")
    );
    let schemas = &schemas["data"]["schemas"];
    let queue = dir.cli(&["add", "--workflow", "report-recheck", "--dry-run"], 0);
    validate(&dir.cli(&["get", "add"], 0)["data"]["resultSchema"], &queue);
    let nested = dir.cli(&["plan", "--workflow", "report-recheck"], 0);
    let simple = test(&direct, 0);
    assert_eq!(
        nested["data"]["nodes"]["approve"]["after"],
        json!(["recheck"])
    );
    assert_eq!(nested["data"]["reviews"]["article/write"]["maxRepairs"], 1);
    for args in [
        &["plan", "--workflow", "report-recheck"][..],
        &["plan", "--workflow", "report-recheck", "--graph"],
    ] {
        let text = dir.start(args).wait(0);
        for marker in [
            "left ∥ right → article",
            "article/write → facts",
            "article/write → review",
            "↩ article/write",
            "maxRepairs = 1",
            "facts ∥ review → recheck",
            "conditional check",
            "when.nonEmpty",
            "a skip without outputs",
            "recheck → approve",
            "the owner approves a version",
            "approve → export",
        ] {
            assert!(text.contains(marker), "{marker} in {text}");
        }
    }
    for args in [&plan[..], &["plan", "--workflow", "article", "--graph"][..]] {
        let text = dir.start(args).wait(0);
        for marker in [
            "conditional check",
            "required check",
            "when.nonEmpty",
            "rejections [facts, review]",
        ] {
            assert!(text.contains(marker), "{text}");
        }
    }
    for (plan, prefix, author) in [
        (&simple["data"], "", "write"),
        (&nested["data"], "", "article/write"),
        (&queue["data"]["plan"], "J1/", "J1/article/write"),
    ] {
        validate(&schemas["plan"], plan);
        assert!(plan["execution"].get("retry").is_none());
        let first = &plan["nodes"][author];
        assert_eq!(first["check"], false);
        assert_eq!(first["resources"], json!([]));
        assert_eq!(first["exports"], json!({}));
        assert!(first.get("when").is_none());
        if author == "write" {
            assert!(first.get("parent").is_none());
        } else {
            assert_eq!(plan["nodes"][author]["parent"], format!("{prefix}article"));
        }
        let check = &plan["nodes"][format!("{prefix}recheck")];
        assert_eq!(
            check["inputs"]["issues"],
            json!({"rejections":[format!("{prefix}facts"),format!("{prefix}review")]})
        );
        assert_eq!(
            check["inputs"]["subject"]["from"],
            format!("{author}.draft")
        );
        assert_eq!(check["when"], json!({"nonEmpty":"issues"}));
        assert_eq!(
            plan["reviews"][author]["groups"][1][format!("{prefix}recheck")],
            "draft"
        );
    }
    let workflow = jsonschema::validator_for(&schemas["workflow"]).unwrap();
    let valid = |s: &str| workflow.is_valid(&json!(toml::from_str::<toml::Value>(s).unwrap()));
    assert!(valid(&direct));
    for bad in [
        direct.replace("[\"review\", \"facts\"]", "[]"),
        direct.replace("[\"review\", \"facts\"]", "['facts','facts']"),
        direct.replace("{ rejections", "{ value=[], rejections"),
        direct.replace("{ rejections", "{ from='review.accepted', rejections"),
        direct.replace("{ nonEmpty", "{ from='review.accepted', nonEmpty"),
        direct.replace("{ nonEmpty", "{ eq=true, nonEmpty"),
        direct.replace("outputs = {}", "outputs.x = {rejections=['facts']}"),
    ] {
        assert!(!valid(&bad), "{bad}");
        test(&bad, 2);
    }
    for bad in [
        direct.replace("\"review\", \"facts\"", "'absent'"),
        direct.replace("\"review\", \"facts\"", "'write'"),
        direct.replace("\"review\", \"facts\"", "'recheck'"),
        direct.replace("\"review\", \"facts\"", "'article/review'"),
        direct.replace("id = \"facts\"", "id='facts'\nafter=['recheck']"),
        direct.replace("nonEmpty = \"issues\"", "nonEmpty='subject'"),
        direct
            .replace("when = { nonEmpty = \"issues\" }", "")
            .replace(
                "check = true\ninputs.subject",
                "check = false\ninputs.subject",
            ),
        direct.replace(
            "inputs.issues = { rejections = [\"review\", \"facts\"] }",
            "inputs.issues={value=[]}",
        ),
        direct.replace("after = [\"recheck\"]", "after=['review','facts']"),
        direct.replace("id = \"export\"", "id='export'\nwhen={nonEmpty='document'}"),
    ] {
        let error = test(&bad, 2);
        assert!(
            error["error"]["message"]
                .as_str()
                .unwrap()
                .contains("article.toml"),
            "{error}"
        );
    }
    let error = test(
        &direct.replace(r#""review", "facts""#, "'review','unknown'"),
        2,
    );
    assert_eq!(
        error["error"]["diagnostic"],
        json!({
            "file":"workflows/article.toml","node":"recheck","field":"inputs.issues.rejections[1]",
            "kind":"unknown_node","received":"unknown","available":["facts","review"]
        })
    );
    let error = test(&direct.replace("write.draft", "write.other"), 2);
    assert_eq!(
        error["error"]["diagnostic"]["available"],
        json!(["write.draft", "write.summary"])
    );
    let wrong_port = direct.replace("id = \"recheck\"\nuses = \"project.recheck@1\"\ncheck = true\ninputs.subject = { from = \"write.draft\" }",
        "id='recheck'\nuses='project.recheck@1'\ncheck=true\ninputs.subject={from='write.summary'}");
    let error = test(&wrong_port, 2);
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("recheck.inputs.issues.rejections"),
        "{error}"
    );
    let branch = extended.replace("id = \"review\"", "id='second'\nuses='project.submission@1'\ninputs.left={from='left.notes'}\ninputs.right={from='right.notes'}\n[[nodes]]\nid='review'")
        .replacen("article.draft","second.draft",1);
    let error = test(&branch, 2);
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("recheck.inputs.issues.rejections"),
        "{error}"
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

    let wrong_type = project.replace(
        "inputs.issues = { type = \"array\" }",
        "inputs.issues={type='string'}",
    );
    dir.write("autopilot.toml", &wrong_type);
    test(&direct, 2);
    let bad_source = format!(
        "{project}\n[sources.files]\nadapter='files'\ndirectory='files'\nworkflow='article'\ninputs.issues={{rejections=['facts']}}"
    );
    dir.write("autopilot.toml", &bad_source);
    assert!(
        !jsonschema::validator_for(&schemas["project"])
            .unwrap()
            .is_valid(&json!(toml::from_str::<toml::Value>(&bad_source).unwrap()))
    );
    test(&direct, 2);
    dir.write("autopilot.toml", project);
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
    let dir = Sandbox::new();
    dir.copy("examples/development");
    let project = development_project();
    dir.write("autopilot.toml", &project);
    let heavy = "workflows/implement-heavy.toml";
    let workflow = fs::read_to_string(dir.root.path().join(heavy))
        .unwrap()
        .replace("id = \"impl\"", "id = \"impl\"\neffort='high'")
        .replace("id = \"candidate\"", "id = \"candidate\"\nmodel='custom'");
    dir.write(heavy, &workflow);
    fs::create_dir(dir.root.path().join("no-tools")).unwrap();
    dir.write(
        "no-tools/git",
        r##"#!/usr/bin/perl
use Cwd qw(getcwd);
my $args=join(' ',@ARGV);
if($args=~/--show-toplevel/){print getcwd()}
elsif($args=~/--git-common-dir/){print getcwd()}
elsif($args=~/symbolic-ref.*refs\/autopilot/){exit 1}
elsif($args=~/rev-parse --verify|show-ref --verify|cat-file -e/){print "a"x40}
elsif($args=~/symbolic-ref/){
    open my $f,'<','branch' or die;
    my $b=<$f>;
    exit 1 if $b eq "detached";
    print "refs/heads/$b";
}elsif($args=~/ls-tree/){
    print "100644 blob 099\tspec/actual/099-\xff.md\0";
    for my $i (1..4){print "100644 blob 00$i\tspec/actual/00$i-task$i.md\0";}
}elsif($args=~/ls-files --stage/){
    print "100644 099 0\tspec/actual/099-\xff.md\0";
    for my $i (1..4){print "100644 00$i 0\tspec/actual/00$i-task$i.md\0";}
}elsif($args=~/cat-file --batch/){
    while (<STDIN>) {
        chomp;
        my $text = "+++\nformat=1\ndepends=[]\nownerCriteria=[]\n+++\n# $_. task\n";
        print "$_ blob ",length($text),"\n",$text,"\n";
    }
}
elsif($args=~/ version$/){print "git version ",(-f "old-git" ? "2.35.9" : "2.36.0"),"\n"}
elsif($args!~/diff|ls-files/){die $args}
"##,
    );
    fs::set_permissions(
        dir.root.path().join("no-tools/git"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    fs::create_dir_all(dir.root.path().join("spec/actual")).unwrap();
    for i in 1..=4 {
        dir.write(
            &format!("spec/actual/00{i}-task{i}.md"),
            &format!("+++\nformat=1\ndepends=[]\nownerCriteria=[]\n+++\n# 00{i}. task\n"),
        );
    }
    dir.write(".git", "virtual checkout");
    dir.write("branch", "main");
    dir.write("autopilot.toml", &format!("{project}\n[operations.'reuse@1']\nkind='external'\nargv=['./read']\nreuse=true\ninputs.x={{type='string'}}\noutputs.y={{type='string'}}"));
    dir.write(
        "workflows/reuse.toml",
        "version=1\n[[nodes]]\nid='file'\nuses='reuse@1'\ninputs.x={value='abc'}",
    );
    let refusal = dir.cli(&["add", "--workflow", "reuse", "--dry-run"], 2);
    let reason = refusal["error"]["message"].as_str().unwrap();
    assert!(
        reason.contains("reuse@1") && reason.contains("J1/file"),
        "{reason}"
    );
    fs::remove_file(dir.root.path().join("workflows/reuse.toml")).unwrap();
    dir.write("autopilot.toml", &project);
    dir.write(
        "workflows/fix.toml",
        r#"version = 1
inputs = ["prompt"]
[[nodes]]
id = "impl"
uses = "prompt.author@1"
inputs.prompt = { from = "input.prompt" }
[[nodes]]
id = "snapshot"
uses = "git.snapshot@1"
after = ["impl"]
[[nodes]]
id = "verify"
uses = "git.verify@1"
inputs.subject = { from = "snapshot.tree" }
[[nodes]]
id = "deliver"
uses = "git.deliver@1"
inputs.candidate = { from = "verify.commit" }
"#,
    );
    // The same virtual checkout also covers the optional Resolve phase.
    let opencode = project
        .replace("executor = \"codex\"", "executor = \"opencode2\"")
        .replace("model='resolver'\n", "");
    dir.write("autopilot.toml", &opencode);
    dir.write(heavy, &workflow.replace("model='custom'", ""));
    let card = dir.cli(&["get", "operations", "spec.author@1"], 0);
    assert_eq!(card["data"]["executor"], "opencode2");
    let add = ["add", "001", "--workflow", "implement-heavy", "--dry-run"];
    // An older Git would stop a run halfway, after the work of the author.
    dir.write("old-git", "");
    let old = dir.cli(&["queue"], 1);
    assert_eq!(old["error"]["code"], "missing_tool");
    assert!(old["error"]["message"].as_str().unwrap().contains("2.35.9"));
    fs::remove_file(dir.root.path().join("old-git")).unwrap();
    let queue = dir.cli(&["queue"], 0);
    let retry = project.replace(
        "[execution]",
        "[execution]\nretry={limit=2,delay='30s',on=['transient','unstarted']}",
    );
    let graph = workflow
        .replace("id = \"impl\"", "id = \"impl\"\nretry={limit=0}")
        .replace(
            "id = \"performance\"",
            "id = \"performance\"\nretry={limit=3,delay='10s',on=['invalidResponse','transient']}",
        );
    dir.write("autopilot.toml", &retry);
    dir.write(heavy, &graph);
    let preview = dir.cli(&add, 0);
    let plan = &preview["data"]["plan"];
    let nodes = &plan["nodes"];
    let inherited = json!({"limit":2,"delayMs":30000,"on":["unstarted"]});
    assert_eq!(
        plan["execution"]["retry"]["on"],
        json!(["unstarted", "transient"])
    );
    assert_eq!(nodes["J1/architecture"]["retry"], inherited);
    assert_eq!(
        nodes["J1/performance"]["retry"],
        json!({"limit":3,"delayMs":10000,"on":["transient","invalidResponse"]})
    );
    assert_eq!(nodes["J1/impl"]["retry"], json!({"limit":0}));
    for id in ["J1/verify", "J1/candidate", "J1/performance"] {
        assert_eq!(nodes[id]["serviceRetry"]["retry"], inherited);
    }
    assert!(nodes["J1/candidate"].get("retry").is_none());
    assert!(
        nodes["J1/candidate"]["serviceRetry"]["phases"]
            .to_string()
            .to_lowercase()
            .contains("resolve")
    );
    let text = dir.start(&add).wait(0);
    assert!(
        text.contains("invalidResponse")
            && text.contains("Resolve")
            && text.contains("external effects"),
        "{text}"
    );
    assert_eq!(dir.cli(&["queue"], 0), queue);
    dir.write(
        heavy,
        &graph.replace("id = \"candidate\"", "id = \"candidate\"\nretry={limit=0}"),
    );
    assert!(
        dir.cli(&add, 2)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("candidate.retry")
    );
    dir.write(
        "autopilot.toml",
        &opencode.replace("--resolve", "--server=url"),
    );
    dir.write(heavy, &workflow);
    let invalid = dir.cli(&add, 2);
    assert_eq!(invalid["error"]["code"], "invalid_project");
    assert_eq!(
        invalid["error"],
        dir.cli(
            &["plan", "--workflow", "report", "--input", "topic=text"],
            2
        )["error"]
    );
    let message = invalid["error"]["message"].as_str().unwrap();
    for part in ["autopilot.toml", "agents.resolver", "args[0]"] {
        assert!(message.contains(part), "{message}");
    }
    dir.write("autopilot.toml", &opencode);
    dir.write(heavy, &workflow.replace("model='custom'", ""));
    assert_eq!(dir.cli(&["queue"], 0), queue);
    let refusal = dir.cli(&add, 2);
    assert_eq!(refusal["error"]["code"], "invalid_project");
    let message = refusal["error"]["message"].as_str().unwrap();
    for part in [
        "implement-heavy.toml",
        "J1/candidate",
        "opencode2",
        "project.resolve@1",
        "model",
        "effort",
    ] {
        assert!(message.contains(part), "{message}");
    }
    let checks = workflow.replace("id = \"audit\"", r#"id="first"
uses="project.arch-review@1"
check=true
inputs.subject={from="candidate.commit"}

[[nodes]]
id="audit""#)
        .replace("inputs.commit = { from = \"candidate.commit\" }",
            "inputs.subject={from='candidate.commit'}\ninputs.issues={rejections=['first']}\ncheck=true");
    let audit = project.replacen(
        "inputs.commit = { type = \"string\" }",
        "inputs.subject={type='string'}\ninputs.issues={type='array'}\noutputs.accepted={type='boolean'}",
        1,
    );
    dir.write("autopilot.toml", &audit);
    dir.write(heavy, &checks);
    dir.cli(&add, 0);
    dir.write(
        heavy,
        &checks.replace("id=\"audit\"", "id='audit'\nwhen={nonEmpty='issues'}"),
    );
    let error = dir.cli(&add, 2);
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("J1/audit.when"),
        "{error}"
    );
    dir.write("autopilot.toml", &opencode);
    dir.write(heavy, &workflow);
    let preview = dir.cli(&add, 0);
    let checked = &preview["data"]["plan"];
    assert_eq!(
        checked["definitions"]["spec.author@1"]["executor"],
        "opencode2"
    );
    settings(
        &checked["nodes"]["J1/candidate"],
        Some("custom"),
        Some("deep"),
    );
    assert_eq!(
        checked["definitions"]["project.resolve@1"]["args"],
        json!(["--resolve"])
    );
    assert_eq!(
        checked["nodes"]["J1/candidate"]["args"],
        json!(["--resolve"])
    );
    assert_eq!(checked["nodes"]["J1/impl"]["args"], json!(["--writer"]));
    dir.write(
        "autopilot.toml",
        &opencode
            .replace("['--resolve']", "[]")
            .replace("['--writer']", "[]"),
    );
    assert!(
        !dir.start(&add)
            .wait(0)
            .contains("widen the agent's permissions")
    );
    dir.write("autopilot.toml", &project);
    let listing = dir.cli(&["available"], 0);
    validate(
        &dir.cli(&["get", "available"], 0)["data"]["resultSchema"],
        &listing,
    );
    let choices = dir.start(&["available"]).wait(0);
    assert!(
        choices.contains("Available 4 · assigned 0 · obstacles or changes 1")
            && choices.contains("refs/heads/main")
            && choices.contains("UTF-8")
            && choices
                .lines()
                .any(|l| l.starts_with("099") && l.contains("Obstacle"))
            && !choices.contains("# 001"),
        "{choices}"
    );
    let items = listing["data"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 5);
    assert_eq!(items[4]["key"], "099");
    assert!(items[4]["problem"].as_str().unwrap().contains("UTF-8"));
    let error = dir.cli(&["add", "--workflow", "missing", "--dry-run"], 2);
    assert_eq!(error["error"]["code"], "invalid_request");
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("get workflows")
    );
    for command in ["simulate", "run"] {
        let error = dir.cli(&[command], 2);
        assert_eq!(error["error"]["code"], "invalid_request");
        assert!(
            error["error"]["message"]
                .as_str()
                .unwrap()
                .contains("empty queue")
        );
    }
    let text = dir.start(&["add", "--all", "--dry-run"]).wait(0);
    for part in [
        "refs/heads/main",
        "0 → 4",
        "widen the agent's permissions",
        "J1",
        "001",
        "task",
        "not written",
        "--json",
    ] {
        assert!(text.contains(part), "{text}");
    }
    assert!(!text.contains("# 001") && !text.contains('{'));
    let develop = [
        "add",
        "--workflow",
        "develop",
        "--input",
        "prompt=test",
        "--dry-run",
    ];
    let preview = dir.cli(&develop, 0);
    let author = &preview["data"]["plan"]["nodes"]["J1/impl"];
    assert_eq!(author["uses"], "prompt.author@1");
    settings(author, Some("writer"), Some("medium"));
    assert_eq!(author["args"], json!(["--writer"]));
    let preview = dir.cli(&["add", "--all", "--dry-run"], 0);
    validate(
        &dir.cli(&["get", "add"], 0)["data"]["resultSchema"],
        &preview,
    );
    assert!(!dir.home.path().join(".local").exists());
    let added = dir.cli(&["add", "--all"], 0);
    let id = added["runId"].as_str().unwrap();
    let before = dir.cli(&["queue"], 0);
    let choices = dir.start(&["available"]).wait(0);
    assert!(
        choices.contains("Available 0 · assigned 4 · obstacles or changes 1")
            && choices
                .lines()
                .any(|l| l.starts_with("001") && l.contains("J1") && l.contains("implement")),
        "{choices}"
    );
    let same = dir.start(&["add", "001"]).wait(0);
    assert!(
        same.contains("No changes")
            && same.contains("ap plan")
            && same.contains("J1 · specs/001")
            && same.contains("ap run")
            && !same.contains("may dispatch")
    );
    let replacement = dir
        .start(&[
            "add",
            "001",
            "--replace",
            "--workflow",
            "implement-heavy",
            "--dry-run",
        ])
        .wait(0);
    assert!(
        replacement
            .lines()
            .any(|line| line.starts_with("Replacement")
                && line.contains("J1")
                && line.contains("0 → 1"))
            && replacement.contains("implement → implement-heavy"),
        "{replacement}"
    );
    assert!(replacement.contains("widen the agent's permissions"));
    let (_, refusal) = dir
        .start(&["add", "001", "--replace", "--after", "J1"])
        .streams(2);
    assert!(refusal.contains("rejected"));
    let report = dir
        .start(&[
            "add",
            "--workflow",
            "report",
            "--input",
            "topic=x",
            "--after",
            "J1",
            "--dry-run",
        ])
        .wait(0);
    assert!(
        report.contains("After")
            && report
                .lines()
                .any(|line| line.contains("manual") && line.ends_with("J1")),
        "{report}"
    );
    assert!(
        report.contains("one commit at a time, ready jobs by priority  ·  J1, J2, J3, J4")
            && report.contains("Audit barrier M1-1  ·  audit after J1, J2, J3, J4"),
        "{report}"
    );
    assert!(!report.contains("widen the agent's permissions"));

    // The same job without an integration stays out of the series and of the
    // group before an audit. Every view tells the way of delivery.
    let apart = [
        "add",
        "--workflow",
        "fix",
        "--input",
        "prompt=x",
        "--dry-run",
    ];
    let text = dir.start(&apart).wait(0);
    assert!(
        text.contains("one commit at a time, ready jobs by priority  ·  J1, J2, J3, J4")
            && text.contains("without waiting for the series  ·  J5")
            && text.contains("Audit barrier M1-1  ·  audit after J1, J2, J3, J4"),
        "{text}"
    );
    let separate = dir.cli(&apart, 0)["data"]["plan"].take();
    let chain = &separate["queue"]["chains"]["J5"];
    assert!(chain.get("candidate").is_none() && chain["deliver"] == "J5/deliver");
    assert_eq!(separate["nodes"]["J5/@base"]["needs"], json!([]));
    assert_eq!(dir.cli(&["queue"], 0), before);
    let err = dir.cli(&["add", "001", "--workflow", "missing"], 2);
    assert_eq!(err["error"]["code"], "invalid_request");
    assert_eq!(dir.cli(&["queue"], 0), before);
    let status = dir.cli(&["status"], 0);
    assert_eq!(
        status["data"]["build"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(dir.cli(&["get", "status"], 0)["data"]["storageVersion"], 8);
    assert_eq!(status["data"]["storageVersion"], 8);
    let cursor = status["data"]["cursor"].to_string();
    assert_eq!(dir.cli(&["watch"], 0)["data"], status["data"]);
    validate(
        &dir.cli(&["get", "queue"], 0)["data"]["resultSchema"],
        &before,
    );
    // The status of a run is read from any directory, so only the queue is
    // compared with the project around it.
    let own = ["nextRead", "sources", "definitionsChanged"];
    for (field, value) in before["data"].as_object().unwrap() {
        if !own.contains(&field.as_str()) {
            assert_eq!(*value, status["data"][field]);
        }
    }
    assert_eq!(before["data"]["sources"], json!(["specs"]));
    assert_eq!(before["data"]["definitionsChanged"], false);
    assert_eq!(
        before["data"]["nextRead"],
        json!(["status", "--run", id, "--json"])
    );
    let text = dir.start(&["status"]).wait(0);
    assert!(text.contains("○ Waiting") && text.contains("J4"));
    assert!(text.contains(concat!("v", env!("CARGO_PKG_VERSION"))));
    assert_eq!(dir.start(&["watch"]).wait(0), text);
    let queue = dir.start(&["queue"]).wait(0);
    assert!(queue.contains("J4") && queue.contains("Priority") && !queue.contains("Waiting"));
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
    let nodes = &plan["data"]["nodes"];
    assert_eq!(nodes["J1/impl"]["uses"], "spec.author@1");
    settings(&nodes["J1/impl"], Some("writer"), Some("medium"));
    settings(&nodes["J1/candidate"], Some("resolver"), Some("deep"));
    assert!(
        plan["data"]["queue"]["routes"]["J1/candidate"]
            .as_array()
            .unwrap()
            .contains(&json!("recheck"))
    );
    assert_eq!(plan["data"]["version"], 3);
    assert!(plan["data"]["queue"]["order"].is_null());
    assert_eq!(status["data"]["order"], json!([]));
    assert_eq!(
        plan["data"]["queue"]["audits"]["M1-1"]["group"],
        json!(["J1", "J2", "J3", "J4"])
    );
    assert_eq!(dir.cli(&["simulate"], 3)["data"]["plan"], plan["data"]);
    for args in [&["plan"][..], &["plan", "--graph"]] {
        let view = dir.start(args).wait(0);
        for fact in [
            "M1-1/audit",
            "Audit barrier M1-1",
            "priority 4",
            "one commit at a time, ready jobs by priority  ·  J1, J2, J3, J4",
            "npm ci",
            "vp run verify",
            "Verify a clean copy of the author commit",
            "Verify again only if a merge or a fix made a new commit",
            "Acceptance into the run result",
        ] {
            assert!(view.contains(fact), "{fact}");
        }
        assert!(view.find("J4/deliver  local").unwrap() < view.find("M1-1/audit  codex").unwrap());
        assert!(!view.contains("instruction") && !view.contains("## Acceptance"));
    }
    assert!(
        dir.cli(
            &["plan", "--workflow", "report", "--input", "topic=text"],
            0
        )["data"]["queue"]
            .is_null()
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
    // Even the first assignment freezes the milestone definitions.
    dir.write("branch", "milestones");
    let file = "workflows/audit.toml";
    let original = fs::read_to_string(dir.root.path().join(file)).unwrap();
    let independent = fs::read_to_string(dir.root.path().join("workflows/fix.toml"))
        .unwrap()
        .replace("prompt", "head")
        .replace("head.author", "prompt.author")
        .replace("inputs.head", "inputs.prompt");
    let valid = include_str!("../src/development/develop.toml")
        .replace("inputs = [\"prompt\"]", "")
        .replace("from = \"input.prompt\"", "value = \"report\"");
    let writers = valid.replace(
        "after = [\"impl\"]",
        "after = ['impl','other']\n[[nodes]]\nid='other'\nuses='prompt.author@1'\ninputs.prompt={value='second'}",
    );
    let empty = dir.cli(&["queue"], 0);
    for (body, cause) in [
        (independent, "git.candidate"),
        (original.replace("head", "extra"), "extra"),
        (writers, "unordered writers"),
    ] {
        dir.write(file, &body);
        for args in [&["add", "001", "--dry-run"][..], &["add", "001"]] {
            let error = dir.cli(args, 2);
            let why = error["error"]["message"].as_str().unwrap();
            assert!(why.contains("audit") && why.contains(cause), "{why}");
            assert_eq!(dir.cli(&["queue"], 0), empty);
        }
    }
    dir.write(file, &valid);
    let help = dir.cli(&["get", "workflows", "audit"], 0);
    assert_eq!(help["data"]["example"], "autopilot plan");
    assert_eq!(help["data"]["direct"], false);
    dir.cli(&["add", "001", "002", "003"], 0);
    let partial = dir.cli(&["plan"], 0);
    assert_eq!(partial["data"]["queue"]["audits"], json!({}));
    assert!(partial["data"]["nodes"].get("M1-1").is_none());
    let full = dir.cli(&["add", "004", "--dry-run"], 0);
    assert_eq!(
        full["data"]["plan"]["queue"]["chains"]["M1-1"]["candidate"],
        "M1-1/candidate"
    );
    dir.write(file, &original);

    dir.write("branch", "priority");
    dir.cli(&["add", "001", "002", "--workflow", "implement-heavy"], 0);
    dir.cli(&["move", "J2", "--first"], 0);
    let priority = dir.cli(&["plan"], 0);
    let nodes = &priority["data"]["nodes"];
    settings(&nodes["J1/impl"], Some("writer"), Some("high"));
    for id in ["J1/architecture", "J1/performance", "J1/audit"] {
        settings(&nodes[id], None, None);
    }
    assert_eq!(nodes["J1/candidate"]["uses"], "git.candidate@1");
    settings(&nodes["J1/candidate"], Some("custom"), Some("deep"));
    settings(
        &priority["data"]["definitions"]["project.resolve@1"],
        Some("resolver"),
        Some("deep"),
    );
    for args in [&["plan"][..], &["plan", "--graph"]] {
        let text = dir.start(args).wait(0);
        let line = text
            .lines()
            .find(|l| l.contains("J1/candidate  local"))
            .unwrap();
        assert!(
            line.contains("a possible integration fix")
                && line.contains("codex")
                && line.contains("model = custom")
                && line.contains("effort = deep")
                && line.contains(r#"args = ["--resolve"]"#),
            "{line}"
        );
        assert!(!text.contains("model = resolver"));
    }
    let graph = dir.start(&["plan", "--graph"]).wait(0);
    assert!(graph.find("J2/deliver  local").unwrap() < graph.find("J1  workflow").unwrap());
    dir.write("branch", "detached");
    dir.cli(&["add", "001"], 2);
    for command in ["status", "pause", "resume", "stop", "cancel"] {
        let err = dir.cli(&[command], 2);
        assert!(err["error"]["message"].as_str().unwrap().contains("--run"));
    }
    assert_eq!(dir.cli(&["status", "--run", id], 0), status);
    dir.write("branch", "main");
    dir.write(
        "autopilot.toml",
        &project
            .replace("'writer'", "'changed'")
            .replace("'medium'", "'low'"),
    );
    dir.write(heavy, &workflow.replace("'high'", "'low'"));
    assert_eq!(dir.cli(&["plan"], 0), plan);
    let extra = dir.cli(&develop, 0);
    settings(
        &extra["data"]["plan"]["nodes"]["J5/impl"],
        Some("writer"),
        Some("medium"),
    );
    let replaced = dir.cli(
        &[
            "add",
            "001",
            "--replace",
            "--workflow",
            "implement-heavy",
            "--dry-run",
        ],
        0,
    );
    let nodes = &replaced["data"]["plan"]["nodes"];
    settings(&nodes["J1/impl"], Some("writer"), Some("high"));
    settings(&nodes["J2/impl"], Some("writer"), Some("medium"));
    let path = dir.root.path().join("workflows/report.toml");
    let source = fs::read_to_string(&path).unwrap();
    dir.write("workflows/report.toml", &format!("{source}\n# changed"));
    assert_eq!(dir.cli(&["plan"], 0), plan);
    fs::remove_file(&path).unwrap();
    assert_eq!(dir.cli(&["plan"], 0), plan);
    let frozen = dir.cli(
        &[
            "add",
            "--workflow",
            "report",
            "--input",
            "topic=ok",
            "--dry-run",
        ],
        0,
    );
    assert_eq!(frozen["data"]["plan"]["inputs"]["J5/topic"], "ok");
    dir.write("workflows/report.toml", &source);
    assert_eq!(dir.cli(&["plan"], 0), plan);
}

fn reuse(dir: &Sandbox, config: &str) {
    let args = ["--workflow", "send", "--input", "document=inbox/sample.txt"];
    let plan = [&["plan"][..], &args].concat();
    let entry = dir.cli(&["get", "operations", "prepare@1"], 0);
    assert_eq!(entry["data"]["reuse"], true);
    let schemas = dir.cli(&["get", "plan"], 0);
    validate(
        &schemas["data"]["schemas"]["project"],
        &toml::from_str(config).unwrap(),
    );
    let file = dir.root.path().join("bin/prepare");
    dir.cli(&plan, 2);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink(&file, dir.root.path().join("link")).unwrap();
    std::os::unix::fs::symlink("bin", dir.root.path().join("linked")).unwrap();
    for program in [
        "prepare",
        "../prepare",
        "bin/../bin/prepare",
        "/usr/bin/perl",
        "./link",
        "linked/prepare",
    ] {
        dir.write("autopilot.toml", &config.replace("./bin/prepare", program));
        assert_eq!(dir.cli(&plan, 2)["error"]["code"], "invalid_project");
    }
    for bad in [
        config.replace("reuse = true", "reuse = 1"),
        config.replace(
            "inputs.document = { type = \"string\", format = \"artifact\" }",
            "",
        ),
        config.replace(
            "outputs.ready = { type = \"string\", format = \"artifact\" }",
            "",
        ),
    ] {
        dir.write("autopilot.toml", &bad);
        dir.cli(&["get", "operations"], 2);
    }
    for kind in ["command", "approval", "agent", "workflow"] {
        let extra = match kind {
            "command" => "argv=['tool']",
            "agent" => "agent='codex'\ninstruction='Read'",
            "workflow" => "workflow='send'",
            _ => "",
        };
        dir.write(
            "autopilot.toml",
            &format!("{config}\n[agents.codex]\nexecutor='codex'\n[operations.'other@1']\nkind='{kind}'\n{extra}\nreuse=true"),
        );
        let error = dir.cli(&plan, 2);
        assert!(
            error["error"]["message"]
                .as_str()
                .unwrap()
                .contains("reuse"),
            "{error}"
        );
    }
    dir.write("autopilot.toml", config);
    let graph = include_str!("../examples/documents/workflows/send.toml");
    dir.write(
        "workflows/send.toml",
        &graph.replace("id = \"prepare\"", "id = \"prepare\"\ncheck = true"),
    );
    let refusal = dir.cli(&plan, 2);
    assert!(
        refusal["error"]["message"]
            .as_str()
            .unwrap()
            .contains("prepare@1")
    );
    dir.write("workflows/send.toml", graph);
    let direct = dir.cli(&plan, 0);
    validate(&schemas["data"]["resultSchema"], &direct);
    let definition = &direct["data"]["definitions"]["prepare@1"];
    assert_eq!(definition["reuse"], true);
    assert_eq!(definition["programSha256"].as_str().unwrap().len(), 64);
    assert!(
        direct["data"]["definitions"]["send@1"]
            .get("reuse")
            .is_none()
    );
    for mode in [vec!["plan"], vec!["plan", "--graph"]] {
        let text = dir.start(&[&mode[..], &args].concat()).wait(0);
        assert!(
            text.contains("reuse = true")
                && text.contains(definition["programSha256"].as_str().unwrap())
        );
    }
    let add = dir.cli(&[&["add", "--dry-run"][..], &args].concat(), 0);
    assert_eq!(&add["data"]["plan"]["definitions"]["prepare@1"], definition);

    let answers = json!({"format":1,"nodes":{
        "prepare":[{"response":{"status":"completed","message":"ok","outputs":{"ready":"ready.txt"}}}],
        "send":[{"response":{"status":"completed","message":"sent"}}]
    }});
    dir.write("answers.json", &answers.to_string());
    let result = dir.cli(
        &[&["simulate", "--answers", "answers.json"][..], &args].concat(),
        0,
    );
    validate(
        &dir.cli(&["get", "simulate"], 0)["data"]["resultSchema"],
        &result,
    );
    let history = result["data"]["history"].as_array().unwrap();
    let event = history
        .iter()
        .map(|r| &r["event"])
        .find(|e| e["type"] == "finished")
        .unwrap();
    assert_eq!(
        event["diagnostics"]["reuse"],
        json!({"reason":"unconfirmed"})
    );
    assert!(event["diagnostics"].get("programStart").is_none());
    assert!(
        history
            .iter()
            .any(|r| r["event"]["type"] == "admit" && r["event"]["attemptId"] == "1:send:1")
    );
    assert!(!dir.root.path().join("outbox").exists());

    dir.write(
        "autopilot.toml",
        &config.replace("reuse = true", "reuse = false"),
    );
    fs::set_permissions(file, fs::Permissions::from_mode(0o644)).unwrap();
    let off = dir.cli(&plan, 0);
    let definition = &off["data"]["definitions"]["prepare@1"];
    assert!(definition.get("reuse").is_none() && definition.get("programSha256").is_none());
    dir.write("autopilot.toml", config);
}

fn sha256_hex(bytes: &[u8]) -> String {
    let out = std::process::Command::new("/usr/bin/perl")
        .args([
            "-MDigest::SHA=sha256_hex",
            "-e",
            "local $/; print sha256_hex(<STDIN>)",
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            use std::io::Write as _;
            child.stdin.take().unwrap().write_all(bytes)?;
            child.wait_with_output()
        })
        .unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn package_digest(files: &[(&str, &str, bool)]) -> String {
    let mut sorted: Vec<_> = files.to_vec();
    sorted.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let mut payload = Vec::new();
    for (path, content, exec) in sorted {
        payload.extend_from_slice(if exec { b"100755 " } else { b"100644 " });
        payload.extend_from_slice(path.as_bytes());
        payload.push(0);
        let hex = sha256_hex(content.as_bytes());
        for i in (0..64).step_by(2) {
            payload.push(u8::from_str_radix(&hex[i..i + 2], 16).unwrap());
        }
    }
    sha256_hex(&payload)
}

fn write_package(dir: &Sandbox, name: &str, files: &[(&str, &str, bool)]) -> String {
    for &(rel, content, exec) in files {
        let full = format!("autopilot.vendor/{name}/{rel}");
        let path = dir.root.path().join(&full);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        dir.write(&full, content);
        let mode = if exec { 0o755 } else { 0o644 };
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    }
    package_digest(files)
}

fn packages() {
    let dir = Sandbox::new();
    let alpha_url = "https://git.example.org/team/alpha.git";
    let beta_url = "file:///srv/git/beta";
    let commit_a = "1111111111111111111111111111111111111111";
    let commit_b = "2222222222222222222222222222222222222222";

    let alpha_toml = r#"version = 2
[execution]
maxParallel = 99
[resources]
hidden = 4
[sources.secret]
adapter = "files"
directory = "inbox"
workflow = "run"
inputs.text = { from = "text" }
[operations."scan@1"]
kind = "external"
reuse = true
description = "Scan in alpha"
argv = ["./bin/tool"]
inputs.text = { type = "string" }
outputs.out = { type = "string" }
[operations."sub@1"]
kind = "workflow"
workflow = "sub"
"#;
    let alpha_sub = r#"version = 1
inputs = ["text"]
[[nodes]]
id = "inner"
uses = "scan@1"
inputs.text = { from = "input.text" }
[outputs]
out = { from = "inner.out" }
"#;
    let alpha_run = r#"version = 1
description = "Alpha ready workflow"
inputs = ["text"]
[[nodes]]
id = "call"
uses = "sub@1"
inputs.text = { from = "input.text" }
[outputs]
out = { from = "call.out" }
"#;
    let beta_toml = r#"version = 2
[operations."scan@1"]
kind = "external"
description = "Scan in beta"
argv = ["./bin/tool"]
inputs.text = { type = "string" }
outputs.out = { type = "string" }
"#;
    let beta_run = r#"version = 1
inputs = ["text"]
[[nodes]]
id = "only"
uses = "scan@1"
inputs.text = { from = "input.text" }
[outputs]
out = { from = "only.out" }
"#;
    let tool = "#!/bin/sh\necho '{\"status\":\"failed\",\"message\":\"must not run\"}'\nexit 1\n";

    let alpha_sha = write_package(
        &dir,
        "alpha",
        &[
            ("autopilot.toml", alpha_toml, false),
            ("bin/tool", tool, true),
            ("workflows/sub.toml", alpha_sub, false),
            ("workflows/run.toml", alpha_run, false),
        ],
    );
    let beta_sha = write_package(
        &dir,
        "beta",
        &[
            ("autopilot.toml", beta_toml, false),
            ("bin/tool", tool, true),
            ("workflows/run.toml", beta_run, false),
        ],
    );

    let consumer_toml = format!(
        r#"version = 2
[packages]
alpha = {{ git = "{alpha_url}" }}
beta = {{ git = "{beta_url}", rev = "v1.0.0" }}
[sources.notes]
adapter = "files"
directory = "inbox"
workflow = "alpha.run"
inputs.text = {{ from = "text" }}
[operations."local@1"]
kind = "external"
argv = ["/bin/echo"]
inputs.a = {{ type = "string" }}
inputs.b = {{ type = "string" }}
outputs.joined = {{ type = "string" }}
"#
    );
    let consumer_wf = r#"version = 1
inputs = ["text"]
[[nodes]]
id = "a"
uses = "alpha.sub@1"
inputs.text = { from = "input.text" }
[[nodes]]
id = "b"
uses = "beta.scan@1"
inputs.text = { from = "input.text" }
[[nodes]]
id = "join"
uses = "local@1"
inputs.a = { from = "a.out" }
inputs.b = { from = "b.out" }
[outputs]
joined = { from = "join.joined" }
"#;
    let lock = format!(
        r#"format = 1

[packages.alpha]
sourceSha256 = "{}"
commit = "{commit_a}"
sha256 = "{alpha_sha}"

[packages.beta]
sourceSha256 = "{}"
commit = "{commit_b}"
sha256 = "{beta_sha}"
rev = "v1.0.0"
"#,
        sha256_hex(alpha_url.as_bytes()),
        sha256_hex(beta_url.as_bytes()),
    );
    dir.write("autopilot.toml", &consumer_toml);
    dir.write("workflows/combined.toml", consumer_wf);
    dir.write("autopilot.lock", &lock);
    fs::create_dir_all(dir.root.path().join("inbox")).unwrap();
    dir.write("inbox/one.txt", "hello");

    let schemas = dir.cli(&["get", "plan"], 0);
    validate(
        &schemas["data"]["schemas"]["project"],
        &toml::from_str(&consumer_toml).unwrap(),
    );
    let sync_help = dir.cli(&["get", "sync"], 0);
    validate(
        &sync_help["data"]["resultSchema"],
        &json!({
            "version": 2,
            "command": "sync",
            "data": {
                "dryRun": true,
                "changed": true,
                "previous": {"beta": {"commit": commit_a, "sha256": beta_sha, "rev": "v1.0.0"}},
                "packages": {
                    "alpha": {"commit": commit_a, "sha256": alpha_sha},
                    "beta": {"commit": commit_b, "sha256": beta_sha, "rev": "v1.0.0"}
                },
                "removed": []
            }
        }),
    );

    // Cards and lists expose provenance only for imported definitions.
    let wfs = dir.cli(&["get", "workflows"], 0);
    let combined_card = dir.cli(&["get", "workflows", "combined"], 0);
    let alpha_card = dir.cli(&["get", "workflows", "alpha.run"], 0);
    assert!(combined_card["data"].get("package").is_none());
    assert_eq!(
        alpha_card["data"]["package"],
        json!({"name": "alpha", "commit": commit_a, "sha256": alpha_sha})
    );
    let ops = dir.cli(&["get", "operations"], 0);
    assert!(
        ops["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["uses"] == "alpha.scan@1" && o["package"] == "alpha")
    );
    assert!(
        ops["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["uses"] == "local@1" && o.get("package").is_none())
    );
    assert!(
        wfs["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["name"] == "beta.run" && w["package"] == "beta")
    );
    let op_card = dir.cli(&["get", "operations", "beta.scan@1"], 0);
    assert_eq!(
        op_card["data"]["package"],
        json!({"name": "beta", "commit": commit_b, "sha256": beta_sha, "rev": "v1.0.0"})
    );
    assert!(
        dir.cli(&["get", "operations", "local@1"], 0)["data"]
            .get("package")
            .is_none()
    );
    let op_card_text = dir.start(&["get", "operations", "beta.scan@1"]).wait(0);
    assert!(op_card_text.contains(commit_b) && op_card_text.contains(&beta_sha));

    // Plan (JSON, text, --graph) and hidden settings isolation.
    let plan = dir.cli(&["plan", "--workflow", "combined", "--input", "text=hi"], 0);
    validate(&schemas["data"]["resultSchema"], &plan);
    assert_eq!(plan["data"]["execution"]["maxParallel"], 1);
    assert_eq!(plan["data"]["resources"], json!({}));
    assert_eq!(
        plan["data"]["packages"],
        json!({
            "alpha": {"commit": commit_a, "sha256": alpha_sha},
            "beta": {"commit": commit_b, "sha256": beta_sha, "rev": "v1.0.0"}
        })
    );
    assert_eq!(
        plan["data"]["definitions"]["alpha.scan@1"]["package"],
        "alpha"
    );
    assert_eq!(
        plan["data"]["definitions"]["beta.scan@1"]["package"],
        "beta"
    );
    assert!(
        plan["data"]["definitions"]["local@1"]
            .get("package")
            .is_none()
    );
    assert!(!plan.to_string().contains(beta_url));
    for flag in [vec!["plan"], vec!["plan", "--graph"]] {
        let args = [&flag[..], &["--workflow", "combined", "--input", "text=hi"]].concat();
        let text = dir.start(&args).wait(0);
        assert!(
            text.contains("alpha")
                && text.contains(commit_a)
                && text.contains(&alpha_sha)
                && text.contains("beta")
                && text.contains(commit_b)
                && text.contains(&beta_sha)
                && text.contains("v1.0.0"),
            "{text}"
        );
    }

    // Direct package workflow + source + add --dry-run + simulation without starting scripts or creating state.
    let direct = dir.cli(
        &["plan", "--workflow", "alpha.run", "--input", "text=hi"],
        0,
    );
    validate(&schemas["data"]["resultSchema"], &direct);
    assert_eq!(
        direct["data"]["packages"],
        json!({"alpha": {"commit": commit_a, "sha256": alpha_sha}})
    );
    assert_eq!(dir.cli(&["available"], 0)["data"]["source"], "notes");
    let preview = dir.cli(&["add", "--all", "--dry-run"], 0);
    assert!(!preview.to_string().contains(beta_url));
    assert!(!preview.to_string().contains(alpha_url));
    let answers = json!({"format":1,"nodes":{"call/inner":[{"response":{"status":"completed","message":"ok","outputs":{"out":"done"}}}]}});
    dir.write("answers.json", &answers.to_string());
    let sim = dir.cli(
        &[
            "simulate",
            "--workflow",
            "alpha.run",
            "--input",
            "text=hi",
            "--answers",
            "answers.json",
        ],
        0,
    );
    assert_eq!(
        sim["data"]["state"]["result"]["outputs"]["out"]["value"],
        "done"
    );
    assert!(!dir.home.path().join(".local").exists());

    // Invalid [packages] declarations (credentials, query, fragment, empty rev, ambiguous names).
    let bad_dir = Sandbox::new();
    for bad in [
        "version = 2\n[packages]\na = { git = \"\" }\n",
        "version = 2\n[packages]\na = { git = \"https://user:secret@git.example.org/repo.git\" }\n",
        "version = 2\n[packages]\na = { git = \"https://git.example.org/repo.git?x=1\" }\n",
        "version = 2\n[packages]\na = { git = \"https://git.example.org/repo.git#frag\" }\n",
        "version = 2\n[packages]\na = { git = \"http://git.example.org/repo.git\" }\n",
        "version = 2\n[packages]\na = { git = \"file://relative/path\" }\n",
        "version = 2\n[packages]\na = { git = \"https://git.example.org/repo.git\", rev = \"\" }\n",
        "version = 2\n[packages]\na = { git = \"https://git.example.org/repo.git\", rev = \"refs/pull/1\" }\n",
        "version = 2\n[packages]\na = { git = \"https://git.example.org/repo.git\", rev = \"HEAD\" }\n",
        "version = 2\n[packages]\na = { git = \"https://git.example.org/repo.git\", unknown = true }\n",
        "version = 2\n[packages]\nAlpha = { git = \"https://git.example.org/a.git\" }\nalpha = { git = \"https://git.example.org/b.git\" }\n",
    ] {
        bad_dir.write("autopilot.toml", bad);
        let err = bad_dir.cli(&["get", "workflows"], 2);
        assert_eq!(err["error"]["code"], "invalid_project", "{bad} -> {err}");
        assert!(!err.to_string().contains("secret"), "{err}");
    }

    // Hidden resource in package is NOT activated in consumer; error names package & resource.
    let need_res_wf = "version = 1\n[[nodes]]\nid = 'r'\nuses = 'scan@1'\nresources = ['hidden']\ninputs.text = { value = 'x' }\n";
    let res_sha = write_package(
        &dir,
        "alpha",
        &[
            ("autopilot.toml", alpha_toml, false),
            ("bin/tool", tool, true),
            ("workflows/sub.toml", alpha_sub, false),
            ("workflows/run.toml", need_res_wf, false),
        ],
    );
    dir.write("autopilot.lock", &lock.replace(&alpha_sha, &res_sha));
    let err = dir.cli(&["get", "workflows"], 2);
    let msg = err["error"]["message"].as_str().unwrap();
    assert!(msg.contains("alpha") && msg.contains("hidden"), "{msg}");

    // Typo in package workflow uses -> diagnostic preserves package path and does NOT suggest local/beta ops.
    let typo_wf = "version = 1\n[[nodes]]\nid = 'r'\nuses = 'local@1'\n";
    let typo_sha = write_package(
        &dir,
        "alpha",
        &[
            ("autopilot.toml", alpha_toml, false),
            ("bin/tool", tool, true),
            ("workflows/sub.toml", alpha_sub, false),
            ("workflows/run.toml", typo_wf, false),
        ],
    );
    dir.write("autopilot.lock", &lock.replace(&alpha_sha, &typo_sha));
    let err = dir.cli(&["get", "workflows"], 2);
    assert_eq!(
        err["error"]["diagnostic"]["file"],
        "autopilot.vendor/alpha/workflows/run.toml"
    );
    assert_eq!(err["error"]["diagnostic"]["available"], json!([]));

    // Cycle inside package workflows preserves package path.
    let cyc_a = "version = 1\n[[nodes]]\nid = 'x'\nuses = 'sub@1'\n";
    let cyc_sub = "version = 1\n[[nodes]]\nid = 'y'\nuses = 'sub@1'\n";
    let cyc_sha = write_package(
        &dir,
        "alpha",
        &[
            ("autopilot.toml", alpha_toml, false),
            ("bin/tool", tool, true),
            ("workflows/sub.toml", cyc_sub, false),
            ("workflows/run.toml", cyc_a, false),
        ],
    );
    dir.write("autopilot.lock", &lock.replace(&alpha_sha, &cyc_sha));
    let err = dir.cli(&["get", "workflows"], 2);
    assert!(
        err["error"]["message"]
            .as_str()
            .unwrap()
            .contains("autopilot.vendor/alpha/workflows/run.toml"),
        "{err}"
    );

    // Wrong type between package output and consumer input.
    write_package(
        &dir,
        "alpha",
        &[
            ("autopilot.toml", alpha_toml, false),
            ("bin/tool", tool, true),
            ("workflows/sub.toml", alpha_sub, false),
            ("workflows/run.toml", alpha_run, false),
        ],
    );
    dir.write("autopilot.lock", &lock);
    dir.write(
        "autopilot.toml",
        &consumer_toml.replace(
            "inputs.a = { type = \"string\" }",
            "inputs.a = { type = \"integer\" }",
        ),
    );
    assert_eq!(
        dir.cli(&["get", "workflows"], 2)["error"]["code"],
        "invalid_project"
    );

    // Full-name collision with local operation names both sources.
    dir.write(
        "autopilot.toml",
        &format!(
            "{consumer_toml}\n[operations.\"alpha.scan@1\"]\nkind = \"command\"\nargv = [\"/bin/echo\"]\n"
        ),
    );
    let err = dir.cli(&["get", "workflows"], 2);
    let msg = err["error"]["message"].as_str().unwrap();
    assert!(
        msg.contains("autopilot.toml") && msg.contains("alpha"),
        "{msg}"
    );

    // Transitive [packages] inside a package is rejected even if vendored on disk.
    let trans_toml = format!(
        "{alpha_toml}\n[packages]\nnested = {{ git = \"https://git.example.org/n.git\" }}\n"
    );
    let trans_sha = write_package(
        &dir,
        "alpha",
        &[
            ("autopilot.toml", &trans_toml, false),
            ("bin/tool", tool, true),
            ("workflows/sub.toml", alpha_sub, false),
            ("workflows/run.toml", alpha_run, false),
        ],
    );
    dir.write("autopilot.toml", &consumer_toml);
    dir.write("autopilot.lock", &lock.replace(&alpha_sha, &trans_sha));
    let err = dir.cli(&["get", "workflows"], 2);
    assert!(
        err["error"]["message"].as_str().unwrap().contains("alpha"),
        "{err}"
    );

    // Built-in git-delivery call from a package: fails without consumer [git] even with a local
    // workflows/git-delivery.toml, succeeds with [git]. Also check built-in operation collision.
    let ship_toml = r#"version = 2
[operations."ship@1"]
kind = "workflow"
workflow = "git-delivery"
[operations."work@1"]
kind = "command"
argv = ["./bin/tool"]
"#;
    let ship_wf = r#"version = 1
[[nodes]]
id = "work"
uses = "work@1"
[[nodes]]
id = "ship"
uses = "ship@1"
after = ["work"]
[outputs]
commit = { from = "ship.commit" }
"#;
    let ship_dir = Sandbox::new();
    let ship_sha = write_package(
        &ship_dir,
        "alpha",
        &[
            ("autopilot.toml", ship_toml, false),
            ("bin/tool", tool, true),
            ("workflows/deliver.toml", ship_wf, false),
        ],
    );
    let ship_consumer = format!("version = 2\n[packages]\nalpha = {{ git = \"{alpha_url}\" }}\n");
    let ship_lock = format!(
        "format = 1\n[packages.alpha]\nsourceSha256 = \"{}\"\ncommit = \"{commit_a}\"\nsha256 = \"{ship_sha}\"\n",
        sha256_hex(alpha_url.as_bytes())
    );
    ship_dir.write("autopilot.toml", &ship_consumer);
    ship_dir.write("autopilot.lock", &ship_lock);
    ship_dir.write(
        "workflows/git-delivery.toml",
        "version = 1\n[[nodes]]\nid = 'x'\nuses = 'alpha.work@1'\n",
    );
    let err = ship_dir.cli(&["get", "workflows"], 2);
    let msg = err["error"]["message"].as_str().unwrap();
    assert!(
        msg.contains("alpha") && msg.contains("git-delivery"),
        "{msg}"
    );
    fs::remove_file(ship_dir.root.path().join("workflows/git-delivery.toml")).unwrap();
    ship_dir.write(
        "autopilot.toml",
        &format!("{ship_consumer}\n[git]\nverify = [\"/bin/true\"]\n"),
    );
    let card = ship_dir.cli(&["get", "workflows", "alpha.deliver"], 0);
    assert_eq!(card["data"]["direct"], false);
    assert_eq!(card["data"]["package"]["name"], "alpha");

    // Local workflow operation wrapping a package workflow that has no package operations of its
    // own must still record that package in plan.packages (direct and queue).
    let wrap_dir = Sandbox::new();
    let wrap_sha = write_package(
        &wrap_dir,
        "team",
        &[
            ("autopilot.toml", "version = 2\n", false),
            ("workflows/empty.toml", "version = 1\nnodes = []\n", false),
        ],
    );
    wrap_dir.write(
        "autopilot.toml",
        &format!(
            "version = 2\n[packages]\nteam = {{ git = \"{alpha_url}\" }}\n[operations.\"call_team@1\"]\nkind = \"workflow\"\nworkflow = \"team.empty\"\n"
        ),
    );
    wrap_dir.write(
        "autopilot.lock",
        &format!(
            "format = 1\n[packages.team]\nsourceSha256 = \"{}\"\ncommit = \"{commit_a}\"\nsha256 = \"{wrap_sha}\"\n",
            sha256_hex(alpha_url.as_bytes())
        ),
    );
    wrap_dir.write(
        "workflows/main.toml",
        "version = 1\n[[nodes]]\nid = 'call'\nuses = 'call_team@1'\n",
    );
    let wrapped_plan = wrap_dir.cli(&["plan", "--workflow", "main"], 0);
    assert_eq!(
        wrapped_plan["data"]["packages"],
        json!({"team": {"commit": commit_a, "sha256": wrap_sha}})
    );
    let wrapped_queue = wrap_dir.cli(&["add", "--workflow", "main", "--dry-run"], 0);
    assert_eq!(
        wrapped_queue["data"]["plan"]["packages"],
        json!({"team": {"commit": commit_a, "sha256": wrap_sha}})
    );

    // Package named "git" defining "snapshot@1" collides with built-in "git.snapshot@1".
    let collide_dir = Sandbox::new();
    let git_pkg_toml =
        "version = 2\n[operations.\"snapshot@1\"]\nkind = \"command\"\nargv = [\"/bin/true\"]\n";
    let git_pkg_sha = write_package(
        &collide_dir,
        "git",
        &[("autopilot.toml", git_pkg_toml, false)],
    );
    collide_dir.write(
        "autopilot.toml",
        &format!("version = 2\n[git]\nverify = [\"/bin/true\"]\n[packages]\ngit = {{ git = \"{alpha_url}\" }}\n"),
    );
    collide_dir.write(
        "autopilot.lock",
        &format!(
            "format = 1\n[packages.git]\nsourceSha256 = \"{}\"\ncommit = \"{commit_a}\"\nsha256 = \"{git_pkg_sha}\"\n",
            sha256_hex(alpha_url.as_bytes())
        ),
    );
    let err = collide_dir.cli(&["get", "operations"], 2);
    let msg = err["error"]["message"].as_str().unwrap();
    assert!(msg.contains("built-in") && msg.contains("git"), "{msg}");

    // Plain checks without packages or Git works cleanly.
    let plain = Sandbox::new();
    plain.copy("examples/checks");
    assert_eq!(
        plain.cli(&["plan", "--workflow", "checks"], 0)["data"].get("packages"),
        None
    );
    assert_eq!(
        plain.cli(&["sync"], 0)["data"],
        json!({"dryRun": false, "changed": false, "previous": {}, "packages": {}, "removed": []})
    );
}
