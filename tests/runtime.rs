// These boundaries require real descriptor closure, process groups, exec,
// filesystem errors and a second SQLite client. The virtual runtime cannot
// tell whether a probe or a descendant actually survived the driver.
use super::{
    Duration, Errno, PATIENCE, PermissionsExt, Pid, Sandbox, Signal, Value, fs, kill, until,
};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const AGENT: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
use JSON::PP;
use Cwd qw(getcwd);
sub mark {
    my ($name,$value)=@_;
    open(my $f,">>","$ENV{HOME}/$name") or die;
    print $f "$value\n";
    close $f or die;
}
if($ARGV[0] eq "--help"){
    mark("probe",$$);
    until(-e "$ENV{HOME}/go"){select undef,undef,undef,.01}
    print "--print\n--resume\n--json-schema\n--output-format stream-json\n--verbose";
    exit;
}
my $payload=decode_json(do {local $/;<STDIN>});
die unless getcwd() eq $payload->{request}{workspace};
my $dir=$ENV{AUTOPILOT_OUTPUT_DIR};
mark("effect",$$);
if(-f "$ENV{HOME}/deny"){mkdir "$dir/result" or die;}
if(-f "$ENV{HOME}/hold"){sleep 300;}
print encode_json({type=>"result",session_id=>"s",structured_output=>{response=>{status=>"completed",message=>"ok",outputs=>{}}}});
"#;

fn agent(timeout: Duration) -> Sandbox {
    let s = Sandbox::new();
    fs::create_dir(s.root.path().join("no-tools")).unwrap();
    s.write("no-tools/claude", AGENT);
    fs::set_permissions(
        s.root.path().join("no-tools/claude"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    s.write("autopilot.toml","version=2\n[execution]\nretry={limit=2,on=['unstarted']}\n[agents.claude]\nexecutor='claude'\n[operations.'a@1']\nkind='agent'\nagent='claude'\ninstruction='build'");
    s.write(
        "workflows/w.toml",
        &format!(
            "version=1\n[[nodes]]\nid='a'\nuses='a@1'\ntimeout='{}s'",
            timeout.as_secs()
        ),
    );
    s
}

fn pid(path: &Path) -> Pid {
    until(|| fs::read_to_string(path).is_ok_and(|s| s.ends_with('\n')));
    Pid::from_raw(fs::read_to_string(path).unwrap().trim().parse().unwrap())
}

fn attempt(s: &Sandbox, run: &str) -> PathBuf {
    let path = s
        .home
        .path()
        .join(".local/state/autopilot")
        .join(run)
        .join("attempts");
    let mut dirs = fs::read_dir(path).unwrap();
    let dir = dirs.next().unwrap().unwrap().path();
    assert!(dirs.next().is_none());
    dir
}

fn detail(s: &Sandbox, run: &str) -> Value {
    s.cli(&["inspect", "--attempt", "1:a:1", "--run", run], 0)["data"].take()
}

fn closed_gate() {
    let s = agent(PATIENCE);
    let mut child = Command::new(env!("CARGO_BIN_EXE_autopilot"))
        .arg("internal-exec")
        .arg(r#"{"executor":"claude","settings":{},"session":null}"#)
        .arg("--")
        .arg(s.root.path().join("no-tools/claude"))
        .env_clear()
        .env("HOME", s.home.path())
        .env("AUTOPILOT_ROLE", "executor")
        .env("AUTOPILOT_OUTPUT_DIR", s.root.path())
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .current_dir(s.root.path())
        .process_group(0)
        .spawn()
        .unwrap();
    let leader = Pid::from_raw(child.id() as i32);
    drop(child.stdin.take());
    let output = child.wait_with_output().unwrap();
    assert!(
        !output.status.success()
            && String::from_utf8_lossy(&output.stderr).contains("not released")
    );
    assert_eq!(kill(leader, None), Err(Errno::ESRCH));
    assert!(!s.home.path().join("probe").exists() && !s.home.path().join("effect").exists());
}

fn probe(mode: &str) {
    // The probe has to start within a short limit, and nothing else.
    let expires = matches!(mode, "timeout" | "late");
    let limit = if expires {
        Duration::from_secs(5)
    } else {
        PATIENCE * 2
    };
    let s = agent(limit);
    let home = s.home.path();
    let mut running = s.start(&["run", "--workflow", "w", "--json"]);
    let probe = pid(&home.join("probe"));
    let driver = Pid::from_raw(running.child.id() as i32);
    let frozen = matches!(mode, "late" | "stop");
    if frozen {
        // Freeze only the driver while the successful probe reaches
        // the handoff. Its group is separate and remains observable.
        super::freeze(&s, driver);
    }
    let status = || s.cli(&["status", "--workflow", "w"], 0);
    let run = status()["runId"].as_str().unwrap().to_owned();
    let dir = attempt(&s, &run);
    let group = pid(&dir.join("pid"));

    let mut stop = None;
    if mode == "crash" {
        running.child.kill().unwrap();
        running.child.wait().unwrap();
    } else {
        if frozen {
            fs::write(home.join("go"), "").unwrap();
            until(|| dir.join("ready").is_file() && kill(probe, None) == Err(Errno::ESRCH));
            assert!(!home.join("effect").exists());
            if mode == "stop" {
                stop = Some(s.start(&["stop", "--run", &run]));
                until(|| status()["data"]["mode"] == "stopped");
            } else {
                std::thread::sleep(limit);
            }
            kill(driver, Signal::SIGCONT).unwrap();
        }
        let output: Value =
            serde_json::from_str(&running.wait(if mode == "stop" { 3 } else { 1 })).unwrap();
        let history = output["data"]["history"].as_array().unwrap();
        assert_eq!(
            history
                .iter()
                .filter(|r| r["event"]["type"] == "attempt_timeout")
                .count(),
            usize::from(mode != "stop")
        );
        assert_eq!(
            history
                .iter()
                .flat_map(|r| r["actions"].as_array().unwrap())
                .filter(|a| a["type"] == "stop")
                .count(),
            1
        );
        if let Some(stop) = stop {
            stop.wait(0);
        }
    }

    until(|| kill(probe, None) == Err(Errno::ESRCH) && kill(group, None) == Err(Errno::ESRCH));
    s.cli(&["resume", "--run", &run], 3);
    let info = detail(&s, &run);
    assert_eq!(info["programStart"], "notStarted", "{info}");
    assert_eq!(info["groupStopped"], true);
    assert_eq!(info["outcome"]["status"], "unstarted");
    assert_eq!(info["timeoutMs"], limit.as_millis() as u64);
    assert_eq!(pid(&home.join("probe")), probe);
    assert!(!home.join("effect").exists());
    assert_eq!(status()["data"]["counts"]["attempts"], 1);
}

fn after_start(mode: &str) {
    let s = agent(PATIENCE * 2);
    let home = s.home.path();
    fs::write(home.join("go"), "").unwrap();
    fs::write(home.join(if mode == "deny" { "deny" } else { "hold" }), "").unwrap();
    let mut running = s.start(&["run", "--workflow", "w", "--json"]);
    let main = pid(&home.join("effect"));
    let id = s.cli(&["status", "--workflow", "w"], 0)["runId"]
        .as_str()
        .unwrap()
        .to_owned();
    let dir = attempt(&s, &id);
    let leader = pid(&dir.join("pid"));
    assert!(dir.join("started").is_file());

    if mode == "deny" {
        let failure: Value = serde_json::from_str(&running.wait(1)).unwrap();
        assert!(failure["error"]["code"].is_string(), "{failure}");
        fs::remove_dir(dir.join("result")).unwrap();
    } else {
        running.child.kill().unwrap();
        running.child.wait().unwrap();
        if mode == "unknown" {
            fs::rename(dir.join("started"), dir.join("released")).unwrap();
        }
    }
    until(|| kill(main, None) == Err(Errno::ESRCH) && kill(leader, None) == Err(Errno::ESRCH));
    let before = detail(&s, &id);
    assert_eq!(before["state"], "needsReconciliation");
    assert_eq!(
        before["site"]["program"],
        s.root.path().join("no-tools/claude").to_str().unwrap()
    );
    fs::rename(
        s.root.path().join("no-tools"),
        s.root.path().join("original"),
    )
    .unwrap();
    fs::create_dir(s.root.path().join("no-tools")).unwrap();
    s.write(
        "no-tools/claude",
        "#!/bin/sh\necho invoked >> \"$HOME/replacement\"\nexit 1\n",
    );
    fs::set_permissions(
        s.root.path().join("no-tools/claude"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    s.write("autopilot.toml", "invalid replacement");
    let resumed = s.cli(&["resume", "--run", &id], 3);
    let after = detail(&s, &id);
    assert_eq!(before["site"], after["site"]);
    assert_eq!(
        after["programStart"],
        if mode == "unknown" {
            "unknown"
        } else {
            "confirmed"
        }
    );
    assert_eq!(after["groupStopped"], true);
    assert_eq!(after["outcome"]["status"], "unknown");
    assert_eq!(after["resultKnown"], false);
    assert_eq!(after["nextRead"][0], "show");
    assert_eq!(resumed["data"]["status"]["counts"]["attempts"], 1);
    assert!(!home.join("replacement").exists());
    assert_eq!(pid(&home.join("effect")), main);
}

pub(super) fn boundaries() {
    std::thread::scope(|scope| {
        // It mostly waits for the limits of the guardian.
        scope.spawn(stubborn_server);
        for mode in ["stop", "timeout", "crash"] {
            private_server(mode);
        }
        unrecorded_server();
    });
    blocked_input();
    closed_gate();
    for mode in ["crash", "timeout", "late", "stop"] {
        probe(mode);
    }
    for mode in ["crash", "unknown", "deny"] {
        after_start(mode);
    }
}

// A large request fills the real stdin pipe. Killing the waiting reader
// must not let the writer's EPIPE decide whether an earlier effect occurred.
fn blocked_input() {
    let s = Sandbox::new();
    s.write(
        "autopilot.toml",
        r#"version=2
[operations."block@1"]
kind="external"
argv=["/usr/bin/perl","-e","open my $f,'>>','effect' or die; print $f 'once'; close $f; sleep 300"]
inputs.payload={type="string"}
"#,
    );
    s.write("workflows/w.toml",&format!("version=1\n[[nodes]]\nid='a'\nuses='block@1'\ntimeout='5s'\ninputs.payload={{value='{}'}}","x".repeat(512*1024)));
    let mut driver = s.start(&["run", "--workflow", "w", "--json"]);
    let status = driver.wait_for_exit();
    let run: Value = serde_json::from_str(&driver.wait(status.code().unwrap())).unwrap();
    let id = run["runId"].as_str().unwrap();
    let view = detail(&s, id);
    assert_eq!(view["outcome"]["status"], "unknown", "{}", view["outcome"]);
    assert_eq!(status.code(), Some(3));
    assert_eq!(view["resultKnown"], false);
    assert_eq!(view["nextRead"][0], "show");
    s.cli(&["resume", "--run", id], 3);
    assert_eq!(
        fs::read_to_string(s.root.path().join("effect")).unwrap(),
        "once"
    );
}

// A server that ignores both its closed stdin and SIGTERM must not keep the
// attempt, its resource and the driver forever.
fn stubborn_server() {
    let s = super::open_code_project();
    let path = "workflows/w.toml";
    let graph = fs::read_to_string(s.root.path().join(path)).unwrap();
    // The server and the agent have to start within it on a slow machine.
    s.write(path, &format!("{graph}timeout='10s'\n"));
    s.write("hold-server", "");
    s.write("mode", "stubborn");
    let mut driver = s.start(&["run", "--workflow", "w", "--json"]);
    let start = std::time::Instant::now();
    while driver.child.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < PATIENCE * 2, "stuck driver");
        std::thread::sleep(Duration::from_millis(50));
    }
    let run: Value = serde_json::from_str(&driver.wait(3)).unwrap();
    let id = run["runId"].as_str().unwrap();
    let server = &super::provider_calls(&s, "serve")[0];
    let group = Pid::from_raw(server["group"].as_i64().unwrap() as i32);
    assert_eq!(nix::sys::signal::killpg(group, None), Err(Errno::ESRCH));
    let view = s.cli(&["inspect", "--run", id, "--attempt", "1:ask:1"], 0)["data"].take();
    assert_eq!(view["groupStopped"], true);
    assert_eq!(view["stopReason"], "attempt_timeout");
    assert!(!s.root.path().join("exited").exists());
}

// The driver can die between the admission and the record of the two groups.
// The marks then prove that nothing has started, as for any other executor.
fn unrecorded_server() {
    let s = super::open_code_project();
    s.write("mode", "hangRun");
    let mut driver = s.start(&["run", "--workflow", "w", "--json"]);
    until(|| s.root.path().join("ask.calls").exists());
    let run = s.cli(&["status", "--workflow", "w"], 0)["runId"]
        .as_str()
        .unwrap()
        .to_owned();
    driver.child.kill().unwrap();
    driver.child.wait().unwrap();
    until(|| s.root.path().join("exited").exists());
    let dir = attempt(&s, &run);
    fs::remove_file(dir.join("pid")).unwrap();
    fs::rename(dir.join("started"), dir.join("pending")).unwrap();
    // The owner is asked about a retry instead of an endless reconciliation.
    let resumed = s.cli(&["resume", "--run", &run], 3);
    assert_eq!(resumed["data"]["status"]["counts"]["active"], 0);
    let view = s.cli(&["inspect", "--run", &run, "--attempt", "1:ask:1"], 0)["data"].take();
    assert_eq!(view["programStart"], "notStarted");
    assert_eq!(view["groupStopped"], true);
    assert_eq!(super::provider_calls(&s, "ask").len(), 1);
}

// Closing the client group (even during preparation) does not release the
// independently draining server. Its stdin also has to close on driver death.
fn private_server(mode: &str) {
    use nix::sys::signal::killpg;

    let s = super::open_code_project();
    let root = s.root.path();
    let rows = |name: &str| super::provider_calls(&s, name);
    let count = |name: &str| fs::read_to_string(root.join(name)).map_or(0, |s| s.lines().count());
    let stopping = mode == "stop";
    let crash = mode == "crash";
    let n = if stopping { 2 } else { 1 };
    let key = format!("1:ask:{n}");
    let mut driver;
    let run;
    let mut stop = None;
    if stopping {
        let first = s.cli(&["run", "--workflow", "w"], 3);
        run = first["runId"].as_str().unwrap().to_owned();
        super::open_code_answer(&s, &first);
        s.write("hold-server", "");
        s.write("mode", "hangExport");
        driver = s.start(&["resume", "--run", &run, "--json"]);
        until(|| count("export.calls") == 1);
        stop = Some(s.start(&["stop", "--run", &run]));
    } else {
        if !crash {
            let path = "workflows/w.toml";
            let mut graph = fs::read_to_string(root.join(path)).unwrap();
            graph.push_str(
                "timeout='10s'\n[[nodes]]\nid='waiting'\nuses='slot@1'\nresources=['slot']\n",
            );
            s.write(path, &graph);
            let mut project = fs::read_to_string(root.join("autopilot.toml")).unwrap();
            project.push_str(
                r#"
[operations."slot@1"]
kind="command"
argv=["/bin/sh","-c","if test -f exited; then echo free; else echo early; fi > acquired"]
"#,
            );
            s.write("autopilot.toml", &project);
        }
        s.write("hold-server", "");
        s.write("mode", "hangRun");
        driver = s.start(&["run", "--workflow", "w", "--json"]);
        until(|| count("ask.calls") == 1);
        run = s.cli(&["status", "--workflow", "w"], 0)["runId"]
            .as_str()
            .unwrap()
            .to_owned();
        if crash {
            driver.child.kill().unwrap();
            driver.child.wait().unwrap();
        }
    }
    let server = &rows("serve")[n - 1];
    let client = &rows(if stopping { "export" } else { "ask" })[0];
    let group = |row: &Value| Pid::from_raw(row["group"].as_i64().unwrap() as i32);
    assert_ne!(group(server), group(client));
    until(|| count("eof") == n && killpg(group(client), None) == Err(Errno::ESRCH));
    assert_eq!(count("exited"), n - 1);
    assert_eq!(killpg(group(server), None), Ok(()));
    let invoked = count("invoked");
    let resume = ["resume", "--run", &run];
    let inspect = || s.cli(&["inspect", "--run", &run, "--attempt", &key], 0)["data"].take();
    if crash {
        s.cli(&resume, 3);
        assert_eq!(inspect()["state"], "needsReconciliation");
    }
    let pending = inspect();
    assert_ne!(pending["groupStopped"], true);
    let status = s.cli(&["status", "--run", &run], 0);
    assert_eq!(status["data"]["counts"]["active"], 1);
    assert_eq!(status["data"]["counts"]["attempts"], n);
    assert!(!root.join("acquired").exists());
    assert_eq!(count("ask.calls"), 1);
    assert_eq!(count("invoked"), invoked);

    s.write("release-server", "");
    if !crash {
        driver.wait(3);
    }
    if let Some(stop) = stop {
        stop.wait(0);
    }
    until(|| count("exited") == n && killpg(group(server), None) == Err(Errno::ESRCH));
    if crash {
        let receipt = attempt(&s, &run).join("pid");
        let groups = fs::read(&receipt).unwrap();
        fs::write(&receipt, b"1").unwrap();
        s.cli(&resume, 1);
        assert_ne!(inspect()["groupStopped"], true);
        fs::write(receipt, groups).unwrap();
        s.cli(&resume, 3);
    }
    let after = inspect();
    assert_eq!(after["groupStopped"], true);
    assert_ne!(after["decision"]["status"], "succeeded");
    assert_eq!(count("invoked"), invoked);
    assert_eq!(
        s.cli(&["status", "--run", &run], 0)["data"]["counts"]["active"],
        0
    );
    if stopping {
        assert_eq!(after["programStart"], "notStarted");
        let pending = s.cli(&resume, 3);
        let request = pending["data"]["status"]["attention"][0]["requestId"]
            .as_str()
            .unwrap();
        s.cli(&["answer", request, "--approve", "--run", &run], 0);
        s.write("mode", "");
        s.cli(&resume, 0);
        let calls = rows("ask");
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1]["task"]["request"]["attemptId"], "1:ask:3");
        assert_eq!(count("export.calls"), 2);
        assert_eq!(count("exited"), 3);
    } else {
        assert_eq!(after["programStart"], "confirmed");
        assert_eq!(after["resultKnown"], false);
        if !crash {
            assert_eq!(after["stopReason"], "attempt_timeout");
            assert_eq!(fs::read_to_string(root.join("acquired")).unwrap(), "free\n");
        }
    }
}
