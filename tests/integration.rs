mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use nix::{
    errno::Errno,
    sys::signal::{Signal, kill},
    unistd::Pid,
};
use serde_json::{Value, json};

use common::{Sandbox, validate};

fn checks(dir: &Sandbox) {
    dir.copy("examples/checks");
    let real = dir.cli(&["run", "--workflow", "checks"], 0);
    let simulated = dir.cli(&["simulate", "--scenario", "checks"], 0);

    assert!(real["runId"].is_string());
    assert_eq!(real["data"]["state"], simulated["data"]["state"]);
    let events = real["data"]["history"].as_array().unwrap();
    assert_eq!(events.len(), 3);

    for (index, event) in events.iter().enumerate() {
        let other = &simulated["data"]["history"][index];

        for field in ["actions", "changes"] {
            assert_eq!(event[field], other[field]);
        }
        assert_eq!(event["event"]["outcome"], other["event"]["outcome"]);
        assert_eq!(
            event["event"]["diagnostics"]["stdout"],
            other["event"]["diagnostics"]["stdout"]
        );
    }

    assert_ne!(
        events[1]["event"]["diagnostics"]["directory"],
        events[2]["event"]["diagnostics"]["directory"]
    );
}

fn pipes(dir: &Sandbox) {
    dir.write(
        "autopilot.toml",
        r#"
version = 1
[operations."foreign@1"]
kind = "external"
argv = ["/usr/bin/perl", "runner.pl", "two words", "$(touch unexpected)", ""]
inputs.raw = { type = "string" }
outputs.size = { type = "integer" }
"#,
    );

    let payload = format!("$(touch unexpected) {}", "z".repeat(256 * 1024));
    dir.write(
        "workflows/foreign.toml",
        &format!(
            r#"
version = 1
[[nodes]]
id = "001"
uses = "foreign@1"
inputs.raw = {{ value = "{payload}" }}
[outputs]
n = {{ from = "001.size" }}
"#
        ),
    );

    dir.write("runner.pl", include_str!("runner.pl"));

    let run = dir.cli(&["run", "--workflow", "foreign"], 0);
    let result = &run["data"]["state"]["result"];

    assert_eq!(result["outputs"]["n"]["value"], payload.len());
    assert!(!dir.root.path().join("unexpected").exists());

    let event = &run["data"]["history"][1]["event"];
    assert_eq!(
        event["outcome"]["message"],
        "1. line\n\n| table |\n|---|\n| x |"
    );
    assert!(
        event["diagnostics"]["stderr"]
            .as_str()
            .unwrap()
            .contains("[truncated]")
    );

    let folder = std::path::Path::new(event["diagnostics"]["directory"].as_str().unwrap());
    assert_eq!(folder.metadata().unwrap().permissions().mode() & 0o077, 0);
    for file in ["stdout", "stderr"] {
        assert!(folder.join(file).metadata().unwrap().len() >= 512 * 1024);
    }

    let request: Value =
        serde_json::from_slice(&fs::read(folder.join("request")).unwrap()).unwrap();
    assert_eq!(
        request,
        json!({"runId":run["runId"],"jobId":"1","version":1,"nodeId":"001",
        "attemptId":event["attemptId"],"workspace":dir.root.path().canonicalize().unwrap(),"inputs":{"raw":payload}})
    );

    let help = dir.cli(&["get", "run"], 0);
    let schemas = &help["data"]["schemas"];
    validate(&schemas["request"], &request);
    validate(
        &schemas["response"],
        &serde_json::from_slice(&fs::read(folder.join("stdout")).unwrap()).unwrap(),
    );
}

fn cancel(dir: &Sandbox) {
    dir.write(
        "autopilot.toml",
        r#"
version = 1
[operations."stop@1"]
kind = "command"
argv = ["/usr/bin/perl", "stop.pl"]
"#,
    );
    dir.write(
        "workflows/stop.toml",
        "version=1\n[[nodes]]\nid='long'\nuses='stop@1'\n",
    );
    dir.write(
        "stop.pl",
        r#"
my $child = fork();
die unless defined $child;
if ($child) {
    open(my $f, ">", "pids") or die;
    print $f "$$ $child";
    close $f;
    rename "pids", "ready" or die;
}
sleep 120;
"#,
    );

    let running = dir.start(&["run", "--workflow", "stop", "--json"]);
    let start = Instant::now();
    let ready = dir.root.path().join("ready");

    while !ready.is_file() {
        if start.elapsed() > Duration::from_secs(10) {
            kill(Pid::from_raw(running.child.id() as i32), Signal::SIGINT).unwrap();
            panic!("process did not start");
        }

        std::thread::sleep(Duration::from_millis(5));
    }

    kill(Pid::from_raw(running.child.id() as i32), Signal::SIGINT).unwrap();
    let output: Value = serde_json::from_str(&running.wait(4)).unwrap();
    assert_eq!(
        output["data"]["state"]["nodes"]["long"]["status"],
        "cancelled"
    );

    let ids = fs::read_to_string(ready).unwrap();
    assert_eq!(ids.split_whitespace().count(), 2);

    for id in ids.split_whitespace() {
        let pid = Pid::from_raw(id.parse().unwrap());

        while kill(pid, None) != Err(Errno::ESRCH) {
            assert!(
                start.elapsed() < Duration::from_secs(12),
                "remaining pid {id}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn pending_cancel(dir: &Sandbox) {
    dir.write(
        "autopilot.toml",
        r#"
version=1
[execution]
maxParallel=2
[operations."interrupt@1"]
kind="command"
argv=["/bin/sh","interrupt.sh"]
[operations."other@1"]
kind="external"
argv=["/usr/bin/perl","-e","local $/; <STDIN>; sleep 1;"]
inputs.input={type="string"}
"#,
    );
    dir.write("interrupt.sh", "kill -INT \"$PPID\"\n");
    dir.write(
        "workflows/race.toml",
        &format!(
            r#"
version=1
[[nodes]]
id="A"
uses="interrupt@1"
[[nodes]]
id="B"
uses="other@1"
inputs.input={{value="{}"}}
[[nodes]]
id="C"
uses="interrupt@1"
after=["A"]
"#,
            "z".repeat(256 * 1024)
        ),
    );

    let run = dir.cli(&["run", "--workflow", "race"], 4);
    let events = run["data"]["history"].as_array().unwrap();
    assert!(
        events
            .iter()
            .flat_map(|r| r["actions"].as_array().unwrap())
            .all(|a| a["nodeId"] != "C")
    );
}

fn main() {
    checks(&Sandbox::new());
    pipes(&Sandbox::new());
    cancel(&Sandbox::new());
    pending_cancel(&Sandbox::new());

    println!("Integration OK (checks, duplex pipes, cancellation)");
}
