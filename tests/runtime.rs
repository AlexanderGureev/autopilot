// These boundaries require real descriptor closure, process groups, exec,
// filesystem errors and a second SQLite client. The virtual runtime cannot
// tell whether a probe or a descendant actually survived the driver.
use super::{Duration, Errno, PermissionsExt, Pid, Sandbox, Signal, Value, fs, kill, until};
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
if(-f "$ENV{HOME}/hold"){sleep 90;}
print encode_json({type=>"result",session_id=>"s",structured_output=>{response=>{status=>"completed",message=>"ok",outputs=>{}}}});
"#;

fn agent() -> Sandbox {
    let s = Sandbox::new();
    fs::create_dir(s.root.path().join("no-tools")).unwrap();
    s.write("no-tools/claude", AGENT);
    fs::set_permissions(
        s.root.path().join("no-tools/claude"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    s.write("autopilot.toml","version=2\n[execution]\nmaxRetries=2\n[operations.'a@1']\nkind='agent'\nexecutor='claude'\ninstruction='build'");
    s.write(
        "workflows/w.toml",
        "version=1\n[[nodes]]\nid='a'\nuses='a@1'\ntimeout='2s'",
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
    let s = agent();
    let mut child = Command::new(env!("CARGO_BIN_EXE_autopilot"))
        .arg0("autopilot:exec")
        .arg(r#"{"executor":"claude","settings":{},"session":null}"#)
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
    let s = agent();
    let home = s.home.path();
    let mut running = s.start(&["run", "--workflow", "w", "--json"]);
    let probe = pid(&home.join("probe"));
    let driver = Pid::from_raw(running.child.id() as i32);
    let status = || s.cli(&["status", "--workflow", "w"], 0);
    let run = status()["runId"].as_str().unwrap().to_owned();
    let dir = attempt(&s, &run);
    let group = pid(&dir.join("pid"));

    let mut stop = None;
    if mode == "crash" {
        running.child.kill().unwrap();
        running.child.wait().unwrap();
    } else {
        if matches!(mode, "late" | "stop") {
            // Freeze only the driver while the successful probe reaches
            // the handoff. Its group is separate and remains observable.
            kill(driver, Signal::SIGSTOP).unwrap();
            fs::write(home.join("go"), "").unwrap();
            until(|| dir.join("ready").is_file() && kill(probe, None) == Err(Errno::ESRCH));
            assert!(!home.join("effect").exists());
            if mode == "stop" {
                stop = Some(s.start(&["stop", "--run", &run]));
                until(|| status()["data"]["mode"] == "stopped");
            } else {
                std::thread::sleep(Duration::from_secs(2));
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
    assert_eq!(info["timeoutMs"], 2000);
    assert_eq!(pid(&home.join("probe")), probe);
    assert!(!home.join("effect").exists());
    assert_eq!(status()["data"]["counts"]["attempts"], 1);
}

fn after_start(mode: &str) {
    let s = agent();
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
argv=["/usr/bin/perl","-e","open my $f,'>>','effect' or die; print $f 'once'; close $f; sleep 60"]
inputs.payload={type="string"}
"#,
    );
    s.write("workflows/w.toml",&format!("version=1\n[[nodes]]\nid='a'\nuses='block@1'\ntimeout='1s'\ninputs.payload={{value='{}'}}","x".repeat(512*1024)));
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
