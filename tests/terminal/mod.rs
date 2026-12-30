// Simulation has no kernel TTY. Only real descriptors can expose a driver
// exiting at a question, raw Ctrl+C being eaten, or echo left disabled.
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use nix::poll::{PollFd, PollFlags, poll};
use nix::pty::{Winsize, openpty};
use rustix::termios::{LocalModes, tcgetattr};

use super::{Sandbox, russian, until};

const FRAME_END: &str = "\x1b[?25l\x1b[H";

pub(super) struct Terminal {
    child: Child,
    input: File,
    output: File,
}

impl Terminal {
    fn open(dir: &Sandbox, args: &[&str]) -> Self {
        Self::at(dir, args, dir.root.path())
    }

    fn at(dir: &Sandbox, args: &[&str], root: &std::path::Path) -> Self {
        Self::at_with_tmp(dir, args, root, None)
    }

    fn at_with_tmp(
        dir: &Sandbox,
        args: &[&str],
        root: &std::path::Path,
        tmpdir: Option<&std::path::Path>,
    ) -> Self {
        let size = Winsize {
            ws_col: 90,
            ws_row: 30,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let pair = openpty(Some(&size), None).unwrap();
        let output = File::from(pair.slave);
        let mut command = Command::new(env!("CARGO_BIN_EXE_autopilot"));
        command
            .args(args)
            .current_dir(root)
            .env_clear()
            .env("HOME", dir.home.path())
            .env(
                "PATH",
                format!(
                    "{}:/usr/bin:/bin",
                    dir.root.path().join("no-tools").display()
                ),
            )
            .env("TERM", "xterm-256color")
            .env("USER", "autopilot-fixture")
            .envs(dir.language.map(|name| ("AUTOPILOT_LANG", name)))
            .stdin(output.try_clone().unwrap())
            .stdout(output.try_clone().unwrap())
            .stderr(output.try_clone().unwrap());
        if let Some(tmp) = tmpdir {
            command.env("TMPDIR", tmp);
        }
        let child = command.spawn().unwrap();

        Self {
            child,
            input: pair.master.into(),
            output,
        }
    }

    #[track_caller]
    fn expect(&mut self, text: &str) -> String {
        self.expect_matching(text, |seen| seen.contains(text))
    }

    // Watch ignores confirmations while the PTY is still accepting the frame.
    // The cursor reset must follow the prompt, even across separate reads.
    #[track_caller]
    fn expect_frame(&mut self, text: &str) -> String {
        self.expect_matching(text, |seen| {
            seen.split_once(text)
                .is_some_and(|(_, rest)| rest.contains(FRAME_END))
        })
    }

    #[track_caller]
    fn expect_matching(&mut self, label: &str, matched: impl Fn(&str) -> bool) -> String {
        let mut bytes = Vec::new();
        let start = Instant::now();
        while start.elapsed() < super::PATIENCE {
            let mut fds = [PollFd::new(self.input.as_fd(), PollFlags::POLLIN)];
            if poll(&mut fds, 100u16).unwrap() == 0 {
                if self.child.try_wait().unwrap().is_some() {
                    break;
                }
                continue;
            }

            let mut buf = [0; 8192];
            let n = self.input.read(&mut buf).unwrap();
            bytes.extend_from_slice(&buf[..n]);
            let seen = String::from_utf8_lossy(&bytes);
            if matched(&seen) {
                return seen.into_owned();
            }
        }
        panic!(
            "Expected {label:?} in {:?}",
            String::from_utf8_lossy(&bytes)
        );
    }

    fn finish(&mut self, code: i32) {
        until(|| self.child.try_wait().unwrap().is_some());
        assert_eq!(self.child.wait().unwrap().code(), Some(code));
        self.assert_restored();
    }

    fn fill_output(&mut self, during: impl Fn()) {
        // The PTY can move queued bytes to the master after EAGAIN. Fill any
        // new space until output stays blocked across the status read.
        rustix::io::ioctl_fionbio(&self.output, true).unwrap();
        until(|| {
            loop {
                match self.output.write(&[b' '; 1024]) {
                    Ok(n) => assert!(n > 0),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(e) => panic!("{e}"),
                }
            }

            during();
            let mut fds = [PollFd::new(self.output.as_fd(), PollFlags::POLLOUT)];
            if poll(&mut fds, 0u16).unwrap() == 0 {
                return true;
            }
            assert_eq!(fds[0].revents(), Some(PollFlags::POLLOUT));
            false
        });
        rustix::io::ioctl_fionbio(&self.output, false).unwrap();
    }

    fn assert_restored(&self) {
        let flags = tcgetattr(&self.output).unwrap().local_modes;
        assert!(flags.contains(LocalModes::ICANON | LocalModes::ECHO));
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if self.child.try_wait().unwrap().is_none() {
            self.child.kill().unwrap();
            self.child.wait().unwrap();
        }
    }
}

// Only a driver on a real TTY paints the selected language. The journal it
// leaves has to open in any other one, with the same facts.
pub(super) fn language(mut dir: Sandbox) {
    dir.write(
        "autopilot.toml",
        r#"version=2
[operations."draft@1"]
kind="external"
argv=["/bin/sh","-c",'''cat >/dev/null; echo '{"status":"completed","message":"ok","outputs":{"text":"draft"}}' ''']
outputs.text={type="string"}
[operations."approve@1"]
kind="approval"
"#,
    );
    dir.write(
        "workflows/ask.toml",
        r#"version=1
[[nodes]]
id="draft"
uses="draft@1"
[[nodes]]
id="ask"
uses="approve@1"
inputs.subject={from="draft.text"}
inputs.question={value="Ship it?"}
"#,
    );
    dir.language = Some("ru");
    let mut run = Terminal::open(&dir, &["run", "--workflow", "ask"]);
    run.expect("Ship it?");
    run.input.write_all(b"?").unwrap();
    let screen = run.expect(&russian("Approve"));
    for english in ["Approve", "Reject", "Detach"] {
        assert!(!screen.contains(english), "{screen}");
    }
    run.input.write_all(b"a\r").unwrap();
    run.expect(&format!("✓ {}", russian("Completed")));
    run.finish(0);

    let status = dir.cli(&["status"], 0);
    let history = dir.start(&["events", "--json"]).wait(0);
    let text = dir.start(&["status"]).wait(0);
    dir.language = None;
    assert_eq!(dir.cli(&["status"], 0), status);
    assert_eq!(dir.start(&["events", "--json"]).wait(0), history);
    assert_ne!(dir.start(&["status"]).wait(0), text);
}

pub(super) fn cancel_retry(dir: &Sandbox, step: &str) {
    let mut terminal = Terminal::open(dir, &["retry", step]);
    terminal.expect("Enter  confirm");
    // An arrow starts with the same byte as Esc, a resize interrupts the wait.
    terminal.input.write_all(b"\x1b[A").unwrap();
    let pid = nix::unistd::Pid::from_raw(terminal.child.id() as i32);
    nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGWINCH).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(terminal.child.try_wait().unwrap().is_none());
    terminal.input.write_all(b"\x1b").unwrap();
    terminal.finish(4);
}

pub(super) fn retry(dir: &Sandbox) {
    use serde_json::{Value, json};
    std::fs::create_dir(dir.root.path().join("no-tools")).unwrap();
    super::install_provider(
        dir,
        "codex",
        concat!(
            include_str!("../common/provider.pl"),
            r#"
my $task=decode_json(do {local $/; <STDIN>});
my $r=$task->{request};
my $node=$r->{nodeId};
open my $file,">>","$node.calls" or die;
print $file encode_json({task=>$task,argv=>\@ARGV}),"\n";
close $file;
if ($node eq "delay" && $r->{attemptId} =~ /:1$/) {
    print encode_json($_),"\n" for ({type=>"thread.started",thread_id=>"session-$node"},{type=>"turn.completed"});
    exit;
}
if ($r->{attemptId} =~ /:1$/) {
    print encode_json($_),"\n" for ({type=>"thread.started",thread_id=>"session-$node"},
        {type=>"turn.started"},{type=>"turn.failed",error=>{message=>"private-network"}});
    exit 1;
}
my $id = (grep { $_ eq "resume" } @ARGV) ? "session-$node" : "fresh-$node";
my $result={status=>"completed",message=>"done",outputs=>{}};
print encode_json($_),"\n" for ({type=>"thread.started",thread_id=>$id},
{type=>"item.completed",item=>{type=>"agent_message",text=>encode_json($result)}},{type=>"turn.completed"});
"#
        ),
    );
    dir.write("autopilot.toml","version=2\n[execution]\nmaxParallel=2\n[agents.codex]\nexecutor='codex'\n[operations.'agent@1']\nkind='agent'\nagent='codex'\ninstruction='review'");
    dir.write(
        "workflows/two.toml",
        "version=1\n[[nodes]]\nid='-left'\nuses='agent@1'\n[[nodes]]\nid='right'\nuses='agent@1'",
    );
    dir.write("workflows/delay.toml", "version=1\n[[nodes]]\nid='delay'\nuses='agent@1'\nretry={limit=1,delay='8s',on=['invalidResponse']}");
    let mut auto = Terminal::open(dir, &["run", "--workflow", "delay"]);
    auto.expect("Retry 1/1");
    let before = dir.cli(&["status", "--workflow", "delay"], 0);
    let run = before["runId"].as_str().unwrap();
    assert_eq!(before["data"]["attention"], json!([]));
    auto.input.write_all(b"q").unwrap();
    auto.expect(&format!("ap watch --run {run}"));
    auto.finish(0);
    let done = dir.cli(
        &[
            "wait",
            "--run",
            run,
            "--for",
            "attention,completed",
            "--timeout",
            "60s",
        ],
        0,
    );
    assert_eq!(done["data"]["counts"]["retries"]["delay"], 1);
    assert_eq!(super::provider_calls(dir, "delay").len(), 2);

    let bad = dir.cli(&["run", "--workflow", "two"], 1);
    let id = bad["runId"].as_str().unwrap();
    let status = || dir.cli(&["status", "--run", id], 0)["data"].take();
    let start = status();
    let follow = |cmd: &Value, code| {
        let args: Vec<_> = cmd
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        serde_json::from_str::<Value>(&dir.start(&args).wait(code)).unwrap()
    };
    let inspect = follow(&start["nextRead"], 0);
    assert_eq!(
        inspect["data"]["nextRead"],
        json!(["retry", "--run", id, "--json", "--", "-left"])
    );
    let proposal = follow(&inspect["data"]["nextRead"], 3);
    super::retry_schema(dir, &proposal);
    assert_eq!(proposal, follow(&inspect["data"]["nextRead"], 3));
    let choices = &proposal["data"]["sessionChoices"];
    assert_eq!(choices.as_array().unwrap().len(), 2);
    assert_eq!(choices[0]["mode"], "continue");
    assert_eq!(choices[1]["mode"], "new");
    assert_ne!(choices[0]["confirmation"], choices[1]["confirmation"]);
    assert_eq!(choices[0]["confirmation"], proposal["data"]["confirmation"]);
    assert!(
        !proposal.to_string().contains("session--left")
            && !proposal.to_string().contains("private-network")
    );
    let commands = dir.start(&["retry", "--run", id, "--", "-left"]).wait(3);
    for choice in choices.as_array().unwrap() {
        let token = choice["confirmation"].as_str().unwrap();
        assert!(
            commands.contains(&format!("ap retry --run {id} --confirm {token} -- -left")),
            "{commands}"
        );
    }
    assert_eq!(
        dir.cli(
            &[
                "retry",
                "right",
                "--run",
                id,
                "--confirm",
                choices[1]["confirmation"].as_str().unwrap()
            ],
            2
        )["error"]["code"],
        "version_conflict"
    );
    follow(&proposal["data"]["nextRead"], 0);
    let text = dir.start(&["inspect", "--run", id, "--", "-left"]).wait(0);
    assert!(
        text.contains(&format!("ap retry --run {id} --json -- -left")),
        "{text}"
    );
    assert_eq!(
        dir.cli(&["retry", "right", "--confirm", "bad"], 2)["error"]["code"],
        "invalid_request"
    );
    cancel_retry(dir, "right");
    std::fs::create_dir(dir.home.path().join("observer")).unwrap();
    outside(dir, id);
    let mut watch = Terminal::open(dir, &["watch", "--run", id]);
    watch.expect("Retry");
    watch.input.write_all(b"kR").unwrap();
    let prompt = watch.expect_frame("New session");
    assert!(
        prompt.contains("1:-left:1")
            && prompt.contains("▶ 1  Continue session")
            && !prompt.contains("private-network"),
        "{prompt}"
    );
    watch.input.write_all(b"2").unwrap();
    watch.expect("▶ 2  New session");
    watch.input.write_all(b"\x1b").unwrap();
    watch.expect("Retry");
    assert_eq!(start["cursor"], status()["cursor"]);
    watch.input.write_all(b"R").unwrap();
    watch.expect("Continue session");
    watch.input.write_all(b"2").unwrap();
    watch.expect_frame("▶ 2  New session");
    dir.cli(&["stop", "--run", id], 0);
    watch.input.write_all(b"\r").unwrap();
    watch.expect("open the proposal again with R");
    assert_eq!(super::provider_calls(dir, "-left").len(), 1);
    let token = proposal["data"]["confirmation"].as_str().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(
            &dir.start(&[
                "retry",
                "--run",
                id,
                "--confirm",
                token,
                "--json",
                "--",
                "-left"
            ])
            .wait(2)
        )
        .unwrap()["error"]["code"],
        "version_conflict"
    );
    watch.input.write_all(b"R").unwrap();
    watch.expect("Resume the run and retry the step");
    watch.input.write_all(b"2").unwrap();
    watch.expect_frame("▶ 2  New session");
    watch.input.write_all(b"\r").unwrap();
    // The footer tells that q and Ctrl+C now address the driver.
    watch.expect("Detach");
    until(|| {
        let s = status();
        s["attention"].as_array().unwrap().len() == 1 && s["running"] == json!([])
    });
    assert_eq!(status()["attention"][0]["nodeId"], "right");
    watch.input.write_all(b"\r").unwrap();
    watch.expect("attempt 2 of 2");
    watch.input.write_all(b"[").unwrap();
    watch.expect("attempt 1 of 2");
    watch.input.write_all(b"]").unwrap();
    watch.expect("attempt 2 of 2");
    let p = dir.cli(&["retry", "right", "--run", id], 3);
    let peers = [0, 1].map(|i| {
        let token = p["data"]["sessionChoices"][i]["confirmation"]
            .as_str()
            .unwrap();
        dir.start(&["retry", "right", "--run", id, "--confirm", token, "--json"])
    });
    let mut codes = peers.map(|mut p| p.wait_for_exit().code().unwrap());
    codes.sort();
    assert_eq!(codes, [0, 2]);
    watch.finish(0);
    assert_eq!(super::provider_calls(dir, "-left").len(), 2);
    assert_eq!(super::provider_calls(dir, "right").len(), 2);
    let events = dir.start(&["events", "--run", id, "--json"]).wait(0);
    assert!(!events.contains(token) && !events.contains("confirmation"));
    let schema = dir.cli(&["get", "events"], 0);
    let retries: Vec<_> = events
        .lines()
        .map(|line| {
            let mut row = serde_json::from_str::<Value>(line).unwrap();
            if row["data"]["event"]["type"] == "retry" {
                super::validate(&schema["data"]["resultSchema"], &row);
            }
            row["data"]["event"].take()
        })
        .filter(|e| e["type"] == "retry")
        .collect();
    assert_eq!(retries.len(), 2);
    assert_eq!(retries[0]["resume"], true);
    assert_eq!(retries[0]["sessionMode"], "new");
    assert_eq!(retries[1]["resume"], false);
    let called = super::provider_calls(dir, "right");
    let continued = called[1]["argv"]
        .as_array()
        .unwrap()
        .contains(&json!("resume"));
    assert_eq!(
        retries[1]["sessionMode"],
        if continued { "continue" } else { "new" }
    );
    let detail = dir.cli(&["inspect", "--run", id, "--attempt", "1:-left:2"], 0);
    assert_eq!(detail["data"]["session"], "fresh--left");
    assert_eq!(detail["data"]["requestedSession"], Value::Null);
    let calls = super::provider_calls(dir, "-left");
    assert!(
        calls[1]["task"]["protocol"]
            .as_str()
            .unwrap()
            .contains("retry")
    );
    assert!(!calls[1]["task"].to_string().contains("private-network"));
    assert_eq!(
        detail["data"]["retry"],
        json!({"kind":"manual","attemptId":"1:-left:1"})
    );

    // Take the lease from watch again. A detached driver must release
    // it at the remaining failure, while Ctrl+C must record Stop.
    for detach in [true, false] {
        let failed = dir.cli(&["run", "--workflow", "two"], 1);
        let run = failed["runId"].as_str().unwrap();
        let mut screen = Terminal::open(dir, &["watch", "--run", run]);
        screen.expect("Retry");
        screen.input.write_all(b"R").unwrap();
        screen.expect_frame("Agent retry");
        screen.input.write_all(b"\r").unwrap();
        if !screen.expect("Detach").contains("Done") {
            screen.expect("Done");
        }
        if detach {
            let status = dir.cli(&["status", "--run", run], 0);
            let remaining = status["data"]["attention"][0]["nodeId"].as_str().unwrap();
            let key = if remaining == "right" { b"jR" } else { b"kR" };
            screen.input.write_all(key).unwrap();
            screen.expect("Continue session");
            screen.input.write_all(b"2").unwrap();
            screen.expect("▶ 2  New session");
            screen.input.write_all(b"\x1b").unwrap();
            screen.expect("Detach");
            screen.input.write_all(b"q").unwrap();
            screen.expect(&format!("ap watch --run {run}"));
        } else {
            screen.input.write_all(b"\x03").unwrap();
        }
        screen.finish(0);
        let status = || dir.cli(&["status", "--run", run], 0)["data"].take();
        until(|| status()["live"] == false);
        assert_eq!(status()["mode"], if detach { "normal" } else { "stopped" });
        dir.cli(&["cancel", "--run", run], 0);
    }

    dir.write(
        "workflows/solo.toml",
        "version=1\n[[nodes]]\nid='solo'\nuses='agent@1'",
    );
    let failed = dir.cli(&["run", "--workflow", "solo"], 1);
    let run = failed["runId"].as_str().unwrap();
    let mut terminal = Terminal::open(dir, &["retry", "solo", "--run", run]);
    terminal.expect("▶ 1  Continue session");
    terminal.input.write_all(b"2").unwrap();
    terminal.expect("▶ 2  New session");
    terminal.input.write_all(b"\r").unwrap();
    terminal.finish(0);
    let info = dir.cli(&["inspect", "--run", run, "--attempt", "1:solo:2"], 0);
    assert_eq!(info["data"]["session"], "fresh-solo");
}

pub(super) fn outside(dir: &Sandbox, id: &str) {
    let mut screen = Terminal::at(
        dir,
        &["watch", "--run", id],
        &dir.home.path().join("observer"),
    );
    screen.expect("Open");
    screen.input.write_all(b"Rpsc").unwrap();
    screen.expect("Read only");
    screen.input.write_all(b"q").unwrap();
    screen.finish(0);
}

// A slow source must not hold the driver, and a reply that comes after a
// cancellation must not reach the queue. Only a live screen has such a reply.
pub(super) fn source() {
    use serde_json::json;
    let dir = Sandbox::new();
    std::fs::create_dir(dir.root.path().join("no-tools")).unwrap();
    super::install_provider(
        &dir,
        "issues",
        r#"#!/usr/bin/perl
sub touch { open my $f, '>>', shift or die; print $f "$$\n"; close $f }
touch('reads');
if (-e 'hold') { touch('reader'); select undef, undef, undef, 0.01 until -e 'release' }
open my $reply, '<', 'reply' or die; print <$reply>;
"#,
    );
    super::install_provider(
        &dir,
        "work",
        r#"#!/usr/bin/perl
use JSON::PP;
my $issue = decode_json(do {local $/; <STDIN>})->{inputs}{issue};
select undef, undef, undef, 0.01 until -e "$ENV{HOME}/done-$issue";
print encode_json({status=>"completed", message=>"ok", outputs=>{}});
"#,
    );
    dir.write(
        "autopilot.toml",
        r#"version=2
[execution]
maxParallel=2
[sources.jira]
adapter="external"
argv=["issues"]
workflow="work"
inputs.issue={from="key"}
[operations."work@1"]
kind="external"
argv=["work"]
inputs.issue={type="string"}
"#,
    );
    dir.write(
        "workflows/work.toml",
        "version=1\ninputs=['issue']\n[[nodes]]\nid='work'\nuses='work@1'\ninputs.issue={from='input.issue'}",
    );
    let path = |name: &str| dir.root.path().join(name);
    let lines = |name: &str| match std::fs::read_to_string(path(name)) {
        Ok(text) => text.lines().map(str::to_owned).collect::<Vec<_>>(),
        Err(_) => Vec::new(),
    };
    let reply = |keys: &[&str]| {
        let items: Vec<_> = keys.iter().map(|k| json!({"key":k,"text":k})).collect();
        dir.write("reply", &json!({"version":1,"items":items}).to_string());
    };
    let hold = || {
        for name in ["release", "reader"] {
            let _ = std::fs::remove_file(path(name));
        }
        dir.write("hold", "");
    };
    let proceed = || {
        std::fs::remove_file(path("hold")).unwrap();
        dir.write("release", "");
    };
    // The program is there. Returns its PID.
    let started = || {
        until(|| !lines("reader").is_empty());
        super::Pid::from_raw(lines("reader")[0].parse().unwrap())
    };
    let stopped = |pid| until(|| super::kill(pid, None).is_err());
    let keys = || {
        let queue = dir.cli(&["queue"], 0)["data"].take();
        let jobs = queue["jobs"].as_array().unwrap().clone();
        jobs.iter()
            .filter_map(|j| Some(j["source"]["key"].as_str()?.to_owned()))
            .collect::<Vec<_>>()
    };
    let live = || dir.cli(&["status"], 0)["data"]["live"] == true;

    for issue in ["M1", "M2"] {
        let input = format!("issue={issue}");
        dir.cli(&["add", "--workflow", "work", "--input", &input], 0);
    }
    let mut driver = Terminal::open(&dir, &["run"]);
    driver.expect("Detach");
    until(|| {
        dir.cli(&["status"], 0)["data"]["running"]
            .as_array()
            .unwrap()
            .len()
            == 2
    });
    let mut observer = Terminal::open(&dir, &["watch"]);
    observer.expect("Quit");

    let add = b":add --source=jira --all\r";
    let mut saved = Vec::new();
    for (screen, pair) in [
        (&mut driver, ["Z-101", "A-20"]),
        (&mut observer, ["Y-1", "B-2"]),
    ] {
        // Esc in a preview. The driver takes a result meanwhile.
        reply(&pair);
        hold();
        screen.input.write_all(add).unwrap();
        let page = screen.expect("Reading the records");
        assert!(page.contains("Source jira"), "{page}");
        let pid = started();
        if saved.is_empty() {
            std::fs::write(dir.home.path().join("done-M1"), "").unwrap();
            until(|| {
                let jobs = dir.cli(&["queue"], 0)["data"]["jobs"].take();
                jobs[0]["progress"]["kind"] == "completed"
            });
            super::kill(pid, None).unwrap();
        }
        screen.input.write_all(b"\x1b").unwrap();
        screen.expect("Select");
        stopped(pid);
        proceed();
        assert!(live() && keys() == saved);

        // A preview reads once, whatever the screen redraws afterwards.
        screen.input.write_all(add).unwrap();
        let page = screen.expect("y confirm");
        let page = if page.contains(pair[1]) {
            page
        } else {
            page + &screen.expect(pair[1])
        };
        assert!(page.find(pair[0]).unwrap() < page.find(pair[1]).unwrap());
        let reads = lines("reads").len();
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(lines("reads").len(), reads);

        // Another order of the new records is another proposal.
        reply(&[pair[1], pair[0]]);
        screen.input.write_all(b"y").unwrap();
        screen.expect("version_conflict");
        assert_eq!(lines("reads").len(), reads + 1);
        assert_eq!(keys(), saved);

        // Esc in a confirmation keeps the proposal on the screen.
        screen.input.write_all(b"\x1b").unwrap();
        screen.expect("Select");
        screen.input.write_all(add).unwrap();
        screen.expect("y confirm");
        hold();
        screen.input.write_all(b"y").unwrap();
        screen.expect("once more");
        let pid = started();
        screen.input.write_all(b"\x1b").unwrap();
        screen.expect("y confirm");
        stopped(pid);
        proceed();
        assert!(live() && keys() == saved);
        screen.input.write_all(b"y").unwrap();
        screen.expect("The queue is updated");
        saved.extend([pair[1].to_owned(), pair[0].to_owned()]);
        assert_eq!(keys(), saved);
    }

    // Ctrl+C keeps its meaning in both roles. Neither takes the late reply.
    reply(&["LATE"]);
    hold();
    observer.input.write_all(add).unwrap();
    observer.expect("Reading the records");
    let pid = started();
    observer.input.write_all(b"\x03").unwrap();
    observer.finish(0);
    stopped(pid);
    assert!(live());
    for stop in [false, true] {
        hold();
        let reads = lines("reads").len();
        driver.input.write_all(add).unwrap();
        driver.expect("Reading the records");
        let pid = started();
        if stop {
            dir.cli(&["stop"], 0);
        } else {
            driver.input.write_all(b"\x03").unwrap();
        }
        driver.finish(3);
        stopped(pid);
        proceed();
        assert!(!live() && keys() == saved);
        if !stop {
            driver = Terminal::open(&dir, &["resume"]);
            driver.expect("Detach");
        }
        assert_eq!(lines("reads").len(), reads + 1);
    }
}

// Only a PTY exercises a live replacement while an approval is being edited.
fn approval_invalidation() {
    let dir = Sandbox::new();
    dir.copy("scenarios/approval");
    dir.write(
        "approval.pl",
        r#"
use JSON::PP;
my $r=decode_json(do {local $/; <STDIN>});
my ($id,$n)=($r->{nodeId},(split /:/,$r->{attemptId})[-1]);
my $out;
if ($id eq 'C' || $id eq 'D') {
    if ($id eq 'D' && $n==1) {until(-e "return"){select undef,undef,undef,0.01}}
    $out={accepted => ($id eq 'D' ? $n>1 : $n!=2) ? JSON::PP::true : JSON::PP::false};
} elsif ($id eq 'E') {
    $out={out=>"receipt"};
} else {
    if ($id eq 'Z' && $n==2) {until(-e "repair"){select undef,undef,undef,0.01}}
    $out={text=>"$id edition $n"};
}
print encode_json({status=>"completed",message=>"done",outputs=>$out});
"#,
    );
    let mut run = Terminal::open(&dir, &["run", "--workflow", "early"]);
    run.expect("Publish article?");
    let first = dir.cli(&["inbox"], 0);
    let id = first["runId"].as_str().unwrap();
    let old = first["data"][0]["requestId"].as_str().unwrap();
    let v1 = first["data"][0]["revision"].as_str().unwrap();
    let other = first["data"][1]["requestId"].as_str().unwrap();
    let mut watch = Terminal::open(&dir, &["watch", "--run", id]);
    watch.expect("Quit");
    watch.input.write_all(b"?").unwrap();
    let original = watch.expect("A edition 1");
    assert!(original.contains(v1), "{original}");
    watch.input.write_all(b"a").unwrap();
    watch.expect(&format!("Approve version {v1}?"));
    // Keep another observer on Q1 across both updates. Its pending Enter
    // may be handled against the old snapshot or after a skipped frame.
    let mut behind = Terminal::open(&dir, &["watch", "--run", id]);
    behind.expect("Quit");
    behind.input.write_all(b"?a").unwrap();
    behind.expect(&format!("Approve version {v1}?"));
    let pid = super::Pid::from_raw(behind.child.id() as i32);
    super::freeze(&dir, pid);

    dir.write("return", "");
    let closed = watch.expect("No answer is needed now");
    assert!(
        closed.contains("withdrawn without an answer")
            && closed.contains("D returned Z for repair")
            && closed.contains(old),
        "{closed}"
    );
    assert_eq!(
        dir.cli(&["show", old, "--run", id], 2)["error"]["code"],
        "stale_request"
    );
    dir.write("repair", "");
    let ready = watch.expect("to go to it");
    let pending = dir.cli(&["inbox", "--run", id], 0);
    assert_eq!(pending["data"][0]["requestId"], other);
    let fresh = pending["data"][1]["requestId"].as_str().unwrap();
    let show = dir.cli(&["show", fresh, "--run", id], 0);
    let v2 = show["data"]["revision"].as_str().unwrap();
    assert_ne!(v1, v2);
    assert!(
        ready.contains(fresh) && ready.contains(v2) && !ready.contains("A edition 2"),
        "{ready}"
    );
    behind.input.write_all(b"\r").unwrap();
    super::kill(pid, super::Signal::SIGCONT).unwrap();
    let skipped = behind.expect("A edition 1");
    assert!(
        skipped.contains(v1)
            && skipped.contains(old)
            && skipped.contains(fresh)
            && skipped.contains(v2),
        "{skipped}"
    );
    behind.input.write_all(b"q").unwrap();
    behind.finish(0);

    watch.input.write_all(b"\r?").unwrap();
    let opened = watch.expect("A edition 2");
    assert!(
        opened.contains(v2) && !opened.contains("Independent?"),
        "{opened}"
    );
    assert_eq!(dir.cli(&["inbox", "--run", id], 0)["data"], pending["data"]);
    assert_eq!(
        dir.cli(&["answer", old, "--approve", "--run", id], 2)["error"]["code"],
        "stale_request"
    );
    watch.input.write_all(b"a\r").unwrap();
    watch.expect(&format!("Answer {fresh} is recorded"));
    let timeline = dir.start(&["events", "--run", id, "--timeline"]).wait(0);
    for part in [
        v1,
        v2,
        &format!("{old} withdrawn"),
        &format!("{fresh} answered"),
        "D returned Z for repair",
    ] {
        assert!(timeline.contains(part), "{timeline}");
    }
    watch.input.write_all(b"q").unwrap();
    watch.finish(0);
    dir.cli(&["answer", other, "--approve", "--run", id], 0);
    run.expect("✓ Completed");
    run.finish(0);
}

pub(super) fn interactive(dir: &Sandbox) {
    approval_invalidation();
    dir.write(
        "autopilot.toml",
        r#"
version = 2
[execution]
maxParallel = 2
[operations."build@1"]
kind = "command"
argv = ["/bin/echo", "ok"]
[operations."review@1"]
kind = "external"
argv = ["/usr/bin/perl", "review.pl"]
[operations."prepare@1"]
kind = "external"
argv = ["/usr/bin/perl","-e",'local $/; <STDIN>; print q|{"status":"completed","message":"done","outputs":{"draft":"edition"}}|']
outputs.draft = {type="string"}
[operations."approve@1"]
kind = "approval"
"#,
    );
    dir.write(
        "workflows/feature.toml",
        r#"
version = 1
[[nodes]]
id = "write"
uses = "build@1"
[[nodes]]
id = "lint"
uses = "build@1"
after = ["write"]
[[nodes]]
id = "check"
uses = "build@1"
after = ["write"]
[[nodes]]
id = "review"
uses = "review@1"
after = ["lint", "check"]
"#,
    );
    dir.write(
        "review.pl",
        r#"
use JSON::PP;
my $request = decode_json(do { local $/; <STDIN> });
print encode_json($request->{answer} eq "ready"
    ? {status => "completed", message => "Accepted"}
    : {status => "blocked", message => "Review now?"});
"#,
    );

    let mut run = Terminal::open(dir, &["run", "--workflow", "feature"]);
    let screen = run.expect("Review now?");
    assert!(screen.contains("Stop") && screen.contains("Detach"));
    assert!(screen.contains("├─╮") && screen.contains("├─╯"));
    assert!(screen.contains("perl") && !screen.contains("history"));

    let mut watch = Terminal::open(dir, &["watch", "--workflow", "feature"]);
    let view = watch.expect("Review now?");
    assert!(view.contains("Quit") && !view.contains("Detach"));
    assert!(
        view.contains("review") && view.contains(" of 4 steps"),
        "{view}"
    );
    watch.input.write_all(b"q").unwrap();
    watch.finish(0);

    // Right goes down to the session of the step and left returns. Raw arrow
    // sequences must stay out of a typed response. An empty one is not sent.
    run.input.write_all(b"\x1b[C").unwrap();
    run.expect("Scroll");
    run.input.write_all(b"\x1b[D").unwrap();
    run.expect("Open");
    run.input
        .write_all(b"?\r\rpsc\x7f\x7f\x7fre\x1b[Cady\r")
        .unwrap();
    run.expect("✓ Completed");
    run.finish(0);
    assert_eq!(dir.cli(&["status"], 0)["data"]["counts"]["attempts"], 5);

    // A final approval can close the driver before the next repaint.
    dir.write(
        "workflows/last.toml",
        r#"version=1
[[nodes]]
id="prepare"
uses="prepare@1"
[[nodes]]
id="last"
uses="approve@1"
inputs.subject={from="prepare.draft"}
inputs.question={value="Final approval?"}
"#,
    );
    let mut last = Terminal::open(dir, &["run", "--workflow", "last"]);
    last.expect("Final approval?");
    let pending = dir.cli(&["inbox"], 0);
    let request = pending["data"][0]["requestId"].as_str().unwrap();
    last.input.write_all(b"?a\r").unwrap();
    let final_frame = last.expect("✓ Completed");
    assert!(
        final_frame.contains(&format!("Answer {request} is recorded.")),
        "{final_frame}"
    );
    last.finish(0);

    let mut stopped = Terminal::open(dir, &["run", "--workflow", "feature"]);
    stopped.expect("Review now?");
    stopped.input.write_all(b"\x03").unwrap();
    stopped.finish(3);
    let saved = dir.cli(&["status", "--workflow", "feature"], 0);
    assert_eq!(saved["data"]["mode"], "stopped");
    let id = saved["runId"].as_str().unwrap();
    let pending = dir.cli(&["inbox", "--run", id], 0);
    let question = pending["data"][0]["requestId"].as_str().unwrap();
    let mut resumed = Terminal::open(dir, &["resume", "--run", id]);
    let screen = resumed.expect("Review now?");
    assert!(screen.contains("Detach"), "{screen}");
    resumed.input.write_all(b"q").unwrap();
    resumed.expect(&format!("ap watch --run {id}"));
    resumed.finish(0);
    drop(resumed);

    // A detached driver must still accept a peer's answer at an idle
    // question without a second resume, even after its terminal is gone.
    assert_eq!(dir.cli(&["status", "--run", id], 0)["data"]["live"], true);
    let answered = dir.cli(&["answer", question, "--run", id, "--text", "ready"], 0);
    assert_eq!(answered["data"]["needsResume"], false);
    dir.cli(
        &[
            "wait",
            "--run",
            id,
            "--for",
            "completed",
            "--timeout",
            "60s",
        ],
        0,
    );

    // Losing the master also makes terminal cleanup and the final report
    // unable to rely on the display. Deliver the shell's hangup explicitly.
    let mut lost = Terminal::open(dir, &["run", "--workflow", "feature"]);
    lost.expect("Review now?");
    let pid = nix::unistd::Pid::from_raw(lost.child.id() as i32);
    nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGHUP).unwrap();
    lost.input = tempfile::tempfile().unwrap();
    until(|| lost.child.try_wait().unwrap().is_some());
    assert_eq!(lost.child.wait().unwrap().code(), Some(3));

    let saved = dir.cli(&["status", "--workflow", "feature"], 0);
    assert_eq!(saved["data"]["mode"], "stopped");
    let id = saved["runId"].as_str().unwrap();
    dir.cli(&["cancel", "--run", id], 0);

    // A killed launcher cannot forward SIGHUP. Its driver must neither
    // consume the shell's input nor treat the crash as an intentional q.
    let mut orphan = Terminal::open(dir, &["run", "--workflow", "feature"]);
    orphan.expect("Review now?");
    orphan.child.kill().unwrap();
    orphan.child.wait().unwrap();
    let status = || dir.cli(&["status", "--workflow", "feature"], 0);
    until(|| status()["data"]["live"] == false);
    let saved = status();
    assert_eq!(saved["data"]["mode"], "stopped");
    orphan.assert_restored();
    let id = saved["runId"].as_str().unwrap();
    dir.cli(&["cancel", "--run", id], 0);
}

// Only a real terminal distinguishes an isolated Esc from an arrow sequence.
pub(super) fn missing_tool(dir: &Sandbox) {
    let mut watch = Terminal::open(dir, &["watch"]);
    watch.expect("./missing-review-tool");
    watch.input.write_all(b"q").unwrap();
    watch.finish(0);
}

// The question belongs to the acceptance step itself, so its own state differs
// from the one of a step held by an earlier question.
pub(super) fn stopped_integration(dir: &Sandbox) {
    let mut watch = Terminal::open(dir, &["watch"]);
    watch.expect("Waits for 010, it has stopped");
    watch.input.write_all(b"q").unwrap();
    watch.finish(0);
}

// On a closed run no new event can mask a missed redraw after Esc.
// The author's commit exists before its check, so it is not a candidate yet.
pub(super) fn commit(dir: &Sandbox, run: &str) {
    let mut watch = Terminal::open(dir, &["watch", "--run", run]);
    watch.expect("Open");
    watch.input.write_all(b"\r").unwrap();
    // The cursor waits on the snapshot that asks the owner.
    watch.expect("candidate");
    watch.input.write_all(b"j\r").unwrap();
    watch.expect("exit 1");
    watch.input.write_all(b"[[").unwrap();
    let screen = watch.expect("not checked yet");
    assert!(!screen.contains("is ready"), "{screen}");
    watch.input.write_all(b"q").unwrap();
    watch.finish(0);
}

// Only a PTY can show which task Enter opens after the selected job
// changes generation and an audit moves into its previous row.
pub(super) fn regroup(dir: &Sandbox) {
    let mut watch = Terminal::open(dir, &["watch"]);
    let queue = watch.expect("Start → ap run");
    assert!(queue.contains("Waits for M1-1"), "{queue}");
    watch.input.write_all(b"jj\r").unwrap();
    let graph = watch.expect("Clean up");
    assert!(graph.contains("020"), "{graph}");

    dir.cli(&["add", "020", "--replace", "--workflow", "fix"], 0);
    watch.expect("M1-1");
    watch.input.write_all(b"\r").unwrap();
    let graph = watch.expect("Clean up");
    assert!(graph.contains("020") && graph.contains("export"), "{graph}");
    watch.input.write_all(b"q").unwrap();
    watch.expect("\x1b[?1049l");
    watch.finish(0);
}

pub(super) fn completed_queue(dir: &Sandbox) {
    let mut watch = Terminal::open(dir, &["watch"]);
    let screen = watch.expect("Open");
    let status = dir.cli(&["status"], 0);
    let steps = &status["data"]["counts"]["steps"];
    let ready = steps["succeeded"].as_u64().unwrap() + steps["skipped"].as_u64().unwrap();
    let count = format!("{ready} of {}", steps["total"]);
    assert!(dir.start(&["status"]).wait(0).contains(&count));

    // A person gets the outcome and one way to take the result, an agent the rest.
    let series = &status["data"]["gitResult"];
    let mut card = Terminal::open(dir, &["status"]);
    let text = card.expect("ap watch");
    card.finish(0);
    let (merge, save) = (
        text.contains(series["apply"].as_str().unwrap()),
        text.contains(series["save"].as_str().unwrap()),
    );
    assert!(text.contains(&count) && merge != save, "{text}");
    assert_eq!(merge, series["branchWarning"].is_null(), "{text}");
    assert!(!text.contains("Mode ") && !text.contains(status["runId"].as_str().unwrap()));
    // The queue is measured in tasks and shows each of them by its spec.
    assert!(
        screen.contains("3") && screen.contains(" of 3 jobs"),
        "{screen}"
    );
    assert!(screen.contains("030") && screen.contains("three"));
    assert!(!screen.contains("architecture") && !screen.contains("J3"));

    // The logo can finish drawing after the first frame of the queue.
    if !screen.contains("▄███") {
        watch.expect("▄███");
    }

    // Down, then right: the arrows alone lead into a task and its step.
    watch.input.write_all(b"\x1b[B\x1b[C").unwrap();
    let graph = watch.expect("architecture");
    assert!(graph.contains("020") && graph.contains("two"), "{graph}");
    watch.input.write_all(b"\x1b[C").unwrap();
    watch.expect("Scroll");
    watch.input.write_all(b"\x1b[D").unwrap();
    watch.expect("architecture");
    watch.input.write_all(b"?").unwrap();
    watch.expect("There are no open questions");
    watch.input.write_all(b"\x1b").unwrap();
    watch.expect("architecture");
    watch.input.write_all(b"\x1b").unwrap();
    // Only changed rows are repainted. The header is the same on both pages.
    watch.expect("three");

    // Returning to the queue keeps the cursor on the second task.
    watch.input.write_all(b"\r").unwrap();
    let graph = watch.expect("architecture");
    assert!(graph.contains("020"), "{graph}");
    watch.input.write_all(b"q").unwrap();

    // Drain the PTY until the alternate screen is restored. Otherwise the
    // last redraw can fill the buffer before the child reads q.
    watch.expect("\x1b[?1049l");
    watch.finish(0);
}

// A simulated executor cannot split writes on live pipes or reveal a watch
// that waits for process exit, mixes attempts or interprets terminal escapes.
pub(super) fn agents(dir: &Sandbox) {
    until(|| dir.root.path().join("partial-ready").exists());
    let mut watch = Terminal::open(dir, &["watch", "--workflow", "two"]);
    watch.expect("Open");
    watch.input.write_all(b"k\r").unwrap();
    let codex = watch.expect("cargo check --offline");
    assert!(!codex.contains("piece") && !codex.contains("src/second.rs"));
    assert!(codex.contains("progress 124") && !codex.contains("#tool-one"));
    assert!(codex.contains("$ cargo check --offline"));
    assert!(!codex.contains("/bin/zsh") && !codex.contains("CARGO_"));
    assert!(!codex.contains("echo extra"));

    watch.input.write_all(b"\r").unwrap();
    watch.expect("end-of-command");
    watch.input.write_all(&[b'k'; 36]).unwrap();
    let expanded = watch.expect("CARGO_TARGET_DIR");
    assert!(expanded.contains("/bin/zsh -lc") && expanded.contains("CARGO_NET_OFFLINE"));
    watch.input.write_all(b"\rG").unwrap();
    watch.expect("cargo check --offline");

    assert!(!codex.contains("progress 100"));
    watch.input.write_all(&[b'k'; 60]).unwrap();
    let beginning = watch.expect("progress 100");
    assert!(!beginning.contains("never-record-901487"));

    let status = dir.cli(&["status", "--workflow", "two"], 0);
    let id = status["runId"].as_str().unwrap();
    for (key, call) in [("1:one:1", "tool-one"), ("1:two:1", "tool-two")] {
        let a = dir.cli(&["inspect", "--run", id, "--attempt", key], 0);
        assert_eq!(a["data"]["current"]["callId"], call);
        let logs = dir.cli(&["logs", "--run", id, "--attempt", key, "--tail", "1"], 0);
        let records: Vec<_> = logs["data"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["kind"] != "notice" && r["kind"] != "gap")
            .collect();
        assert_eq!(records.len(), 1, "{logs}");
        assert_eq!(records[0]["callId"], call, "{logs}");
        if call == "tool-one" {
            let raw = records[0]["line"].as_str().unwrap();
            assert!(raw.starts_with("$ /bin/zsh -lc 'export CARGO_NET_OFFLINE="));
            assert!(raw.ends_with("end-of-command'"));
        }
        assert!(!logs.to_string().contains("never-record-901487"));
    }
    let timeline = dir
        .start(&["events", "--timeline", "--run", id, "--json"])
        .wait(0);
    let last = timeline
        .lines()
        .filter_map(|line| {
            let mut doc: serde_json::Value = serde_json::from_str(line).unwrap();
            let row = doc["data"].take();
            matches!(row["kind"].as_str(), Some("message" | "tool" | "result")).then_some(row)
        })
        .next_back()
        .unwrap();
    let broad = dir.cli(&["logs", "1", "--run", id, "--tail", "1"], 0);
    let mut visible = broad["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| !matches!(r["kind"].as_str(), Some("notice" | "gap")));
    let row = visible.next().unwrap();
    assert!(visible.next().is_none() && row.get("directory").unwrap().is_null());
    assert_eq!(row["attemptId"], last["attemptId"]);
    assert_eq!(row["callId"], last["callId"]);
    dir.write("finish-line", "");
    watch.input.write_all(b"G").unwrap();
    watch.expect("1 command");
    watch.input.write_all(b"\r").unwrap();
    let completed = watch.expect("piece complete");
    assert!(completed.contains("✓ Result  #tool-one"));
    let after = dir.cli(&["status", "--run", id], 0);
    assert_eq!(after["data"]["cursor"], status["data"]["cursor"]);
    assert_eq!(
        after["data"]["executors"][0]["lastActivity"]["success"],
        true
    );
    assert_eq!(
        after["data"]["executors"][0]["current"]["status"],
        "unknown"
    );
    watch.input.write_all(b"\x1b").unwrap();
    watch.expect("Open");

    // Both Enter keys can arrive in one PTY read, before the first session frame.
    watch.input.write_all(b"j\r\r").unwrap();
    let claude = watch.expect("✓ Result  #parallel");
    assert!(claude.contains("#tool-two Read src/second.rs"), "{claude}");
    assert!(!claude.contains("piece complete") && !claude.contains("never-record-901487"));
    assert!(claude.contains("[1/3] Checking ") && !claude.contains("\x1b[2Jproject"));

    // The last record closes the parallel call. The first read is still active.
    watch.input.write_all(b"\r").unwrap();
    let summary = watch.expect("Now  Read file src/second.rs");
    assert!(summary.contains("2 file reads"), "{summary}");

    watch.input.write_all(b"q").unwrap();
    watch.expect("\x1b[?1049l");
    watch.finish(0);
}

// The persisted decision and the current run state must both be clear
// when opening a fresh terminal after the owner has already answered.
pub(super) fn approved_retry(dir: &Sandbox, run: &str) {
    let mut watch = Terminal::open(dir, &["watch", "--run", run]);
    let graph = watch.expect(&format!("ap resume --run {run}"));
    assert!(
        graph.contains("Stopped") && graph.contains("Reconciliation is needed"),
        "{graph}"
    );
    watch.input.write_all(b"\r").unwrap();
    let session = watch.expect("Retry approved");
    assert!(session.contains("The process has stopped"), "{session}");
    assert_eq!(session.matches("Allow one retry").count(), 1, "{session}");
    watch.input.write_all(b"q").unwrap();
    watch.finish(0);
}

// Only a kernel PTY can prove EAGAIN before the first child exits, while
// cancellation and dispatch still have to work on that very same terminal.
pub(super) fn backpressure(dir: &Sandbox) {
    dir.write(
        "autopilot.toml",
        r#"version=2
[operations."first@1"]
kind="command"
argv=["/bin/sh","-c","touch first; while test ! -e release; do sleep 0.05; done"]
[operations."second@1"]
kind="command"
argv=["/bin/sh","-c","touch second; sleep 300"]
"#,
    );
    dir.write(
        "workflows/flow.toml",
        r#"version=1
[[nodes]]
id="one"
uses="first@1"
[[nodes]]
id="two"
uses="second@1"
after=["one"]
"#,
    );
    let mut run = Terminal::open(dir, &["run", "--workflow", "flow"]);
    run.expect("Running");
    until(|| dir.root.path().join("first").exists());
    let status = || dir.cli(&["status", "--workflow", "flow"], 0)["data"].clone();

    run.fill_output(|| assert_eq!(status()["executors"][0]["nodeId"], "one"));

    dir.write("release", "");
    until(|| dir.root.path().join("second").exists());
    run.input.write_all(b"\x03").unwrap();
    until(|| status()["mode"] == "stopped");
    run.finish(3);
}

// Only a real PTY can prove that q releases the invoking process, restores
// the terminal, and leaves the original command running after a hangup.
pub(super) fn clean(dir: &Sandbox, id: &str, crash: bool) {
    let mut screen = Terminal::open(dir, &["clean", "--run", id]);
    screen.expect("Type yes");
    screen.input.write_all(b"yes\n").unwrap();
    if crash {
        assert!(screen.child.wait().unwrap().code().is_none());
    } else {
        screen.finish(0);
    }
}

pub(super) fn background(dir: &Sandbox) {
    dir.write(
        "autopilot.toml",
        r#"version=2
[execution]
maxParallel=2
[notifications]
channels=["terminal"]
[operations."go@1"]
kind="command"
argv=["/usr/bin/perl","-e",'alarm 300; open my $f,">>","starts" or die; print $f "started\n"; close $f; until (-e "finish") { select undef,undef,undef,.02 }']
[operations."after@1"]
kind="command"
argv=["/bin/sh","-c","touch next"]
"#,
    );
    dir.write(
        "workflows/job.toml",
        r#"version=1
[[nodes]]
id="job"
uses="go@1"
[[nodes]]
id="next"
uses="after@1"
after=["job"]
"#,
    );
    let tmp = tempfile::Builder::new()
        .prefix("ap-t-")
        .tempdir_in("/tmp")
        .unwrap();
    let mut run = Terminal::at_with_tmp(
        dir,
        &["run", "--workflow", "job"],
        dir.root.path(),
        Some(tmp.path()),
    );
    run.expect("Running");
    let starts = dir.root.path().join("starts");
    until(|| starts.exists());
    let sock = std::fs::read_dir(tmp.path())
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path().join("s"))
        .find(|path| path.exists())
        .expect("foreground socket");
    let _stalled = std::os::unix::net::UnixStream::connect(&sock).unwrap();
    let before = dir.cli(&["status", "--workflow", "job"], 0);
    let id = before["runId"].as_str().unwrap();
    run.input.write_all(b"c").unwrap();
    run.expect("Cancel and clean");
    run.input.write_all(b"\x1b").unwrap();
    run.expect("Running");
    run.input.write_all(b"p").unwrap();
    run.expect("New steps paused · finishing 1");
    run.input.write_all(b"s\r").unwrap();
    run.expect("Keep running in the background");
    run.input.write_all(b"q").unwrap();
    run.expect(&format!("ap watch --run {id}"));
    run.finish(0);
    drop(run);

    let status = dir.cli(&["status", "--run", id], 0);
    assert_eq!(status["data"]["live"], true);
    assert_eq!(
        status["data"]["cursor"],
        before["data"]["cursor"].as_u64().unwrap() + 1
    );
    let mut watch = Terminal::open(dir, &["watch", "--run", id]);
    watch.expect("New steps paused · finishing 1");
    watch.input.write_all(b"s").unwrap();
    watch.expect("Close this view");
    dir.write("finish", "");
    watch.expect("Paused · no steps running");
    watch.input.write_all(b"q").unwrap();
    watch.finish(0);
    let mut watch = Terminal::open(dir, &["watch", "--run", id]);
    watch.expect("Paused · no steps running");
    assert!(
        dir.start(&["status", "--run", id])
            .wait(0)
            .contains("Paused · no steps running")
    );
    assert!(!dir.root.path().join("next").exists());
    watch.input.write_all(b"p").unwrap();
    watch.expect("Completed");
    watch.input.write_all(b"\x03").unwrap();
    watch.finish(0);

    dir.cli(
        &[
            "wait",
            "--run",
            id,
            "--for",
            "completed",
            "--timeout",
            "60s",
        ],
        0,
    );
    assert_eq!(std::fs::read_to_string(&starts).unwrap(), "started\n");
    assert!(dir.root.path().join("next").exists());
    until(|| dir.cli(&["status", "--run", id], 0)["data"]["live"] == false);
    let status = dir.cli(&["status", "--run", id], 0);
    assert_eq!(
        status["data"]["notifications"][0]["delivery"]["status"],
        "failed"
    );
    std::fs::remove_file(dir.root.path().join("finish")).unwrap();
    std::fs::remove_file(dir.root.path().join("next")).unwrap();
    for observer in [false, true] {
        std::fs::remove_file(&starts).unwrap();
        let mut screen = Terminal::open(dir, &["run", "--workflow", "job"]);
        screen.expect("Running");
        until(|| starts.exists());
        let id = dir.cli(&["status"], 0)["runId"]
            .as_str()
            .unwrap()
            .to_owned();
        if observer {
            screen.input.write_all(b"q").unwrap();
            screen.finish(0);
            screen = Terminal::open(dir, &["watch", "--run", &id]);
            screen.expect("Running");
        }
        screen.input.write_all(b"s\rs").unwrap();
        let choice = screen.expect("Back without changes");
        assert!(
            choice.contains("Interrupt current steps") && choice.contains("permission"),
            "{choice}"
        );
        screen.input.write_all(b"\x1b").unwrap();
        screen.expect("Pause new steps");
        let state = dir.cli(&["status", "--run", &id], 0);
        assert_eq!(state["data"]["mode"], "normal");
        assert_eq!(state["data"]["counts"]["active"], 1);
        screen.input.write_all(b"s").unwrap();
        screen.expect_frame("Back without changes");
        screen.input.write_all(b"\r\r").unwrap();
        if observer {
            screen.expect("Stopped");
            screen.input.write_all(b"q").unwrap();
            screen.finish(0);
        } else {
            let next = screen.expect(&format!("ap watch --run {id}"));
            assert!(next.contains("press ?"), "{next}");
            screen.finish(3);
        }
        until(|| dir.cli(&["status"], 0)["data"]["live"] == false);
        assert_eq!(dir.cli(&["status"], 0)["data"]["mode"], "stopped");
        let inbox = dir.cli(&["inbox", "--run", &id], 0);
        // The observer can still write the answer when the foreground
        // launcher's socket directory cannot be created.
        let mut again = Terminal::at_with_tmp(
            dir,
            &["watch", "--run", &id],
            dir.root.path(),
            observer.then_some(starts.as_path()),
        );
        again.expect("Review retry and resume");
        again.input.write_all(b"s").unwrap();
        again.expect(&format!("ap stop --run {id}"));
        again.input.write_all(b"?\r").unwrap();
        let choice = again.expect("Leave without answering");
        for fact in [
            "job go@1",
            "Attempt 1:job:1",
            "Version",
            "external action may repeat",
            "Other permitted work",
            "Allow one retry and resume the run",
        ] {
            assert!(choice.contains(fact), "{fact} in {choice}");
        }
        again.input.write_all(b"\x1b").unwrap();
        again.expect("Review retry and resume");
        assert_eq!(dir.cli(&["inbox", "--run", &id], 0), inbox);
        again.input.write_all(b"R").unwrap();
        again.expect_frame("Allow one retry and resume the run");
        again.input.write_all(b"\r").unwrap();
        if observer {
            let failure = again.expect(&format!("Check the run with ap watch --run {id}"));
            assert!(
                failure.contains("is recorded") && failure.contains("Not a directory"),
                "{failure}"
            );
            again.finish(1);
            assert_eq!(dir.cli(&["status"], 0)["data"]["mode"], "stopped");
            approved_retry(dir, &id);
            again = Terminal::open(dir, &["resume", "--run", &id]);
        }
        let driver = again.expect("Detach");
        assert!(driver.contains("Ctrl+C"), "{driver}");
        until(|| std::fs::read_to_string(&starts).unwrap().lines().count() >= 2);
        assert_eq!(
            std::fs::read_to_string(&starts).unwrap(),
            "started\nstarted\n"
        );
        let events = dir.start(&["events", "--run", &id, "--json"]).wait(0);
        let records: Vec<_> = events
            .lines()
            .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()["data"]["event"].take())
            .collect();
        let once = |kind, attempt: Option<&str>| {
            let mut found = records.iter().enumerate().filter(|(_, e)| {
                e["type"] == kind && attempt.is_none_or(|id| e["attemptId"] == id)
            });
            let (i, _) = found
                .next()
                .unwrap_or_else(|| panic!("{kind} in {records:?}"));
            assert!(found.next().is_none(), "{records:?}");
            i
        };
        let answer = once("answer", None);
        let resume = once("resume", None);
        assert!(once("stop", None) < answer && answer < resume);
        assert!(
            records[resume + 1..once("admit", Some("1:job:2"))]
                .iter()
                .any(|e| e["type"] == "reconciled" && e["attemptId"] == "1:job:1"),
            "{records:?}"
        );
        if !observer {
            again.input.write_all(b"q").unwrap();
            again.expect(&format!("ap watch --run {id}"));
            again.finish(0);
            again = Terminal::open(dir, &["watch", "--run", &id]);
            again.expect("Running");
        }
        again.input.write_all(b"c").unwrap();
        again.expect("Cancel and clean");
        again
            .input
            .write_all(if observer { b"1p" } else { b"2p" })
            .unwrap();
        if !observer {
            again.expect("Type yes");
            again.input.write_all(b"yes\n").unwrap();
            again.expect("Removed");
            again.finish(0);
            dir.cli(&["status", "--run", &id], 2);
        } else {
            again.finish(4);
            assert_eq!(
                dir.cli(&["status", "--run", &id], 0)["data"]["state"],
                "cancelled"
            );
        }
        assert!(!dir.root.path().join("next").exists());
    }
    competing_decisions(dir);
}

// Two real terminals can display the same card while only one of them
// refreshes it. A queued Enter must not acquire a new meaning.
fn competing_decisions(dir: &Sandbox) {
    dir.write(
        "workflows/pair.toml",
        "version=1\n[[nodes]]\nid='one'\nuses='go@1'\n[[nodes]]\nid='two'\nuses='go@1'",
    );
    let starts = dir.root.path().join("starts");
    let count = || std::fs::read_to_string(&starts).unwrap().lines().count();
    for pair in [false, true] {
        let initial = count();
        let mut driver = Terminal::open(
            dir,
            &["run", "--workflow", if pair { "pair" } else { "job" }],
        );
        driver.expect("Running");
        until(|| count() == initial + if pair { 2 } else { 1 });
        driver.input.write_all(b"\x03").unwrap();
        driver.finish(3);
        let inbox = dir.cli(&["inbox"], 0);
        let id = inbox["runId"].as_str().unwrap();
        let args = ["watch", "--run", id];
        let mut first = Terminal::open(dir, &args);
        first.expect("Quit");
        let mut second = Terminal::open(dir, &args);
        second.expect("Quit");
        if pair {
            first.input.write_all(b"?").unwrap();
            first.expect("Approval allows");
            first.input.write_all(b"a").unwrap();
            first.expect("Approve version");
            second.input.write_all(b"??").unwrap();
            second.expect("Approval allows");
        } else {
            let size = rustix::termios::tcgetwinsize(&first.output).unwrap();
            let mut small = size;
            small.ws_row = 10;
            small.ws_col = 30;
            rustix::termios::tcsetwinsize(&first.output, small).unwrap();
            first.input.write_all(b"?jjjjjjjjjjjjjj").unwrap();
            let page = first.expect("Review choices");
            assert!(page.contains("Attempt 1:job:1"), "{page}");
            first.input.write_all(b"\rjjjjjjjjjjjjj").unwrap();
            first.expect("answering or resuming");
            rustix::termios::tcsetwinsize(&first.output, size).unwrap();
            first.expect("Allow one retry and resume the run");
            let mut outside = Terminal::at(dir, &args, dir.home.path());
            outside.expect("Read only");
            outside.input.write_all(b"?\r").unwrap();
            let card = outside.expect("Approval allows");
            assert!(!card.contains("resume the run"), "{card}");
            outside.input.write_all(b"q").unwrap();
            outside.finish(0);
            second.input.write_all(b"?").unwrap();
            second.expect_frame("Allow one retry and resume the run");
        }
        let pid = super::Pid::from_raw(first.child.id() as i32);
        super::freeze(dir, pid);
        second.input.write_all(b"r").unwrap();
        second.expect_frame("Reject version");
        second.input.write_all(b"\r").unwrap();
        second.expect("is recorded");
        second.input.write_all(b"q").unwrap();
        second.finish(0);
        let before = dir.cli(&["status", "--run", id], 0);
        assert_eq!(before["data"]["mode"], "stopped");
        first.input.write_all(b"\r").unwrap();
        super::kill(pid, super::Signal::SIGCONT).unwrap();
        first.expect(if pair {
            "The action changed"
        } else {
            "Rejected"
        });
        if pair {
            first.input.write_all(b"\ra").unwrap();
            first.expect_frame("Allow one retry and resume the run?");
        }
        assert_eq!(
            dir.cli(&["status", "--run", id], 0)["data"]["cursor"],
            before["data"]["cursor"]
        );
        if pair {
            // Delay the answer commit. No driver exists yet, even though
            // another driver candidate must wait for this decision.
            let state = dir.home.path().join(".local/state/autopilot");
            let db = rusqlite::Connection::open(state.join("runs.sqlite3")).unwrap();
            db.execute_batch("BEGIN IMMEDIATE").unwrap();
            let election = File::open(state.join(id).join("attempts")).unwrap();
            first.input.write_all(b"\r").unwrap();
            until(|| match election.try_lock() {
                Ok(()) => {
                    election.unlock().unwrap();
                    false
                }
                Err(std::fs::TryLockError::WouldBlock) => true,
                Err(e) => panic!("{e}"),
            });
            assert_eq!(dir.cli(&["status", "--run", id], 0)["data"]["live"], false);
            db.execute_batch("ROLLBACK").unwrap();
            drop(election);
            drop(db);
            first.expect("Detach");
            until(|| count() == initial + 3);
            // The observer must have released its access before the new
            // driver offers cleanup in the same terminal.
            first.input.write_all(b"c").unwrap();
            first.expect("Cancel and clean");
            first.input.write_all(b"2").unwrap();
            first.expect("Type yes");
            first.input.write_all(b"yes\n").unwrap();
            first.expect("Removed");
            first.finish(0);
            dir.cli(&["status", "--run", id], 2);
        } else {
            first.input.write_all(b"q").unwrap();
            first.finish(0);
            assert_eq!(
                dir.cli(&["status", "--run", id], 0)["data"]["mode"],
                "stopped"
            );
            dir.cli(&["cancel", "--run", id], 0);
        }
    }
}

// Split UTF-8, marker loss, replacement with a symlink and parallel terminal
// observers all require real files, pipes and independent clients.
pub(super) fn streams(dir: &Sandbox) {
    use std::fs;
    dir.write(
        "autopilot.toml",
        r#"version=2
[operations."script@1"]
kind="command"
argv=["/usr/bin/perl","script.pl","two words"]
[operations."external@1"]
kind="external"
argv=["/usr/bin/perl","external.pl"]
"#,
    );
    dir.write(
        "workflows/streams.toml",
        r#"version=1
[[nodes]]
id="script"
uses="script@1"
[[nodes]]
id="external"
uses="external@1"
after=["script"]
"#,
    );
    dir.write(
        "script.pl",
        r#"
$|=1;
sub wait_for {until(-e $_[0]){select undef,undef,undef,0.01}}
alarm 300;
print "start-old\n";
wait_for("next");
print "before-err\n";
wait_for("err");
print STDERR "middle-err\n";
wait_for("split");
print "broken-\xc3";
wait_for("more");
print "\x9f\e[2J-safe\n";
print "x"x40000,"\n\x00bad\n";
print "row $_\n" for 1..35;
wait_for("append");
print "one record ","y"x150,"\n";
wait_for("evict");
print "extra $_\n" for 1..1300;
wait_for("lose-index");
open my $index,">","$ENV{AUTOPILOT_OUTPUT_DIR}/activity" or die;
close $index;
wait_for("done");
print "last-no-newline";
"#,
    );
    dir.write(
        "external.pl",
        r#"
use JSON::PP;
my $req=decode_json(do {local $/;<STDIN>});
$|=1;
if(!exists $req->{answer}){
 print '{"status":"blocked","message":"Continue?"}';
 print STDERR "external-live\n";
 until(-e "answer"){select undef,undef,undef,0.01}
}else{
 print '{"private":"hidden-json-value"}';
 print STDERR "external-retry\n";
 until(-e "final"){select undef,undef,undef,0.01}
}
"#,
    );
    let mut run = Terminal::open(dir, &["run", "--workflow", "streams"]);
    run.expect("Running");
    run.input.write_all(b"\r").unwrap();
    let old = run.expect("stdout  start-old");
    assert!(old.contains("two words") && !old.contains("??:??"));

    let mut watch = Terminal::open(dir, &["watch", "--workflow", "streams"]);
    watch.expect("Running");
    watch.input.write_all(b"\r").unwrap();
    let late = watch.expect("stdout  start-old");
    watch.input.write_all(b"\x1b").unwrap();
    let graph = watch.expect("Open");

    // A terminal can reveal the cursor after entering the alternate screen.
    // The session repaint must not leave it on the last updated line.
    let updates = format!("{late}{graph}");
    let after = updates.split_once("stdout  start-old").unwrap().1;
    assert!(
        after.split_once("Open").unwrap().0.contains(FRAME_END),
        "cursor left in session text"
    );

    watch.input.write_all(b"j\r").unwrap();
    let waiting = watch.expect("Waits for script");
    assert!(!waiting.contains("attempt"));
    watch.input.write_all(b"g\r").unwrap();
    watch.expect("stdout  start-old");
    dir.write("next", "");
    watch.expect("stdout  before-err");
    dir.write("err", "");
    watch.expect("stderr  middle-err");
    dir.write("split", "");
    let ordered = run.expect("stderr  middle-err");
    assert!(ordered.find("before-err").unwrap() < ordered.find("middle-err").unwrap());
    dir.write("more", "");
    let split = watch.expect("stdout  row 35");
    assert!(!split.contains("\x1b[2J-safe"));
    watch.input.write_all(&[b'k'; 40]).unwrap();
    let first = watch.expect("broken-ß");
    assert!(
        first.contains("A long record")
            && first.contains("damaged line")
            && !first.contains("\x1b[2J-safe")
    );
    dir.write("append", "");
    watch.expect("New records +1");
    dir.write("evict", "");
    watch.expect("Left the feed");
    run.expect("extra 1300");

    // A large repaint exceeds the kernel PTY buffer. A reader draining it
    // must get the last row without an input timeout per partial write,
    // both in the driver's event loop and in the standalone viewer.
    for view in [&mut run, &mut watch] {
        let size = rustix::termios::tcgetwinsize(&view.output).unwrap();
        let mut tall = size;
        tall.ws_row = 800;
        // Such a timeout slows down every repaint, a busy machine only some.
        until(|| {
            rustix::termios::tcsetwinsize(&view.output, tall).unwrap();
            let start = Instant::now();
            view.input.write_all(b"G").unwrap();
            view.expect("extra 1300");
            let fast = start.elapsed() < Duration::from_secs(1);
            rustix::termios::tcsetwinsize(&view.output, size).unwrap();
            fast
        });
    }

    dir.write("lose-index", "");
    dir.write("done", "");
    let done = watch.expect("last-no-newline");
    assert!(!done.contains("was truncated") && !done.contains("was replaced"));
    if !done.contains("exit 0") {
        watch.expect("exit 0");
    }
    watch.input.write_all(b"g\r").unwrap();
    let external = watch.expect("stderr  external-live");
    let state = dir.cli(&["status", "--workflow", "streams"], 0);
    let run_id = state["runId"].as_str().unwrap();
    let logs = dir.cli(&["logs", "--run", run_id, "--attempt", "1:external:1"], 0);
    assert_eq!(logs["data"][0]["line"], "external-live");
    assert!(!logs.to_string().contains("Continue?"));
    let first_turn = dir.start(&[
        "logs",
        "--run",
        run_id,
        "--attempt",
        "1:external:1",
        "--follow",
        "--json",
    ]);
    assert!(!external.contains("blocked") && !external.contains("Continue?"));

    // The first turn must contribute at least one displayed second to the total.
    until(|| {
        let status = dir.cli(&["status", "--run", run_id], 0);
        status["data"]["executors"][0]["durationMs"]
            .as_u64()
            .unwrap()
            >= 1000
    });
    dir.write("answer", "");
    watch.expect("Continue?");
    watch.input.write_all(b"[?\r[]Gjk\r").unwrap();
    watch.expect("is recorded.");
    watch.input.write_all(b"g\r").unwrap();
    let retry = watch.expect("external-retry");
    let seen = first_turn.wait(0);
    assert!(seen.contains("external-live") && !seen.contains("external-retry"));
    assert!(retry.contains("attempt 2 of 2") && !retry.contains("hidden-json-value"));

    watch.input.write_all(b"\x1b").unwrap();
    let graph = watch.expect("Open");
    let (before, total) = graph.split_once("total ").expect("missing step total");
    let attempt = before.rsplit_once("external").unwrap().1;
    fn clock(s: &str) -> &str {
        s.split(|c: char| !c.is_ascii_digit() && c != ':')
            .find(|v| v.contains(':'))
            .unwrap()
    }
    assert!(clock(attempt) < clock(total), "{graph}");

    watch.input.write_all(b"\r").unwrap();
    watch.expect("external-retry");
    watch.input.write_all(b"[k").unwrap();
    let previous = watch.expect("external-live");
    assert!(previous.contains("attempt 1 of 2") && !previous.contains("external-retry"));
    watch.input.write_all(b"]").unwrap();
    watch.expect("external-retry");
    watch.input.write_all(b"[").unwrap();
    watch.expect("external-live");
    dir.write("final", "");
    watch.expect("Error");
    watch.input.write_all(b"G").unwrap();
    let bad = watch.expect("expected one external response");
    assert!(!bad.contains("hidden-json-value"));
    let tail = dir
        .start(&["logs", "external", "--run", run_id, "--tail", "1"])
        .wait(0);
    assert!(
        tail.contains("1:external:2")
            && tail.contains("expected one external response")
            && !tail.contains("hidden-json-value")
            && !tail.contains("external-live")
    );
    watch.input.write_all(b"q").unwrap();
    watch.finish(0);
    run.finish(1);

    let facts = || {
        ["status", "inspect", "events"].map(|cmd| match cmd {
            "inspect" => dir.cli(&[cmd, "script"], 0),
            "events" => serde_json::Value::String(dir.start(&["events", "--json"]).wait(0)),
            _ => dir.cli(&[cmd, "--workflow", "streams"], 0),
        })
    };
    let mut before = facts();
    // The failed run is still open, so its wall clock includes this wait.
    let elapsed = before[0]["data"]["durationMs"].take().as_u64().unwrap();
    let unchanged = || {
        let mut after = facts();
        assert!(after[0]["data"]["durationMs"].take().as_u64().unwrap() >= elapsed);
        assert_eq!(after, before);
    };
    let log = dir.cli(&["logs", "script", "--tail", "1"], 0);
    let path = std::path::Path::new(log["data"][0]["directory"].as_str().unwrap());
    assert!(
        fs::read(path.join("stdout"))
            .unwrap()
            .ends_with(b"last-no-newline")
    );
    fs::remove_file(path.join("activity")).unwrap();
    let unknown = dir.cli(&["logs", "script"], 0);
    assert!(
        unknown["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["line"] == "last-no-newline" && r["order"] == "unknown")
    );
    assert!(
        unknown["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "gap")
    );

    let mut saved = Terminal::open(dir, &["watch", "--workflow", "streams"]);
    saved.expect("Open");
    saved.input.write_all(b"k\r").unwrap();
    let unmarked = saved.expect("last-no-newline");
    assert!(unmarked.contains("??:??") && unmarked.contains("exit 0"));
    unchanged();

    fs::write(path.join("stdout"), "replacement\n").unwrap();
    saved.expect("was truncated");
    let original = path.join("stdout");
    fs::rename(&original, path.join("old")).unwrap();
    fs::write(&original, "another\n").unwrap();
    saved.expect("was replaced");
    fs::OpenOptions::new()
        .append(true)
        .open(&original)
        .unwrap()
        .write_all(b"fresh-data\n")
        .unwrap();

    let fresh = saved.expect("fresh-data");
    assert!(
        !fresh.contains("last-no-newline")
            && !fresh.contains("replacement")
            && !fresh.contains("another")
    );
    for unexpected_entry in ["missing", "link"] {
        saved.input.write_all(b"\x1b").unwrap();
        saved.expect("Open");
        let stdout = path.join("stdout");
        match unexpected_entry {
            "missing" => fs::remove_file(&stdout).unwrap(),
            "link" => std::os::unix::fs::symlink(path.join("stderr"), stdout).unwrap(),
            _ => unreachable!(),
        }
        saved.input.write_all(b"\r").unwrap();
        let view = saved.expect("Output is unavailable");
        assert!(view.contains("exit 0") && view.contains("accepted"));
    }
    saved.input.write_all(b"\x03").unwrap();
    saved.finish(0);
    unchanged();

    dir.write(
        "workflows/failed.toml",
        "version=1\n[[nodes]]\nid='failure'\nuses='script@1'",
    );
    dir.write(
        "script.pl",
        "print STDERR 'warning-without-newline'; until(-e 'later'){select undef,undef,undef,0.01} print \"later-stdout\\n\"; exit 7;",
    );
    let mut script = Terminal::open(dir, &["run", "--workflow", "failed"]);
    script.expect("Running");
    script.input.write_all(b"\r").unwrap();
    script.expect("warning-without-newline");
    dir.write("later", "");
    // The run stays open here, and its outcome has to outlive the screen.
    let text = script.expect("ap watch --run");
    let (_, outcome) = text.split_once("\x1b[?1049l").unwrap();
    assert!(outcome.contains("× Error"), "{outcome}");
    script.finish(1);
    let mut failed = Terminal::open(dir, &["watch", "--workflow", "failed"]);
    failed.expect("Open");
    failed.input.write_all(b"\r").unwrap();
    let view = failed.expect("warning-without-newline");
    assert!(view.contains("exit 7") && view.contains("refused"));
    assert!(view.find("warning-without-newline").unwrap() < view.find("later-stdout").unwrap());
    failed.input.write_all(b"q").unwrap();
    failed.finish(0);
}

// The failure is explained on the graph and in the session. Private stderr
// stays hidden in both.
pub(super) fn silent_agent(dir: &Sandbox, run: &str) {
    let mut view = Terminal::open(dir, &["watch", "--run", run]);
    let graph = view.expect("Open");
    assert!(graph.contains("Error"), "{graph}");
    view.input.write_all(b"\r").unwrap();
    let session = view.expect("exit 19");
    assert!(!graph.contains("hidden-agent-stderr"));
    assert!(!session.contains("hidden-agent-stderr"));
    view.input.write_all(b"q").unwrap();
    view.expect("\x1b[?1049l");
    view.finish(0);
}

// Only the PTY shows whether a long ID or a command was clipped by the footer.
pub(super) fn answer(
    dir: &Sandbox,
    run: &str,
    request: &str,
    text: &str,
    partial: bool,
) -> Terminal {
    dir.write("response", text);
    let mut watch = Terminal::open(dir, &["watch", "--run", run]);
    watch.expect("Open");
    watch.input.write_all(b"?").unwrap();
    watch.expect("Reply");
    write!(watch.input, ":answer {request} --file response\r").unwrap();

    let next = if partial {
        "Questions left: 1. Next question → ?".into()
    } else {
        format!("ap resume --run {run}")
    };
    let seen = watch.expect(&next);
    assert!(
        seen.contains(&format!("Answer {request} is recorded.")),
        "{seen}"
    );
    assert_eq!(seen.contains("ap resume --run"), !partial);
    if !partial {
        watch.input.write_all(b"q").unwrap();
        watch.finish(0);
    }
    watch
}

pub(super) fn after_peer(mut watch: Terminal, run: &str) {
    watch.expect(&format!("ap resume --run {run}"));
    watch.input.write_all(b"q").unwrap();
    watch.finish(0);
}

pub(super) fn verdict(dir: &Sandbox, run: &str, missing: bool) {
    let mut watch = Terminal::open(dir, &["watch", "--run", run]);
    watch.expect("Open");
    watch.input.write_all(b"\r").unwrap();
    watch.expect("new-edition");
    watch.input.write_all(b"[").unwrap();
    let ready = if missing {
        "Output is unavailable"
    } else {
        "● fix-this"
    };
    let mut seen = watch.expect(ready);
    assert!(seen.contains("attempt 1 of 2"), "{seen}");

    if !seen.split_once(ready).unwrap().1.contains("Rejected") {
        seen.push_str(&watch.expect("Rejected"));
    }
    let loaded = &seen[seen.find(ready).unwrap()..];
    assert_eq!(loaded.matches("fix-this").count(), 1, "{loaded}");
    watch.input.write_all(b"q").unwrap();
    watch.finish(0);
}

// The PTY also checks that the editor clears the submitted value when
// switching to the error page, and that a revision is pinned at ':'.
pub(super) fn queue_errors(dir: &Sandbox, project: &str) {
    let mut screen = Terminal::open(dir, &["watch"]);
    screen.expect("Open");
    let marker = "private-017";
    for (definition, code) in [
        (project.to_owned(), "invalid_request"),
        (
            project.replace("minLength = 40", "minLength = 1"),
            "invalid_request",
        ),
    ] {
        dir.write("autopilot.toml", &definition);
        let input = format!("topic={marker}");
        let args = ["add", "--workflow", "report", "--input", &input];
        let json = dir.cli(&args, 2);
        let (_, plain) = dir.start(&args).streams(2);
        assert_eq!(json["error"]["code"], code);
        assert_eq!(plain.lines().last().unwrap(), json["error"]["message"]);
        write!(screen.input, ":{}", args.join(" ")).unwrap();
        screen.expect(marker);
        screen.input.write_all(b"\r").unwrap();
        let error = screen.expect("minLength");
        assert!(error.contains(code), "{error}");
        for text in [&error, &plain] {
            assert!(
                text.contains("topic")
                    && text.contains("string")
                    && text.contains("minLength")
                    && !text.contains(marker),
                "{text}"
            );
        }
        screen.input.write_all(b"q").unwrap();
        screen.finish(0);
        screen = Terminal::open(dir, &["watch"]);
        screen.expect("Open");
    }

    dir.write("autopilot.toml", project);
    screen.input.write_all(b":move J1 --first").unwrap();
    screen.expect("move J1");
    let edit = dir.cli(&["add", "020"], 0);
    screen.input.write_all(b"\r").unwrap();
    screen.expect("version_conflict");
    assert_eq!(
        dir.cli(&["queue"], 0)["data"]["revision"],
        edit["data"]["queue"]["revision"]
    );
    screen.input.write_all(b"q").unwrap();
    screen.finish(0);
}

// Some providers only supply the final message in the recorded outcome.
// Expanding it must reach the same UTF-8 record boundary as logs.
pub(super) fn long_message(dir: &Sandbox, id: &str) {
    let mut watch = Terminal::open(dir, &["watch", "--run", id]);
    watch.expect("Open");
    watch.input.write_all(b"\r").unwrap();
    let compact = watch.expect("in full]");
    assert!(!compact.contains("inside-record"));
    watch.input.write_all(b"\r").unwrap();
    let full = watch.expect("[truncated]");
    assert!(full.contains("inside-record"), "{full}");
    watch.input.write_all(b"q").unwrap();
    watch.finish(0);
}

pub(super) fn agent(dir: &Sandbox, id: &str, summary: &str) {
    let mut watch = Terminal::open(dir, &["watch", "--run", id]);
    watch.expect("Open");
    watch.input.write_all(b"\r").unwrap();
    // Interleaved calls and results are one group. The standalone error
    // has no matching start, but still counts as a failure.
    let compact = watch.expect(summary);
    assert!(
        compact.contains("2 file reads")
            && compact.contains("2 errors")
            && !compact.contains("#4 read_file"),
        "{compact}"
    );
    watch.input.write_all(b"\r").unwrap();
    let mut seen = watch.expect("Tool  ");
    let start = seen.find("Tool  ").unwrap();
    if !seen[start..].contains("Engine") {
        seen.push_str(&watch.expect("Engine"));
    }
    let loaded = &seen[start..];
    for activity in [
        "Tool  #2 read_file",
        "Tool  #4 read_file",
        "× Error  #4 read_file",
        "✓ Result  #2",
        "× Error  #3 write_file",
    ] {
        assert!(loaded.contains(activity), "{activity}: {seen}");
    }
    assert!(!seen.contains("hidden-"), "{seen}");
    assert_eq!(loaded.matches("ready in full").count(), 1, "{seen}");
    watch.input.write_all(b"q").unwrap();
    watch.finish(0);
}

fn plain(raw: &str) -> String {
    let mut out = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for ch in chars.by_ref() {
                if ch.is_ascii_alphabetic() {
                    break;
                }
            }
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

// A real PTY is needed to prove that the gallery, foreground launcher and
// observer take turns reading the same descriptor and restore its flags.
pub(super) fn gallery() {
    use serde_json::Value;
    use std::fs;
    use std::path::Path;

    let mut dir = Sandbox::new();
    let data = dir.home.path().join(".local/share/autopilot/demos");
    let project = |name: &str| {
        let mut builds = fs::read_dir(data.join(name)).unwrap();
        let path = builds.next().unwrap().unwrap().path();
        assert!(builds.next().is_none());
        path
    };
    let invoke = |root: &Path, args: &[&str], code| {
        let output = Command::new(env!("CARGO_BIN_EXE_autopilot"))
            .args(args)
            .arg("--json")
            .current_dir(root)
            .env_clear()
            .env("HOME", dir.home.path())
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(code), "{reply}");
        reply
    };
    let cli = |root: &Path, args: &[&str]| invoke(root, args, 0);
    let key = |tty: &mut Terminal, keys: &[u8], expected: &str| {
        tty.input.write_all(keys).unwrap();
        tty.expect(expected)
    };
    let mut tty = Terminal::open(&dir, &["demo"]);
    tty.expect("Live demos");
    assert!(!data.exists());
    assert!(!dir.home.path().join(".local/state/autopilot").exists());
    // The installer need not own either short name. The shown commands
    // must work after changing directory, even outside the caller's PATH.
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir(dir.root.path().join("no-tools")).unwrap();
    let bin = dir.home.path().join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_autopilot"), bin.join("autopilot")).unwrap();
    dir.write("no-tools/ap", "#!/bin/sh\nexit 91\n");
    fs::set_permissions(
        dir.root.path().join("no-tools/ap"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    key(&mut tty, b"c", "autopilot-feature");
    let copied = key(&mut tty, b"\r", "Esc Back");
    assert!(copied.contains("Copy ready") && copied.contains("Try it in this copy"));
    assert!(copied.contains("cd ./autopilot-feature"), "{copied}");
    assert!(
        copied.contains(r#""$HOME/.local/bin/autopilot" add 010-json.txt"#),
        "{copied}"
    );
    assert!(copied.contains("workflows/feature.toml") && !copied.contains("ap add 010-json.txt"));
    let copy = dir.root.path().join("autopilot-feature");
    assert!(!copy.join(".git").exists());
    assert!(!data.exists());
    key(&mut tty, b"q", "Live demos");
    key(&mut tty, b"c", "autopilot-feature");
    key(&mut tty, b"\r", "Keep your files");
    key(&mut tty, b"\x1b", "Live demos");
    cli(&copy, &["add", "010-json.txt"]);
    assert_eq!(
        cli(&copy, &["plan"])["data"]["reviews"]["J1/implement"]["maxRepairs"],
        1
    );

    let plan = key(&mut tty, b"p", "Repair limit");
    assert!(
        plan.contains("review-json") && plan.contains("review-text"),
        "{plan}"
    );
    let feature = project("feature");
    assert!(!data.join("issues").exists());
    let first = cli(&feature, &["plan"]);
    let id = first["runId"].as_str().unwrap();
    assert_eq!(first["data"]["reviews"]["J1/implement"]["maxRepairs"], 1);
    key(&mut tty, b"\x1b", "Live demos");
    key(&mut tty, b"p", "Repair limit");
    key(&mut tty, b"g", "maxRepairs");
    key(&mut tty, b"j", "definitions");
    assert_eq!(cli(&feature, &["status"])["data"]["counts"]["attempts"], 0);
    key(&mut tty, b"\r", "Detach");
    tty.input.write_all(b"p").unwrap();
    until(|| cli(&feature, &["status"])["data"]["state"] == "paused");
    key(&mut tty, b"q", "Live demos");
    assert_eq!(cli(&feature, &["status"])["runId"], id);

    let issues_card = key(&mut tty, b"\x1b[B\x1b[B", "› issues");
    if !issues_card
        .split_once("› issues")
        .unwrap()
        .1
        .contains("q Quit")
    {
        tty.expect("q Quit");
    }
    // One Enter, without a preview, starts the second project.
    key(&mut tty, b"\r", "Z-101");
    key(&mut tty, b"q", "Live demos");
    let issues = project("issues");
    let other = cli(&issues, &["status"]);
    assert_ne!(other["runId"], id);
    key(&mut tty, b"\x1b[A\x1b[A", "› feature");
    key(&mut tty, b"\r", "Quit");
    tty.input.write_all(b"p").unwrap();
    until(|| cli(&feature, &["status"])["data"]["state"] == "running");
    key(&mut tty, b"q", "Live demos");
    tty.input.write_all(b"q").unwrap();
    tty.finish(0);

    let elsewhere = tempfile::tempdir().unwrap();
    let mut tty = Terminal::at(&dir, &["demo"], elsewhere.path());
    let list = tty.expect("i Paths");
    assert!(!list.contains(id) && !list.contains("/autopilot/demos/"));
    key(&mut tty, b"i", id);
    key(&mut tty, b"\x1b", "Live demos");
    until(|| cli(&feature, &["status"])["data"]["state"] == "succeeded");
    assert_eq!(
        cli(&feature, &["history"])["data"]["runs"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(cli(&feature, &["status"])["data"]["counts"]["attempts"], 7);
    tty.expect("Repeat");
    key(&mut tty, b"h", "History");
    let summary = key(&mut tty, b"\r", "f View files");
    assert!(summary.contains("tasks.py list --json") && summary.contains("Write docs"));
    assert!(
        summary.contains("J1/review-text requested a fix")
            && summary.contains("Checks passed · J1/review-json + J1/review-text"),
        "{summary}"
    );
    assert!(!summary.contains("import argparse") && !summary.contains("/artifacts/"));
    key(&mut tty, b"f", "import argparse");
    key(&mut tty, b"\x1b", "f View files");
    key(&mut tty, b"i", "/artifacts/");
    key(&mut tty, b"\x1b", "f View files");
    key(&mut tty, b"w", "Quit");
    key(&mut tty, b"q", "Live demos");
    key(&mut tty, b"\r", "Detach");
    key(&mut tty, b"q", "Live demos");
    let again = cli(&feature, &["status"]);
    assert_ne!(again["runId"], id);
    let second = again["runId"].as_str().unwrap();
    until(|| cli(&feature, &["status"])["data"]["state"] == "succeeded");
    key(&mut tty, b"h", second);
    key(&mut tty, b"d", "Enter Clean");
    key(&mut tty, b"\r", "Type yes");
    key(&mut tty, b"yes\n", "Live demos");
    let remaining = cli(&feature, &["history"]);
    let runs = remaining["data"]["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0]["runId"], id);

    let inspected = cli(&feature, &["inspect", "J1", "--run", id]);
    let file = inspected["data"]["artifacts"][0]["path"].as_str().unwrap();
    fs::write(file, "DO NOT DISPLAY").unwrap();
    key(&mut tty, b"h", "History");
    let shown = key(&mut tty, b"\r", "Artifact unavailable");
    assert!(!shown.contains("DO NOT DISPLAY"));
    key(&mut tty, b"q", "Live demos");
    tty.fill_output(std::thread::yield_now);
    tty.input.write_all(b"\x1b[B\x03").unwrap();
    tty.finish(1);

    // Restoring the project files cannot replace a different pinned plan.
    let config = issues.join("autopilot.toml");
    let original = fs::read_to_string(&config).unwrap();
    fs::write(
        &config,
        original.replace("maxParallel = 2", "maxParallel = 1"),
    )
    .unwrap();
    let queued = cli(&issues, &["add", "Z-101"]);
    cli(&issues, &["add", "QA-7", "--after", "J1"]);
    cli(&issues, &["add", "--all"]);
    fs::write(&config, original).unwrap();
    let mut rejected = Terminal::open(&dir, &["demo", "issues"]);
    rejected.expect("different project files");
    rejected.finish(2);
    assert_eq!(cli(&issues, &["status"])["data"]["counts"]["attempts"], 0);
    cli(
        &issues,
        &["cancel", "--run", queued["runId"].as_str().unwrap()],
    );

    // A restored file cannot make a different stored input eligible.
    let task = feature.join("tasks/010-json.txt");
    let original = fs::read(&task).unwrap();
    fs::write(&task, "Different input").unwrap();
    let queued = cli(&feature, &["add", "010-json.txt"]);
    fs::write(&task, original).unwrap();
    let mut rejected = Terminal::open(&dir, &["demo", "feature"]);
    rejected.expect("Incomplete queue");
    rejected.input.write_all(b"q").unwrap();
    rejected.finish(0);
    assert_eq!(cli(&feature, &["status"])["data"]["counts"]["attempts"], 0);
    cli(
        &feature,
        &["cancel", "--run", queued["runId"].as_str().unwrap()],
    );

    // A stale plan must not authorize a smaller queue.
    let mut tty = Terminal::open(&dir, &["demo"]);
    tty.expect("Live demos");
    key(&mut tty, b"\x1b[B\x1b[B", "› issues");
    // Drain the first plan through its footer before checking the new one.
    let shown = key(&mut tty, b"p", "Enter Start");
    assert!(
        shown.contains("QA-7") && shown.contains("QA-7   ←   Z-101"),
        "{shown}"
    );
    let before = cli(&issues, &["plan"]);
    assert_eq!(before["data"]["queue"]["jobs"][1]["after"][0], "J1");
    cli(&issues, &["remove", "J5"]);
    let updated = key(&mut tty, b"\r", "Review cancellation");
    assert!(
        updated.contains("The queue changed") && !updated.contains("Enter Start"),
        "{updated}"
    );
    let list = key(&mut tty, b"\x1b", "Enter Open");
    assert!(list.contains("Incomplete queue") && !list.contains("ap run"));
    key(&mut tty, b"\r", "Incomplete queue");
    let partial = cli(&issues, &["status"]);
    assert_eq!(partial["data"]["counts"]["attempts"], 0);
    assert_eq!(partial["data"]["counts"]["jobs"], 4);
    key(&mut tty, b"x", "Live demos");
    assert_eq!(
        cli(
            &issues,
            &["status", "--run", before["runId"].as_str().unwrap()]
        )["data"]["state"],
        "cancelled"
    );
    tty.input.write_all(b"q").unwrap();
    tty.finish(0);

    // A direct preview must not allocate a run. Recheck the shipped inputs
    // on confirmation, even if the file was changed while viewing the plan.
    let mut tty = Terminal::open(&dir, &["demo"]);
    tty.expect("Live demos");
    key(&mut tty, b"\x1b[B\x1b[B\x1b[B\x1b[B", "› competitors");
    let preview = key(&mut tty, b"p", "Esc Back");
    assert!(preview.contains("topic=\"cli\""), "{preview}");
    let (_, research) = preview.split_once("search").unwrap();
    assert!(
        research
            .split_once("research × N")
            .unwrap()
            .1
            .contains("combine"),
        "{preview}"
    );
    let plans = project("competitors");
    let offers = plans.join("offers.csv");
    let saved = fs::read(&offers).unwrap();
    fs::write(&offers, b"changed").unwrap();
    key(&mut tty, b"\r", "Keep your files");
    fs::write(&offers, saved).unwrap();
    key(&mut tty, b"q", "Live demos");
    key(&mut tty, b"p", "research × N");
    key(&mut tty, b"\x1b", "Live demos");
    key(&mut tty, b"h", "No runs yet");
    let list = key(&mut tty, b"q", "Live demos");
    if !list.split_once("Live demos").unwrap().1.contains("q Quit") {
        tty.expect("q Quit");
    }

    key(&mut tty, b"\r", "research/0");
    key(&mut tty, b"\r", "cli-alpha | 60 USD/month | 5 x 12");
    key(&mut tty, b"q", "Pricing five seats");
    // Opening history mid-run must stay live through the final result.
    key(&mut tty, b"h", "History");
    tty.input.write_all(b"\r").unwrap();
    let live = tty.expect_matching("5 of 5 steps", |seen| plain(seen).contains("5 of 5 steps"));
    assert!(
        !live.contains(concat!(env!("CARGO_PKG_VERSION"), "-")) && live.contains("competitors"),
        "{live}"
    );
    key(&mut tty, b"q", "Live demos");

    // The driver keeps the question while the gallery previews another
    // project. Only a new decision after explicit resume may release export.
    key(&mut tty, b"\x1b[B", "Your approval required");
    let preview = key(&mut tty, b"p", "Esc Back");
    assert!(
        preview.contains("author/write")
            && preview.contains("No automatic repair")
            && !preview.contains("On rejection, return"),
        "{preview}"
    );
    let prompt = "Export this edition to news.md locally?";
    key(&mut tty, b"\r", prompt);
    let news = project("newsroom");
    let pending = || {
        let inbox = cli(&news, &["inbox"]);
        let id = inbox["data"][0]["requestId"].as_str().unwrap();
        cli(&news, &["show", id])
    };
    let first = pending();
    assert_eq!(
        cli(&news, &["status"])["data"]["artifacts"],
        serde_json::json!([])
    );
    key(&mut tty, b"q", "Live demos");
    key(&mut tty, b"\x1b[A", "› competitors");
    key(&mut tty, b"p", "research × N");
    key(&mut tty, b"\x1b", "Live demos");
    key(&mut tty, b"\x1b[B", "› newsroom");
    key(&mut tty, b"\r", prompt);
    assert_eq!(pending(), first);
    let page = key(&mut tty, b"?", "40 seats");
    assert!(
        page.contains("Version") && page.contains("May 12"),
        "{page}"
    );
    key(&mut tty, b"r\r", "rejected, resume");
    until(|| cli(&news, &["status"])["data"]["live"] == false);
    key(&mut tty, b"q", "Live demos");
    key(&mut tty, b"\r", "r Resume");
    assert_eq!(cli(&news, &["inbox"])["data"], serde_json::json!([]));
    assert_eq!(
        cli(&news, &["status"])["data"]["artifacts"],
        serde_json::json!([])
    );
    key(&mut tty, b"r", prompt);
    let second = pending();
    assert_eq!(second["runId"], first["runId"]);
    assert_ne!(second["data"]["requestId"], first["data"]["requestId"]);
    let subject = second["data"]["inputs"]["subject"]["value"]
        .as_str()
        .unwrap();
    let page = key(&mut tty, b"?", "Reject");
    assert!(
        page.contains("10:00–18:00") && page.contains("free registration"),
        "{page}"
    );
    key(&mut tty, b"a\r", "f View files");
    let result = cli(&news, &["inspect", "1"]);
    assert_eq!(
        result["data"]["result"]["outputs"]["news"]["value"],
        "news.md"
    );
    let path = result["data"]["artifacts"][0]["path"].as_str().unwrap();
    assert_eq!(fs::read(path).unwrap(), subject.as_bytes());
    key(&mut tty, b"f", "40 seats");
    key(&mut tty, b"q", "f View files");
    key(&mut tty, b"q", "Live demos");

    // A failed repeat must not reopen the previous success.
    let db =
        rusqlite::Connection::open(dir.home.path().join(".local/state/autopilot/runs.sqlite3"))
            .unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    key(&mut tty, b"\r", "before creating a run");
    db.execute_batch("ROLLBACK").unwrap();
    key(&mut tty, b"q", "Live demos");
    tty.input.write_all(b"q").unwrap();
    tty.finish(0);

    // A direct preview must compare the saved graph too. A manual run
    // can pin another edition before the original files are restored.
    let graph = news.join("workflows/newsroom.toml");
    let original = fs::read_to_string(&graph).unwrap();
    fs::write(&graph, original.replace(prompt, "Different question?")).unwrap();
    let manual = invoke(&news, &["run", "--workflow", "newsroom"], 3);
    fs::write(&graph, original).unwrap();
    let mut tty = Terminal::open(&dir, &["demo"]);
    tty.expect("Live demos");
    key(&mut tty, b"\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B", "› newsroom");
    // The workspace path and build name can push any word onto the next row.
    let conflict = format!(
        "conflict with active run {}",
        manual["runId"].as_str().unwrap()
    );
    tty.input.write_all(b"p").unwrap();
    tty.expect_matching(&conflict, |seen| {
        seen.split("\x1b[")
            .filter_map(|part| part.split_once(|c: char| c.is_ascii_alphabetic()))
            .flat_map(|(_, text)| text.split_whitespace())
            .collect::<Vec<_>>()
            .join(" ")
            .contains(&conflict)
    });
    key(&mut tty, b"q", "Live demos");
    tty.input.write_all(b"q").unwrap();
    tty.finish(0);
    assert_eq!(pending()["runId"], manual["runId"]);
    cli(
        &news,
        &["cancel", "--run", manual["runId"].as_str().unwrap()],
    );

    // Both widths use the same translated controls and the same saved data.
    for language in [None, Some("ru")] {
        dir.language = language;
        let local = |text: &str| {
            if language.is_some() {
                russian(text)
            } else {
                text.to_owned()
            }
        };
        let mut tty = Terminal::open(&dir, &["demo"]);
        tty.expect(&local("AUTOPILOT   /   Live demos"));
        let mut size = rustix::termios::tcgetwinsize(&tty.output).unwrap();
        size.ws_col = 38;
        size.ws_row = 14;
        rustix::termios::tcsetwinsize(&tty.output, size).unwrap();
        let narrow = tty.expect("PgUp/PgDn");
        assert!(
            narrow.contains("› feature") && narrow.contains("p "),
            "{narrow}"
        );
        key(&mut tty, b"\x1b[B\x1b[B", "› issues");
        key(&mut tty, b"h", "issues");
        let previous = other["runId"].as_str().unwrap();
        key(&mut tty, b"\x1b[A", &format!("› {previous}"));
        key(&mut tty, b"\r", &local("Completed"));
        key(&mut tty, b"f", "Z-101");
        key(&mut tty, b"]", "QA-7");
        key(&mut tty, b"\x1b", &local("Completed"));
        key(&mut tty, b"q", "› issues");
        key(
            &mut tty,
            b"p",
            local("Checked plan  /  {name}")
                .trim_end_matches("{name}")
                .trim_end(),
        );
        key(&mut tty, b"\x1b", "› issues");
        // Scroll down to the 10th demo on the narrow screen: keep selection,
        // scroll indicator and actions visible, and preserve selection on return.
        let last_row = key(
            &mut tty,
            b"\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B",
            "› conflict",
        );
        let tail = last_row.split_once("› conflict").unwrap().1;
        assert!(
            tail.contains("PgUp/PgDn") && tail.contains("p "),
            "{last_row}"
        );
        key(&mut tty, b"h", &local("No runs yet."));
        let returned = key(&mut tty, b"\x1b", "› conflict");
        assert!(
            returned
                .split_once("› conflict")
                .unwrap()
                .1
                .contains("PgUp/PgDn"),
            "{returned}"
        );
        tty.input.write_all(b"q").unwrap();
        tty.finish(0);
    }

    gallery_recovery();
    gallery_git();
    gallery_agents();
    gallery_team();
    gallery_conflict();
}

// Only a real PTY and live child process group can verify s -> Esc,
// confirmed s -> Enter group termination, reopening from another directory
// and combined retry-and-resume on the shipped recovery demo.
fn gallery_recovery() {
    use nix::{errno::Errno, sys::signal::kill, unistd::Pid};
    use serde_json::Value;
    use std::fs;
    use std::path::Path;

    let mut dir = Sandbox::new();
    let data = dir.home.path().join(".local/share/autopilot/demos");
    let project = || {
        let mut builds = fs::read_dir(data.join("recovery")).unwrap();
        let path = builds.next().unwrap().unwrap().path();
        assert!(builds.next().is_none());
        path
    };
    let cli = |root: &Path, args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_autopilot"))
            .args(args)
            .arg("--json")
            .current_dir(root)
            .env_clear()
            .env("HOME", dir.home.path())
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(0), "{reply}");
        reply
    };
    let key = |tty: &mut Terminal, keys: &[u8], expected: &str| {
        tty.input.write_all(keys).unwrap();
        tty.expect(expected)
    };
    let select = |tty: &mut Terminal, tail: &str| {
        tty.input
            .write_all(b"\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B")
            .unwrap();
        tty.expect_matching(&format!("› recovery .. {tail}"), |seen| {
            seen.split_once("› recovery")
                .is_some_and(|(_, rest)| rest.contains(tail))
        })
    };

    // Scenario 1: confirmed HTTP 503 -> resume opens question -> switch screens
    // without deciding -> reject (no retry) -> reconsider -> approve -> verify result.
    let mut tty = Terminal::open(&dir, &["demo"]);
    tty.expect("Live demos");
    let card = select(&mut tty, "q Quit");
    assert!(
        card.contains("Your approval required")
            && card.contains("HTTP 503")
            && card.contains("s → Enter"),
        "{card}"
    );
    let plan = key(&mut tty, b"p", "Esc Back");
    assert!(
        plan.contains("2.4.txt")
            && plan.contains("build")
            && plan.contains("check")
            && plan.contains("publish")
            && plan.contains("verify"),
        "{plan}"
    );
    let root = project();
    key(&mut tty, b"\x1b", "Live demos");
    assert_eq!(cli(&root, &["status"])["data"]["counts"]["attempts"], 0);

    let mut failed = key(&mut tty, b"\r", "r Resume");
    if !failed.split_once("r Resume").unwrap().1.contains("q Back") {
        failed.push_str(&tty.expect("q Back"));
    }
    let failed_frame = failed.rsplit("\x1b[2J").next().unwrap_or(&failed);
    assert!(
        failed_frame.contains("J1/publish")
            && failed_frame.contains("HTTP 503")
            && failed_frame.contains("The step was not accepted")
            && failed_frame.contains("J1:J1/publish:1")
            && failed_frame.contains("w Graph and attempts"),
        "{failed_frame}"
    );
    let id1 = cli(&root, &["status"])["runId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        cli(&root, &["inspect", "J1", "--run", &id1])["data"]["artifacts"],
        serde_json::json!([])
    );

    // Opening the failed graph via w shows the confirmed HTTP 503 cause without retrying.
    let graph = key(&mut tty, b"w", "Quit");
    assert!(graph.contains("HTTP 503"), "{graph}");
    key(&mut tty, b"q", "Live demos");
    assert_eq!(
        cli(&root, &["inspect", "J1/publish", "--run", &id1])["data"]["nodes"]["J1/publish"]["attemptIds"],
        serde_json::json!(["J1:J1/publish:1"])
    );
    key(&mut tty, b"\r", "r Resume");

    key(&mut tty, b"r", "Waiting for an answer");
    let q1_screen = key(&mut tty, b"?", "Version J1:J1/publish:1:");
    assert!(
        q1_screen.contains("HTTP 503")
            && q1_screen.contains("Allow one retry")
            && q1_screen.contains("Approval allows the action to be retried.")
            && q1_screen.contains("J1/publish publish@1"),
        "{q1_screen}"
    );
    let q1 = cli(&root, &["inbox", "--run", &id1])["data"][0].clone();
    key(&mut tty, b"\x1b", "Waiting for an answer");
    key(&mut tty, b"q", "Live demos");
    tty.input.write_all(b"q").unwrap();
    tty.finish(0);

    // Return from another directory: same run, same open question, reject leaves 1 attempt.
    let elsewhere = tempfile::tempdir().unwrap();
    let mut tty = Terminal::at(&dir, &["demo"], elsewhere.path());
    tty.expect("Live demos");
    select(&mut tty, "q Quit");
    key(&mut tty, b"\r", "Waiting for an answer");
    assert_eq!(cli(&root, &["inbox", "--run", &id1])["data"][0], q1);
    key(&mut tty, b"?", "Version J1:J1/publish:1:");
    key(&mut tty, b"r\r", "rejected, resume");
    until(|| cli(&root, &["status", "--run", &id1])["data"]["live"] == false);
    assert_eq!(
        cli(&root, &["inspect", "J1/publish", "--run", &id1])["data"]["nodes"]["J1/publish"]["attemptIds"],
        serde_json::json!(["J1:J1/publish:1"])
    );
    key(&mut tty, b"q", "Live demos");

    // Reconsider via standard resume, approve and inspect release.md + receipt.json.
    key(&mut tty, b"\r", "r Resume");
    key(&mut tty, b"r", "Waiting for an answer");
    let q2 = cli(&root, &["inbox", "--run", &id1])["data"][0].clone();
    assert_ne!(q2["requestId"], q1["requestId"]);
    key(&mut tty, b"?", "Version J1:J1/publish:1:");
    let mut done = key(&mut tty, b"a\r", "f View files");
    if !done
        .split_once("f View files")
        .unwrap()
        .1
        .contains("q Back")
    {
        done.push_str(&tty.expect("q Back"));
    }
    assert!(
        done.contains("Notes 2.4") && done.contains("Receipt verified"),
        "{done}"
    );
    let first_file = key(&mut tty, b"f", "Esc Back");
    assert!(
        first_file.contains("receipt.json") && first_file.contains("\"version\": \"2.4\""),
        "{first_file}"
    );
    let second_file = key(&mut tty, b"]", "Esc Back");
    assert!(
        second_file.contains("release.md")
            && second_file.contains("# Notes 2.4")
            && !second_file.contains("Shared notebooks"),
        "{second_file}"
    );
    key(&mut tty, b"\x1b", "f View files");
    let release_sha = cli(
        &root,
        &["inspect", "--run", &id1, "--attempt", "J1:J1/publish:1"],
    )["data"]["inputs"]["release"]["artifact"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        cli(
            &root,
            &["inspect", "--run", &id1, "--attempt", "J1:J1/publish:2"],
        )["data"]["inputs"]["release"]["artifact"],
        release_sha
    );
    key(&mut tty, b"q", "Repeat demo");

    // Scenario 2: repeat after completion, wait for real publish start via logs,
    // verify s -> Esc keeps running, then s -> Enter kills the real process group.
    tty.input.write_all(b"\r").unwrap();
    let mut id2 = String::new();
    until(|| {
        let status = cli(&root, &["status"]);
        let run = status["runId"].as_str().unwrap_or("");
        if run.is_empty() || run == id1 {
            return false;
        }
        let active = status["data"]["executors"]
            .as_array()
            .is_some_and(|list| list.iter().any(|e| e["attemptId"] == "J1:J1/publish:1"));
        if !active {
            return false;
        }
        let logs = cli(
            &root,
            &["logs", "--run", run, "--attempt", "J1:J1/publish:1"],
        );
        if logs["data"].as_array().is_some_and(|rows| {
            rows.iter().any(|r| {
                r["line"]
                    .as_str()
                    .is_some_and(|l| l.contains("Publishing release.md"))
            })
        }) {
            id2 = run.to_owned();
            return true;
        }
        false
    });
    let attempts_root = dir
        .home
        .path()
        .join(".local/state/autopilot")
        .join(&id2)
        .join("attempts");
    let attempt_dir = fs::read_dir(&attempts_root)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            fs::read_to_string(path.join("stderr"))
                .is_ok_and(|text| text.contains("Publishing release.md"))
        })
        .expect("publish attempt directory");
    let pgid: i32 = fs::read_to_string(attempt_dir.join("pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(kill(Pid::from_raw(-pgid), None).is_ok());

    let stop_prompt = key(&mut tty, b"s", "Keep running in the background");
    assert!(
        stop_prompt.contains("Interrupt current steps")
            && stop_prompt.contains("Back without changes"),
        "{stop_prompt}"
    );
    key(&mut tty, b"\x1b", "Pause new steps");
    let still_running = cli(&root, &["status", "--run", &id2])["data"].clone();
    assert_eq!(still_running["mode"], "normal");
    assert_eq!(still_running["live"], true);

    tty.input.write_all(b"s").unwrap();
    tty.expect_frame("Keep running in the background");
    tty.input.write_all(b"\r").unwrap();
    until(|| kill(Pid::from_raw(-pgid), None) == Err(Errno::ESRCH));
    until(|| cli(&root, &["status", "--run", &id2])["data"]["live"] == false);
    let mut stopped_screen = tty.expect("w Graph and attempts");
    if !stopped_screen
        .split_once("w Graph and attempts")
        .unwrap()
        .1
        .contains("q Back")
    {
        stopped_screen.push_str(&tty.expect("q Back"));
    }
    let stopped_frame = stopped_screen
        .rsplit("\x1b[2J")
        .next()
        .unwrap_or(&stopped_screen);
    assert!(
        stopped_frame.contains("J1/publish")
            && stopped_frame.contains("J1:J1/publish:1")
            && stopped_frame.contains("unknown")
            && stopped_frame.contains("effect unknown")
            && stopped_frame.contains("w Graph and attempts"),
        "{stopped_frame}"
    );
    key(&mut tty, b"q", "Live demos");
    tty.input.write_all(b"q").unwrap();
    tty.finish(0);

    // Before consent: attempt 1 records unknown + confirmed start + stopped group
    // + verified release.md SHA-256, while no receipt is exported and verify has not run.
    let attempt = cli(
        &root,
        &["inspect", "--run", &id2, "--attempt", "J1:J1/publish:1"],
    )["data"]
        .clone();
    assert_eq!(attempt["outcome"]["status"], "unknown");
    assert_eq!(attempt["programStart"], "confirmed");
    assert_eq!(attempt["groupStopped"], true);
    assert_eq!(attempt["inputs"]["release"]["artifact"], release_sha);
    assert!(attempt["inputs"]["release"]["version"].is_u64());
    let before = cli(&root, &["inspect", "J1", "--run", &id2])["data"].clone();
    assert_eq!(before["artifacts"], serde_json::json!([]));
    assert_eq!(
        before["nodes"]["J1/verify"]["attemptIds"],
        serde_json::json!([])
    );
    assert_eq!(
        before["nodes"]["J1/publish"]["attemptIds"],
        serde_json::json!(["J1:J1/publish:1"])
    );

    // Reopen from another directory: w -> R shows combined retry-and-resume, Esc leaves
    // it stopped without retrying, then ? -> Enter approves, reconciles and finishes.
    let elsewhere2 = tempfile::tempdir().unwrap();
    let mut tty = Terminal::at(&dir, &["demo"], elsewhere2.path());
    tty.expect("Live demos");
    select(&mut tty, "q Quit");
    key(&mut tty, b"\r", "w Graph and attempts");
    key(&mut tty, b"w", "Review retry and resume");
    let combined = key(&mut tty, b"R", "Leave without answering");
    assert!(
        combined.contains("Attempt J1:J1/publish:1")
            && combined.contains("external action may repeat")
            && combined.contains("Allow one retry and resume the run"),
        "{combined}"
    );
    key(&mut tty, b"\x1b", "Review retry and resume");
    assert_eq!(
        cli(&root, &["status", "--run", &id2])["data"]["mode"],
        "stopped"
    );
    assert_eq!(
        cli(&root, &["inspect", "J1/publish", "--run", &id2])["data"]["nodes"]["J1/publish"]["attemptIds"],
        serde_json::json!(["J1:J1/publish:1"])
    );
    tty.input.write_all(b"?").unwrap();
    tty.expect_frame("Leave without answering");
    key(&mut tty, b"\r", "Repeat demo");

    let final_status = cli(&root, &["status", "--run", &id2])["data"].clone();
    assert_eq!(final_status["state"], "succeeded");
    let final_job = cli(&root, &["inspect", "J1", "--run", &id2])["data"].clone();
    assert_eq!(
        final_job["nodes"]["J1/build"]["attemptIds"],
        serde_json::json!(["J1:J1/build:1"])
    );
    assert_eq!(
        final_job["nodes"]["J1/check"]["attemptIds"],
        serde_json::json!(["J1:J1/check:1"])
    );
    assert_eq!(
        final_job["nodes"]["J1/publish"]["attemptIds"],
        serde_json::json!(["J1:J1/publish:1", "J1:J1/publish:2"])
    );
    assert_eq!(
        final_job["nodes"]["J1/verify"]["attemptIds"],
        serde_json::json!(["J1:J1/verify:1"])
    );
    assert_eq!(
        cli(
            &root,
            &["inspect", "--run", &id2, "--attempt", "J1:J1/publish:2"],
        )["data"]["inputs"]["release"]["artifact"],
        release_sha
    );
    let artifacts = final_job["artifacts"].as_array().unwrap();
    assert_eq!(artifacts.len(), 2);
    let receipt_path = artifacts.iter().find(|a| a["name"] == "receipt").unwrap()["path"]
        .as_str()
        .unwrap();
    let receipt: Value = serde_json::from_slice(&fs::read(receipt_path).unwrap()).unwrap();
    assert_eq!(receipt["sha256"], release_sha);

    let raw_events = Command::new(env!("CARGO_BIN_EXE_autopilot"))
        .args(["events", "--run", &id2, "--json"])
        .current_dir(&root)
        .env_clear()
        .env("HOME", dir.home.path())
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    assert!(raw_events.status.success());
    let records: Vec<Value> = String::from_utf8(raw_events.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap()["data"]["event"].take())
        .collect();
    let pos = |kind: &str, attempt: Option<&str>| {
        records
            .iter()
            .position(|e| e["type"] == kind && attempt.is_none_or(|a| e["attemptId"] == a))
            .unwrap_or_else(|| panic!("{kind} {attempt:?} in {records:?}"))
    };
    let answer = pos("answer", None);
    let resume = pos("resume", None);
    let admit2 = pos("admit", Some("J1:J1/publish:2"));
    assert!(answer < resume && resume < admit2, "{records:?}");
    assert!(
        records[resume + 1..admit2]
            .iter()
            .any(|e| e["type"] == "reconciled" && e["attemptId"] == "J1:J1/publish:1"),
        "{records:?}"
    );

    key(&mut tty, b"h", &id2);
    key(&mut tty, b"\r", "f View files");
    key(&mut tty, b"f", "receipt.json");
    key(&mut tty, b"]", "# Notes 2.4");
    key(&mut tty, b"\x1b", "f View files");
    key(&mut tty, b"q", "Live demos");
    tty.input.write_all(b"q").unwrap();
    tty.finish(0);

    // Russian card keeps both experiences and controls readable.
    let ru_examples: toml::Value =
        toml::from_str(include_str!("../../locales/ru/examples.toml")).unwrap();
    let ru_purpose = ru_examples["recovery"]["purpose"].as_str().unwrap();
    dir.language = Some("ru");
    let mut ru = Terminal::open(&dir, &["demo"]);
    ru.expect(&russian("AUTOPILOT   /   Live demos"));
    let ru_card = select(&mut ru, "s → Enter");
    assert!(
        ru_card.contains(ru_purpose)
            && ru_card.contains(&russian("Your approval required"))
            && ru_card.contains("HTTP 503"),
        "{ru_card}"
    );
    ru.input.write_all(b"q").unwrap();
    ru.finish(0);
}

// The run command prints its own handover before the gallery takes the
// terminal back. Check only the final, fully rendered gallery screen.
fn git_result(tty: &mut Terminal) -> String {
    let seen = tty.expect_matching("Git result", |seen| {
        let frame = seen.rsplit("\x1b[2J").next().unwrap();
        frame.contains("Series · complete") && frame.contains("q Back")
    });
    seen.rsplit("\x1b[2J").next().unwrap().to_owned()
}

// Full SHAs and preservation commands are in the secondary view.
fn git_details(tty: &mut Terminal, sha: &str) -> String {
    tty.input.write_all(b"i").unwrap();
    let mut details = tty.expect("Esc Back");
    while !plain(&details).contains(&format!("git branch NAME {sha}"))
        || !(details.contains("--attr-source=")
            || plain(&details).contains("An external diff needs Git with --attr-source support."))
    {
        tty.input.write_all(b"\x1b[6~").unwrap();
        details.push_str(&tty.expect("Esc Back"));
    }
    tty.input.write_all(b"\x1b").unwrap();
    tty.expect("q Back");
    details
}

// Criterion 3: real PTY view of the Git demo queue, contributions, audit
// conclusion, diff hints (with and without --attr-source), preservation and
// targeted cleanup.
fn gallery_git() {
    use serde_json::Value;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    let mut dir = Sandbox::new();
    let data = dir.home.path().join(".local/share/autopilot/demos");
    let project = |root: &Path| {
        let mut builds = fs::read_dir(root.join("git")).unwrap();
        let path = builds.next().unwrap().unwrap().path();
        assert!(builds.next().is_none());
        path
    };
    let invoke = |home: &Path, root: &Path, args: &[&str], code| {
        let output = Command::new(env!("CARGO_BIN_EXE_autopilot"))
            .args(args)
            .arg("--json")
            .current_dir(root)
            .env_clear()
            .env("HOME", home)
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(code), "{reply}");
        reply
    };
    let key = |tty: &mut Terminal, keys: &[u8], expected: &str| {
        tty.input.write_all(keys).unwrap();
        tty.expect(expected)
    };
    let git = |root: &Path, args: &[&str]| {
        let out = Command::new("/usr/bin/git")
            .env_clear()
            .env("LC_ALL", "C")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("PATH", "/usr/bin:/bin")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
    };

    // Navigate to git, inspect checked plan, start, wait for completion, and
    // verify comparison hints, audit conclusion, patch viewer and paths in EN and RU.
    let mut tty = Terminal::open(&dir, &["demo"]);
    tty.expect("Live demos");
    key(
        &mut tty,
        b"\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B",
        "› git",
    );
    let plan = key(&mut tty, b"p", "M1-1 (audit)");
    assert!(
        plan.contains("010-r4t3s")
            && plan.contains("011-r4t3s")
            && plan.contains("Independent commit"),
        "{plan}"
    );
    let queue = key(&mut tty, b"\r", "Detach");
    assert!(
        queue.contains("010-r4t3s")
            && queue.contains("011-r4t3s")
            && queue.contains("M1-1")
            && queue.contains("J3"),
        "{queue}"
    );
    let mut shown = git_result(&mut tty);

    let repo = project(&data);
    let first = invoke(dir.home.path(), &repo, &["status"], 0);
    let run1 = first["runId"].as_str().unwrap().to_owned();
    let series_sha = first["data"]["gitResult"]["resultSha"]
        .as_str()
        .unwrap()
        .to_owned();
    let base_sha = first["data"]["gitResult"]["baseSha"]
        .as_str()
        .unwrap()
        .to_owned();
    let diff_cmd = first["data"]["gitResult"]["diff"]
        .as_str()
        .unwrap()
        .to_owned();
    let ind_sha = first["data"]["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["accepted"]["independent"] == true)
        .unwrap()["accepted"]["candidateSha"]
        .as_str()
        .unwrap()
        .to_owned();

    assert!(
        shown.contains("Audit passed")
            && shown.contains("support.patch")
            && shown.contains(&ind_sha[..8])
            && !shown.contains(&series_sha)
            && !shown.contains("--attr-source="),
        "{shown}"
    );
    shown.push_str(&git_details(&mut tty, &ind_sha));
    let flat = plain(&shown);
    assert!(
        flat.contains(&series_sha)
            && flat.contains(&base_sha)
            && flat.contains(&ind_sha)
            && flat.contains("--attr-source=")
            && flat.contains(&format!("git branch NAME {series_sha}"))
            && flat.contains(&format!("git branch NAME {ind_sha}"))
            && flat.contains("support.patch")
            && flat.contains("Audit passed"),
        "{flat}"
    );
    // Confirm the shown diff command runs in the demo repository.
    let diff_args: Vec<&str> = diff_cmd.split_whitespace().skip(1).collect();
    let diff_out = git(&repo, &diff_args);
    assert!(diff_out.contains("store/shipping.py") && diff_out.contains("store/stock.py"));

    key(&mut tty, b"f", "help@example.invalid");
    key(&mut tty, b"\x1b", "f View files");
    key(&mut tty, b"i", "/artifacts/");
    key(&mut tty, b"\x1b", "f View files");
    key(&mut tty, b"w", "Quit");
    key(&mut tty, b"q", "Live demos");

    // Repeat to create a second run, then inspect clean --dry-run and preserve
    // both SHAs before targeted cleanup.
    key(&mut tty, b"\r", "010-r4t3s");
    key(&mut tty, b"q", "Live demos");
    until(|| invoke(dir.home.path(), &repo, &["status"], 0)["data"]["state"] == "succeeded");
    let second = invoke(dir.home.path(), &repo, &["status"], 0);
    let run2 = second["runId"].as_str().unwrap().to_owned();
    assert_ne!(run1, run2);

    // Preview cleanup of run1 in gallery and verify both SHAs are listed.
    key(&mut tty, b"h", &run2);
    key(&mut tty, b"\x1b[B", &format!("› {run1}"));
    let mut preview = key(&mut tty, b"d", "Enter Clean");
    while !plain(&preview).contains(&format!("git branch NAME {ind_sha}")) {
        tty.input.write_all(b"\x1b[6~").unwrap();
        preview.push_str(&tty.expect("Enter Clean"));
    }
    let flat_preview = plain(&preview);
    assert!(
        flat_preview.contains(&format!("git branch NAME {series_sha}"))
            && flat_preview.contains(&format!("git branch NAME {ind_sha}")),
        "{flat_preview}"
    );
    // Save both results in the demo repository before targeted cleanup.
    git(&repo, &["branch", "saved-series", &series_sha]);
    git(&repo, &["branch", "saved-support", &ind_sha]);
    key(&mut tty, b"\r", "Type yes");
    key(&mut tty, b"yes\n", "Live demos");
    tty.input.write_all(b"q").unwrap();
    tty.finish(0);

    // Both saved branches remain accessible and sibling run2 stays intact.
    assert_eq!(git(&repo, &["rev-parse", "saved-series"]), series_sha);
    assert_eq!(git(&repo, &["rev-parse", "saved-support"]), ind_sha);
    assert_eq!(
        invoke(dir.home.path(), &repo, &["history"], 0)["data"]["runs"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        invoke(dir.home.path(), &repo, &["status", "--run", &run2], 0)["data"]["state"],
        "succeeded"
    );

    // Check Russian rendering of the git demo result screen.
    dir.language = Some("ru");
    let mut tty = Terminal::open(&dir, &["demo"]);
    tty.expect(&russian("AUTOPILOT   /   Live demos"));
    key(
        &mut tty,
        b"\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B",
        "› git",
    );
    key(&mut tty, b"h", &run2);
    let ru_result = key(&mut tty, b"\r", &russian("Series · complete"));
    let flat_ru = plain(&ru_result);
    assert!(
        flat_ru.contains(
            &russian("Source branch {branch} stayed at {base}")
                .replace("{branch}", "main")
                .replace("{base}", &base_sha[..8])
        ),
        "{flat_ru}"
    );
    key(&mut tty, b"q", "› git");
    tty.input.write_all(b"q").unwrap();
    tty.finish(0);

    // With a Git that refuses --attr-source, verify the unavailable reason is
    // displayed while keeping both SHAs, bounds and save commands.
    let no_attr = Sandbox::new();
    let fake_bin = no_attr.root.path().join("no-tools");
    fs::create_dir_all(&fake_bin).unwrap();
    let fake_git = fake_bin.join("git");
    fs::write(
        &fake_git,
        r#"#!/bin/sh
case " $* " in
  *" --attr-source="*)
    echo 'unsupported --attr-source' >&2
    exit 129;;
esac
exec /usr/bin/git "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&fake_git, fs::Permissions::from_mode(0o755)).unwrap();

    let mut tty = Terminal::open(&no_attr, &["demo"]);
    tty.expect("Live demos");
    key(
        &mut tty,
        b"\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B",
        "› git",
    );
    key(&mut tty, b"\r", "010-r4t3s");
    let mut degraded = git_result(&mut tty);
    let no_attr_repo = project(&no_attr.home.path().join(".local/share/autopilot/demos"));
    let st = invoke(no_attr.home.path(), &no_attr_repo, &["status"], 0)["data"].take();
    assert_eq!(st["gitResult"]["diff"], Value::Null);
    assert!(
        st["gitResult"]["unavailable"]
            .as_str()
            .unwrap()
            .contains("unsupported --attr-source")
    );
    let s_sha = st["gitResult"]["resultSha"].as_str().unwrap();
    let b_sha = st["gitResult"]["baseSha"].as_str().unwrap();
    let i_sha = st["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["accepted"]["independent"] == true)
        .unwrap()["accepted"]["candidateSha"]
        .as_str()
        .unwrap();

    degraded.push_str(&git_details(&mut tty, i_sha));
    let flat_degraded = plain(&degraded);
    assert!(
        flat_degraded.contains("unsupported --attr-source")
            && flat_degraded.contains("An external diff needs Git with --attr-source support.")
            && flat_degraded.contains(b_sha)
            && flat_degraded.contains(s_sha)
            && flat_degraded.contains(i_sha)
            && flat_degraded.contains(&format!("git branch NAME {s_sha}"))
            && flat_degraded.contains(&format!("git branch NAME {i_sha}"))
            && flat_degraded.contains("Audit passed"),
        "{flat_degraded}"
    );
    key(&mut tty, b"q", "Live demos");
    tty.input.write_all(b"q").unwrap();
    tty.finish(0);
}

// Only a real PTY can exercise expanding Claude tool calls with Enter, leaving
// and returning to the same blocked session, typing a quoted headline via ?,
// opening the reviewer session from the graph and flipping attempts with [ ].
fn gallery_agents() {
    use serde_json::Value;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    let mut dir = Sandbox::new();
    // Place a canary claude on the caller PATH used by Terminal::at_with_tmp.
    let canary_log = dir.home.path().join("canary-called");
    let canary = dir.root.path().join("no-tools/claude");
    fs::create_dir_all(canary.parent().unwrap()).unwrap();
    fs::write(
        &canary,
        format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\nexit 99\n",
            canary_log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&canary, fs::Permissions::from_mode(0o755)).unwrap();

    let data = dir.home.path().join(".local/share/autopilot/demos");
    let project = || {
        let mut builds = fs::read_dir(data.join("agents")).unwrap();
        let path = builds.next().unwrap().unwrap().path();
        assert!(builds.next().is_none());
        path
    };
    let cli = |root: &Path, args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_autopilot"))
            .args(args)
            .arg("--json")
            .current_dir(root)
            .env_clear()
            .env("HOME", dir.home.path())
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(0), "{reply}");
        reply
    };
    let key = |tty: &mut Terminal, keys: &[u8], expected: &str| {
        tty.input.write_all(keys).unwrap();
        tty.expect(expected)
    };
    let select = |tty: &mut Terminal, tail: &str| {
        tty.input.write_all(b"\x1b[B").unwrap();
        tty.expect_matching(&format!("› agents .. {tail}"), |seen| {
            seen.split_once("› agents")
                .is_some_and(|(_, rest)| rest.contains(tail))
        })
    };

    let mut tty = Terminal::open(&dir, &["demo"]);
    tty.expect("Live demos");
    let card = select(&mut tty, "q Quit");
    assert!(
        card.contains("Local simulator")
            && card.contains("Your answer required")
            && card.contains("Clay Yard")
            && card.contains("Saturday in Clay")
            && card.contains("HTTP 429"),
        "{card}"
    );

    // Copy prompt warns about installed clients outside ./bin/demo-env before confirmation.
    let copy_prompt = key(&mut tty, b"c", "Esc Cancel");
    assert!(
        copy_prompt.contains("Outside the training environment")
            && copy_prompt.contains("installed")
            && copy_prompt.contains("./bin/demo-env"),
        "{copy_prompt}"
    );
    key(&mut tty, b"\x1b", "Live demos");

    // Checked plan shows the local simulator notice, steps and 3 s transient retry.
    let plan = key(&mut tty, b"p", "Esc Back");
    assert!(
        plan.contains("Local simulator runs claude")
            && plan.contains("workshop.txt")
            && plan.contains("author")
            && plan.contains("review")
            && plan.contains("publish")
            && plan.contains("3 s (transient)"),
        "{plan}"
    );
    let root = project();
    key(&mut tty, b"\x1b", "Live demos");
    assert_eq!(cli(&root, &["status"])["data"]["counts"]["attempts"], 0);

    // Start the demo and wait for author's blocked question.
    key(&mut tty, b"\r", "Waiting for an answer");
    let run_id = cli(&root, &["status"])["runId"]
        .as_str()
        .unwrap()
        .to_owned();
    let inbox = cli(&root, &["inbox", "--run", &run_id])["data"].clone();
    assert_eq!(inbox.as_array().unwrap().len(), 1);
    let q1 = inbox[0]["requestId"].as_str().unwrap().to_owned();
    let before_job = cli(&root, &["inspect", "J1", "--run", &run_id])["data"].clone();
    assert_eq!(before_job["artifacts"], serde_json::json!([]));
    assert_eq!(
        before_job["nodes"]["J1/review"]["attemptIds"],
        serde_json::json!([])
    );
    assert_eq!(
        before_job["nodes"]["J1/publish"]["attemptIds"],
        serde_json::json!([])
    );
    let author1 = cli(
        &root,
        &["inspect", "--run", &run_id, "--attempt", "J1:J1/author:1"],
    )["data"]
        .clone();
    let sid1 = author1["diagnostics"]["session"]
        .as_str()
        .unwrap()
        .to_owned();

    // Enter opens author's session; Enter again expands the Read tool call and its actual output.
    let collapsed = key(&mut tty, b"\r", "Read file workshop.txt");
    assert!(collapsed.contains("1 file read"), "{collapsed}");
    let expanded = key(&mut tty, b"\r", "Seats: 8");
    assert!(
        expanded.contains(&sid1)
            && expanded.contains("#call-read-workshop")
            && expanded.contains("Studio: Clay Yard")
            && expanded.contains("Price: 25 USD"),
        "{expanded}"
    );
    key(&mut tty, b"\r", "1 file read");
    key(&mut tty, b"\x1b", "Waiting for an answer");

    // Leave from the question without answering and exit gallery.
    key(&mut tty, b"q", "Live demos");
    tty.input.write_all(b"q").unwrap();
    tty.finish(0);

    // Return from another directory to the exact same run ID and open question.
    let elsewhere = tempfile::tempdir().unwrap();
    let mut tty = Terminal::at(&dir, &["demo"], elsewhere.path());
    tty.expect("Live demos");
    select(&mut tty, "q Quit");
    key(&mut tty, b"\r", "Waiting for an answer");
    assert_eq!(cli(&root, &["inbox", "--run", &run_id])["data"], inbox);

    // Type a custom headline with spaces and quotes via ?, Enter (reply), text, Enter.
    let headline = "Clay & \"Coffee\" Morning";
    let mut question_screen = key(&mut tty, b"?", "inbox/workshop.txt");
    if !question_screen
        .split_once("inbox/workshop.txt")
        .unwrap()
        .1
        .contains("Quit")
    {
        question_screen.push_str(&tty.expect("Quit"));
    }
    assert!(
        question_screen.contains("Clay Yard") && question_screen.contains("Saturday in Clay"),
        "{question_screen}"
    );
    tty.input.write_all(b"\r").unwrap();
    tty.input.write_all(headline.as_bytes()).unwrap();
    tty.input.write_all(b"\r").unwrap();

    // Watch the live run through author continuation, reviewer HTTP 429 + 3 s
    // automatic retry and publish until completion.
    tty.expect("3 of 3 steps");
    until(|| cli(&root, &["status", "--run", &run_id])["data"]["state"] == "succeeded");

    // Verify exact attempt facts, session continuation, HTTP 429 transient retry and flyer bytes.
    let final_status = cli(&root, &["status", "--run", &run_id])["data"].clone();
    assert_eq!(final_status["state"], "succeeded");
    let final_job = cli(&root, &["inspect", "J1", "--run", &run_id])["data"].clone();
    assert_eq!(
        final_job["nodes"]["J1/author"]["attemptIds"],
        serde_json::json!(["J1:J1/author:1", "J1:J1/author:2"])
    );
    assert_eq!(
        final_job["nodes"]["J1/review"]["attemptIds"],
        serde_json::json!(["J1:J1/review:1", "J1:J1/review:2"])
    );
    assert_eq!(
        final_job["nodes"]["J1/publish"]["attemptIds"],
        serde_json::json!(["J1:J1/publish:1"])
    );

    let author2 = cli(
        &root,
        &["inspect", "--run", &run_id, "--attempt", "J1:J1/author:2"],
    )["data"]
        .clone();
    assert_eq!(author2["requestedSession"], sid1);
    assert_eq!(author2["diagnostics"]["session"], sid1);
    assert_eq!(author2["turn"]["requestId"], q1);
    assert_eq!(author2["turn"]["answer"], headline);

    let review1 = cli(
        &root,
        &["inspect", "--run", &run_id, "--attempt", "J1:J1/review:1"],
    )["data"]
        .clone();
    let review2 = cli(
        &root,
        &["inspect", "--run", &run_id, "--attempt", "J1:J1/review:2"],
    )["data"]
        .clone();
    assert_eq!(review1["outcome"]["status"], "failed");
    assert_eq!(review1["diagnostics"]["exitCode"], 1);
    assert!(
        review1["outcome"]["message"]
            .as_str()
            .unwrap()
            .contains("HTTP 429")
    );
    assert_eq!(review1["retryCause"], "transient");
    assert_eq!(review2["retry"]["kind"], "automatic");
    assert_eq!(review2["retry"]["attemptId"], "J1:J1/review:1");
    assert!(review2["retry"]["dueAt"].is_u64());
    assert_ne!(review2["diagnostics"]["session"].as_str().unwrap(), sid1);
    assert_eq!(
        review1["inputs"]["brief"]["artifact"],
        review2["inputs"]["brief"]["artifact"]
    );
    assert_eq!(
        review1["inputs"]["subject"]["artifact"],
        review2["inputs"]["subject"]["artifact"]
    );

    let artifacts = final_job["artifacts"].as_array().unwrap();
    assert_eq!(artifacts.len(), 1);
    assert_eq!(artifacts[0]["name"], "flyer");
    let expected_flyer = format!(
        "# {headline}\n\nOpen Pottery Workshop at Clay Yard\n\n- Studio: Clay Yard\n- Day: Saturday\n- Time: 11:00\n- Seats: 8\n- Price: 25 USD\n"
    );
    let flyer_path = artifacts[0]["path"].as_str().unwrap();
    assert_eq!(fs::read(flyer_path).unwrap(), expected_flyer.as_bytes());

    // On the completed graph focus is on publish; move up to review,
    // enter its session and compare both attempts with [ and ].
    key(&mut tty, b"k", "Verified flyer.md");
    let rev_attempt2 = key(&mut tty, b"\r", "2 file reads");
    assert!(rev_attempt2.contains("attempt 2 of 2"), "{rev_attempt2}");
    let rev_attempt1 = key(&mut tty, b"[", "attempt 1 of 2");
    assert!(rev_attempt1.contains("HTTP 429"), "{rev_attempt1}");
    key(&mut tty, b"]", "attempt 2 of 2");
    let rev_expanded = key(&mut tty, b"\r", "#call-review-draft");
    assert!(
        rev_expanded.contains("Note: Ask the owner") && rev_expanded.contains(headline),
        "{rev_expanded}"
    );
    key(&mut tty, b"\x1b", "3 of 3 steps");
    key(&mut tty, b"q", "Repeat demo");

    // Open the result from history and view flyer.md with f.
    key(&mut tty, b"h", &run_id);
    let mut finished = key(&mut tty, b"\r", "f View files");
    if !finished
        .split_once("f View files")
        .unwrap()
        .1
        .contains("q Back")
    {
        finished.push_str(&tty.expect("q Back"));
    }
    assert!(
        finished.contains(headline) && finished.contains("Local simulator runs claude"),
        "{finished}"
    );
    let file_view = key(&mut tty, b"f", "Esc Back");
    assert!(
        file_view.contains(headline) && file_view.contains("Price: 25 USD"),
        "{file_view}"
    );
    key(&mut tty, b"\x1b", "f View files");
    key(&mut tty, b"q", "Live demos");
    tty.input.write_all(b"q").unwrap();
    tty.finish(0);

    // Russian card keeps the local simulator notice, answer requirement and retry visible.
    let ru_examples: toml::Value =
        toml::from_str(include_str!("../../locales/ru/examples.toml")).unwrap();
    let ru_purpose = ru_examples["agents"]["purpose"].as_str().unwrap();
    let ru_flow = ru_examples["agents"]["story"]["flow"]
        .as_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    dir.language = Some("ru");
    let mut ru = Terminal::open(&dir, &["demo"]);
    ru.expect(&russian("AUTOPILOT   /   Live demos"));
    let ru_card = select(&mut ru, "HTTP 429");
    assert!(
        ru_card.contains(ru_purpose)
            && ru_card.contains(&russian("Your answer required"))
            && ru_card.contains(ru_flow),
        "{ru_card}"
    );
    ru.input.write_all(b"q").unwrap();
    ru.finish(0);

    assert!(
        !canary_log.exists(),
        "canary claude must never run during gallery_agents"
    );
}

// Criteria 1 & 2: real PTY exercise of the team demo (card guide separate from
// watch, plan with maxParallel=2 and resource phone=1, pause, preview + Esc,
// confirmed :add, :move --first, approve while paused, detach/reopen across
// gallery, live resource-wait observation with a free slot, rejected move of
// the running phone owner, timeline check, Russian UI, and batch return).
fn gallery_team() {
    use serde_json::Value;
    use std::fs;
    use std::path::Path;

    let mut dir = Sandbox::new();
    let data = dir.home.path().join(".local/share/autopilot/demos");
    let project = |root: &Path| {
        let mut builds = fs::read_dir(root.join("team")).unwrap();
        let path = builds.next().unwrap().unwrap().path();
        assert!(builds.next().is_none());
        path
    };
    let invoke = |home: &Path, root: &Path, args: &[&str], code| {
        let output = Command::new(env!("CARGO_BIN_EXE_autopilot"))
            .args(args)
            .arg("--json")
            .current_dir(root)
            .env_clear()
            .env("HOME", home)
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(code), "{reply}");
        reply
    };
    let key = |tty: &mut Terminal, keys: &[u8], expected: &str| {
        tty.input.write_all(keys).unwrap();
        tty.expect(expected)
    };
    let select = |tty: &mut Terminal, tail: &str| {
        tty.input.write_all(b"\x1b[B\x1b[B\x1b[B").unwrap();
        tty.expect_matching(&format!("› team .. {tail}"), |seen| {
            seen.split_once("› team")
                .is_some_and(|(_, rest)| rest.contains(tail))
        })
    };

    // Open gallery, inspect team card, separate step guide (g), and checked plan (p).
    let mut tty = Terminal::open(&dir, &["demo"]);
    tty.expect("q Quit");
    let card = select(&mut tty, "q Quit");
    assert!(
        card.contains("Your approval required")
            && card.contains("g Steps")
            && card.contains(":add urgent.txt --after J1")
            && card.contains("? → a → Enter"),
        "{card}"
    );
    let guide = key(&mut tty, b"g", "Esc Back");
    assert!(
        guide.contains("Steps  /  team")
            && guide.contains(":add urgent.txt --after J1")
            && guide.contains(":move J5 --first")
            && guide.contains("resume --run ID"),
        "{guide}"
    );
    key(&mut tty, b"\x1b", "q Quit");

    let plan = key(&mut tty, b"p", "Esc Back");
    assert!(
        plan.contains("Enter Start")
            && plan.contains("Parallel limit  2")
            && plan.contains("Resource phone  ·  limit 1")
            && plan.contains("start.txt")
            && plan.contains("login.txt   ←   start.txt")
            && plan.contains("cart.txt   ←   start.txt")
            && plan.contains("manual.txt   ←   start.txt")
            && plan.contains("resources phone")
            && !plan.contains("urgent.txt"),
        "{plan}"
    );
    let root = project(&data);
    let planned = invoke(dir.home.path(), &root, &["plan"], 0)["data"].take();
    assert_eq!(planned["execution"]["maxParallel"], 2);
    assert_eq!(planned["resources"], serde_json::json!({"phone": 1}));
    assert_eq!(
        planned["nodes"]["J2/check"]["resources"],
        serde_json::json!(["phone"])
    );
    assert_eq!(
        planned["nodes"]["J3/check"]["resources"],
        serde_json::json!(["phone"])
    );
    assert_eq!(
        planned["nodes"]["J4/check"]["resources"],
        serde_json::json!([])
    );

    // Start from plan -> J1 reaches approval -> detach to gallery to view g Steps -> return.
    key(&mut tty, b"\r", "An answer is needed");
    let initial = invoke(dir.home.path(), &root, &["status"], 0);
    let run_id = initial["runId"].as_str().unwrap().to_owned();
    assert_eq!(initial["data"]["state"], "attention");
    assert_eq!(initial["data"]["live"], true);
    let q1 = invoke(dir.home.path(), &root, &["inbox", "--run", &run_id], 0)["data"][0].clone();

    key(&mut tty, b"q", "q Quit");
    let mid_guide = key(&mut tty, b"g", "Esc Back");
    assert!(mid_guide.contains(":move J5 --first"), "{mid_guide}");
    key(&mut tty, b"\x1b", "q Quit");
    key(&mut tty, b"\r", "An answer is needed");
    assert_eq!(
        invoke(dir.home.path(), &root, &["inbox", "--run", &run_id], 0)["data"][0],
        q1
    );

    // Pause, preview :add + Esc (nothing added), then confirm with y, then :move J5 --first.
    tty.input.write_all(b"p").unwrap();
    until(|| {
        invoke(dir.home.path(), &root, &["status", "--run", &run_id], 0)["data"]["mode"] == "paused"
    });
    assert_eq!(
        invoke(dir.home.path(), &root, &["inbox", "--run", &run_id], 0)["data"][0],
        q1
    );

    let preview = key(&mut tty, b":add urgent.txt --after J1\r", "y confirm");
    assert!(
        preview.contains("urgent.txt") && preview.contains("J1"),
        "{preview}"
    );
    assert_eq!(
        invoke(dir.home.path(), &root, &["queue"], 0)["data"]["jobs"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    key(&mut tty, b"\x1b", "Select");
    assert_eq!(
        invoke(dir.home.path(), &root, &["queue"], 0)["data"]["jobs"]
            .as_array()
            .unwrap()
            .len(),
        4
    );

    key(&mut tty, b":add urgent.txt --after J1\r", "y confirm");
    key(&mut tty, b"y", "The queue is updated");
    let after_add = invoke(dir.home.path(), &root, &["queue"], 0)["data"].take();
    let jobs = after_add["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 5);
    assert_eq!(jobs[4]["jobId"], "J5");
    assert_eq!(jobs[4]["source"]["key"], "urgent.txt");
    assert_eq!(jobs[4]["after"], serde_json::json!(["J1"]));

    key(&mut tty, b":move J5 --first\r", "The queue is updated");
    let after_move = invoke(dir.home.path(), &root, &["queue"], 0)["data"].take();
    assert_eq!(after_move["jobs"][0]["jobId"], "J5");
    assert_eq!(after_move["jobs"][0]["after"], serde_json::json!(["J1"]));

    // Approve J1 while paused -> no new checks start -> exit to gallery and return.
    let question_view = key(&mut tty, b"?", "Mobile Store build 42");
    assert!(question_view.contains("Version"), "{question_view}");
    key(&mut tty, b"a\r", "is recorded");
    assert_eq!(
        invoke(dir.home.path(), &root, &["inbox", "--run", &run_id], 0)["data"],
        serde_json::json!([])
    );
    let paused = invoke(dir.home.path(), &root, &["status", "--run", &run_id], 0)["data"].take();
    assert_eq!(paused["mode"], "paused");
    assert_eq!(paused["counts"]["attempts"], 1);

    key(&mut tty, b"q", "q Quit");
    let still_paused = invoke(dir.home.path(), &root, &["status", "--run", &run_id], 0);
    assert_eq!(still_paused["runId"], run_id);
    assert_eq!(still_paused["data"]["counts"]["attempts"], 1);

    key(&mut tty, b"\r", "Paused · no steps running");
    assert_eq!(
        invoke(dir.home.path(), &root, &["status", "--run", &run_id], 0)["data"]["counts"]["attempts"],
        1
    );

    // Resume with p -> J5 (urgent) takes phone first alongside J4 (manual).
    // Once J4 finishes while a phone check holds phone, one slot is free and
    // remaining phone checks wait solely for resource phone (without fixing the
    // completion winner between independent J4 and J5).
    tty.input.write_all(b"p").unwrap();
    until(|| {
        let st = invoke(dir.home.path(), &root, &["status", "--run", &run_id], 0)["data"].take();
        assert_ne!(
            st["state"], "succeeded",
            "finished before observing resource wait: {st}"
        );
        let running = st["running"].as_array().unwrap();
        let j4_done = st["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|j| j["jobId"] == "J4" && j["progress"]["kind"] == "completed");
        if j4_done && running.len() == 1 {
            let owner = running[0].as_str().unwrap();
            let (owner_job, owner_node, waiting_nodes, target_job): (&str, &str, &[&str], &str) =
                match owner {
                    "J5:J5/check:1" => ("J5", "J5/check", &["J2/check", "J3/check"], "J2"),
                    "J2:J2/check:1" => ("J2", "J2/check", &["J3/check"], "J3"),
                    _ => return false,
                };
            assert_eq!(st["executors"][0]["nodeId"], owner_node);
            for waiting in waiting_nodes {
                let waits = st["waits"][waiting].as_array().unwrap();
                assert_eq!(waits.len(), 1, "{waiting}: {waits:?}");
                assert_eq!(waits[0]["kind"], "resource");
                assert_eq!(waits[0]["name"], "phone");
                assert_eq!(waits[0]["attemptIds"], serde_json::json!([owner]));
            }

            // Req 5: Moving a dispatched job must not release phone or change the queue.
            let rev_before = st["revision"].as_u64().unwrap();
            let rejected = invoke(
                dir.home.path(),
                &root,
                &["move", owner_job, "--before", target_job],
                2,
            );
            assert_eq!(rejected["error"]["code"], "invalid_request");
            assert_eq!(
                invoke(dir.home.path(), &root, &["queue"], 0)["data"]["revision"].as_u64(),
                Some(rev_before)
            );
            return true;
        }
        false
    });

    // Watch displays the resource wait and finishes cleanly; inspect result and reports in gallery.
    tty.expect("Waits for resource phone");
    tty.expect("✓ Completed");
    assert_eq!(
        invoke(dir.home.path(), &root, &["status", "--run", &run_id], 0)["data"]["state"],
        "succeeded"
    );
    key(&mut tty, b"q", "q Quit");
    key(&mut tty, b"h", &run_id);
    let mut result_screen = key(&mut tty, b"\r", "f View files");
    while !result_screen.contains("manual.txt") {
        tty.input.write_all(b"\x1b[6~").unwrap();
        result_screen.push_str(&tty.expect("f View files"));
    }
    assert!(
        result_screen.contains("urgent.txt")
            && result_screen.contains("login.txt")
            && result_screen.contains("cart.txt")
            && result_screen.contains("manual.txt"),
        "{result_screen}"
    );
    let report = key(&mut tty, b"f", "Esc Back");
    assert!(
        report.contains("order-42") && report.contains("Verdict: Passed"),
        "{report}"
    );
    key(&mut tty, b"\x1b", "q Back");
    key(&mut tty, b"q", "q Quit");
    tty.input.write_all(b"q").unwrap();
    tty.finish(0);

    // Criterion 2: Cross-check events --timeline against plan and live status:
    // J5 gets phone first, then J2, then J3; never two phone owners; J4 overlaps J5.
    let raw_timeline = Command::new(env!("CARGO_BIN_EXE_autopilot"))
        .args(["events", "--run", &run_id, "--timeline", "--json"])
        .current_dir(&root)
        .env_clear()
        .env("HOME", dir.home.path())
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    assert!(raw_timeline.status.success());
    let mut starts = std::collections::BTreeMap::<String, u64>::new();
    let mut ends = std::collections::BTreeMap::<String, u64>::new();
    let mut phone_order = Vec::<String>::new();
    for line in String::from_utf8(raw_timeline.stdout).unwrap().lines() {
        let doc: Value = serde_json::from_str(line).unwrap();
        let data = &doc["data"];
        let Some(cursor) = data["cursor"].as_u64() else {
            continue;
        };
        if let Some(actions) = data["actions"].as_array() {
            for act in actions {
                if act["type"] == "start" {
                    let node = act["nodeId"].as_str().unwrap().to_owned();
                    if matches!(node.as_str(), "J5/check" | "J2/check" | "J3/check") {
                        phone_order.push(node.clone());
                    }
                    starts.insert(node, cursor);
                }
            }
        }
        if data["event"]["type"] == "finished" {
            let attempt = data["event"]["attemptId"].as_str().unwrap();
            let node = attempt.split(':').nth(1).unwrap().to_owned();
            ends.insert(node, cursor);
        }
    }
    assert_eq!(phone_order, vec!["J5/check", "J2/check", "J3/check"]);
    assert!(starts["J5/check"] < ends["J5/check"]);
    assert!(ends["J5/check"] <= starts["J2/check"]);
    assert!(starts["J2/check"] < ends["J2/check"]);
    assert!(ends["J2/check"] <= starts["J3/check"]);
    assert!(starts["J3/check"] < ends["J3/check"]);
    assert!(starts["J4/check"] < ends["J5/check"] && starts["J5/check"] < ends["J4/check"]);

    // Russian card, guide (g), and plan (p) show localized instructions and resource limits.
    dir.language = Some("ru");
    let ru_list_end =
        russian("p {preview}\n↑↓ Select   Enter {action}   h History   c Copy   {info}q Quit")
            .rsplit("{info}")
            .next()
            .unwrap()
            .to_owned();
    let ru_plan_end = russian("Enter Start   g Full plan   j JSON   ↑↓ Scroll   Esc Back");
    let mut ru = Terminal::open(&dir, &["demo"]);
    ru.expect(&ru_list_end);
    let ru_steps_hint = russian("g Steps   ");
    let ru_card = select(&mut ru, &ru_list_end);
    assert!(
        ru_card.contains(ru_steps_hint.trim_end())
            && ru_card.contains(&russian("Your approval required"))
            && ru_card.contains(":add urgent.txt --after J1"),
        "{ru_card}"
    );
    let ru_guide = key(&mut ru, b"g", &russian("↑↓ Scroll   Esc Back"));
    assert!(
        ru_guide.contains(&russian("Steps  /  {name}").replace("{name}", "team"))
            && ru_guide.contains(":add urgent.txt --after J1")
            && ru_guide.contains(":move J5 --first"),
        "{ru_guide}"
    );
    key(&mut ru, b"\x1b", &ru_list_end);
    let ru_resource = russian("Resource {resource}  ·  limit {capacity}")
        .replace("{resource}", "phone")
        .replace("{capacity}", "1");
    let ru_plan = key(&mut ru, b"p", &ru_plan_end);
    assert!(
        ru_plan.contains(&ru_resource)
            && ru_plan.contains(&russian("resources {names}").replace("{names}", "phone")),
        "{ru_plan}"
    );
    key(&mut ru, b"\x1b", &ru_list_end);
    ru.input.write_all(b"q").unwrap();
    ru.finish(0);

    // Returning through the gallery after a batch run (code 3, no live driver)
    // opens details with r Resume and g Steps, then resumes and finishes cleanly.
    let batch_dir = Sandbox::new();
    let batch = Command::new(env!("CARGO_BIN_EXE_autopilot"))
        .args(["demo", "team", "--json"])
        .current_dir(batch_dir.root.path())
        .env_clear()
        .env("HOME", batch_dir.home.path())
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    assert_eq!(batch.status.code(), Some(3));
    let batch_reply: Value = serde_json::from_slice(&batch.stdout).unwrap();
    let batch_id = batch_reply["runId"].as_str().unwrap().to_owned();
    let batch_root = Path::new(batch_reply["data"]["status"]["workspace"].as_str().unwrap());

    let mut tty = Terminal::open(&batch_dir, &["demo"]);
    tty.expect("q Quit");
    let batch_card = select(&mut tty, "q Quit");
    assert!(batch_card.contains("Enter Open"), "{batch_card}");
    let details = key(&mut tty, b"\r", "q Back");
    assert!(
        details.contains("r Resume")
            && details.contains("g Steps")
            && details.contains("w Graph and attempts"),
        "{details}"
    );
    let guide_back = key(&mut tty, b"g", "Esc Back");
    assert!(guide_back.contains("resume --run ID"), "{guide_back}");
    key(&mut tty, b"\x1b", "q Back");
    key(&mut tty, b"r", "An answer is needed");
    key(&mut tty, b"?", "Mobile Store build 42");
    let finished = key(&mut tty, b"a\r", "q Back");
    assert!(finished.contains("f View files"), "{finished}");
    assert_eq!(
        invoke(
            batch_dir.home.path(),
            batch_root,
            &["status", "--run", &batch_id],
            0
        )["data"]["state"],
        "succeeded"
    );
    key(&mut tty, b"q", "q Quit");
    tty.input.write_all(b"q").unwrap();
    tty.finish(0);
}

// Only a real PTY can exercise opening the conflict graph, resolution session,
// expanded Claude tool calls, MergeConflict attempt and Recheck of the new SHA
// from the gallery alongside EN/RU rendering and degraded --attr-source display.
fn gallery_conflict() {
    use serde_json::Value;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    let mut dir = Sandbox::new();
    let canary_log = dir.home.path().join("canary-conflict-called");
    let canary = dir.root.path().join("no-tools/claude");
    fs::create_dir_all(canary.parent().unwrap()).unwrap();
    fs::write(
        &canary,
        format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\nexit 99\n",
            canary_log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&canary, fs::Permissions::from_mode(0o755)).unwrap();

    let data = dir.home.path().join(".local/share/autopilot/demos");
    let project = |root: &Path| {
        let mut builds = fs::read_dir(root.join("conflict")).unwrap();
        let path = builds.next().unwrap().unwrap().path();
        assert!(builds.next().is_none());
        path
    };
    let invoke = |home: &Path, root: &Path, args: &[&str], code| {
        let output = Command::new(env!("CARGO_BIN_EXE_autopilot"))
            .args(args)
            .arg("--json")
            .current_dir(root)
            .env_clear()
            .env("HOME", home)
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(code), "{reply}");
        reply
    };
    let key = |tty: &mut Terminal, keys: &[u8], expected: &str| {
        tty.input.write_all(keys).unwrap();
        tty.expect(expected)
    };
    let select = |tty: &mut Terminal, tail: &str| {
        tty.input
            .write_all(b"\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B\x1b[B")
            .unwrap();
        tty.expect_matching(&format!("› conflict .. {tail}"), |seen| {
            seen.split_once("› conflict")
                .is_some_and(|(_, rest)| rest.contains(tail))
        })
    };

    // 1. Card, copy warning, checked plan, live run and finished result in EN.
    let mut tty = Terminal::open(&dir, &["demo"]);
    tty.expect("Live demos");
    let card = select(&mut tty, "q Quit");
    assert!(
        card.contains("Python 3, Git")
            && card.contains("Local simulator")
            && card.contains("No answer needed")
            && card.contains("channels.json")
            && card.contains("[\"email\"]")
            && card.contains("no notifications are sent"),
        "{card}"
    );

    let copy_prompt = key(&mut tty, b"c", "Esc Cancel");
    assert!(
        copy_prompt.contains("Outside the training environment")
            && copy_prompt.contains("./bin/demo-env"),
        "{copy_prompt}"
    );
    key(&mut tty, b"\x1b", "Live demos");

    let mut plan = key(&mut tty, b"p", "Esc Back");
    while !plain(&plan).contains("Conflict resolution resolve@1") {
        tty.input.write_all(b"\x1b[6~").unwrap();
        plan.push_str(&tty.expect("Esc Back"));
    }
    let flat_plan = plain(&plan);
    assert!(
        flat_plan.contains("Parallel limit 2")
            && flat_plan.contains("Local simulator runs claude")
            && flat_plan.contains("push.txt")
            && flat_plan.contains("sms.txt")
            && flat_plan.contains("project repair limit 1")
            && flat_plan.contains("Conflict resolution resolve@1 · claude"),
        "{flat_plan}"
    );

    key(&mut tty, b"\r", "Detach");
    let mut shown = git_result(&mut tty);
    assert!(
        plain(&shown).contains("Local simulator runs claude"),
        "{shown}"
    );

    let repo = project(&data);
    let first = invoke(dir.home.path(), &repo, &["status"], 0);
    let run_id = first["runId"].as_str().unwrap().to_owned();
    let base_sha = first["data"]["gitResult"]["baseSha"]
        .as_str()
        .unwrap()
        .to_owned();
    let result_sha = first["data"]["gitResult"]["resultSha"]
        .as_str()
        .unwrap()
        .to_owned();
    let order = first["data"]["order"].as_array().unwrap();
    let conflicted_job = order[1].as_str().unwrap().to_owned();

    assert!(
        shown.contains("[\"email\",\"sms\",\"push\"]") && !shown.contains("--attr-source="),
        "{shown}"
    );
    shown.push_str(&git_details(&mut tty, &result_sha));
    let flat = plain(&shown);
    assert!(
        flat.contains(&base_sha)
            && flat.contains(&result_sha)
            && flat.contains(&format!("Source branch main stayed at {:.8}", base_sha))
            && flat.contains("--attr-source=")
            && flat.contains(&format!("git branch NAME {result_sha}"))
            && flat.contains("Merge conflict resolved by an agent · files 1")
            && flat.contains("channels.json")
            && flat.contains("[\"email\",\"sms\",\"push\"]"),
        "{flat}"
    );

    // 2. Open graph & attempts from the result screen, find the conflicted job,
    //    open ship/candidate, inspect Recheck of the new SHA, expanded Resolve
    //    tool calls and the MergeConflict attempt.
    key(&mut tty, b"w", "Quit");
    if conflicted_job == "J2" {
        key(&mut tty, b"j", "sms.txt");
    }
    key(&mut tty, b"\r", "candidate");
    // Cursor starts on show; two steps up reach ship/candidate, which opens on Recheck.
    key(&mut tty, b"kk", "ship/candidate");
    let opened = key(&mut tty, b"\r", "OK");
    let flat_recheck = plain(&opened);
    assert!(
        flat_recheck.contains(&format!("Verifying commit {result_sha}"))
            && flat_recheck.contains("Ran 3 tests"),
        "{flat_recheck}"
    );

    // Walk back with [ from Recheck (5) -> InspectCandidate (4) -> Seal (3) -> Resolve (2).
    key(&mut tty, b"[", "InspectCandidate");
    key(&mut tty, b"[", "is ready");
    let resolve_collapsed = key(&mut tty, b"[", "1 edit");
    assert!(
        plain(&resolve_collapsed).contains("2 file reads"),
        "{resolve_collapsed}"
    );
    let resolve_expanded = key(&mut tty, b"\r", "[\"email\",\"sms\",\"push\"]");
    let flat_resolve = plain(&resolve_expanded);
    assert!(
        flat_resolve.contains("#call-read-conflict")
            && flat_resolve.contains("<<<<<<<")
            && flat_resolve.contains("#call-read-versions")
            && flat_resolve.contains("#call-write-channels")
            && flat_resolve.contains("[\"email\",\"sms\",\"push\"]"),
        "{flat_resolve}"
    );

    // Walk back once more to Integrate (1) to confirm the merge conflict path and sides.
    let merge_attempt = key(&mut tty, b"[", "merge conflict");
    assert!(
        plain(&merge_attempt).contains("channels.json"),
        "{merge_attempt}"
    );

    key(&mut tty, b"\x1b", "candidate");
    key(&mut tty, b"\x1b", "Quit");
    key(&mut tty, b"q", "Live demos");
    tty.input.write_all(b"q").unwrap();
    tty.finish(0);

    // 3. Russian card and result screen.
    let ru_examples: toml::Value =
        toml::from_str(include_str!("../../locales/ru/examples.toml")).unwrap();
    let ru_purpose = ru_examples["conflict"]["purpose"].as_str().unwrap();
    let ru_task = ru_examples["conflict"]["story"]["task"]
        .as_str()
        .unwrap()
        .lines()
        .last()
        .unwrap();
    let ru_back = russian("i Paths   w Graph and attempts   ↑↓ Scroll   q Back");
    let ru_back_tail = ru_back.split("   ").last().unwrap();
    dir.language = Some("ru");
    let mut ru = Terminal::open(&dir, &["demo"]);
    ru.expect(&russian("AUTOPILOT   /   Live demos"));
    let ru_card = select(&mut ru, ru_task);
    assert!(
        ru_card.contains("Python 3, Git")
            && ru_card.contains(ru_purpose)
            && ru_card.contains("channels.json")
            && ru_card.contains("[\"email\"]"),
        "{ru_card}"
    );
    key(&mut ru, b"h", &run_id);
    let mut ru_result = key(&mut ru, b"\r", &russian("Series · complete"));
    while !plain(&ru_result).contains("[\"email\",\"sms\",\"push\"]") {
        ru.input.write_all(b"\x1b[6~").unwrap();
        ru_result.push_str(&ru.expect(ru_back_tail));
    }
    let flat_ru = plain(&ru_result);
    assert!(
        flat_ru.contains(
            &russian("Source branch {branch} stayed at {base}")
                .replace("{branch}", "main")
                .replace("{base}", &base_sha[..8])
        ) && flat_ru.contains(&russian("Merge conflict resolved by an agent"))
            && flat_ru.contains("channels.json")
            && flat_ru.contains("[\"email\",\"sms\",\"push\"]"),
        "{flat_ru}"
    );
    key(&mut ru, b"q", "› conflict");
    ru.input.write_all(b"q").unwrap();
    ru.finish(0);

    // 4. Degraded Git refusing --attr-source still shows reason, bounds, final line and save command.
    let no_attr = Sandbox::new();
    let fake_bin = no_attr.root.path().join("no-tools");
    fs::create_dir_all(&fake_bin).unwrap();
    let fake_git = fake_bin.join("git");
    fs::write(
        &fake_git,
        r#"#!/bin/sh
case " $* " in
  *" --attr-source="*)
    echo 'unsupported --attr-source' >&2
    exit 129;;
esac
exec /usr/bin/git "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&fake_git, fs::Permissions::from_mode(0o755)).unwrap();
    let fake_canary = fake_bin.join("claude");
    fs::write(
        &fake_canary,
        format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\nexit 99\n",
            canary_log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&fake_canary, fs::Permissions::from_mode(0o755)).unwrap();

    let mut tty = Terminal::open(&no_attr, &["demo"]);
    tty.expect("Live demos");
    select(&mut tty, "q Quit");
    key(&mut tty, b"\r", "Detach");
    let mut degraded = git_result(&mut tty);
    let no_attr_repo = project(&no_attr.home.path().join(".local/share/autopilot/demos"));
    let st = invoke(no_attr.home.path(), &no_attr_repo, &["status"], 0)["data"].take();
    assert_eq!(st["gitResult"]["diff"], Value::Null);
    assert!(
        st["gitResult"]["unavailable"]
            .as_str()
            .unwrap()
            .contains("unsupported --attr-source")
    );
    let b_sha = st["gitResult"]["baseSha"].as_str().unwrap();
    let s_sha = st["gitResult"]["resultSha"].as_str().unwrap();
    degraded.push_str(&git_details(&mut tty, s_sha));
    let flat_degraded = plain(&degraded);
    assert!(
        flat_degraded.contains("unsupported --attr-source")
            && flat_degraded.contains("An external diff needs Git with --attr-source support.")
            && flat_degraded.contains(b_sha)
            && flat_degraded.contains(s_sha)
            && flat_degraded.contains(&format!("git branch NAME {s_sha}"))
            && flat_degraded.contains("channels.json")
            && flat_degraded.contains("[\"email\",\"sms\",\"push\"]"),
        "{flat_degraded}"
    );
    key(&mut tty, b"q", "Live demos");
    tty.input.write_all(b"q").unwrap();
    tty.finish(0);

    assert!(
        !canary_log.exists(),
        "canary claude must never run during gallery_conflict"
    );
}

pub(super) fn switch(dir: &Sandbox, run: &str) {
    let mut screen = Terminal::open(dir, &["watch", "--run", run]);
    screen.expect("J1");
    screen.input.write_all(b"g").unwrap();
    screen.expect("new (claude)");
    let preview = b":switch old --step J1/write\r";
    screen
        .input
        .write_all(&[&preview[..], b"y"].concat())
        .unwrap();
    screen.expect_frame("old (agy)");
    dir.cli(
        &[
            "switch", "--step", "J1/write", "--effort", "low", "--run", run,
        ],
        0,
    );
    screen.input.write_all(b"y").unwrap();
    screen.expect("version_conflict");
    let next = || {
        dir.cli(&["inspect", "J1/write", "--run", run], 0)["data"]["nodes"]["J1/write"]["nextAgent"]
            .clone()
    };
    assert_eq!(next()["name"], "new");
    screen.input.write_all(b"\x1b").unwrap();
    screen.expect("new (claude)");
    screen.input.write_all(preview).unwrap();
    screen.expect_frame("old (agy)");
    screen.input.write_all(b"y").unwrap();
    screen.expect("Agent switch recorded");
    assert_eq!(next()["name"], "old");
    screen.input.write_all(b"q").unwrap();
    screen.finish(0);
}
