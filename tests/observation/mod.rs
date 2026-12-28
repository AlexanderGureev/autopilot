// A simulated executor cannot lose its activity file independently of its
// pipes, fill another process's stdout or prove that no project was loaded.
use super::{Sandbox, Value, until};
use std::fs;
use std::process::{Command, Stdio};

fn outside(dir: &Sandbox, run: &str, cmd: &str, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_autopilot"));
    c.env_clear()
        .env("HOME", dir.home.path())
        .env("PATH", "/no-tools")
        .current_dir(dir.home.path().join("observer"))
        .args([cmd, "--run", run])
        .args(args);
    c
}

fn read(dir: &Sandbox, run: &str, cmd: &str, args: &[&str]) -> String {
    let out = outside(dir, run, cmd, args).output().unwrap();
    assert!(
        out.status.success(),
        "{cmd} {args:?} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn rows(s: &str) -> Vec<Value> {
    s.lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap()["data"].take())
        .collect()
}

pub(super) fn queue(dir: &Sandbox, id: &str) {
    fs::create_dir(dir.home.path().join("observer")).unwrap();
    let status = rows(&read(dir, id, "status", &["--json"])).remove(0);
    assert_eq!(status["target"]["branch"], "refs/heads/AIS-20");
    assert_eq!(
        status["workspace"],
        dir.root.path().canonicalize().unwrap().to_str().unwrap()
    );
    for row in status["executors"].as_array().unwrap() {
        let a = row["attemptId"].as_str().unwrap();
        let attempt = rows(&read(dir, id, "inspect", &["--attempt", a, "--json"])).remove(0);
        assert_eq!(attempt["phase"], "author");
        assert_eq!(row["executor"]["executor"], attempt["executor"]["executor"]);
        assert!(attempt["inputs"].is_object() && attempt["work"]["base"].is_string());
        assert!(read(dir, id, "inspect", &["--attempt", a]).contains(a));
    }
    assert_eq!(status["counts"]["active"], 2);
    assert!(read(dir, id, "events", &["--timeline"]).contains("J1/impl"));
    assert!(read(dir, id, "status", &[]).contains("refs/heads/AIS-20"));
}

pub(super) fn streams(dir: &Sandbox) {
    dir.write(
        "autopilot.toml",
        r#"version=2
[execution]
maxParallel=2
[operations."print@1"]
kind="command"
argv=["/usr/bin/perl","writer.pl"]
[operations."join@1"]
kind="command"
argv=["/bin/echo","joined"]
"#,
    );
    dir.write(
        "workflows/observe.toml",
        r#"version=1
[[nodes]]
id="left"
uses="print@1"
[[nodes]]
id="right"
uses="print@1"
[[nodes]]
id="join"
uses="join@1"
after=["left","right"]
"#,
    );
    dir.write(
        "writer.pl",
        r#"use strict;
$|=1;
alarm 300;
sub gate {until (-e $_[0]) {select undef,undef,undef,.01}}
if (mkdir "leader") {
    print "head\nfirst\npart";
    open(my $d,">path") or die;
    print $d $ENV{AUTOPILOT_OUTPUT_DIR};
    close $d;
    gate("grow");
    print "ial\n";
    gate("end");
    print "last";
} else {
    print "unfinished";
    gate("release");
    print "other\n";
}
"#,
    );
    let driver = dir.start(&["run", "--workflow", "observe", "--json"]);
    fs::create_dir(dir.home.path().join("observer")).unwrap();
    let path = dir.root.path().join("path");
    until(|| fs::read_to_string(&path).is_ok_and(|s| !s.is_empty()));
    let folder = std::path::PathBuf::from(fs::read_to_string(path).unwrap());
    let run = dir.cli(&["status", "--workflow", "observe"], 0);
    let id = run["runId"].as_str().unwrap();
    let status = || rows(&read(dir, id, "status", &["--json"])).remove(0);
    until(|| {
        let current = status();
        let executors = current["executors"].as_array().unwrap();
        executors.len() == 2 && executors.iter().all(|v| v["lastOutputAt"].is_number())
    });
    let live = status();
    assert_eq!(live["mode"], "normal");
    assert_eq!(live["progress"]["kind"], "running");
    let both = live["executors"].as_array().unwrap();
    let talk = both
        .iter()
        .find(|row| row["lastActivity"]["kind"] == "stdout")
        .unwrap();
    assert!(talk["lastOutputAt"].is_number());
    assert!(talk["lastActivity"].get("line").is_none());
    let detail_for = |row: &Value| {
        dir.cli(
            &[
                "inspect",
                "--run",
                id,
                "--attempt",
                row["attemptId"].as_str().unwrap(),
            ],
            0,
        )
    };
    assert_eq!(detail_for(talk)["data"]["lastActivity"]["line"], "first");
    assert!(
        both.iter()
            .any(|row| row["lastActivity"]["status"] == "pending")
    );
    let quiet = both
        .iter()
        .find(|row| row["lastActivity"]["status"] == "pending")
        .unwrap()["attemptId"]
        .as_str()
        .unwrap();
    let silent = dir.cli(&["logs", "--run", id, "--attempt", quiet], 0);
    assert_eq!(silent["data"][0]["status"], "pending", "{silent}");
    let key = talk["attemptId"].as_str().unwrap();
    let join = read(dir, id, "inspect", &["join"]);
    for phrase in [
        "join   WAITING",
        "Actions dispatched 0",
        "1:left:1",
        "1:right:1",
        "automatically",
        "/bin/echo joined",
    ] {
        assert!(join.contains(phrase), "{join}");
    }
    assert_eq!(join.matches("RUNNING").count(), 2);
    let detail = || rows(&read(dir, id, "inspect", &["join", "--json"])).remove(0);
    assert_eq!(detail()["nodes"]["join"]["waits"], live["waits"]["join"]);
    for cmd in ["pause", "resume", "stop"] {
        assert_eq!(
            outside(dir, id, cmd, &[]).output().unwrap().status.code(),
            Some(2)
        );
    }

    super::terminal::outside(dir, id);
    let start = |n: &str| {
        outside(
            dir,
            id,
            "logs",
            &["--attempt", key, "--json", "--tail", n, "--follow"],
        )
    };
    let mut observer = start("1").stdout(Stdio::piped()).spawn().unwrap();
    let mut first = std::io::BufReader::new(observer.stdout.take().unwrap());
    let mut line = String::new();
    use std::io::{BufRead, Read};
    first.read_line(&mut line).unwrap();
    assert_eq!(rows(&line)[0]["line"], "first");
    let mut second = start("1").stdout(Stdio::piped()).spawn().unwrap();
    let mut peer = std::io::BufReader::new(second.stdout.take().unwrap());
    let mut other = String::new();
    peer.read_line(&mut other).unwrap();
    assert_eq!(line, other);
    drop(peer);
    until(|| second.try_wait().unwrap().is_some());

    // The issue may be visible in SQLite before its files are created.
    let delayed = folder.with_extension("delayed");
    fs::rename(&folder, &delayed).unwrap();
    let mut early = start("0").stdout(Stdio::piped()).spawn().unwrap();
    let mut early_output = std::io::BufReader::new(early.stdout.take().unwrap());
    let mut initial = String::new();
    early_output.read_line(&mut initial).unwrap();
    assert_eq!(rows(&initial)[0]["kind"], "gap");
    fs::rename(&delayed, &folder).unwrap();

    // Separate the writer's open file from the published path. Expose
    // first a complete prefix, then half a record and finally a late mark.
    let marks = folder.join("activity");
    let original = folder.join("saved");
    fs::rename(&marks, &original).unwrap();
    fs::copy(&original, &marks).unwrap();
    let prefix = fs::read(&marks).unwrap();
    dir.write("grow", "");
    until(|| {
        original.metadata().unwrap().len() >= prefix.len() as u64 + 32
            && fs::read_to_string(folder.join("stdout")).is_ok_and(|s| s.ends_with("partial\n"))
    });
    let bytes = fs::read(&original).unwrap();
    fs::write(&marks, &bytes[..prefix.len() + 16]).unwrap();
    let unmarked = status();
    let row = unmarked["executors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["attemptId"] == key)
        .unwrap();
    assert_eq!(detail_for(row)["data"]["lastActivity"]["line"], "partial");
    assert_eq!(row["lastActivity"]["time"]["status"], "unknown");
    let summary = read(dir, id, "status", &[]);
    assert!(
        summary.contains("stdout · unknown") && !summary.contains("partial"),
        "{summary}"
    );
    assert_eq!(unmarked["cursor"], live["cursor"]);
    loop {
        let mut next = String::new();
        assert_ne!(first.read_line(&mut next).unwrap(), 0);
        let row = &rows(&next)[0];
        line.push_str(&next);
        if row["line"] == "partial" {
            break;
        }
        assert_eq!(row["kind"], "gap");
    }
    // A mark precedes its bytes. While they are on their way, the output ends
    // before them and nothing is lost or damaged.
    let last = &bytes[bytes.len() - 32..];
    let field = |i: usize| u64::from_le_bytes(last[i * 8..][..8].try_into().unwrap());
    let next = [field(0), field(1) + 7, field(2), 7 << 1].map(u64::to_le_bytes);
    fs::write(&marks, [&bytes, next.as_flattened()].concat()).unwrap();
    let coming = status();
    let row = coming["executors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["attemptId"] == key)
        .unwrap();
    assert_eq!(row["lastActivity"]["time"], field(0));
    assert_eq!(row["lastOutputAt"], field(0));
    let info = detail_for(row);
    assert_eq!(info["data"]["lastActivity"]["line"], "partial");
    assert!(info["data"].get("gap").is_none(), "{info}");
    fs::write(&marks, &bytes).unwrap();
    dir.write("release", "");
    until(|| status()["counts"]["active"] == 1);
    dir.cli(&["pause", "--run", id], 0);
    let paused = detail();
    assert_eq!(paused["mode"], "paused");
    let paused_text = read(dir, id, "status", &[]);
    assert_eq!(paused_text.matches("Mode paused").count(), 1);
    assert!(!paused_text.contains("Dispatch is stopped"));
    let waits = paused["nodes"]["join"]["waits"].as_array().unwrap();
    assert_eq!(waits.len(), 2);
    assert_eq!(waits[0]["attemptId"], key);
    assert_eq!(waits[1]["kind"], "pause");
    assert_eq!(
        paused["nodes"]["join"]["planned"]["needs"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(!read(dir, id, "inspect", &["join"]).contains("automatically"));
    dir.write("end", "");
    first.read_to_string(&mut line).unwrap();
    assert!(observer.wait().unwrap().success());
    let lines: Vec<_> = rows(&line)
        .into_iter()
        .filter(|v| v["kind"] == "stdout")
        .map(|v| v["line"].clone())
        .collect();
    assert_eq!(lines, ["first", "partial", "last"]);
    driver.wait(3);
    let idle = read(dir, id, "status", &[]);
    assert!(
        idle.contains("join")
            && idle.contains("waits for dispatch")
            && idle.matches("no driver").count() == 1,
        "{idle}"
    );
    let mut appeared = String::new();
    early_output.read_to_string(&mut appeared).unwrap();
    assert!(early.wait().unwrap().success());
    assert_eq!(
        rows(&appeared)
            .into_iter()
            .filter(|v| v["kind"] == "stdout")
            .map(|v| v["line"].clone())
            .collect::<Vec<_>>(),
        ["head", "first", "partial", "last"]
    );
    dir.cli(&["resume", "--run", id], 0);
    fs::remove_file(folder.join("stdout")).unwrap();
    let fallback = read(dir, id, "logs", &["--attempt", key, "--json"]);
    assert!(
        fallback.contains("diagnostics")
            && fallback.contains("partial")
            && fallback.contains("gap")
    );
    let watch = rows(&read(dir, id, "watch", &["--json"]));
    assert_eq!(watch[0]["state"], "succeeded");
    assert_eq!(watch[0]["mode"], "normal");
    assert_eq!(rows(&read(dir, id, "wait", &["--json"]))[0], status());
}

pub(super) fn flags(dir: &Sandbox) {
    dir.write(
        "autopilot.toml",
        "version=2\n[operations.'fail@1']\nkind='command'\nargv=['/usr/bin/false']",
    );
    for (i, name) in ["normal", "--help", "--attempt", "--json"]
        .iter()
        .enumerate()
    {
        let workflow = format!("flags{i}");
        dir.write(
            &format!("workflows/{workflow}.toml"),
            &format!("version=1\n[[nodes]]\nid='{name}'\nuses='fail@1'"),
        );
        let run = dir.cli(&["run", "--workflow", &workflow], 1);
        let id = run["runId"].as_str().unwrap();
        let args = run["data"]["status"]["nextRead"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect::<Vec<_>>();
        let detail = rows(&dir.start(&args).wait(0)).remove(0);
        assert_eq!(detail["nodes"][name]["state"]["status"], "failed");
        let attempt: Vec<_> = detail["nextRead"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        let issued = rows(&dir.start(&attempt).wait(0)).remove(0);
        assert_eq!(issued["attemptId"], detail["nodes"][name]["attemptIds"][0]);
        assert_eq!(issued["decision"], detail["result"]);
        let status = dir.start(&["status", "--run", id]).wait(0);
        let command = status
            .lines()
            .find_map(|l| l.strip_prefix("→ autopilot inspect "))
            .unwrap();
        let mut text = vec!["inspect"];
        text.extend(command.split_whitespace());
        assert!(
            dir.start(&text)
                .wait(0)
                .starts_with(&format!("Step {name}   FAILED"))
        );
    }
    for args in [
        &["inspect", "--attempt", "x"][..],
        &["events", "--timeline", "--since", "0"],
        &["logs", "normal", "--follow"],
        &["logs", "--run", "bad", "--attempt", "x", "normal"],
        &["status", "--run", "bad"],
    ] {
        assert_eq!(dir.cli(args, 2)["error"]["code"], "invalid_request");
    }
    let run = dir.cli(&["status", "--workflow", "flags0"], 0);
    for cmd in ["inspect", "events", "logs"] {
        assert_eq!(
            dir.cli(
                &[
                    cmd,
                    "--run",
                    run["runId"].as_str().unwrap(),
                    "--attempt",
                    "normal"
                ],
                2
            )["error"]["code"],
            "invalid_request"
        );
    }
}

// Actual subscribers can attach after the message but before process exit.
// The hidden-stderr notice acknowledges both subscriptions without a sleep.
pub(super) fn verdict(dir: &Sandbox) {
    use std::io::{BufRead, BufReader, Read};

    dir.write("autopilot.toml", r#"version=2
[operations."draft@1"]
kind="external"
argv=["/usr/bin/perl","-MJSON::PP","-e",'local $/; my $q=decode_json(<STDIN>); print encode_json({status=>"completed",message=>"done",outputs=>{draft=>$q->{repair} ? "B" : "A"}})']
outputs.draft={type="string"}
[agents.codex]
executor="codex"
[agents.claude]
executor="claude"
[operations."check@1"]
kind="agent"
agent="codex"
instruction="verify"
inputs.subject={type="string"}
outputs.accepted={type="boolean"}
[operations."a@1"]
kind="agent"
agent="codex"
instruction="ask"
[operations."b@1"]
kind="agent"
agent="claude"
skill="ask"
"#);
    dir.write(
        "workflows/verdict.toml",
        r#"version=1
[[nodes]]
id="draft"
uses="draft@1"
maxRepairs=1
[[nodes]]
id="check"
uses="check@1"
check=true
inputs.subject={from="draft.draft"}
"#,
    );
    fs::create_dir(dir.home.path().join("observer")).unwrap();
    let driver = dir.start(&["run", "--workflow", "verdict", "--json"]);
    until(|| {
        let state = dir.cli(&["status", "--workflow", "verdict"], 0);
        let current = &state["data"]["executors"][0];
        current["lastActivity"]["kind"] == "message"
            && current["notice"].is_string()
            && current["lastActivity"].get("line").is_none()
            && dir.cli(
                &[
                    "inspect",
                    "--run",
                    state["runId"].as_str().unwrap(),
                    "--attempt",
                    "1:check:1",
                ],
                0,
            )["data"]["lastActivity"]["line"]
                == "fix-this"
    });
    let status = dir.cli(&["status", "--workflow", "verdict"], 0);
    let id = status["runId"].as_str().unwrap();
    let key = "1:check:1";
    let subscribe = |n: &str| {
        let mut child = outside(
            dir,
            id,
            "logs",
            &["--attempt", key, "--follow", "--tail", n, "--json"],
        )
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let mut text = String::new();
        reader.read_line(&mut text).unwrap();
        assert_eq!(rows(&text)[0]["kind"], "notice");
        if n == "1" {
            reader.read_line(&mut text).unwrap();
            assert_eq!(rows(&text)[1]["line"], "fix-this");
        }
        (child, reader, text)
    };
    let subscriptions = [subscribe("1"), subscribe("0")];
    dir.write("verdict", "");
    for (i, (mut child, mut reader, mut text)) in subscriptions.into_iter().enumerate() {
        reader.read_to_string(&mut text).unwrap();
        assert!(child.wait().unwrap().success());
        let lines = rows(&text);
        let last = lines.last().unwrap();
        assert_eq!(last["status"], "rejected", "{text}");
        assert_eq!(last["line"].as_str().unwrap().contains("fix-this"), i == 1);
        assert_eq!(text.matches("fix-this").count(), 1);
        assert!(!text.contains("new-edition") && !text.contains("hidden-review"));
    }
    let result: Value = serde_json::from_str(&driver.wait(0)).unwrap();
    assert_eq!(result["data"]["state"]["repairs"]["draft"], 1);
    let events = rows(&read(dir, id, "events", &["--attempt", key, "--json"]));
    assert!(
        events
            .iter()
            .any(|r| r["event"]["outcome"]["message"] == "fix-this")
    );

    let job = read(dir, id, "inspect", &["1", "--json"]);
    assert!(!job.contains("hidden-review"));
    let nodes = &rows(&job)[0]["nodes"];
    for node in ["draft", "check"] {
        let diagnostic = &nodes[node]["diagnostics"];
        assert!(diagnostic.is_object());
        for field in ["stdout", "stderr", "stdoutTail", "stderrTail"] {
            assert!(diagnostic.get(field).is_none());
        }
    }
    super::terminal::verdict(dir, id, false);
    let detail = dir.cli(&["inspect", "--run", id, "--attempt", key], 0);
    assert!(!detail.to_string().contains("hidden-review"));
    assert_eq!(detail["data"]["inputs"]["subject"]["value"], "A");
    fs::remove_file(
        std::path::Path::new(detail["data"]["diagnostics"]["directory"].as_str().unwrap())
            .join("stdout"),
    )
    .unwrap();
    super::terminal::verdict(dir, id, true);
    for tail in ["0", "1"] {
        let args = ["--attempt", key, "--tail", tail];
        let text = read(dir, id, "logs", &args);
        assert_eq!(text.matches("fix-this").count(), 1, "{text}");
        assert!(text.contains("accepted=false") && text.contains("exit 0") && text.contains("gap"));
    }
}

// Wait for a real subscription, then for its report of the oversized record.
// Neither marker depends on a delay between the pipe and the journal commit.
// Return the records of the subscriber and of the finished attempt.
pub(super) fn agent(dir: &Sandbox, id: &str, key: &str, hidden_stderr: bool) -> [Vec<Value>; 2] {
    use std::io::{BufRead, BufReader, Read};

    let tail = if hidden_stderr { "0" } else { "1" };
    until(|| {
        let status = dir.cli(&["status", "--run", id], 0);
        let executor = &status["data"]["executors"][0];
        executor["attemptId"] == key
            && executor["current"]["kind"] == "tool"
            && (!hidden_stderr || executor["notice"].is_string())
    });
    let detail = dir.cli(&["inspect", "--run", id, "--attempt", key], 0);
    assert_eq!(detail["data"]["current"]["callId"], "2");
    fs::create_dir(dir.home.path().join("observer")).unwrap();
    let mut child = outside(
        dir,
        id,
        "logs",
        &["--attempt", key, "--tail", tail, "--follow", "--json"],
    )
    .stdout(Stdio::piped())
    .spawn()
    .unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut text = String::new();
    reader.read_line(&mut text).unwrap();
    assert_eq!(
        rows(&text)[0]["kind"],
        if hidden_stderr { "notice" } else { "tool" }
    );
    dir.write("send-result", "");
    while !text.contains("A long record was skipped") {
        assert_ne!(reader.read_line(&mut text).unwrap(), 0, "{text}");
    }
    let logs = |n| dir.cli(&["logs", "--attempt", key, "--run", id, "--tail", n], 0)["data"].take();
    for current in [&text, &logs("30").to_string()] {
        assert!(
            !current.contains("ready in full") && !current.contains("hidden-"),
            "{current}"
        );
    }
    // The copy of the reply is hidden and must not use up the tail.
    let latest = logs("1");
    assert!(
        latest
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "result"),
        "{latest}"
    );
    dir.write("finish-agent", "");
    reader.read_to_string(&mut text).unwrap();
    assert!(child.wait().unwrap().success());
    let history = logs("30");
    for batch in [
        rows(&text),
        history.as_array().unwrap().clone(),
        logs("1").as_array().unwrap().clone(),
    ] {
        let visible: Vec<_> = batch
            .iter()
            .filter(|r| !matches!(r["kind"].as_str(), Some("notice" | "gap")))
            .collect();
        let last = visible.last().unwrap();
        assert_eq!(last["kind"], "message");
        assert_eq!(last["line"], "ready in full");
        let recorded = serde_json::to_string(&batch).unwrap();
        assert_eq!(recorded.matches("ready in full").count(), 1, "{recorded}");
        assert!(!recorded.contains("hidden-"), "{recorded}");
        assert!(recorded.contains("A long record was skipped"));
    }
    let entries = history.as_array().unwrap();
    assert!(
        entries
            .iter()
            .any(|r| r["kind"] == "tool" && r["callId"] == "2" && r["line"] == "read_file")
    );
    assert!(
        entries
            .iter()
            .any(|r| r["kind"] == "result" && r["callId"] == "2" && r["success"] == true)
    );
    assert!(entries.iter().any(|r| r["kind"] == "result"
        && r["callId"] == "3"
        && r["success"] == false
        && r["line"].as_str().unwrap().starts_with("write_file")));
    [rows(&text), entries.clone()]
}
