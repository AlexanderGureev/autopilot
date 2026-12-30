mod common;
mod delivery;
mod observation;
mod runtime;
mod terminal;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use nix::{
    errno::Errno,
    sys::signal::{Signal, kill},
    unistd::Pid,
};
use serde_json::{Value, json};

use common::{PATIENCE, Sandbox, russian, validate};

fn checks(dir: &Sandbox) {
    dir.copy("examples/checks");

    // Only the real CLI writes the preflight plan to stderr and the result to
    // stdout. Both streams appear together in a first-time user's terminal.
    let (result, plan) = dir.start(&["run", "--workflow", "checks"]).streams(0);
    assert!(plan.contains("/bin/echo format") && plan.contains("/bin/echo test"));
    assert!(plan.contains("format → test") && plan.contains("may change project files"));
    assert!(result.contains("checks") && result.contains("✓ Completed"));
    assert!(
        result.contains("2 of 2")
            && result.contains("Actions dispatched 2, service phases included")
    );
    assert!(plan.lines().count() + result.lines().count() <= 10);

    for field in ["history", "attemptId", "diagnostics", "storageVersion"] {
        assert!(!result.contains(field), "{field}");
    }

    let status = dir.start(&["status", "--workflow", "checks"]).wait(0);
    assert_eq!(status.matches("✓ Completed").count(), 1);
    assert!(status.contains("checks") && status.contains("2 of 2"));

    let real = dir.cli(&["run", "--workflow", "checks"], 0);
    let simulated = dir.cli(&["simulate", "--scenario", "checks"], 0);

    assert!(real["runId"].is_string());
    assert_eq!(real["data"]["state"], simulated["data"]["state"]);
    assert_eq!(real["data"]["state"]["mode"], "normal");
    assert_eq!(real["data"]["status"]["mode"], "normal");
    assert_eq!(real["data"]["status"]["state"], "succeeded");
    assert_eq!(real["data"]["status"]["active"], false);
    let events = real["data"]["history"].as_array().unwrap();
    assert_eq!(events.len(), 5);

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
        events[2]["event"]["diagnostics"]["directory"],
        events[4]["event"]["diagnostics"]["directory"]
    );
}

fn pipes(dir: &Sandbox) {
    dir.write(
        "autopilot.toml",
        r#"
version = 2
[operations."foreign@1"]
kind = "external"
argv = ["/usr/bin/perl", "runner.pl", "two words", "literal 'q' \"$HOME\"; *", ""]
inputs.raw = { type = "string" }
outputs.size = { type = "integer" }
"#,
    );

    let payload = format!(r#"literal 'q' "$HOME"; * {}"#, "z".repeat(256 * 1024));
    let literal = serde_json::to_string(&payload).unwrap();
    dir.write(
        "workflows/foreign.toml",
        &format!(
            r#"
version = 1
[[nodes]]
id = "001"
uses = "foreign@1"
inputs.raw = {{ value = {literal} }}
[outputs]
n = {{ from = "001.size" }}
"#
        ),
    );

    dir.write("runner.pl", include_str!("runner.pl"));

    let text = dir.start(&["run", "--workflow", "foreign"]).wait(0);
    assert!(text.contains(&format!("n = {}", payload.len())));
    assert!(!text.contains("last diagnostic") && !text.contains("attemptId"));

    let run = dir.cli(&["run", "--workflow", "foreign"], 0);
    let result = &run["data"]["state"]["result"];

    assert_eq!(result["outputs"]["n"]["value"], payload.len());

    let event = &run["data"]["history"].as_array().unwrap().last().unwrap()["event"];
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
    let saved_request: Value =
        serde_json::from_str(&fs::read_to_string(folder.join("request")).unwrap()).unwrap();
    assert_eq!(saved_request["inputs"]["raw"], payload);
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

    let logs = dir.cli(&["logs", "001", "--tail", "1"], 0);
    assert_eq!(logs["data"][0]["line"], "last diagnostic");

    let help = dir.cli(&["get", "run"], 0);
    let schemas = &help["data"]["schemas"];
    validate(&schemas["request"], &request);
    validate(
        &schemas["response"],
        &serde_json::from_slice(&fs::read(folder.join("stdout")).unwrap()).unwrap(),
    );
}

fn cancel(dir: &Sandbox) {
    use std::os::unix::process::CommandExt;

    use rustix::process::{WaitId, WaitIdOptions, waitid};

    dir.write(
        "autopilot.toml",
        r#"
version = 2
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
    print $f "$$ $child " . getpgrp(0);
    close $f;
    rename "pids", "ready" or die;
}
sleep 300;
"#,
    );

    let mut running = dir.start(&["run", "--workflow", "stop", "--json"]);
    let ready = dir.root.path().join("ready");
    until(|| ready.is_file());

    // Only a real process group can reproduce macOS returning EPERM when
    // a second SIGKILL finds only zombies. Keep one member unreaped until exit.
    let ids = fs::read_to_string(ready).unwrap();
    let leader = ids.split_whitespace().last().unwrap().parse().unwrap();
    let mut member = std::process::Command::new("/usr/bin/true")
        .env_clear()
        .process_group(leader)
        .spawn()
        .unwrap();

    waitid(
        WaitId::Pid(rustix::process::Pid::from_child(&member)),
        WaitIdOptions::EXITED | WaitIdOptions::NOWAIT,
    )
    .unwrap()
    .unwrap();

    kill(Pid::from_raw(running.child.id() as i32), Signal::SIGINT).unwrap();
    running.wait_for_exit();
    assert!(member.wait().unwrap().success());

    let output: Value = serde_json::from_str(&running.wait(3)).unwrap();
    assert_eq!(output["data"]["status"]["mode"], "stopped");
    assert_eq!(output["data"]["status"]["state"], "paused");
    assert_eq!(output["data"]["status"]["unknown"]["long"], "1:long:1");
    let id = output["runId"].as_str().unwrap();

    assert_eq!(ids.split_whitespace().count(), 3);

    for id in ids.split_whitespace() {
        let pid = Pid::from_raw(id.parse().unwrap());

        until(|| kill(pid, None) == Err(Errno::ESRCH));
    }

    for signal in [Signal::SIGINT, Signal::SIGHUP, Signal::SIGTERM] {
        let inbox = dir.cli(&["inbox", "--run", id], 0);
        let key = inbox["data"][0]["requestId"].as_str().unwrap();
        dir.cli(&["answer", key, "--approve", "--run", id], 0);
        fs::remove_file(dir.root.path().join("ready")).unwrap();

        let mut resumed = dir.start(&["resume", "--run", id, "--json"]);
        resumed.wait_until(|_| dir.root.path().join("ready").exists());
        kill(Pid::from_raw(resumed.child.id() as i32), signal).unwrap();
        let report: Value = serde_json::from_str(&resumed.wait(3)).unwrap();
        assert_eq!(report["data"]["status"]["mode"], "stopped");
        assert_eq!(report["data"]["status"]["state"], "paused");
    }
    let inbox = dir.cli(&["inbox", "--run", id], 0);
    let key = inbox["data"][0]["requestId"].as_str().unwrap();
    dir.cli(&["answer", key, "--approve", "--run", id], 0);
    terminal::approved_retry(dir, id);
    dir.write("stop.pl", "exit 0;");
    assert_eq!(
        dir.cli(&["resume", "--run", id], 0)["data"]["status"]["state"],
        "succeeded"
    );

    // A real lease disappears with the driver. Cancellation must reconcile
    // the lost process, keep its unknown effect and never issue a retry.
    fs::remove_file(dir.root.path().join("ready")).unwrap();
    dir.write(
        "stop.pl",
        "open(my $f, '>', 'ready') or die; close $f; sleep 300;",
    );
    let mut orphan = dir.start(&["run", "--workflow", "stop", "--json"]);
    orphan.wait_until(|_| dir.root.path().join("ready").exists());
    orphan.child.kill().unwrap();
    orphan.child.wait().unwrap();
    let cancellation = dir.cli(&["cancel", "--clean"], 3);
    validate(
        &dir.cli(&["get", "cancel"], 0)["data"]["resultSchema"],
        &cancellation,
    );
    let data = &cancellation["data"];
    assert_eq!(data["status"]["counts"]["attempts"], 1);
    assert_eq!(data["cleanup"]["pending"][0]["unknown"]["long"], "1:long:1");
    assert_eq!(
        dir.cli(&["status", "--run", id], 0)["data"]["state"],
        "succeeded"
    );
}

fn pending_cancel(dir: &Sandbox) {
    dir.write(
        "autopilot.toml",
        r#"
version=2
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

    let run = dir.cli(&["run", "--workflow", "race"], 3);
    assert_eq!(run["data"]["status"]["mode"], "stopped");
    let events = run["data"]["history"].as_array().unwrap();
    assert!(
        events
            .iter()
            .flat_map(|r| r["actions"].as_array().unwrap())
            .all(|a| a["nodeId"] != "C")
    );
}

fn controls() {
    let dir = Sandbox::new();
    dir.copy("examples/checks");
    assert_eq!(
        dir.cli(&["available"], 2)["error"]["code"],
        "invalid_request"
    );
    dir.copy("examples/development");
    assert_eq!(dir.cli(&["available"], 1)["error"]["code"], "missing_tool");
    cancel(&Sandbox::new());
    pending_cancel(&Sandbox::new());
    control(&Sandbox::new());
    for signal in [false, true] {
        delivery::admission(&Sandbox::new(), signal);
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("switch") {
        switch_agent(&Sandbox::new());
        return switch_programs(&Sandbox::new());
    }
    if std::env::args().nth(1).as_deref() == Some("gallery") {
        return terminal::gallery();
    }
    if std::env::args().nth(1).as_deref() == Some("audits") {
        delivery::regroup(&Sandbox::new());
        return delivery::audits(&Sandbox::new());
    }
    if std::env::args().nth(1).as_deref() == Some("retry") {
        invalid_provider(&Sandbox::new());
        terminal::retry(&Sandbox::new());
        delivery::retry_preview(&Sandbox::new());
        open_code_retry();
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("release") {
        return worktree_release();
    }
    if std::env::args().nth(1).as_deref() == Some("materials") {
        delivery::interrupted_checkout(&Sandbox::new());
        return delivery::materials(&Sandbox::new());
    }
    if std::env::args().nth(1).as_deref() == Some("repro") {
        return delivery::repro(&Sandbox::new());
    }
    if std::env::args().nth(1).as_deref() == Some("runtime") {
        managed();
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("control") {
        controls();
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("terminal") {
        terminals();
        agents(&Sandbox::new());
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("series") {
        series();
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("delivery") {
        deliveries();
        delivery::crash(&Sandbox::new());
        return;
    }

    // Suites mostly wait for real processes and share no project or HOME.
    // The longest ones start first, at most one per available core.
    let suites: [fn(); 12] = [
        || pinned(&Sandbox::new()),
        managed,
        deliveries,
        || python("tests/packages.py"),
        || python("tests/specs.py"),
        processes,
        || python("tests/examples.py"),
        || python("tests/documents.py"),
        || python("tests/git_documents.py"),
        || python("tests/program_source.py"),
        || python("tests/materials.py"),
        || sqlite(&Sandbox::new()),
    ];
    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());

    std::thread::scope(|scope| {
        for _ in 0..workers.min(suites.len()) {
            scope.spawn(|| {
                while let Some(suite) = suites.get(next.fetch_add(1, Ordering::Relaxed)) {
                    suite();
                }
            });
        }
    });

    println!("Integration OK (child processes, SQLite recovery, Git worktrees)");
}

fn series() {
    delivery::regroup(&Sandbox::new());
    delivery::audits(&Sandbox::new());
    delivery::invalid_log(&Sandbox::new());
    delivery::retention();
    delivery::conflicts();
    delivery::interrupted_checkout(&Sandbox::new());
    delivery::materials(&Sandbox::new());
}

fn worktree_release() {
    delivery::swapped_cache(&Sandbox::new());
    delivery::release(&Sandbox::new());
    delivery::foreach_worktree(&Sandbox::new());
    delivery::foreach_release(&Sandbox::new());
    delivery::protected_checkout(&Sandbox::new());
    delivery::retained_checkouts(&Sandbox::new());
}

fn deliveries() {
    series();
    delivery::repro(&Sandbox::new());
    delivery::preflight(&Sandbox::new());
    worktree_release();
    delivery::route(&Sandbox::new());
    delivery::reversed(&Sandbox::new());
    delivery::clean_copy(&Sandbox::new());
    delivery::independent(&Sandbox::new());
    delivery::retry_preview(&Sandbox::new());
}

// Simulation cannot observe real filter invocation, child writes, file
// identity, or a writer killed between document publication and SQLite.
// Checkout conversion and substitution between prepare and the first
// path consumer can only be observed in the real assigned worktree.
fn python(suite: &str) {
    let status = std::process::Command::new("python3")
        .args(["-B", "-I", suite, env!("CARGO_BIN_EXE_autopilot")])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .status()
        .unwrap();
    assert!(status.success(), "{suite}: {status}");
}

// Only real binaries can exercise exec, inherited locks and incompatible
// private histories in a single database during a concurrent update.
fn pinned(dir: &Sandbox) {
    let project = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut command = std::process::Command::new("python3");
    command
        .args(["-B", "-I"])
        .arg(project.join("tests/pinned.py"))
        .arg(env!("CARGO_BIN_EXE_autopilot"))
        .current_dir(dir.root.path())
        .env_clear()
        .env("CARGO", env!("CARGO"))
        .env(
            "CARGO_HOME",
            std::env::var_os("CARGO_HOME")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| {
                    std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join(".cargo")
                }),
        )
        .env("HOME", dir.home.path())
        .env("TMPDIR", dir.root.path())
        .env("PATH", std::env::var_os("PATH").unwrap());
    let rustup = std::env::var_os("RUSTUP_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join(".rustup")
        });
    command.env("RUSTUP_HOME", rustup);

    // Cargo runs rustc in each dependency's directory. Keep rustup from
    // installing components requested by their rust-toolchain.toml files.
    if let Some(toolchain) = std::env::var_os("RUSTUP_TOOLCHAIN") {
        command.env("RUSTUP_TOOLCHAIN", toolchain);
    }

    let status = command.status().unwrap();
    assert!(status.success(), "pinned runs: {status}");
}

fn terminals() {
    terminal::retry(&Sandbox::new());
    delivery::diagnostics(&Sandbox::new());
    observation::flags(&Sandbox::new());
    observation::streams(&Sandbox::new());
    terminal::interactive(&Sandbox::new());
    terminal::source();
    terminal::gallery();
    terminal::language(Sandbox::new());
    terminal::background(&Sandbox::new());
    terminal::backpressure(&Sandbox::new());
    terminal::streams(&Sandbox::new());
}

fn processes() {
    terminals();
    quickstart(&Sandbox::new());
    release(&Sandbox::new());
    stalled_terminal(&Sandbox::new());
    controls();
    article(&Sandbox::new());
}

fn managed() {
    switch_agent(&Sandbox::new());
    switch_programs(&Sandbox::new());
    delivery::swapped(&Sandbox::new());
    delivery::verify_timeout(&Sandbox::new());
    delivery::lost_receipt(&Sandbox::new());
    runtime::boundaries();
    for lookup in [false, true] {
        delivery::timeout(&Sandbox::new(), lookup);
    }
    checks(&Sandbox::new());
    pipes(&Sandbox::new());
    agents(&Sandbox::new());
    provider_options(&Sandbox::new());
    agy(&Sandbox::new());
    opencode2();
    damaged_material(&Sandbox::new());
    invalid_provider(&Sandbox::new());

    for abandon in [false, true] {
        probe_stop(&Sandbox::new(), "claude", abandon);
    }
    probe_stop(&Sandbox::new(), "agy", false);

    vanished(&Sandbox::new());
}

// A real publisher can lose the CLI response after GitHub accepted a write.
// The engine never sees these operations. Exercise retries against a local gh.
fn release(dir: &Sandbox) {
    let project = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let status = std::process::Command::new("python3")
        .args(["-B", "-I"])
        .arg(project.join("tests/release.py"))
        .current_dir(dir.root.path())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", dir.home.path())
        .status()
        .unwrap();

    assert!(status.success(), "release publication scenario: {status}");
}

// The engine cannot observe a shell continuing in the caller's project after a
// failed download. Exercise the same plain text that the landing page copies.
fn quickstart(dir: &Sandbox) {
    let site = dir.home.path().join("site");
    let status = std::process::Command::new("python3")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tools/landing"))
        .arg("--build")
        .arg(&site)
        .status()
        .unwrap();
    assert!(status.success(), "{status}");

    dir.copy("examples/checks");
    let existing = dir.home.path().join(".local/bin/autopilot");
    fs::create_dir_all(existing.parent().unwrap()).unwrap();
    fs::write(
        &existing,
        "#!/bin/sh\necho \"$@\" >> \"$HOME/unexpected\"\n",
    )
    .unwrap();
    fs::set_permissions(&existing, fs::Permissions::from_mode(0o755)).unwrap();

    let offline = r#"
curl() {
    echo "simulated download error" >&2
    return 22
}
"#;

    for page in ["index.html", "ru/index.html"] {
        let html = fs::read_to_string(site.join(page)).unwrap();
        let (_, html) = html.split_once("<kbd id=\"quickstart\">").unwrap();
        let (raw, _) = html.split_once("</kbd>").unwrap();
        let commands = raw
            .replace("&gt;", ">")
            .replace("&lt;", "<")
            .replace("&quot;", "\"")
            .replace("&amp;", "&");

        let output = std::process::Command::new("/bin/sh")
            .args(["-c", &format!("{offline}\n{commands}")])
            .current_dir(dir.root.path())
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", dir.home.path())
            .env("TMPDIR", dir.home.path())
            .output()
            .unwrap();

        assert_eq!(output.status.code(), Some(22), "{page}: {output:?}");
        assert!(!dir.home.path().join("unexpected").exists(), "{page}");
        assert!(!dir.root.path().join("install.sh").exists(), "{page}");
    }
}

fn install_provider(dir: &Sandbox, name: &str, source: &str) {
    let path = format!("no-tools/{name}");
    dir.write(&path, source);
    fs::set_permissions(
        dir.root.path().join(path),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
}

// Validate both turns against the published schema, including the files
// request on a session continuation or a repair.
fn artifact_requests(dir: &Sandbox) {
    let schema = &dir.cli(&["get", "run"], 0)["data"]["schemas"]["request"];
    let requests = fs::read_to_string(dir.root.path().join("requests")).unwrap();
    let mut names = Vec::new();
    for line in requests.lines() {
        let request: Value = serde_json::from_str(line).unwrap();
        validate(schema, &request);
        let name = request["artifactDir"].as_str().unwrap();
        assert!(!dir.root.path().join(name).exists());
        names.push(name.to_owned());
    }
    assert_eq!(names.len(), 2);
    assert_ne!(names[0], names[1]);
}

// Provider flags, provider envelopes, pipe EOF and persistence of actual
// file copies are outside the virtual executor's observation.
fn agents(dir: &Sandbox) {
    fs::create_dir(dir.root.path().join("no-tools")).unwrap();
    std::os::unix::fs::symlink(
        env!("CARGO_BIN_EXE_autopilot"),
        dir.root.path().join("no-tools/autopilot"),
    )
    .unwrap();
    for name in ["codex", "claude"] {
        install_provider(
            dir,
            name,
            concat!(
                include_str!("common/provider.pl"),
                include_str!("provider.pl")
            ),
        );
    }
    let project = r#"version=2
[execution]
maxParallel=2
[agents.codex]
executor="codex"
args=["--sandbox", "read-only", "--extra", "", "two words", "--extra", "$HOME $(echo *) ' \" ; \\"]
[agents.claude]
executor="claude"
args=["--extra", "claude only"]
[operations."a@1"]
kind="agent"
agent="codex"
model='literal/$name'
instruction="ask"
[operations."b@1"]
kind="agent"
agent="claude"
effort='future-level'
skill="ask"
outputs.file={type='string',format='artifact'}
"#;
    dir.write("autopilot.toml", project);
    dir.write(
        "workflows/two.toml",
        r#"version=1
[[nodes]]
id="one"
uses="a@1"
effort='hi"gh\tail'
[[nodes]]
id="two"
uses="b@1"
model='other;model'
"#,
    );

    let driver = dir.start(&["run", "--workflow", "two", "--json"]);
    until(|| dir.cli(&["status", "--workflow", "two"], 0)["data"]["counts"]["active"] == 2);
    terminal::agents(dir);
    dir.write("finish-turn", "");
    let run: Value = serde_json::from_str(&driver.wait(3)).unwrap();
    let id = run["runId"].as_str().unwrap();
    let pending = dir.start(&["run", "--workflow", "two"]).wait(3);
    assert!(
        pending.contains("? Needs attention")
            && pending.contains(&format!("ap inbox --run {id}"))
            && pending.contains("Open questions: 2")
    );
    assert!(pending.contains(id) && !pending.contains("history"));
    for modified in [
        project
            .replace("literal/$name", "changed")
            .replace("future-level", "changed"),
        project.replace("read-only", "changed"),
    ] {
        dir.write("autopilot.toml", &modified);
        let conflict = dir.cli(&["run", "--workflow", "two"], 2);
        assert_eq!(conflict["error"]["code"], "invalid_request");
        assert!(conflict["error"]["message"].as_str().unwrap().contains(id));
    }

    let inbox = dir.cli(&["inbox", "--run", id], 0);
    let requests = inbox["data"].as_array().unwrap();
    assert_eq!(requests.len(), 2);
    let mut prior_watch = None;

    for q in requests {
        let request = q["requestId"].as_str().unwrap();
        let node = q["nodeId"].as_str().unwrap();
        assert_eq!(q["kind"], "question");
        assert_eq!(q["session"], format!("session-{node}-1"));
        let detail = dir.cli(&["show", request], 0);
        for (k, v) in q.as_object().unwrap() {
            assert_eq!(&detail["data"][k], v);
        }
        assert!(q.get("inputs").is_none() && q.get("turn").is_none() && q.get("message").is_none());
        let step = dir.start(&["inspect", node, "--run", id]).wait(0);
        assert!(
            step.contains(&format!("show {request} --run {id}"))
                && step.matches("--attempt").count() == 1,
            "{step}"
        );
        let text = format!("{node}\nline 2\n");
        let args = ["answer", request, "--run", id, "--text", &text];
        let partial = q == &requests[0];
        let current = terminal::answer(dir, id, request, &text, partial);
        if partial {
            prior_watch = Some(current);
        } else {
            terminal::after_peer(prior_watch.take().unwrap(), id);
        }
        let confirmation = dir.start(&args).wait(0);
        assert!(confirmation.contains(&format!("Answer {request} is recorded.")));
        assert_eq!(
            confirmation.contains(&format!("ap inbox --run {id}")),
            partial
        );
        assert_eq!(
            confirmation.contains(&format!("ap resume --run {id}")),
            !partial
        );
        let answer = dir.cli(&args, 0);
        let mut expected = json!({"accepted":true,"requestId":request,"needsResume":true});
        if q == &requests[0] {
            expected["remainingRequests"] = json!(1);
            expected["nextRead"] = json!(["inbox", "--run", id]);
        }
        assert_eq!(answer["data"], expected);
        assert_eq!(dir.cli(&args, 0), answer);
        assert_eq!(
            dir.cli(&["answer", request, "--text", "other"], 2)["error"]["code"],
            "stale_request"
        );
    }

    let restored = dir.cli(&["resume", "--run", id], 0);
    assert_eq!(restored["data"]["status"]["counts"]["attempts"], 5);
    artifact_requests(dir);
    assert_eq!(
        restored["data"]["state"]["nodes"]["two"]["outputs"]["file"]["value"],
        "note"
    );
    for scope in ["one", "1"] {
        let text = dir.start(&["inspect", scope, "--run", id]).wait(0);
        for n in 1..=3 {
            assert!(text.contains(&format!("1:one:{n}")));
        }
        if scope == "one" {
            assert!(text.contains("Executor of the last dispatch 1:one:3    codex"));
            assert!(text.contains("Actions dispatched 3"));
            assert_eq!(text.matches("--attempt").count(), 1);
            assert!(text.contains(&format!("inspect --run {id} --attempt 1:one:3")));
        }
    }
    let raw = dir.start(&["events", "--run", id, "--json"]).wait(0);
    assert!(raw.matches("hidden-after-lost").count() >= 2);
    for scope in [&["one"][..], &["--attempt", "1:one:3"]] {
        let args = [&["logs", "--run", id, "--tail", "1"][..], scope].concat();
        let doc = dir.cli(&args, 0);
        assert!(!doc.to_string().contains("private-packet"));
        let rows = doc["data"].as_array().unwrap();
        let (last, earlier) = rows.split_last().unwrap();
        assert_eq!(last["kind"], "message");
        assert_eq!(last["line"], "ok");
        assert_eq!(last["attemptId"], "1:one:3");
        assert!(
            earlier
                .iter()
                .all(|r| matches!(r["kind"].as_str(), Some("notice" | "gap")))
        );
        if scope == ["one"] {
            assert!(earlier.iter().any(|r| r["attemptId"] == "1:one:2"
                && r["status"] == "lost"
                && r["historical"] == true));
        }
        assert!(!doc.to_string().contains("hidden-after-lost"));
    }
    for key in ["1:one:2", "1:one:3"] {
        let inspect = dir.cli(&["inspect", "--run", id, "--attempt", key], 0);
        let path = inspect["data"]["diagnostics"]["directory"]
            .as_str()
            .unwrap();
        for delete in [false, true] {
            if delete {
                fs::remove_dir_all(path).unwrap();
            }
            for scope in ["one", "1"] {
                let rows = dir.cli(&["logs", scope, "--run", id], 0);
                assert!(
                    rows["data"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|r| r["attemptId"] == key)
                );
                assert!(!rows.to_string().contains("hidden-after-lost"));
            }
            for cmd in ["inspect", "logs", "events"] {
                let mut args = vec![cmd, "--run", id, "--attempt", key];
                if cmd == "events" {
                    args.push("--timeline");
                }
                for json in [false, true] {
                    if json {
                        args.push("--json");
                    }
                    let v = dir.start(&args).wait(0);
                    assert!(
                        v.contains("Internal agent diagnostics are hidden")
                            && !v.contains("hidden-after-lost"),
                        "{cmd} {key} {v}"
                    );
                }
            }
        }
    }
    assert_eq!(
        dir.cli(&["wait", "--for", "completed"], 0)["data"]["state"],
        "succeeded"
    );
    observation::verdict(dir);
}

// Count actual program starts separately from --help, including a refusal
// after stdin. A missing capability must never deliver the assignment.
fn provider_options(dir: &Sandbox) {
    fs::create_dir(dir.root.path().join("no-tools")).unwrap();
    let program = concat!(
        include_str!("common/provider.pl"),
        r#"
open my $f, ">>", "starts" or die;
print $f encode_json(\@ARGV), "\n";
close $f or die;
my $q=decode_json(do {local $/;<STDIN>})->{request};
exit 23 if grep { $_ eq "--unsupported" } @ARGV;
if ($q->{nodeId} eq "failed" || $q->{nodeId} eq "failedAgain") {
    print encode_json($_),"\n" for
        {type=>"thread.started",thread_id=>"review"},
        {type=>"turn.started"},
        {type=>"turn.failed",error=>{message=>($q->{nodeId} eq "failed" ? "hidden-provider-details" : "429 transient invalidResponse")}};
    exit 1;
}
my $result = $q->{nodeId} eq "ask" ? {status=>"blocked",message=>"continue?"} :
    {status=>"completed",message=>"ok",outputs=>{}};
print encode_json($_),"\n" for
    {type=>"thread.started",thread_id=>"thread"},
    {type=>"item.completed",item=>{type=>"agent_message",text=>encode_json($result)}},
    {type=>"turn.completed"};
"#
    );
    let install = |name: &str, source: &str| install_provider(dir, name, source);
    install(
        "codex",
        &program
            .replace("[SESSION_ID]", r"[OPTIONS]\nOptions:\n      --list  Passing SESSION_ID is unsupported.")
            .replace("-c, --config <key=value>",
                r"    --skip-git-repo-check   Works with -c overrides\n          -c key=value is only supported outside exec"),
    );
    install(
        "claude",
        &program.replace(
            "--effort <level>",
            r"--effort-limit  See --effort\n                --effort is unavailable",
        ),
    );
    let starts = || {
        fs::read_to_string(dir.root.path().join("starts"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>()
    };
    let run = |name: &str, executor: &str, agent: &str, fields: &str, code| {
        dir.write("autopilot.toml", &format!(
            "version=2\n[agents.worker]\nexecutor='{executor}'\n{agent}\n[operations.'a@1']\nkind='agent'\nagent='worker'\ninstruction='ask'"
        ));
        dir.write(
            &format!("workflows/{name}.toml"),
            &format!("version=1\n[[nodes]]\nid='{name}'\nuses='a@1'\n{fields}"),
        );
        dir.cli(&["run", "--workflow", name], code)
    };

    run("plain", "codex", "", "", 0);
    let ask = run("ask", "codex", "", "model='resume'", 3);
    let calls = starts();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0][1], "--skip-git-repo-check");
    assert_eq!(&calls[0].as_array().unwrap()[5..], &[json!("-")]);
    assert_eq!(
        &calls[1].as_array().unwrap()[5..],
        &[json!("--model"), json!("resume"), json!("-")]
    );

    let id = ask["runId"].as_str().unwrap();
    let question = ask["data"]["status"]["attention"][0]["requestId"]
        .as_str()
        .unwrap();
    dir.cli(&["answer", question, "--run", id, "--text", "yes"], 0);
    let resumed = dir.cli(&["resume", "--run", id], 1);
    let refused = |result: &Value, node: &str, executor: &str, missing: &str| {
        let reason = result["data"]["state"]["nodes"][node]["reason"]
            .as_str()
            .unwrap();
        assert!(
            reason.contains(executor) && reason.contains(&format!("missing capability {missing}")),
            "{reason}"
        );
        assert_eq!(starts(), calls);
    };
    refused(&resumed, "ask", "codex", "SESSION_ID");
    refused(
        &run("config", "codex", "", "effort='high'", 1),
        "config",
        "codex",
        "-c",
    );
    refused(
        &run("level", "claude", "", "effort='high'", 1),
        "level",
        "claude",
        "--effort",
    );

    install("codex", program);
    let rejected = run(
        "reject",
        "codex",
        "args=['--unsupported']",
        "effort='future-level'",
        1,
    );
    let reason = &rejected["data"]["state"]["nodes"]["reject"]["reason"];
    assert!(reason.as_str().unwrap().contains("23"), "{reason}");
    let calls = starts();
    assert_eq!(calls.len(), 3);
    assert_eq!(
        &calls[2].as_array().unwrap()[4..],
        &[
            json!("--unsupported"),
            json!("-c"),
            json!(r#"model_reasoning_effort="future-level""#),
            json!("-")
        ]
    );

    // The process exit alone cannot distinguish a rejected turn from a CLI failure.
    for node in ["failed", "failedAgain"] {
        let bad = run(
            node,
            "codex",
            "",
            "retry={limit=1,delay='1s',on=['invalidResponse']}",
            1,
        );
        let reason = bad["data"]["state"]["nodes"][node]["reason"]
            .as_str()
            .unwrap();
        assert!(
            reason.contains("turn.failed")
                && !reason.contains("429")
                && !reason.contains("hidden-provider-details"),
            "{reason}"
        );
        assert_eq!(bad["data"]["state"]["attempts"][node], 1);
    }
    assert_eq!(starts().len(), 5);
}

const AGY: &str = concat!(include_str!("common/provider.pl"), include_str!("agy.pl"));

fn provider_calls(dir: &Sandbox, node: &str) -> Vec<Value> {
    fs::read_to_string(dir.root.path().join(format!("{node}.calls")))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

// Start the observer only after the driver has acquired its lease and
// delivered this turn. A concurrent status probe also tests that lease.
fn wait_for_turn(dir: &Sandbox, count: usize) {
    until(|| {
        fs::read_to_string(dir.root.path().join("ask.calls"))
            .is_ok_and(|calls| calls.matches('\n').count() == count)
    });
}

// The real CLI boundary includes the encoding of the nested request, exactly
// one line followed by EOF, and the difference between a probe and a turn.
fn agy(dir: &Sandbox) {
    fs::create_dir(dir.root.path().join("no-tools")).unwrap();
    dir.write(
        "autopilot.toml",
        r#"version=2
[execution]
maxParallel=4
[agents.agy]
executor="agy"
[agents.reviewer]
executor="agy"
args=["--settings", '{"workspace":{"profile":"report data"}}', "--custom-flag"]
[operations."ask@1"]
kind="agent"
agent="reviewer"
model='literal/$name'
instruction="hidden-assignment"
inputs.topic={type="string"}
outputs.text={type="string",description="hidden-description"}
[operations."plain@1"]
kind="agent"
agent="agy"
skill="explain"
[operations."seq@1"]
kind="agent"
agent="agy"
instruction="nested"
outputs.seq={type="array"}
[operations."next@1"]
kind="command"
argv=["/bin/echo","next"]
"#,
    );
    dir.write(
        "workflows/ask.toml",
        r#"version=1
[[nodes]]
id="ask"
uses="ask@1"
effort='hi"gh\tail'
inputs.topic={value="hidden-input \"A\"\nB"}
"#,
    );
    let unavailable = dir.cli(&["run", "--workflow", "ask"], 1);
    assert_eq!(unavailable["error"]["code"], "missing_tool");
    assert!(
        unavailable["error"]["message"]
            .as_str()
            .unwrap()
            .contains("agy")
    );
    install_provider(dir, "agy", AGY);
    let blocked = dir.cli(&["run", "--workflow", "ask"], 3);
    let id = blocked["runId"].as_str().unwrap();
    let request = blocked["data"]["status"]["attention"][0]["requestId"]
        .as_str()
        .unwrap();
    let info = |key: &str| dir.cli(&["inspect", "--run", id, "--attempt", key], 0)["data"].take();
    let first = info("1:ask:1");
    assert_eq!(first["requestedSession"], Value::Null);
    assert_eq!(first["session"], "chat-ask");
    assert_eq!(first["outcome"]["message"], "Which version?");
    let answer = "Use \"A\"\nthen B";
    dir.cli(&["answer", request, "--text", answer, "--run", id], 0);
    let driver = dir.start(&["resume", "--run", id, "--json"]);
    wait_for_turn(dir, 2);
    let pending = info("1:ask:2");
    assert_eq!(pending["requestedSession"], "chat-ask");
    assert_eq!(pending["session"]["status"], "pending");
    dir.write("send-init", "");
    let [live, history] = observation::agent(dir, id, "1:ask:2", true);
    for (kind, call, line) in [
        ("result", "3", "write_file: disk is full"),
        ("tool", "6", "run_command wc -l report.md"),
        ("result", "6", "run_command"),
        ("tool", "8", "edit_file docs/report.md"),
        ("result", "8", "edit_file: no edits were applied"),
    ] {
        assert!(
            history
                .iter()
                .any(|r| r["kind"] == kind && r["callId"] == call && r["line"] == line),
            "{kind} {call} {line}: {history:?}"
        );
    }
    // The parts of one step are one message, even for the subscriber that
    // came between them.
    for records in [live, history] {
        let messages: Vec<_> = records
            .iter()
            .filter(|r| r["kind"] == "message")
            .map(|r| r["line"].as_str().unwrap())
            .collect();
        assert_eq!(
            messages,
            ["Checking the report\nand its sources.", "ready in full"]
        );
    }
    driver.wait(0);
    let second = info("1:ask:2");
    assert_eq!(
        second["site"]["program"],
        json!(dir.root.path().join("no-tools/agy"))
    );
    assert_eq!(second["requestedSession"], "chat-ask");
    assert_eq!(second["session"], "chat-ask");
    assert_eq!(
        second["outcome"]["outputs"]["text"].as_str().unwrap().len(),
        40011
    );
    assert_eq!(second["decision"]["status"], "succeeded");
    terminal::agent(dir, id, "1 command · 1 edit · 1 error");

    let calls = provider_calls(dir, "ask");
    assert_eq!(calls.len(), 2);
    for (i, call) in calls.iter().enumerate() {
        let task = &call["task"];
        assert_eq!(task["assignment"]["instruction"], "hidden-assignment");
        assert!(
            !task.to_string().contains("--settings") && !task.to_string().contains("--custom-flag")
        );
        assert_eq!(
            task["outputs"]["text"],
            json!({"type":"string","description":"hidden-description"})
        );
        assert!(task["work"].is_null() && task["recovery"] == json!([]));
        let q = &task["request"];
        assert_eq!(q["runId"], id);
        assert_eq!(q["attemptId"], format!("1:ask:{}", i + 1));
        assert_eq!(q["inputs"]["topic"], "hidden-input \"A\"\nB");
        let argv = call["argv"].as_array().unwrap();
        let schema: Value = serde_json::from_str(argv[6].as_str().unwrap()).unwrap();
        validate(
            &schema,
            &json!({"response":{"status":"blocked","message":"?"}}),
        );
        validate(
            &schema,
            &json!({"response":{"status":"completed","message":"ok","outputs":{"text":"a"}}}),
        );
        let completion = schema["properties"]["response"]["anyOf"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|s| s["properties"].get("outputs"))
            .unwrap();
        assert_eq!(completion["properties"], task["outputs"]);
        assert_eq!(completion["required"], json!(["text"]));
        let mut args = vec![
            "--no-server",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--json-schema",
            argv[6].as_str().unwrap(),
            "--model",
            "literal/$name",
            "--effort",
            r#"hi"gh\tail"#,
        ];
        if i == 0 {
            assert!(q.get("answer").is_none() && q.get("requestId").is_none());
        } else {
            assert_eq!(q["requestId"], request);
            assert_eq!(q["answer"], answer);
            args.extend(["--conversation", "chat-ask"]);
        }
        let extra = [
            "--settings",
            r#"{"workspace":{"profile":"report data"}}"#,
            "--custom-flag",
        ];
        assert_eq!([&first, &second][i]["executor"]["args"], json!(extra));
        args.extend(extra);
        assert_eq!(argv, &args);
    }

    let plain = "version=1\n[[nodes]]\nid='plain'\nuses='plain@1'\n";
    dir.write("workflows/plain.toml", plain);
    let run = || ["run", "--workflow", "plain"];
    for (old, new, missing) in [
        (
            "(text, stream-json). Requires",
            "(text). For stream-json output use",
            "--input-format stream-json",
        ),
        (
            "Input format (text, stream-json). Requires --output-format stream-json",
            "text   For output use --output-format (json, stream-json)",
            "--input-format stream-json",
        ),
        (
            "(text, json, stream-json)",
            "(text, json)",
            "--output-format stream-json",
        ),
        (
            "--no-server",
            "--not-server   See --no-server",
            "--no-server",
        ),
    ] {
        install_provider(dir, "agy", &AGY.replace(old, new));
        let refusal = dir.cli(&run(), 1);
        let why = refusal["data"]["state"]["nodes"]["plain"]["reason"]
            .as_str()
            .unwrap();
        assert!(why.contains("agy") && why.contains(missing), "{why}");
        assert!(!dir.root.path().join("plain.calls").exists());
        dir.cli(&["cancel", "--run", refusal["runId"].as_str().unwrap()], 0);
    }
    install_provider(
        dir,
        "agy",
        &AGY.replace("  --model\n  --effort\n  --conversation\n", ""),
    );
    let ok = dir.cli(&run(), 0);
    assert_eq!(ok["data"]["state"]["nodes"]["plain"]["status"], "succeeded");
    let plain = provider_calls(dir, "plain");
    assert_eq!(plain[0]["argv"].as_array().unwrap().len(), 7);
    assert_eq!(plain[0]["task"]["assignment"]["skill"], "explain");
    dir.write(
        "workflows/settings.toml",
        r#"version=1
[[nodes]]
id="model"
uses="plain@1"
model="literal"
[[nodes]]
id="level"
uses="plain@1"
effort="high"
"#,
    );
    let bad = dir.cli(&["run", "--workflow", "settings"], 1);
    for (node, flag) in [("model", "--model"), ("level", "--effort")] {
        let reason = &bad["data"]["state"]["nodes"][node]["reason"];
        assert!(reason.as_str().unwrap().contains(flag), "{bad}");
        assert!(!dir.root.path().join(format!("{node}.calls")).exists());
    }
    let run = bad["runId"].as_str().unwrap();
    dir.cli(&["cancel", "--run", run], 0);
    install_provider(dir, "agy", &AGY.replace("  --conversation\n", ""));
    dir.cli(&["run", "--workflow", "settings"], 0);
    dir.write(
        "workflows/resume.toml",
        "version=1\n[[nodes]]\nid='resume'\nuses='plain@1'",
    );
    let blocked = dir.cli(&["run", "--workflow", "resume"], 3);
    let id = blocked["runId"].as_str().unwrap();
    let request = blocked["data"]["status"]["attention"][0]["requestId"]
        .as_str()
        .unwrap();
    dir.cli(&["answer", request, "--text", "yes", "--run", id], 0);
    let refused = dir.cli(&["resume", "--run", id], 1);
    assert!(
        refused["data"]["state"]["nodes"]["resume"]["reason"]
            .as_str()
            .unwrap()
            .contains("--conversation")
    );
    assert_eq!(provider_calls(dir, "resume").len(), 1);
    dir.cli(&["cancel", "--run", id], 0);
    for (node, flag, value) in [
        ("model", "--model", "literal"),
        ("level", "--effort", "high"),
    ] {
        assert_eq!(
            &provider_calls(dir, node)[0]["argv"].as_array().unwrap()[7..],
            &[flag, value]
        );
    }
    invalid_agy(dir);
}

// These two malformed replies would succeed on a portless operation if the
// optional external wrapper or the default empty outputs were applied first.
const INVALID_AGENT_REPLIES: [(&str, &str); 3] = [
    (
        "ambiguous",
        r#"{"response":{"status":"completed","message":"ok","outputs":{}},"status":"failed"}"#,
    ),
    (
        "bare",
        r#"{"status":"completed","message":"ok","outputs":{}}"#,
    ),
    (
        "implicit",
        r#"{"response":{"status":"completed","message":"ok"}}"#,
    ),
];

const OPENCODE: &str = include_str!("opencode2.pl");

fn open_code_project() -> Sandbox {
    let dir = Sandbox::new();
    fs::create_dir(dir.root.path().join("no-tools")).unwrap();
    install_provider(
        &dir,
        "opencode",
        "#!/bin/sh\necho wrong > other-cli; exit 1\n",
    );
    install_provider(&dir, "opencode2", OPENCODE);
    dir.write(
        "autopilot.toml",
        r#"version=2
[execution]
maxParallel=4
retry={limit=1,on=['unstarted']}
[resources]
slot=1
[agents.opencode2]
executor="opencode2"
[agents.reviewer]
executor="opencode2"
args=["--extra","run only"]
[operations."ask@1"]
kind="agent"
agent="reviewer"
model="acme/review"
effort="medium"
instruction="review"
inputs.topic={type="string"}
outputs.text={type="string"}
[operations."plain@1"]
kind="agent"
agent="opencode2"
skill="review"
"#,
    );
    dir.write(
        "workflows/w.toml",
        r#"version=1
[[nodes]]
id="ask"
uses="ask@1"
effort="high"
resources=["slot"]
inputs.topic={value="first line\nsecond line"}
"#,
    );
    dir
}

fn open_code_answer(dir: &Sandbox, blocked: &Value) {
    let request = blocked["data"]["status"]["attention"][0]["requestId"]
        .as_str()
        .unwrap();
    dir.cli(
        &[
            "answer",
            request,
            "--text",
            "Use A",
            "--run",
            blocked["runId"].as_str().unwrap(),
        ],
        0,
    );
}

fn stopped_servers(dir: &Sandbox, count: usize) -> Vec<Value> {
    let servers = provider_calls(dir, "serve");
    assert_eq!(servers.len(), count);
    for server in &servers {
        let pid = Pid::from_raw(server["pid"].as_i64().unwrap() as i32);
        assert_eq!(kill(pid, None), Err(Errno::ESRCH));
        assert_eq!(
            server["argv"],
            json!(["serve", "--stdio", "--hostname", "127.0.0.1", "--port", "0"])
        );
        assert_eq!(
            server["dir"],
            json!(dir.root.path().canonicalize().unwrap())
        );
    }
    assert!(!dir.root.path().join("other-cli").exists());
    servers
}

fn open_code_turns() {
    use sha2::{Digest, Sha256};
    let dir = open_code_project();
    let first = dir.cli(&["run", "--workflow", "w"], 3);
    let id = first["runId"].as_str().unwrap();
    assert!(!dir.root.path().join("export.calls").exists());
    open_code_answer(&dir, &first);
    dir.write("mode", "askAgain");
    let second = dir.cli(&["resume", "--run", id], 3);
    open_code_answer(&dir, &second);
    dir.write("mode", "observe");
    let third = dir.start(&["resume", "--run", id, "--json"]);
    wait_for_turn(&dir, 3);
    observation::agent(&dir, id, "1:ask:3", false);
    let result = third.wait(0);
    terminal::agent(&dir, id, "2 errors");

    let servers = stopped_servers(&dir, 3);
    let calls = provider_calls(&dir, "ask");
    let exports = provider_calls(&dir, "export");
    assert_eq!((calls.len(), exports.len()), (3, 2));
    let mut passwords = std::collections::BTreeSet::new();
    for (i, call) in calls.iter().enumerate() {
        let server = &servers[i];
        let url = server["url"].as_str().unwrap();
        let digest = server["digest"].as_str().unwrap();
        assert!(passwords.insert(digest));
        assert_eq!(call["digest"], digest);
        assert_ne!(call["group"], server["group"]);
        let task = &call["task"];
        let request = &task["request"];
        assert_eq!(task["assignment"]["instruction"], "review");
        assert!(!task.to_string().contains("--extra"));
        assert!(
            task["protocol"]
                .as_str()
                .unwrap()
                .contains("responseSchema")
        );
        assert!(task["work"].is_null() && task["recovery"] == json!([]));
        assert_eq!(request["inputs"]["topic"], "first line\nsecond line");
        assert_eq!(request["runId"], id);
        let key = format!("1:ask:{}", i + 1);
        assert_eq!(request["attemptId"], key);
        let schema = &task["responseSchema"];
        validate(
            schema,
            &json!({"response":{"status":"blocked","message":"?"}}),
        );
        validate(
            schema,
            &json!({"response":{"status":"completed","message":"ok","outputs":{"text":"A"}}}),
        );
        let port = &schema["properties"]["response"]["anyOf"][0]["properties"]["outputs"];
        assert_eq!(port["properties"], task["outputs"]);
        assert_eq!(port["required"], json!(["text"]));

        // The arguments of the project come last and cannot take ours as a value.
        let mut args = vec!["run", "--server", url, "--format", "json"];
        if i > 0 {
            args.extend(["--session", "ses_ask"]);
        }
        args.extend(["--model", "acme/review#high", "--extra", "run only"]);
        let info = dir.cli(&["inspect", "--run", id, "--attempt", &key], 0)["data"].take();
        assert_eq!(
            info["site"]["program"],
            json!(dir.root.path().join("no-tools/opencode2"))
        );
        assert_eq!(info["session"], "ses_ask");
        assert_eq!(info["groupStopped"], true);
        if i == 0 {
            assert_eq!(info["requestedSession"], Value::Null);
            assert!(request.get("answer").is_none());
        } else {
            let export = &exports[i - 1];
            assert_eq!(
                export["argv"],
                json!(["session", "export", "ses_ask", "--server", url])
            );
            assert_eq!(export["digest"], digest);
            assert_eq!(export["dir"], server["dir"]);
            assert_eq!(export["group"], call["group"]);
            assert_eq!(info["requestedSession"], "ses_ask");
            assert_eq!(request["answer"], "Use A");
            assert!(request["requestId"].is_string());
        }
        assert_eq!(call["argv"], json!(args));
        if i == 2 {
            assert_eq!(
                info["outcome"]["outputs"]["text"].as_str().unwrap().len(),
                40011
            );
        }
    }
    // The fixture records only digests. Check all the persisted streams,
    // launcher receipts and public history for a leaked environment value.
    let clean = |bytes: &[u8]| {
        for token in bytes
            .split(|b| !b.is_ascii_hexdigit())
            .filter(|s| s.len() == 64)
        {
            let mut hash = String::new();
            for byte in Sha256::digest(token) {
                use std::fmt::Write;
                write!(hash, "{byte:02x}").unwrap();
            }
            assert!(!passwords.contains(hash.as_str()), "server password leaked");
        }
    };
    clean(result.as_bytes());
    let attempts = dir
        .home
        .path()
        .join(".local/state/autopilot")
        .join(id)
        .join("attempts");
    for attempt in fs::read_dir(attempts).unwrap() {
        for file in fs::read_dir(attempt.unwrap().path()).unwrap() {
            let bytes = fs::read(file.unwrap().path()).unwrap();
            clean(&bytes);
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains("hidden-stderr") && !text.contains("hidden-transcript"));
        }
    }
}

fn open_code_history() {
    for case in [
        "stale",
        "open",
        "failed",
        "interrupted",
        "idleError",
        "exportError",
        "stuckExport",
        "twoExports",
        "lostDescendant",
        "asInfo",
        "asUser",
        "asAssistant",
        "asIdle",
        "otherId",
        "otherDir",
        "empty",
        "otherNode",
        "unanswered",
        "changed",
        "noSession",
        "noExport",
    ] {
        let dir = open_code_project();
        let first = dir.cli(&["run", "--workflow", "w"], 3);
        let id = first["runId"].as_str().unwrap();
        open_code_answer(&dir, &first);
        let previous = if case == "stale" {
            dir.write("mode", "askAgain");
            let second = dir.cli(&["resume", "--run", id], 3);
            open_code_answer(&dir, &second);
            2
        } else {
            1
        };
        dir.write("mode", case);
        match case {
            "noSession" => install_provider(
                &dir,
                "opencode2",
                &OPENCODE.replace("--session, -s", "--other, -s"),
            ),
            "noExport" => install_provider(
                &dir,
                "opencode2",
                &OPENCODE.replace("--server string\\n", "--other string\\n"),
            ),
            _ => {}
        }
        let failed = dir.cli(&["resume", "--run", id], 1);
        let why = failed["data"]["state"]["nodes"]["ask"]["reason"]
            .as_str()
            .unwrap();
        assert!(
            why.contains("opencode2") && !why.contains("hidden-"),
            "{case}: {why}"
        );
        let sent = case == "changed";
        let probed = !matches!(case, "noSession" | "noExport");
        let key = format!("1:ask:{}", previous + 1);
        let info = dir.cli(&["inspect", "--run", id, "--attempt", &key], 0)["data"].take();
        assert_eq!(
            info["programStart"],
            if sent { "confirmed" } else { "notStarted" },
            "{case}"
        );
        assert_eq!(info["groupStopped"], true);
        assert_eq!(
            provider_calls(&dir, "ask").len(),
            previous + usize::from(sent),
            "{case}"
        );
        if probed {
            assert_eq!(provider_calls(&dir, "export").len(), previous, "{case}");
        }
        stopped_servers(&dir, previous + usize::from(probed));
    }
}

fn open_code_refusals() {
    let run = ["run", "--workflow", "w"];
    let missing = open_code_project();
    fs::remove_file(missing.root.path().join("no-tools/opencode2")).unwrap();
    let error = missing.cli(&run, 1);
    assert_eq!(error["error"]["code"], "missing_tool");
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("opencode2")
    );
    assert!(!missing.root.path().join("other-cli").exists());

    for (old, new, flag) in [
        ("--stdio\\n", "--no-stdio\\n", "--stdio"),
        ("--model, -m", "--other, -m", "--model"),
        (
            "default, json)",
            "default). For json use --other",
            "--format json",
        ),
    ] {
        let dir = open_code_project();
        install_provider(&dir, "opencode2", &OPENCODE.replace(old, new));
        let error = dir.cli(&run, 1);
        let why = error["data"]["state"]["nodes"]["ask"]["reason"]
            .as_str()
            .unwrap();
        assert!(why.contains("opencode2") && why.contains(flag), "{why}");
        assert!(!dir.root.path().join("ask.calls").exists());
        assert!(!dir.root.path().join("serve.calls").exists());
    }
    for mode in [
        "serverError",
        "rejected",
        "http://localhost:1234",
        "http://127.0.0.1:0",
        "http://127.0.0.1:65536",
        "http://user@127.0.0.1:1234",
        "http://127.0.0.1:1234/x",
        "http://127.0.0.1:1234/?q",
        "http://127.0.0.1:1234#fragment",
    ] {
        let dir = open_code_project();
        dir.write(
            if mode.starts_with("http") {
                "url"
            } else {
                "mode"
            },
            mode,
        );
        let failed = dir.cli(&run, 1);
        let reason = failed["data"]["state"]["nodes"]["ask"]["reason"]
            .as_str()
            .unwrap();
        assert!(
            reason.contains("opencode2") && !reason.contains("hidden-"),
            "{reason}"
        );
        stopped_servers(&dir, 1);
        if mode == "rejected" {
            assert_eq!(provider_calls(&dir, "ask").len(), 1);
            assert!(reason.contains("23"));
        } else {
            assert!(!dir.root.path().join("ask.calls").exists());
        }
    }
}

fn open_code_events() {
    let dir = open_code_project();
    let mut graph = "version=1\n".to_owned();
    for (name, raw) in INVALID_AGENT_REPLIES {
        dir.write(&format!("{name}.reply"), raw);
    }
    let cases = [
        "noFinish",
        "reusedStep",
        "model",
        "noText",
        "tool",
        "twice",
        "prose",
        "truncated",
        "length",
        "duplicate",
        "wrongPart",
        "emptyId",
        "foreign",
        "error",
        "broken",
        "exit",
    ];
    let names = cases
        .into_iter()
        .chain(INVALID_AGENT_REPLIES.map(|(name, _)| name));
    for node in names.clone() {
        graph.push_str(&format!("[[nodes]]\nid='{node}'\nuses='plain@1'\n"));
        if node == "ambiguous" {
            graph.push_str("retry={limit=1,delay='1s',on=['invalidResponse']}\n");
        }
        if node == "model" {
            graph.push_str("model='Acme/$future'\n");
        }
    }
    dir.write("workflows/events.toml", &graph);
    let failed = dir.cli(&["run", "--workflow", "events"], 1);
    stopped_servers(&dir, names.clone().count());
    for name in names {
        let node = &failed["data"]["state"]["nodes"][name];
        let calls = provider_calls(&dir, name);
        assert_eq!(calls.len(), 1);
        let argv = calls[0]["argv"].as_array().unwrap();
        assert_eq!(calls[0]["task"]["assignment"]["skill"], "review");
        match name {
            "noFinish" => {
                assert_eq!(node["status"], "succeeded", "{node}");
                assert_eq!(argv.len(), 5);
            }
            "model" => {
                assert_eq!(node["status"], "succeeded", "{node}");
                assert_eq!(&argv[5..], &[json!("--model"), json!("Acme/$future")]);
            }
            _ => {
                assert_eq!(node["status"], "failed", "{name}: {node}");
                let why = node["reason"].as_str().unwrap();
                assert!(
                    why.contains("opencode2") && !why.contains("hidden-"),
                    "{name}: {why}"
                );
            }
        }
    }
    let logs = dir.cli(
        &[
            "logs",
            "1",
            "--run",
            failed["runId"].as_str().unwrap(),
            "--tail",
            "200",
        ],
        0,
    );
    assert!(!logs.to_string().contains("hidden-"));
}

fn retry(dir: &Sandbox, id: &str, step: &str, code: i32) -> Value {
    let p = dir.cli(&["retry", step, "--run", id], 3);
    let answer = dir.cli(
        &[
            "retry",
            step,
            "--run",
            id,
            "--confirm",
            p["data"]["confirmation"].as_str().unwrap(),
        ],
        code,
    );
    assert_eq!(answer["command"], "retry");
    answer
}

// Only the provider's exported messages establish which request was actually
// sent. A refused export must not advance the address used by the next probe.
fn open_code_retry() {
    let refusal = open_code_project();
    refusal.write("mode", "firstError");
    let failed = refusal.cli(&["run", "--workflow", "w"], 1);
    let id = failed["runId"].as_str().unwrap();
    let p = refusal.cli(&["retry", "ask", "--run", id], 3);
    assert_eq!(p["data"]["sessionChoices"][0]["mode"], "new");
    assert!(!p.to_string().contains("hidden-first"));

    let dir = open_code_project();
    let workflow = fs::read_to_string(dir.root.path().join("workflows/w.toml")).unwrap();
    dir.write(
        "workflows/w.toml",
        &format!("{workflow}\nretry={{limit=1,delay='1s',on=['invalidResponse']}}"),
    );
    dir.write("ask.reply", "broken JSON");
    let failed = dir.cli(&["run", "--workflow", "w"], 1);
    let id = failed["runId"].as_str().unwrap();
    let info = dir.cli(&["inspect", "--run", id, "--attempt", "1:ask:1"], 0);
    assert_eq!(info["data"]["session"], "ses_ask");
    fs::remove_file(dir.root.path().join("ask.reply")).unwrap();
    let blocked = retry(&dir, id, "ask", 3);
    assert_eq!(provider_calls(&dir, "export").len(), 2);
    let q = blocked["data"]["status"]["attention"][0]["requestId"]
        .as_str()
        .unwrap();
    let show = dir.cli(&["show", q, "--run", id], 0);
    let same = dir.cli(&["retry", "ask", "--run", id], 3);
    assert_eq!(same["data"], show["data"]);
    assert!(same["data"].get("confirmation").is_none());
    assert!(same["data"].get("sessionChoices").is_none());
    assert!(
        dir.start(&["retry", "ask", "--run", id])
            .wait(3)
            .contains(&format!("ap show {q} --run {id}"))
    );
    assert_eq!(
        dir.cli(&["status", "--run", id], 0)["data"]["cursor"],
        blocked["data"]["status"]["cursor"]
    );
    open_code_answer(&dir, &blocked);
    dir.write("ask.reply", "malformed");
    let resumed = dir.cli(&["resume", "--run", id], 1);
    assert_eq!(resumed["data"]["state"]["retries"]["ask"], 1);
    let automatic = dir.cli(&["inspect", "--run", id, "--attempt", "1:ask:5"], 0);
    assert_eq!(automatic["data"]["retry"]["kind"], "automatic");
    assert_eq!(automatic["data"]["retry"]["attemptId"], "1:ask:4");
    assert_eq!(automatic["data"]["retry"]["cause"], "invalidResponse");
    assert_eq!(automatic["data"]["retry"]["number"], 1);
    for mode in ["stale", "otherNode", "idleError"] {
        dir.write("mode", mode);
        let p = dir.cli(&["retry", "ask", "--run", id], 3);
        assert_eq!(p["data"]["sessionChoices"][0]["mode"], "continue");
        retry(&dir, id, "ask", 1);
        assert_eq!(provider_calls(&dir, "ask").len(), 5);
    }
    dir.write("mode", "valid");
    dir.write(
        "ask.reply",
        r#"{"response":{"status":"failed","message":"refused"}}"#,
    );
    retry(&dir, id, "ask", 1);
    fs::remove_file(dir.root.path().join("ask.reply")).unwrap();
    let good = retry(&dir, id, "ask", 0);
    retry_schema(&dir, &good);
    let calls = provider_calls(&dir, "ask");
    assert_eq!(calls.len(), 7);
    for call in &calls[1..] {
        assert!(
            call["argv"]
                .as_array()
                .unwrap()
                .windows(2)
                .any(|pair| pair == [json!("--session"), json!("ses_ask")])
        );
    }
    for call in &calls[3..] {
        assert_eq!(call["task"]["request"]["answer"], "Use A");
    }
    assert_eq!(provider_calls(&dir, "export").len(), 9);
}

fn retry_schema(dir: &Sandbox, response: &Value) {
    validate(
        &dir.cli(&["get", "retry"], 0)["data"]["resultSchema"],
        response,
    );
}

fn opencode2() {
    open_code_retry();
    open_code_turns();
    open_code_history();
    open_code_refusals();
    open_code_events();
}

fn invalid_agy(dir: &Sandbox) {
    install_provider(dir, "agy", AGY);
    let mut graph = String::from("version=1\n");
    for (node,raw) in INVALID_AGENT_REPLIES.into_iter().chain([
        ("extra",r#"{"response":{"status":"completed","message":"ok","outputs":{}},"other":"hidden-extra"}"#),
        ("duplicate",r#"{"response":{"status":"completed","message":"hidden-dup","message":"ok","outputs":{}}}"#),
        ("question",r#"{"response":{"status":"blocked","message":"hidden-question","outputs":{}}}"#),
        ("null",r#"{"response":{"status":"completed","message":"hidden-null","outputs":null}}"#),
        ("invalid",r#"{"response":{"status":"invalid","message":"hidden-invalid"}}"#),
    ]) {
        dir.write(&format!("{node}.reply"),raw);
        graph.push_str(&format!("[[nodes]]\nid='{node}'\nuses='plain@1'\n[[nodes]]\nid='next-{node}'\nuses='next@1'\nafter=['{node}']\n"));
    }
    let cases = [
        "refused",
        "text",
        "denied",
        "cut",
        "twice",
        "wrongStep",
        "wrongResult",
        "noInit",
        "secondInit",
        "invalidId",
        "exit",
        "status",
        "error",
        "broken",
        "late",
        "failure",
        "wrong",
        "deeper",
    ];
    for node in cases {
        let (op, input) = match node {
            "wrong" => ("ask", "inputs.topic={value='hidden-input'}"),
            "deeper" => ("seq", ""),
            _ => ("plain", ""),
        };
        graph.push_str(&format!("[[nodes]]\nid='{node}'\nuses='{op}@1'\n{input}\n"));
    }
    for node in ["text", "denied", "broken", "ambiguous"] {
        graph = graph.replace(
            &format!("id='{node}'"),
            &format!("id='{node}'\nretry={{limit=1,on=['invalidResponse'],delay='1s'}}"),
        );
    }
    dir.write("workflows/invalid.toml", &graph);
    let bad = dir.cli(&["run", "--workflow", "invalid"], 1);
    for (node, n) in [("text", 2), ("denied", 1), ("broken", 1), ("ambiguous", 1)] {
        assert_eq!(provider_calls(dir, node).len(), n);
    }
    let state = &bad["data"]["state"];
    let id = bad["runId"].as_str().unwrap();
    for (name, node) in state["nodes"].as_object().unwrap() {
        if name.starts_with("next-") {
            assert!(state["attempts"].get(name).is_none(), "{name}");
            continue;
        }
        assert_eq!(node["status"], "failed", "{name} {node}");
        let reason = node["reason"].as_str().unwrap();
        assert!(!reason.contains("hidden-"), "{name}: {reason}");
        match name.as_str() {
            "failure" => assert_eq!(reason, "declined by agent"),
            "wrong" => assert!(reason.contains("expected string"), "{reason}"),
            "text" => assert!(
                reason.contains("structured_output") && !reason.contains("denied_actions"),
                "{reason}"
            ),
            "denied" => assert!(
                reason.contains("structured_output")
                    && reason.contains("denied_actions")
                    && reason.contains("read_file")
                    && !reason.contains("outside the workspace"),
                "{reason}"
            ),
            _ => assert!(reason.contains("agy"), "{name}: {reason}"),
        }
    }
    retry(dir, id, "refused", 1);
    let calls = provider_calls(dir, "refused");
    assert_eq!(calls.len(), 2);
    assert!(
        calls[1]["argv"]
            .as_array()
            .unwrap()
            .windows(2)
            .any(|v| v == [json!("--conversation"), json!("chat-refused")])
    );
    for node in ["cut", "status", "wrongStep", "exit"] {
        let p = dir.cli(&["retry", node, "--run", id], 3);
        assert_eq!(p["data"]["sessionChoices"][0]["mode"], "new", "{node}");
    }
    let logs = dir
        .cli(&["logs", "1", "--run", id, "--tail", "100"], 0)
        .to_string();
    assert!(!logs.contains("hidden-"), "{logs}");
    assert_eq!(logs.matches("declined by agent").count(), 1);
    let denied = dir.cli(&["logs", "denied", "--run", id], 0);
    assert!(
        denied["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["kind"] == "result"
                && row["callId"] == "7"
                && row["success"] == false
                && row["line"] == "read_file: outside the workspace"),
        "{denied}"
    );
    let long = denied["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["kind"] == "message")
        .unwrap()["line"]
        .as_str()
        .unwrap();
    assert!(long.len() <= 32 * 1024 && long.ends_with("[truncated]"));
    let wrong = dir.cli(&["inspect", "--run", id, "--attempt", "1:wrong:1"], 0);
    assert_eq!(wrong["data"]["outcome"]["status"], "completed");
    assert_eq!(wrong["data"]["decision"]["status"], "failed");
    dir.cli(&["cancel", "--run", id], 0);

    dir.write(
        "workflows/context.toml",
        "version=1\n[[nodes]]\nid='changed'\nuses='plain@1'\n[[nodes]]\nid='lost'\nuses='plain@1'",
    );
    let blocked = dir.cli(&["run", "--workflow", "context"], 3);
    let id = blocked["runId"].as_str().unwrap();
    for request in blocked["data"]["state"]["requests"]
        .as_object()
        .unwrap()
        .keys()
    {
        dir.cli(&["answer", request, "--text", "yes", "--run", id], 0);
    }
    let failed = dir.cli(&["resume", "--run", id], 1);
    for node in ["changed", "lost"] {
        assert_eq!(provider_calls(dir, node).len(), 2);
        let reason = failed["data"]["state"]["nodes"][node]["reason"]
            .as_str()
            .unwrap();
        assert!(
            reason.contains("agy") && !reason.contains("hidden-"),
            "{reason}"
        );
    }
    dir.cli(&["cancel", "--run", id], 0);

    dir.write(
        "workflows/deep.toml",
        "version=1\n[[nodes]]\nid='deep'\nuses='seq@1'",
    );
    let result = dir.start(&["run", "--workflow", "deep", "--json"]).wait(0);
    let value = format!(r#""seq":{}"end"{}"#, "[".repeat(127), "]".repeat(127));
    assert!(result.contains(&value));
    let status = dir.cli(&["status", "--workflow", "deep"], 0);
    let id = status["runId"].as_str().unwrap();
    let logs = dir.cli(&["logs", "deep", "--run", id], 0);
    let message = logs["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["kind"] == "message")
        .unwrap()["line"]
        .as_str()
        .unwrap();
    assert!(message.len() <= 32 * 1024 && message.ends_with("[truncated]"));
    assert!(message.contains("inside-record"));
    terminal::long_message(dir, id);
}

fn article(dir: &Sandbox) {
    let project = r#"version=2
[execution]
maxParallel=2
[operations."project.write@1"]
kind="external"
argv=["/usr/bin/perl","article.pl"]
inputs.topic={type="string"}
outputs.draft={type="string",format="artifact"}
outputs.summary={type="object"}
[operations."project.review@1"]
kind="external"
argv=["/usr/bin/perl","article.pl"]
inputs.subject={type="string",format="artifact"}
outputs.accepted={type="boolean"}
[operations."project.approve@1"]
kind="approval"
[operations."project.export@1"]
kind="external"
argv=["/usr/bin/perl","article.pl"]
inputs.document={type="string",format="artifact"}
inputs.summary={type="object"}
"#;
    dir.write("autopilot.toml", project);

    let graph = include_str!("../examples/article/workflows/article.toml")
        .replace(
            "maxRepairs = 2",
            "maxRepairs = 1\ninputs.topic={value='topic'}",
        )
        .replace("project.facts", "project.review");
    dir.write(
        "workflows/article.toml",
        &format!("{graph}\ninputs.summary={{from='write.summary'}}"),
    );
    dir.write("article.pl", include_str!("article.pl"));
    dir.cli(&["plan", "--workflow", "article"], 0);
    assert!(!dir.root.path().join("trace").exists());
    let run = dir.cli(&["run", "--workflow", "article"], 3);
    let status = &run["data"]["status"];
    assert_eq!(status["counts"]["repairs"]["write"], 1);
    artifact_requests(dir);

    // Only the real pipes and retained files can expose late or mixed
    // stderr from a previous attempt after the next one has succeeded.
    let logs = dir.cli(&["logs", "review", "--tail", "1"], 0);
    let rows = logs["data"].as_array().unwrap();
    let refusal = rows.iter().position(|r| r["status"] == "rejected").unwrap();
    let old = dir.cli(
        &[
            "logs",
            "--run",
            run["runId"].as_str().unwrap(),
            "--attempt",
            "1:review:1",
            "--tail",
            "0",
        ],
        0,
    );
    assert!(
        old["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["historical"] == true && r["status"] == "rejected")
    );
    assert_eq!(rows[refusal]["attemptId"], "1:review:1");
    assert_eq!(rows[refusal]["historical"], true);
    assert!(
        rows[refusal]["line"]
            .as_str()
            .unwrap()
            .contains("accepted=false")
    );
    assert_eq!(rows.last().unwrap()["line"], "review version B");
    assert_eq!(rows.last().unwrap()["attemptId"], "1:review:2");
    assert_eq!(rows.iter().filter(|r| r["kind"] == "stderr").count(), 1);
    let text = dir.start(&["logs", "review", "--tail", "1"]).wait(0);
    assert!(text.find("Attempt history").unwrap() < text.find("review version B").unwrap());
    let q = status["attention"][0]["requestId"].as_str().unwrap();
    let request = dir.cli(&["show", q], 0);
    assert_eq!(request["data"]["kind"], "approval");
    assert!(
        request["data"]["revision"]
            .as_str()
            .unwrap()
            .contains("1:write:2")
    );
    dir.write("draft", "modified");
    dir.cli(&["answer", q, "--approve"], 0);
    dir.cli(&["resume"], 0);
    let trace = fs::read_to_string(dir.root.path().join("trace")).unwrap();
    assert_eq!(trace.lines().count(), 7);
    assert_eq!(trace.lines().last(), Some("export"));
}

#[track_caller]
fn until(mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(start.elapsed() < PATIENCE, "fixture timeout");
        std::thread::sleep(Duration::from_millis(10));
    }
}

// Suspend a child between two reads of the database. A process suspended in the
// middle of one keeps its lock, and then every writer fails instead of waiting.
fn freeze(dir: &Sandbox, pid: Pid) {
    use rustix::process::{WaitId, WaitIdOptions, waitid};

    let path = dir.home.path().join(".local/state/autopilot/runs.sqlite3");
    let db = rusqlite::Connection::open(path).unwrap();
    db.busy_timeout(Duration::ZERO).unwrap();
    let id = WaitId::Pid(rustix::process::Pid::from_raw(pid.as_raw()).unwrap());

    until(|| {
        kill(pid, Signal::SIGSTOP).unwrap();
        waitid(id.clone(), WaitIdOptions::STOPPED).unwrap().unwrap();
        let free = db.execute_batch("BEGIN EXCLUSIVE; ROLLBACK").is_ok();
        if !free {
            kill(pid, Signal::SIGCONT).unwrap();
        }
        free
    });
}

// A virtual store cannot reproduce SQLite lock contention, process death
// across an outstanding commit, or two real processes taking over I/O.
fn sqlite(dir: &Sandbox) {
    orphan(&Sandbox::new());
    delivery::crash(&Sandbox::new());
    dir.write(
        "autopilot.toml",
        r#"version=2
[operations."action@1"]
kind="external"
inputs.topic={type="string"}
argv=["/usr/bin/perl","step.pl"]
"#,
    );
    dir.write(
        "workflows/crash.toml",
        r#"version=1
inputs=["topic"]
[[nodes]]
id="first"
uses="action@1"
inputs.topic={from="input.topic"}
[[nodes]]
id="second"
uses="action@1"
inputs.topic={from="input.topic"}
after=["first"]
"#,
    );
    dir.write(
        "step.pl",
        r#"
my $input = <STDIN>;
open(my $f,">>","trace") or die;
print $f "start\n";
close $f;
open(my $d,">","directory") or die;
print $d $ENV{AUTOPILOT_OUTPUT_DIR};
close $d;
until (-f "finish") {select undef,undef,undef,0.02}
print '{"status":"completed","message":"ok"}';
"#,
    );
    let args = ["run", "--workflow", "crash", "--input", "topic=x"];
    let mut active = dir.start(&args);

    let root = dir.root.path();
    until(|| root.join("directory").is_file());
    let status = dir.cli(&["status", "--workflow", "crash"], 0);
    let id = status["runId"].as_str().unwrap();
    assert!(status["data"]["live"].as_bool().unwrap());
    assert_eq!(dir.cli(&args, 3)["runId"], id);
    let conflict = dir.cli(&["run", "--workflow", "crash", "--input", "topic=y"], 2);
    assert!(conflict["error"]["message"].as_str().unwrap().contains(id));

    let database = dir.home.path().join(".local/state/autopilot/runs.sqlite3");
    let db = rusqlite::Connection::open(&database).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    dir.write("finish", "");
    let directory = fs::read_to_string(root.join("directory")).unwrap();
    until(|| std::path::Path::new(&directory).join("result").is_file());
    active.child.kill().unwrap();
    active.child.wait().unwrap();
    db.execute_batch("ROLLBACK").unwrap();
    drop(db);

    dir.write("autopilot.toml", "invalid while recovering");
    let resume = ["resume", "--run", id, "--json"];
    let first = dir.start(&resume);
    let second = dir.start(&resume);
    for mut invocation in [first, second] {
        let mut code = None;
        until(|| {
            code = invocation.child.try_wait().unwrap().and_then(|s| s.code());
            code.is_some()
        });
        assert!(matches!(code, Some(0 | 3)));
        let data: Value = serde_json::from_str(&invocation.wait(code.unwrap())).unwrap();
        assert_eq!(data["runId"], id);
    }
    let done = dir.cli(&["status", "--run", id], 0);
    assert_eq!(done["data"]["state"], "succeeded");
    assert_eq!(
        fs::read_to_string(root.join("trace")).unwrap(),
        "start\nstart\n"
    );
    let events = dir
        .start(&["events", "--run", id, "--since", "1", "--json"])
        .wait(0);
    let records: Vec<Value> = events
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(records[0]["data"]["cursor"], 2);
    let confirmations: Vec<_> = records
        .iter()
        .filter(|r| {
            r["data"]["event"]["type"] == "reconciled"
                && r["data"]["event"]["attemptId"] == "1:first:1"
        })
        .collect();
    assert_eq!(confirmations.len(), 1);
    assert_eq!(
        confirmations[0]["data"]["changes"]["first"]["status"],
        "succeeded"
    );
    let grant = records
        .iter()
        .find(|r| r["data"]["actions"][0]["nodeId"] == "second")
        .unwrap();
    assert!(
        confirmations[0]["data"]["cursor"].as_u64().unwrap()
            < grant["data"]["cursor"].as_u64().unwrap()
    );
    assert_eq!(
        records.last().unwrap()["data"]["cursor"],
        done["data"]["cursor"]
    );
    assert!(
        dir.start(&[
            "events",
            "--run",
            id,
            "--since",
            &done["data"]["cursor"].to_string(),
            "--json"
        ])
        .wait(0)
        .is_empty()
    );
    assert_eq!(dir.cli(&["status"], 2)["error"]["code"], "invalid_project");
    dir.cli(&["inspect", "second", "--run", id], 0);
    dir.cli(&["inspect", "1", "--run", id], 0);
    dir.cli(&["logs", "first", "--tail", "1", "--run", id], 0);
    assert_eq!(dir.cli(&["status", "--run", id], 0), done);

    for corrupt in [false, true] {
        let copy = Sandbox::new();
        copy.copy("examples/checks");
        let target = copy.home.path().join(".local/state/autopilot/runs.sqlite3");
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::copy(&database, &target).unwrap();
        if corrupt {
            fs::write(&target, b"damaged").unwrap();
        } else {
            let db = rusqlite::Connection::open(&target).unwrap();
            db.execute_batch("PRAGMA user_version=999").unwrap();
        }
        let bytes = fs::read(&target).unwrap();
        assert_eq!(
            copy.cli(&["run", "--workflow", "checks"], 1)["error"]["code"],
            "storage"
        );
        assert_eq!(fs::read(&target).unwrap(), bytes);
    }
}

fn control(dir: &Sandbox) {
    dir.write(
        "autopilot.toml",
        r#"version=2
[execution]
maxParallel=2
[operations."action@1"]
kind="command"
argv=["/usr/bin/perl","long.pl"]
[operations."fail@1"]
kind="command"
argv=["/bin/sh","-c","exit 1"]
"#,
    );
    dir.write(
        "workflows/control.toml",
        r#"version=1
[[nodes]]
id="A"
uses="fail@1"
[[nodes]]
id="B"
uses="action@1"
"#,
    );
    dir.write(
        "long.pl",
        r#"
open(my $f,">","pid") or die; print $f $$; close $f;
until (-f "finish") {select undef,undef,undef,0.01}
"#,
    );
    let running = dir.start(&["run", "--workflow", "control", "--json"]);
    until(|| dir.root.path().join("pid").exists());
    let attention = dir.cli(&["wait", "--for", "attention,completed"], 1);
    assert_eq!(attention["data"]["attention"][0]["nodeId"], "A");
    assert_eq!(attention["data"]["running"][0], "1:B:1");
    let id = attention["runId"].as_str().unwrap();
    dir.cli(&["pause", "--run", id], 0);
    let terminal = dir.start(&["wait", "--for", "completed", "--run", id, "--json"]);
    // The observer has its own clock. Only a live process and a separate
    // SQLite reader can show that timeout does not release the driver.
    let status = || dir.cli(&["status", "--run", id], 0)["data"].clone();
    let before = status();
    let args = ["wait", "--for", "completed", "--run", id, "--timeout", "1s"];
    let plain = dir.start(&args);
    let timeout = dir.cli(&args, 1);
    let (out, err) = plain.streams(1);
    assert!(out.is_empty() && err.contains(&format!("status --run {id}")));
    assert_eq!(timeout["error"]["code"], "wait_timeout");
    assert_eq!(timeout["error"]["message"], err.trim_end());
    assert_eq!(timeout["runId"], id);

    let after = status();
    for field in ["cursor", "counts", "running", "live", "mode"] {
        assert_eq!(after[field], before[field]);
    }
    let pid = fs::read_to_string(dir.root.path().join("pid")).unwrap();
    kill(Pid::from_raw(pid.parse().unwrap()), None).unwrap();
    assert_eq!(after["live"], true);
    let stopped = dir.cli(&["stop", "--run", id], 0);
    assert_eq!(stopped["data"]["running"], json!([]));
    assert_eq!(stopped["data"]["unknown"]["B"], "1:B:1");
    running.wait(3);
    assert_eq!(
        dir.cli(&["wait", "--run", id], 3)["data"]["nextRead"][0],
        "show"
    );
    dir.cli(&["cancel", "--run", id], 0);
    assert_eq!(
        serde_json::from_str::<Value>(&terminal.wait(4)).unwrap()["data"]["state"],
        "cancelled"
    );
    dir.write("finish", "");
    let fresh = dir.cli(&["run", "--workflow", "control"], 1);
    assert_ne!(fresh["runId"], id);
    assert_eq!(fresh["data"]["state"]["nodes"]["B"]["status"], "succeeded");

    let failure = dir.start(&["run", "--workflow", "control"]).wait(1);
    let reason = fresh["data"]["status"]["attention"][0]["reason"]
        .as_str()
        .unwrap();
    assert!(failure.contains("✗ Failed") && failure.contains(reason));
    assert!(failure.contains("autopilot inspect A --run") && !failure.contains("history"));

    assert_eq!(
        dir.cli(&["wait", "--for", "attention"], 1)["data"]["attention"][0]["nodeId"],
        "A"
    );
    assert_eq!(
        dir.cli(&["status", "--run", id], 0)["data"]["state"],
        "cancelled"
    );
}

fn damaged_material(dir: &Sandbox) {
    dir.write(
        "autopilot.toml",
        r#"version=2
[operations."make@1"]
kind="external"
argv=["/usr/bin/perl","make.pl"]
outputs.copy={type="string",format="artifact"}
outputs.file={type="string",format="artifact"}
[operations."approve@1"]
kind="approval"
[operations."send@1"]
kind="external"
argv=["/usr/bin/touch","forbidden"]
inputs.file={type="string",format="artifact"}
"#,
    );
    dir.write(
        "workflows/files.toml",
        r#"version=1
[[nodes]]
id="make"
uses="make@1"
[[nodes]]
id="approve"
uses="approve@1"
inputs.subject={from="make.file"}
inputs.question={value="Accept?"}
[[nodes]]
id="send"
uses="send@1"
inputs.file={from="approve.subject"}
"#,
    );
    let outside = dir.home.path().join("outside");
    fs::write(&outside, "outside").unwrap();
    dir.write("owner", "original");
    for relative in [
        "link/outside",
        "alias",
        "../owner",
        outside.to_str().unwrap(),
        "missing",
        "owner",
        "sub/safe",
    ] {
        dir.write("make.pl", &format!(r#"use JSON::PP;
local $/;
my $dir = decode_json(<STDIN>)->{{artifactDir}};
mkdir "$dir/sub" or die $!;
open my $file, ">", "$dir/sub/safe" or die $!;
print $file "original";
close $file or die;
symlink $ENV{{HOME}}, "$dir/link" or die;
symlink "$ENV{{HOME}}/outside", "$dir/alias" or die;
print encode_json({{status=>"completed",message=>"done",outputs=>{{copy=>"sub/safe",file=>"{relative}"}}}});"#));
        let run = dir.cli(
            &["run", "--workflow", "files"],
            if relative == "sub/safe" { 3 } else { 1 },
        );
        let id = run["runId"].as_str().unwrap();
        assert_eq!(fs::read_to_string(&outside).unwrap(), "outside");
        assert_eq!(
            fs::read_to_string(dir.root.path().join("owner")).unwrap(),
            "original"
        );
        if relative != "sub/safe" {
            let reason = run["data"]["state"]["nodes"]["make"]["reason"]
                .as_str()
                .unwrap();
            assert!(
                reason.contains("1:make:1: capture artifact file"),
                "{reason}"
            );
            let attempt = &dir.cli(&["inspect", "--run", id, "--attempt", "1:make:1"], 0)["data"];
            let diagnostics = &attempt["diagnostics"];
            assert_eq!(diagnostics["programStart"], "confirmed");
            assert_eq!(diagnostics["groupStopped"], true);
            assert_eq!(diagnostics["artifacts"], json!({}));
            assert!(attempt["outcome"].get("outputs").is_none());
            assert_eq!(dir.cli(&["inbox"], 0)["data"], json!([]));
            dir.cli(&["cancel", "--run", id], 0);
            continue;
        }

        let q = run["data"]["status"]["attention"][0]["requestId"]
            .as_str()
            .unwrap();
        let hash = run["data"]["state"]["nodes"]["make"]["outputs"]["file"]["artifact"]
            .as_str()
            .unwrap();
        let stored = dir
            .home
            .path()
            .join(".local/state/autopilot")
            .join(id)
            .join("artifacts")
            .join(hash);
        fs::write(&stored, "modified").unwrap();
        let error = dir.cli(&["answer", q, "--approve"], 1);
        assert_eq!(error["error"]["code"], "storage");
        assert_eq!(
            dir.cli(&["inbox", "--run", id], 0)["data"][0]["requestId"],
            q
        );
        fs::write(&stored, "original").unwrap();
        dir.cli(&["answer", q, "--approve"], 0);
        fs::write(&stored, "modified").unwrap();
        let result = dir.cli(&["resume"], 1);
        // The saved output is now checked before committing the consumer's
        // assignment. There must be no send attempt or replacement question.
        assert_eq!(result["error"]["code"], "storage", "{result}");
        assert!(
            result["error"]["message"].as_str().is_some_and(
                |message| message.contains(hash) && message.contains("damaged artifact")
            ),
            "{result}"
        );
        let status = dir.cli(&["status", "--run", id], 0);
        let counts = &status["data"]["counts"];
        assert_eq!(counts["attempts"], 1, "{status}");
        assert_eq!(counts["waiting"], 1, "{status}");
        assert_eq!(counts["requests"], 0, "{status}");
    }
    assert!(!dir.root.path().join("forbidden").exists());
}

fn orphan(dir: &Sandbox) {
    dir.write(
        "autopilot.toml",
        r#"version=2
[operations."one@1"]
kind="command"
argv=["/usr/bin/perl","orphan.pl"]
"#,
    );
    dir.write(
        "workflows/orphan.toml",
        "version=1\n[[nodes]]\nid='one'\nuses='one@1'",
    );
    dir.write(
        "orphan.pl",
        r#"
$|=1;
print "before crash\n";
open(my $file,">>","times") or die;
print $file "$$\n";
close $file;
sleep 300 unless -e "ok";
"#,
    );

    let mut running = dir.start(&["run", "--workflow", "orphan"]);
    let trace = dir.root.path().join("times");
    until(|| fs::read_to_string(&trace).is_ok_and(|s| s.contains('\n')));
    until(|| {
        let status = dir.cli(&["status"], 0);
        let a = &status["data"]["executors"][0];
        a["lastActivity"]["kind"].is_string()
            && dir.cli(
                &[
                    "inspect",
                    "--attempt",
                    a["attemptId"].as_str().unwrap(),
                    "--run",
                    status["runId"].as_str().unwrap(),
                ],
                0,
            )["data"]["lastActivity"]["line"]
                == "before crash"
    });
    let pid = Pid::from_raw(fs::read_to_string(&trace).unwrap().trim().parse().unwrap());
    running.child.kill().unwrap();
    running.child.wait().unwrap();
    until(|| kill(pid, None) == Err(Errno::ESRCH));
    // The actual driver lease disappears on SIGKILL. An operator write
    // before recovery must not charge the time spent without a driver.
    let idle = dir.cli(&["status"], 0);
    let id = idle["runId"].as_str().unwrap();
    let view = || dir.cli(&["inspect", "--run", id, "--attempt", "1:one:1"], 0)["data"].clone();
    let lost = view();
    assert_eq!(lost["state"], "needsReconciliation");
    assert_eq!(lost["durationMs"]["status"], "unknown");
    let trail = dir
        .start(&[
            "logs",
            "--run",
            id,
            "--attempt",
            "1:one:1",
            "--follow",
            "--json",
        ])
        .wait(0);
    assert!(trail.contains("before crash") && trail.contains("reconciliation"));
    let paused = dir.cli(&["pause"], 0);
    assert_eq!(idle["data"]["executors"][0]["durationMs"], 0);
    assert!(paused["data"]["executors"].as_array().unwrap().is_empty());
    assert_eq!(paused["data"]["unknown"]["one"], "1:one:1");
    let unknown = dir.cli(&["logs", "one", "--run", id], 0);
    assert!(unknown.to_string().contains("outcome is unknown"));
    assert!(!unknown.to_string().contains("Executor error"));
    let recovered = view();
    assert_eq!(recovered["state"], "finished");
    assert_eq!(recovered["durationMs"]["status"], "unknown");
    assert_eq!(recovered["finishedAt"]["status"], "unknown");
    assert_eq!(recovered["lastOutputAt"], lost["lastOutputAt"]);
    assert_eq!(recovered["nextRead"][0], "show");
    let timeline = dir
        .start(&["events", "--timeline", "--run", id, "--json"])
        .wait(0);
    assert!(timeline.find("before crash").unwrap() < timeline.find("reconciled").unwrap());
    let held = dir.cli(&["resume"], 3);
    let q = held["data"]["status"]["attention"][0]["requestId"]
        .as_str()
        .unwrap();
    assert!(
        dir.cli(&["show", q], 0)["data"]["message"]
            .as_str()
            .unwrap()
            .contains("unknown")
    );
    dir.cli(&["resume"], 3);
    assert_eq!(fs::read_to_string(&trace).unwrap().lines().count(), 1);
    dir.cli(&["answer", q, "--approve"], 0);
    dir.write("ok", "");
    dir.cli(&["resume"], 0);
    assert_eq!(fs::read_to_string(&trace).unwrap().lines().count(), 2);

    // The killed process never wrote a result. Its directory must still
    // carry enough evidence for safe cleanup after the retry succeeds.
    dir.cli(&["clean", "--run", id], 0);
}

// Simulation cannot see the provider's real exit code alongside the JSON
// envelope, or check which environment survived the launcher and resume.
fn invalid_provider(dir: &Sandbox) {
    fs::create_dir(dir.root.path().join("no-tools")).unwrap();
    let path = dir.root.path().join("no-tools/claude");
    dir.write("no-tools/claude",concat!(include_str!("common/provider.pl"), r#"
my $q=decode_json(do {local $/;<STDIN>})->{request};
my $node=$q->{nodeId};
open my $f,">>","$node.calls" or die;
print $f encode_json({argv=>\@ARGV}),"\n";
close $f or die;
if ($node eq "oversized"){ $|=1; print "x" x (8*1024*1024+1); sleep 300; exit; }
if ($node eq "broken"){ print "not-json";exit; }
if ($node eq "ambiguous" || $node eq "mismatch" || $node eq "nested") {
    my $reply={response=>{status=>"completed",message=>"ok",outputs=>{accepted=>JSON::PP::true}}};
    $reply->{status}="failed" if $node eq "ambiguous";
    print encode_json({type=>"system",subtype=>"init",session_id=>"other"}),"\n" if $node eq "mismatch";
    my $result={type=>"result",session_id=>$node,structured_output=>$reply};
    $result->{parent_tool_use_id}="child" if $node eq "nested";
    print encode_json($result);
    exit;
}
if ($node eq "different" && !exists $q->{answer}){
    print encode_json({type=>"result",session_id=>"previous",structured_output=>{status=>"blocked",message=>"next?"}});
    exit;
}
if ($node=~/^(different|extra|wrong|empty)$/){
    my $id=$node eq "empty" ? " " : $node;
    my $outputs={accepted=>JSON::PP::true};
    $outputs->{extra}=1 if $node eq "extra";
    $outputs->{accepted}="1" if $node eq "wrong";
    print encode_json({type=>"result",session_id=>$id,structured_output=>{status=>"completed",message=>"test",outputs=>$outputs}});
    exit;
}
if ($q->{nodeId} eq "malformed") {
    print encode_json({type=>"result",session_id=>"bad-reply",structured_output=>{response=>{status=>"invalid",message=>"visible-marker"}}});
    exit 0;
}
if ($q->{nodeId} eq "silent") {
    print STDERR "hidden-agent-stderr\n";
    exit 19;
}
if ($q->{nodeId} eq "login" || $q->{nodeId} eq "denied") {
    print encode_json({type=>"result",is_error=>JSON::PP::true,
        api_error=>"no_credential",result=>"Not logged in - never-record-901487"});
    exit($q->{nodeId} eq "login" ? 1 : 0);
}
if ($node eq "contradiction") {
    print encode_json({type=>"result",is_error=>JSON::PP::true,
        api_error=>"authentication_error",api_error_status=>429,error=>{code=>"busy"}});
    exit 1;
}
if ($node eq "refusal") {
    print encode_json({type=>"system",session_id=>"own"}),"\n";
    print encode_json({type=>"result",parent_tool_use_id=>"sub",session_id=>"child"}),"\n";
    my $result = {type=>"result",is_error=>JSON::PP::true,result=>"never-record-901487"};
    if (grep { $_ eq "--resume" } @ARGV) {
        $result->{api_error_status}=429;
    } else {
        $result->{session_id}="own";
    }
    print encode_json($result);
    exit 1;
}
if ($q->{nodeId} eq "busy") {
    print encode_json({type=>"result",is_error=>JSON::PP::true,
        api_error_status=>429,result=>"never-record-901487"});
    exit 1;
}
if ($node eq "first") {
    print encode_json({type=>"system",subtype=>"api_retry",session_id=>"shared",
        attempt=>1,max_retries=>3,retry_delay_ms=>1000,error_status=>undef}),"\n";
}
my $keys=$q->{nodeId} eq "bad"?'"accepted":false,"accepted":true':'"accepted":true';
print '{"type":"result","session_id":"shared","structured_output":{"status":"completed","message":"ok","outputs":{'.$keys.'}}}';
"#));
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    dir.write(
        "autopilot.toml",
        r#"version=2
[agents.claude]
executor="claude"
[operations."provider@1"]
kind="agent"
agent="claude"
instruction="go"
outputs.accepted={type="boolean"}
[operations."other@1"]
kind="command"
argv=["/bin/echo","ok"]
"#,
    );
    dir.write(
        "workflows/silent.toml",
        "version=1\n[[nodes]]\nid='silent'\nuses='provider@1'",
    );
    let failed = dir.cli(&["run", "--workflow", "silent"], 1);
    let id = failed["runId"].as_str().unwrap();
    let key = "1:silent:1";
    let raw = || {
        dir.start(&["events", "--run", id, "--attempt", key, "--json"])
            .wait(0)
    };
    let original = raw();
    assert!(original.contains("hidden-agent-stderr"));
    assert!(
        dir.start(&[
            "logs",
            "--run",
            id,
            "--attempt",
            key,
            "--tail",
            "0",
            "--follow",
            "--json"
        ])
        .wait(0)
        .is_empty()
    );
    let detail = dir.cli(&["inspect", "--run", id, "--attempt", key], 0);
    let folder = detail["data"]["diagnostics"]["directory"].as_str().unwrap();
    let hint = format!("ap events --run {id} --attempt {key} --json");
    for remove in [false, true] {
        if remove {
            fs::remove_dir_all(folder).unwrap();
        }
        for scope in [&["silent"][..], &["1"], &["--attempt", key]] {
            let args = [&["logs", "--run", id][..], scope].concat();
            let doc = dir.cli(&args, 0);
            for text in [doc.to_string(), dir.start(&args).wait(0)] {
                assert!(!text.contains("hidden-agent-stderr"));
                assert!(
                    text.contains("exit 19")
                        && text.contains("before its first message")
                        && text.contains(&hint),
                    "{text}"
                );
            }
            let rows = doc["data"].as_array().unwrap();
            assert!(
                rows.iter().all(|v| v["attemptId"] == key
                    && matches!(v["kind"].as_str(), Some("notice" | "gap")))
            );
            assert_eq!(rows.iter().filter(|v| v["status"] == "failed").count(), 1);
        }
        terminal::silent_agent(dir, id);
        assert_eq!(raw(), original);
    }
    dir.cli(&["cancel", "--run", id], 0);

    dir.write(
        "workflows/malformed.toml",
        "version=1\n[[nodes]]\nid='malformed'\nuses='provider@1'",
    );
    let malformed = dir.cli(&["run", "--workflow", "malformed"], 1);
    let id = malformed["runId"].as_str().unwrap();
    let logs = || dir.cli(&["logs", "malformed", "--run", id, "--tail", "1"], 0);
    let visible = logs();
    assert_eq!(visible["data"][0]["line"], "visible-marker");
    fs::remove_file(
        std::path::Path::new(visible["data"][0]["directory"].as_str().unwrap()).join("stdout"),
    )
    .unwrap();
    let after = logs();
    assert!(
        after["data"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| matches!(r["kind"].as_str(), Some("notice" | "gap")))
    );
    assert_eq!(after.to_string().matches("unknown variant").count(), 1);
    dir.cli(&["cancel", "--run", id], 0);

    dir.write(
        "workflows/errors.toml",
        r#"version=1
[[nodes]]
id="login"
uses="provider@1"
retry={limit=1,delay='1s',on=['transient','invalidResponse']}
[[nodes]]
id="denied"
uses="provider@1"
retry={limit=1,delay='1s',on=['transient','invalidResponse']}
[[nodes]]
id="contradiction"
uses="provider@1"
retry={limit=1,delay='1s',on=['transient']}
[[nodes]]
id="busy"
uses="provider@1"
retry={limit=1,delay='1s',on=['transient']}
"#,
    );
    let failed = dir.cli(&["run", "--workflow", "errors"], 1);
    let id = failed["runId"].as_str().unwrap();
    let nodes = &failed["data"]["state"]["nodes"];
    for node in ["login", "denied"] {
        let reason = nodes[node]["reason"].as_str().unwrap();
        assert!(
            reason.contains("Not logged in") && reason.contains("claude auth login"),
            "{reason}"
        );
        assert!(
            dir.cli(&["inspect", node, "--run", id], 0)
                .to_string()
                .contains(reason)
        );
    }
    assert!(nodes["busy"]["reason"].as_str().unwrap().contains("429"));
    for (node, n) in [
        ("login", 1),
        ("denied", 1),
        ("busy", 2),
        ("contradiction", 1),
    ] {
        assert_eq!(provider_calls(dir, node).len(), n);
    }
    assert!(
        !failed["data"]["status"]
            .to_string()
            .contains("never-record-901487")
    );
    let source = dir.cli(&["inspect", "--run", id, "--attempt", "1:busy:1"], 0);
    assert_eq!(source["data"]["retryCause"], "transient");
    assert_eq!(source["data"]["diagnostics"]["agentFact"]["status"], 429);
    let again = dir.cli(&["inspect", "--run", id, "--attempt", "1:busy:2"], 0);
    let retry = &again["data"]["retry"];
    assert_eq!(retry["kind"], "automatic");
    assert_eq!(retry["attemptId"], "1:busy:1");
    let text = dir.start(&["events", "--run", id]).wait(0);
    for part in ["automatic", "transient", "1:busy:1", "dueAt"] {
        assert!(text.contains(part), "{text}");
    }
    assert_eq!(
        retry["dueAt"].as_u64().unwrap(),
        source["data"]["recordedAt"].as_u64().unwrap() + 1000
    );
    assert!(again["data"]["issuedAt"].as_u64().unwrap() >= retry["dueAt"].as_u64().unwrap());
    assert!(
        again["data"]["retryBlock"]
            .as_str()
            .unwrap()
            .contains("limit")
    );
    validate(
        &dir.cli(&["get", "inspect"], 0)["data"]["resultSchema"],
        &again,
    );
    assert!(
        dir.cli(&["logs", "login", "--run", id], 0)
            .to_string()
            .contains("claude auth login")
    );
    dir.cli(&["cancel", "--run", id], 0);

    dir.write(
        "workflows/session.toml",
        r#"version=1
[[nodes]]
id="first"
uses="provider@1"
[[nodes]]
id="second"
uses="provider@1"
[[nodes]]
id="third"
uses="other@1"
"#,
    );
    let run = dir.cli(&["run", "--workflow", "session"], 1);
    assert_eq!(
        run["data"]["state"]["nodes"]["first"]["status"],
        "succeeded"
    );
    assert_eq!(run["data"]["state"]["nodes"]["second"]["status"], "failed");
    assert_eq!(
        run["data"]["state"]["nodes"]["third"]["status"],
        "succeeded"
    );
    dir.cli(&["cancel", "--run", run["runId"].as_str().unwrap()], 0);
    let cases = [
        ("refusal", "CLI error"),
        ("empty", "invalid provider session ID"),
        ("broken", "malformed JSON"),
        ("ambiguous", "ambiguous provider response"),
        ("mismatch", "different provider session"),
        ("nested", "missing Claude result"),
        ("extra", "expected outputs"),
        ("wrong", "expected boolean"),
        ("oversized", "exceeds"),
        ("bad", "duplicate JSON field"),
    ];
    let mut graph = String::from("version=1\n");
    for (node, _) in cases {
        graph.push_str(&format!("[[nodes]]\nid='{node}'\nuses='provider@1'\n"));
    }
    graph = graph.replace(
        "uses='provider@1'",
        "uses='provider@1'\nretry={limit=1,delay='1s',on=['invalidResponse']}",
    );
    dir.write("workflows/invalid.toml", &graph);
    let bad = dir.cli(&["run", "--workflow", "invalid"], 1);
    for (node, _) in cases {
        assert_eq!(
            provider_calls(dir, node).len(),
            if matches!(node, "extra" | "wrong") {
                2
            } else {
                1
            },
            "{node}"
        );
    }
    let empty = dir.cli(
        &[
            "inspect",
            "--run",
            bad["runId"].as_str().unwrap(),
            "--attempt",
            "1:empty:1",
        ],
        0,
    );
    assert_eq!(empty["data"]["session"]["status"], "unknown");
    let id = bad["runId"].as_str().unwrap();
    let rejected = dir.cli(&["inspect", "wrong", "--run", id], 0);
    assert_eq!(rejected["data"]["nextRead"][0], "retry");
    let proposal = dir.cli(&["retry", "wrong", "--run", id], 3);
    assert_eq!(proposal["data"]["attemptId"], "1:wrong:2");
    for (node, cause) in cases {
        let reason = &bad["data"]["state"]["nodes"][node]["reason"];
        assert!(
            reason.as_str().is_some_and(|s| s.contains(cause)),
            "{node}: {reason}"
        );
    }
    self::retry(dir, id, "refusal", 1);
    let calls = provider_calls(dir, "refusal");
    assert_eq!(calls.len(), 2);
    assert!(
        calls[1]["argv"]
            .as_array()
            .unwrap()
            .windows(2)
            .any(|v| v == [json!("--resume"), json!("own")])
    );
    let no_id = dir.cli(&["inspect", "--run", id, "--attempt", "1:refusal:2"], 0);
    assert_eq!(no_id["data"]["requestedSession"], "own");
    assert_eq!(no_id["data"]["session"]["status"], "unknown");
    assert_eq!(no_id["data"]["retryCause"], "transient");
    for node in ["refusal", "nested", "mismatch"] {
        let p = dir.cli(&["retry", node, "--run", id], 3);
        assert_eq!(p["data"]["sessionChoices"][0]["mode"], "new", "{node}");
        assert!(!p.to_string().contains("never-record"));
    }
    dir.cli(&["cancel", "--run", bad["runId"].as_str().unwrap()], 0);
    dir.write(
        "workflows/different.toml",
        "version=1\n[[nodes]]\nid='different'\nuses='provider@1'",
    );
    let blocked = dir.cli(&["run", "--workflow", "different"], 3);
    let id = blocked["runId"].as_str().unwrap();
    let key = blocked["data"]["status"]["attention"][0]["requestId"]
        .as_str()
        .unwrap();
    dir.cli(&["answer", key, "--text", "ok", "--run", id], 0);
    let bad = dir.cli(&["resume", "--run", id], 1);
    assert_eq!(
        bad["data"]["state"]["nodes"]["different"]["reason"],
        "different provider session"
    );
    let refused = dir.cli(&["inspect", "--run", id, "--attempt", "1:different:2"], 0);
    assert_eq!(refused["data"]["requestedSession"], "previous");
    assert_eq!(refused["data"]["session"]["status"], "unknown");
    dir.cli(&["cancel", "--run", id], 0);

    dir.write(
        "workflows/duplicate.toml",
        "version=1\n[[nodes]]\nid='bad'\nuses='provider@1'",
    );
    let bad = dir.cli(&["run", "--workflow", "duplicate"], 1);
    assert_eq!(bad["data"]["state"]["nodes"]["bad"]["status"], "failed");
    dir.cli(&["cancel", "--run", bad["runId"].as_str().unwrap()], 0);
    dir.write(
        "no-tools/codex",
        concat!(include_str!("common/provider.pl"), r#"
my $node=decode_json(do {local $/; <STDIN>})->{request}{nodeId};
my $bad='{"status":"completed","message":"ok","outputs":{"accepted":false,"accepted":true}}';
my $good='{"status":"completed","message":"ok","outputs":{"accepted":true}}';
my $msg={type=>"item.completed",item=>{type=>"agent_message",text=>$node eq "bad"?$bad:$good}};
$msg->{item}{text}="malformed" if $node eq "malformed";
print encode_json($_),"\n" for ({type=>"thread.started",thread_id=>$node},$msg,{type=>"turn.completed"});
print encode_json($msg) if $node eq "late";
print encode_json({type=>"turn.completed"}) if $node eq "double";
"#),
    );
    fs::set_permissions(
        dir.root.path().join("no-tools/codex"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    let project = fs::read_to_string(dir.root.path().join("autopilot.toml")).unwrap();
    fs::remove_file(dir.root.path().join("workflows/errors.toml")).unwrap();
    dir.write("autopilot.toml", &project.replace("claude", "codex"));
    dir.write(
        "workflows/duplicate.toml",
        r#"version=1
[[nodes]]
id="bad"
uses="provider@1"
[[nodes]]
id="late"
uses="provider@1"
[[nodes]]
id="double"
uses="provider@1"
retry={limit=1,on=['invalidResponse'],delay='1s'}
[[nodes]]
id="malformed"
uses="provider@1"
retry={limit=1,on=['invalidResponse'],delay='1s'}
"#,
    );
    let bad = dir.cli(&["run", "--workflow", "duplicate"], 1);
    assert_eq!(bad["data"]["state"]["retries"], json!({"malformed":1}));
    for node in ["bad", "late", "double", "malformed"] {
        assert_eq!(
            bad["data"]["state"]["nodes"][node]["status"], "failed",
            "{node}"
        );
    }
    dir.cli(&["cancel", "--run", bad["runId"].as_str().unwrap()], 0);

    // Only real provider streams show a session-loss packet contradicting
    // activity in the turn. Starting a fresh session would repeat the effect.
    for provider in ["codex", "claude"] {
        dir.write(&format!("no-tools/{provider}"), concat!(include_str!("common/provider.pl"), r#"
my $q=decode_json(do {local $/; <STDIN>})->{request};
my $id=$q->{nodeId};
my $reply={status=>"blocked",message=>"go?"};
if ($id =~ /^contradiction/) {
    print encode_json({type=>"error",error=>{code=>"session_not_found"}}),"\n";
    $reply={unexpected=>1};
}
if ($id eq "value") {
    my $obj={'$serde_json::private::Number'=>"payload-marker"};
    $reply={response=>{status=>"completed",message=>"published",outputs=>{obj=>$obj}}};
}
if (exists $q->{answer}) {
    open my $file,">>",$id or die;
    print $file "effect\n";
    close $file or die;
    my $lost={code=>"session_not_found"};
    if ($id eq "reconnecting") {
        print encode_json($_),"\n" for {type=>"thread.started",thread_id=>$id},
            {type=>"error",message=>"Reconnecting... 1/2"},
            {type=>"error",error=>{code=>"thread_not_found"}};
    } elsif ($codex) {
        print encode_json({type=>"item.completed",item=>{type=>"command_execution",exit_code=>0}}),"\n";
        print encode_json({type=>"turn.failed",error=>$lost});
    } elsif ($id eq "tool") {
        print encode_json({type=>"assistant",message=>{content=>[{type=>"tool_use",name=>"Edit"}]}}),"\n";
        print encode_json({type=>"result",session_id=>$id,is_error=>JSON::PP::true,error=>$lost});
    } else {
        print encode_json({type=>"result",session_id=>$id,error=>$lost,structured_output=>$reply});
    }
    exit 1;
}
if ($codex) {
    print encode_json($_),"\n" for ({type=>"thread.started",thread_id=>$id},
        {type=>"item.completed",item=>{type=>"agent_message",text=>encode_json($reply)}},{type=>"turn.completed"});
} else {
    print encode_json({type=>"result",session_id=>$id,structured_output=>$reply});
}
"#));
    }
    // The raw provider frames and visible logs must agree on what is
    // presentation text, even for objects containing a numeric marker key.
    dir.write(
        "workflows/packet.toml",
        "version=1\n[[nodes]]\nid='value'\nuses='packet@1'",
    );
    for provider in ["codex", "claude"] {
        dir.write(
            "autopilot.toml",
            &format!(
                "{project}\n[agents.worker]\nexecutor='{provider}'\n[operations.'packet@1']\nkind='agent'\nagent='worker'\ninstruction='read'\noutputs.obj={{type='object'}}"
            ),
        );
        dir.start(&["run", "--workflow", "packet"]).wait(0);
        let logs = dir.cli(&["logs", "value"], 0);
        assert_eq!(logs["data"][0]["line"], "published", "{provider}: {logs}");
        assert!(!logs.to_string().contains("payload-marker"));
    }
    fs::remove_file(dir.root.path().join("workflows/packet.toml")).unwrap();

    dir.write(
        "autopilot.toml",
        &format!(
            "{project}\n[agents.worker]\nexecutor='codex'\n[operations.'cmd@1']\nkind='agent'\nagent='worker'\ninstruction='go'"
        ),
    );
    dir.write(
        "workflows/lost.toml",
        r#"version=1
[[nodes]]
id="exec"
uses="cmd@1"
[[nodes]]
id="reconnecting"
uses="cmd@1"
[[nodes]]
id="tool"
uses="provider@1"
[[nodes]]
id="reply"
uses="provider@1"
"#,
    );
    dir.write(
        "workflows/contradiction.toml",
        r#"version=1
[[nodes]]
id="contradictionC"
uses="cmd@1"
[[nodes]]
id="contradictionA"
uses="provider@1"
"#,
    );
    let rejected = dir.cli(&["run", "--workflow", "contradiction"], 1);
    let id = rejected["runId"].as_str().unwrap();
    for node in ["contradictionA", "contradictionC"] {
        let attempt = format!("1:{node}:1");
        let info = dir.cli(&["inspect", "--run", id, "--attempt", &attempt], 0);
        assert_eq!(info["data"]["session"]["status"], "unknown", "{node}");
    }
    dir.cli(&["cancel", "--run", id], 0);
    let blocked = dir.cli(&["run", "--workflow", "lost"], 3);
    let id = blocked["runId"].as_str().unwrap();
    for key in blocked["data"]["state"]["requests"]
        .as_object()
        .unwrap()
        .keys()
    {
        dir.cli(&["answer", key, "--text", "go", "--run", id], 0);
    }
    let bad = dir.cli(&["resume", "--run", id], 1);
    for node in ["exec", "reconnecting", "tool", "reply"] {
        assert_eq!(
            fs::read_to_string(dir.root.path().join(node)).unwrap(),
            "effect\n",
            "{node}"
        );
        assert_eq!(
            bad["data"]["state"]["nodes"][node]["reason"], "inconsistent provider session loss",
            "{node}"
        );
    }

    codex_reconnect(dir);
}

// Only the real adapter sees reconnects, the final message and the
// program exit together. Both recoveries must unblock the next step.
fn codex_reconnect(dir: &Sandbox) {
    install_provider(
        dir,
        "codex",
        concat!(
            include_str!("common/provider.pl"),
            r#"
my $q=decode_json(do {local $/; <STDIN>})->{request};
my $node=$q->{nodeId};
open my $calls, ">>", "$node.calls" or die;
print $calls encode_json({argv=>\@ARGV, request=>$q}),"\n";
close $calls or die;

sub emit { print encode_json($_),"\n" for @_ }
if ($node eq "reported" && grep { $_ eq "resume" } @ARGV) {
    emit({type=>"error",error=>{code=>"session_not_found"}});
    exit 1;
}
my $reply=$node eq "reported" ? {status=>"failed",message=>"task failed"} :
    {status=>"completed",message=>"ok",outputs=>{}};
my $msg={type=>"item.completed",item=>{type=>"agent_message",text=>encode_json({response=>$reply})}};
$msg->{thread_id}="other" if $node eq "foreignThread";
emit({type=>"thread.started",thread_id=>$node},{type=>"turn.started"});
emit({type=>"turn.started"}) if $node eq "doubleTurn";
emit($msg) if $node eq "stale";
if ($node eq "recover") {
    emit({type=>"error",message=>"Reconnecting... waiting for network (connection failed)"});
} else {
    emit({type=>"error",message=>"Reconnecting... $_/5 (request timed out)"}) for 2..5;
    $msg->{item}{phase}=$node eq "commentary" ? "commentary" : "final_answer";
}
if ($node eq "fallback") {
    emit({type=>"item.completed",item=>{id=>"item_303",type=>"error",severity=>"warning",
        message=>"Falling back from WebSockets to HTTPS transport. private details"}});
}
if ($node =~ /^(exhausted|twiceFailed|afterFailure|brokenEnd|both)$/) {
    emit({type=>"error",message=>"private transport details"});
    emit({type=>"turn.failed",error=>{message=>"request timed out"}});
    emit({type=>"turn.failed"}) if $node eq "twiceFailed";
    emit($msg) if $node eq "afterFailure";
    emit({type=>"turn.completed"}) if $node eq "both";
    print "{" if $node eq "brokenEnd";
    exit 1;
}
emit({type=>"error",message=>"connection failed"}) if $node eq "fatal";
emit({type=>"error",message=>"Reconnecting... 6/5"}) if $node eq "counter";
emit({type=>"error",message=>"Reconnecting... 1/2",error=>{code=>"permission_denied"}}) if $node eq "structured";
emit({type=>"turn.failed"}) if $node eq "failed";
emit($msg) unless $node eq "stale";
emit({type=>"turn.completed"}) unless $node eq "incomplete";
emit({type=>"error",message=>"Reconnecting... 1/2"}) if $node eq "lateError";
exit 23 if $node eq "exit";
"#
        ),
    );
    dir.write(
        "workflows/connection.toml",
        r#"version=1
[[nodes]]
id="recover"
uses="cmd@1"
[[nodes]]
id="fallback"
uses="cmd@1"
[[nodes]]
id="next"
uses="other@1"
after=["recover","fallback"]
"#,
    );
    let recovered = dir.cli(&["run", "--workflow", "connection"], 0);
    let state = &recovered["data"]["state"];
    for node in ["recover", "fallback"] {
        assert_eq!(provider_calls(dir, node).len(), 1, "{node}");
    }
    assert_eq!(state["nodes"]["next"]["status"], "succeeded");
    let id = recovered["runId"].as_str().unwrap();
    let info = dir.cli(&["inspect", "--run", id, "--attempt", "1:fallback:1"], 0);
    assert_eq!(info["data"]["session"], "fallback");
    let logs = dir.cli(&["logs", "fallback", "--run", id], 0);
    let diagnostics = |text: &str| {
        logs["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["kind"] == "stdout" && row["line"] == text)
    };
    for n in 2..=5 {
        assert!(diagnostics(&format!("Reconnecting... {n}/5")));
    }
    assert!(diagnostics(
        "Falling back from WebSockets to HTTPS transport."
    ));
    assert!(!logs.to_string().contains("private details"));

    let failures = [
        ("exhausted", "turn.failed"),
        ("twiceFailed", "turn.failed"),
        ("doubleTurn", "ambiguous Codex turn"),
        ("foreignThread", "different provider session"),
        ("afterFailure", "turn.failed"),
        ("both", "turn.failed"),
        ("brokenEnd", "JSON"),
        ("stale", "missing final Codex message"),
        ("commentary", "missing final Codex message"),
        ("incomplete", "missing Codex turn.completed"),
        ("exit", "code 23"),
        ("failed", "turn.failed"),
        ("reported", "task failed"),
        ("counter", "Codex failed: error"),
        ("fatal", "Codex failed: error"),
        ("structured", "Codex failed: error"),
        ("lateError", "Codex failed: error"),
    ];
    let mut graph = String::from("version=1\n");
    for (node, _) in failures {
        graph.push_str(&format!("[[nodes]]\nid='{node}'\nuses='cmd@1'\nretry={{limit=1,delay='1s',on=['invalidResponse']}}\n"));
    }
    dir.write("workflows/interrupted.toml", &graph);
    let interrupted = dir.cli(&["run", "--workflow", "interrupted"], 1);
    let state = &interrupted["data"]["state"];
    for (node, cause) in failures {
        let reason = &state["nodes"][node]["reason"];
        assert!(
            reason.as_str().is_some_and(|s| s.contains(cause)),
            "{node}: {reason}"
        );
        assert_eq!(provider_calls(dir, node).len(), 1, "{node}");
    }
    let id = interrupted["runId"].as_str().unwrap();
    let issues = interrupted["data"]["status"]["attention"]
        .as_array()
        .unwrap();
    for (step, reason) in [
        ("exhausted", "Agent call error"),
        ("reported", "The agent reported a failure"),
    ] {
        let issue = issues.iter().find(|v| v["nodeId"] == step).unwrap();
        assert_eq!(issue["reason"], reason);
    }
    let info = dir.cli(&["inspect", "--run", id, "--attempt", "1:exhausted:1"], 0);
    assert_eq!(info["data"]["session"], "exhausted");
    assert_eq!(info["data"]["exitCode"], 1);
    assert!(
        info["data"]["problem"]["line"]
            .as_str()
            .unwrap()
            .contains("Executor error")
    );
    assert!(!info.to_string().contains("private transport"));
    for node in [
        "twiceFailed",
        "doubleTurn",
        "foreignThread",
        "afterFailure",
        "both",
        "brokenEnd",
        "incomplete",
    ] {
        let p = dir.cli(&["retry", node, "--run", id], 3);
        assert_eq!(p["data"]["sessionChoices"][0]["mode"], "new", "{node}");
    }
    retry(dir, id, "exhausted", 1);
    let calls = provider_calls(dir, "exhausted");
    assert_eq!(calls.len(), 2);
    assert!(
        calls[1]["argv"]
            .as_array()
            .unwrap()
            .windows(2)
            .any(|v| v == [json!("resume"), json!("exhausted")])
    );
    let logs = dir.cli(&["logs", "exhausted", "--run", id], 0);
    assert!(
        !logs["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "message")
    );
    let info = dir.cli(&["inspect", "--run", id, "--attempt", "1:reported:1"], 0);
    assert_eq!(info["data"]["lastActivity"]["kind"], "message");
    assert_eq!(info["data"]["lastActivity"]["line"], "task failed");
    let lost = retry(dir, id, "reported", 1);
    assert_eq!(
        lost["data"]["state"]["nodes"]["reported"]["status"],
        "failed"
    );
    let refusal = dir.cli(&["inspect", "--run", id, "--attempt", "1:reported:2"], 0);
    assert_eq!(refusal["data"]["outcome"]["status"], "lost");
    assert_eq!(refusal["data"]["requestedSession"], "reported");
    assert_eq!(provider_calls(dir, "reported").len(), 2);
    let p = dir.cli(&["retry", "reported", "--run", id], 3);
    assert_eq!(p["data"]["sessionChoices"][0]["mode"], "new");
}

// Only concurrent CLI processes can release the driver lease between the
// stop request and the caller's next read of the SQLite journal.
fn probe_stop(dir: &Sandbox, provider: &str, abandon: bool) {
    fs::create_dir(dir.root.path().join("no-tools")).unwrap();
    install_provider(
        dir,
        provider,
        r#"#!/usr/bin/perl
if ($ARGV[0] eq "--help") {
    open(my $f,">","probe") or die;
    print $f $$;
    close $f;
    sleep 300;
    print "--print\n--resume\n--json-schema\n--output-format stream-json\n--verbose\n--input-format stream-json\n--no-server";
} else {
    open(my $f,">","forbidden") or die;
}
"#,
    );
    dir.write(
        "autopilot.toml",
        &format!(
            "version=2\n[agents.worker]\nexecutor='{provider}'\n[operations.'a@1']\nkind='agent'\nagent='worker'\ninstruction='ask'"
        ),
    );
    dir.write(
        "workflows/w.toml",
        "version=1\n[[nodes]]\nid='a'\nuses='a@1'",
    );

    let running = dir.start(&["run", "--workflow", "w"]);
    let probe = dir.root.path().join("probe");
    until(|| fs::read_to_string(&probe).is_ok_and(|s| !s.is_empty()));
    let pid = Pid::from_raw(fs::read_to_string(probe).unwrap().parse().unwrap());

    let stopped = if abandon {
        let status = dir.cli(&["status", "--workflow", "w"], 0);
        let id = status["runId"].as_str().unwrap();
        dir.cli(&["cancel", "--run", id], 0)["data"]["status"].take()
    } else {
        dir.cli(&["stop"], 0)["data"].take()
    };

    running.wait(if abandon { 4 } else { 3 });
    until(|| kill(pid, None) == Err(Errno::ESRCH));
    assert!(!dir.root.path().join("forbidden").exists());

    let saved = dir.cli(&["status", "--workflow", "w"], 0);
    assert_eq!(stopped["running"], json!([]));
    assert_eq!(
        stopped["state"],
        if abandon { "cancelled" } else { "paused" }
    );
    assert_eq!(stopped["cursor"], saved["data"]["cursor"]);
    assert_eq!(stopped["unknown"], saved["data"]["unknown"]);
}

fn vanished(dir: &Sandbox) {
    dir.write(
        "writer",
        r#"#!/usr/bin/perl
local $/; <STDIN>;
unlink "writer" or die;
print '{"status":"completed","message":"ok","outputs":{"text":"submitted"}}';
"#,
    );
    fs::set_permissions(
        dir.root.path().join("writer"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    dir.write("autopilot.toml",r#"version=2
[operations."write@1"]
kind="external"
argv=["./writer"]
outputs.text={type="string"}
[operations."check@1"]
kind="external"
argv=["/usr/bin/perl","-e",'local $/; <STDIN>; print q|{"status":"completed","message":"fix","outputs":{"accepted":false}}|;']
inputs.subject={type="string"}
outputs.accepted={type="boolean"}
"#);
    dir.write(
        "workflows/fail.toml",
        r#"version=1
[[nodes]]
id="-author"
uses="write@1"
maxRepairs=1
[[nodes]]
id="audit"
uses="check@1"
inputs.subject={from="-author.text"}
check=true
"#,
    );
    let run = dir.cli(&["run", "--workflow", "fail"], 1);
    assert_eq!(run["data"]["status"]["counts"]["repairs"]["-author"], 0);
    assert_eq!(
        run["data"]["history"].as_array().unwrap().last().unwrap()["event"]["outcome"]["status"],
        "unstarted"
    );
    let args: Vec<_> = run["data"]["status"]["nextRead"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    let why: Value = serde_json::from_str(&dir.start(&args).wait(0)).unwrap();
    assert_eq!(
        why["data"]["nodes"]["-author"]["review"]["verdicts"]["audit"]["accepted"],
        false
    );
}

// A virtual sender cannot fill the real descriptor connected to stderr.
// Exercise the channel with backpressure in the existing process route.
fn stalled_terminal(dir: &Sandbox) {
    use std::io::{ErrorKind, Write};
    use std::os::{fd::OwnedFd, unix::net::UnixStream};
    use std::process::{Command, Stdio};

    dir.write("autopilot.toml",r#"version=2
[notifications]
channels=["terminal"]
[operations."hold@1"]
kind="command"
argv=["/usr/bin/perl","-e","alarm 300; mkdir 'started' or die; until(-e 'go'){select undef,undef,undef,0.01}"]
"#);
    dir.write(
        "workflows/hold.toml",
        "version=1\n[[nodes]]\nid='hold'\nuses='hold@1'",
    );
    let (_reader, mut writer) = UnixStream::pair().unwrap();
    // Backpressure applies to both the preflight plan and the notification.
    writer.set_nonblocking(true).unwrap();
    loop {
        match writer.write(&[0; 4096]) {
            Ok(n) => assert!(n > 0),
            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
            Err(e) => panic!("fill descriptor: {e}"),
        }
    }
    writer.set_nonblocking(false).unwrap();

    let output = OwnedFd::from(writer.try_clone().unwrap());
    let mut child = Command::new(env!("CARGO_BIN_EXE_autopilot"))
        .args(["run", "--workflow", "hold", "--json"])
        .current_dir(dir.root.path())
        .env_clear()
        .env("HOME", dir.home.path())
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(output))
        .spawn()
        .unwrap();

    until(|| dir.root.path().join("started").exists());
    dir.write("go", "");
    until(|| child.try_wait().unwrap().is_some());
    assert!(child.wait().unwrap().success());

    // A disconnected diagnostic reader must not turn an ordinary input
    // error into a Rust panic.
    let (reader, output) = std::io::pipe().unwrap();
    drop(reader);
    let failure = Command::new(env!("CARGO_BIN_EXE_autopilot"))
        .args(["plan", "--workflow", "absent"])
        .current_dir(dir.root.path())
        .env_clear()
        .env("HOME", dir.home.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(output)
        .status()
        .unwrap();
    assert_eq!(failure.code(), Some(2));

    let status = dir.cli(&["status", "--workflow", "hold"], 0);
    assert_eq!(status["data"]["state"], "succeeded");
    assert_eq!(
        status["data"]["notifications"][0]["delivery"]["status"],
        "failed"
    );
}

fn switch_agent(dir: &Sandbox) {
    switch_preflight(&Sandbox::new());
    fs::create_dir(dir.root.path().join("no-tools")).unwrap();
    let program = concat!(
        include_str!("common/provider.pl"),
        r#"
my $raw = do {local $/; <STDIN>};
my $input = decode_json($raw);
my $r = $input->{request};
if (!$codex) {
    open my $f, ">", "started" or die;
    print $f "in progress";
    close $f or die;
    print STDERR "old-private-stderr\n";
    print encode_json({type=>"result",session_id=>"old-private-session",permission_denials=>["old-private-denial"],
        structured_output=>{response=>{status=>"failed",message=>"draft needs a title"}}}),"\n";
    exit;
}
open my $draft, "<", "started" or die;
die unless <$draft> eq "in progress";
open my $calls, ">>", "handover" or die;
print $calls encode_json({argv=>\@ARGV, input=>$input}),"\n";
close $calls or die;
if (grep {$_ eq "resume"} @ARGV) {
    print encode_json({type=>"turn.failed",error=>{code=>"session_not_found"}}),"\n";
    exit 1;
}
my $answer = $r->{answer};
my $result = $answer ? {status=>"completed",message=>"finished",outputs=>{}} :
    {status=>"blocked",message=>"title?"};
print encode_json($_),"\n" for
   {type=>"thread.started",thread_id=>$answer ? "new-session" : "codex-session"},
   {type=>"item.completed",item=>{type=>"agent_message",text=>encode_json({response=>$result})}},
   {type=>"turn.completed"};
"#
    );
    install_provider(dir, "claude", program);
    let project = r#"version=2
[execution]
retry={limit=1,delay="2s",on=["transient"]}
[agents.writer]
executor="claude"
[operations."draft@1"]
kind="agent"
agent="writer"
instruction="write"
"#;
    dir.write("autopilot.toml", project);
    dir.write(
        "workflows/one.toml",
        "version=1\n[[nodes]]\nid='write'\nuses='draft@1'",
    );
    let first = dir.cli(&["run", "--workflow", "one"], 1);
    let run = first["runId"].as_str().unwrap();
    let old = dir.cli(&["retry", "write", "--run", run], 3);
    assert_eq!(old["data"]["sessionChoices"][0]["mode"], "continue");
    assert!(!old.to_string().contains("old-private"));
    let cursor = || dir.cli(&["status", "--run", run], 0)["data"]["cursor"].clone();
    let version = cursor();
    dir.write("autopilot.toml",&format!("{project}\n[agents.editor]\nexecutor='codex'\nargs=['--fixture']\nmodel='model-v'\neffort='low'\n"));
    dir.write("workflows/one.toml", "not a workflow");
    let switch = [
        "switch", "editor", "--from", "writer", "--effort", "high", "--run", run,
    ];
    let preview = [&switch[..], &["--dry-run"]].concat();
    for args in [&switch[..], preview.as_slice()] {
        assert_eq!(dir.cli(args, 1)["error"]["code"], "missing_tool");
    }
    install_provider(dir, "codex", program);
    let text = dir.start(&preview).wait(0);
    for word in [
        "writer",
        "editor",
        "--fixture",
        "high",
        "permissions",
        "retry",
        "retry is off",
    ] {
        assert!(text.contains(word), "{text}");
    }
    let schema = dir.cli(&["get", "switch"], 0)["data"]["resultSchema"].take();
    let mut before = dir.cli(&preview, 0);
    validate(&schema, &before);
    assert_eq!(before["data"]["recorded"], false);
    assert_eq!(before["data"]["steps"][0]["nextRetry"], json!({"limit":0}));
    assert_eq!(cursor(), version);
    let saved = dir.cli(&switch, 0);
    validate(&schema, &saved);
    before["data"]["recorded"] = json!(true);
    assert_eq!(saved, before);
    assert!(!dir.root.path().join("handover").exists());
    let repeat = dir.cli(&switch, 0);
    assert_eq!(repeat["data"]["recorded"], false);
    assert_eq!(cursor(), version.as_u64().unwrap() + 1);
    let stale = dir.cli(
        &[
            "retry",
            "write",
            "--run",
            run,
            "--confirm",
            old["data"]["confirmation"].as_str().unwrap(),
        ],
        2,
    );
    assert_eq!(stale["error"]["code"], "version_conflict");
    let new = dir.cli(&["retry", "write", "--run", run], 3);
    retry_schema(dir, &new);
    assert_eq!(new["data"]["sessionChoices"].as_array().unwrap().len(), 1);
    assert_eq!(new["data"]["sessionChoices"][0]["mode"], "new");
    let assignment = &saved["data"]["steps"][0]["after"];
    assert_eq!(new["data"]["executor"], "claude");
    assert_eq!(&new["data"]["nextAgent"], assignment);
    let text = dir.start(&["retry", "write", "--run", run]).wait(3);
    assert!(
        text.contains("writer (claude)")
            && text.contains("editor (codex)")
            && text.contains("high"),
        "{text}"
    );
    let step = dir.cli(&["inspect", "write", "--run", run], 0);
    validate(
        &dir.cli(&["get", "inspect"], 0)["data"]["resultSchema"],
        &step,
    );
    assert_eq!(&step["data"]["nodes"]["write"]["nextAgent"], assignment);
    let blocked = retry(dir, run, "write", 3);
    assert!(
        blocked["data"]["history"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["event"]["sessionMode"] == "new")
    );
    let question = blocked["data"]["status"]["attention"][0]["requestId"]
        .as_str()
        .unwrap();
    dir.write("autopilot.toml", project);
    dir.cli(
        &["answer", question, "--run", run, "--text", "approved title"],
        0,
    );
    let result = dir.cli(&["resume", "--run", run], 0);
    let calls: Vec<Value> = fs::read_to_string(dir.root.path().join("handover"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(calls.len(), 3);
    for (i, call) in calls.iter().enumerate() {
        let argv = call["argv"].as_array().unwrap();
        assert_eq!(argv.contains(&json!("resume")), i == 1);
        assert!(
            argv.contains(&json!("--fixture"))
                && argv.contains(&json!("model_reasoning_effort=\"high\""))
        );
        let input = &call["input"];
        assert!(
            !input.to_string().contains("old-private-")
                && !input.to_string().contains("/attempts/")
        );
        if i != 1 {
            assert!(
                input["recovery"]
                    .to_string()
                    .contains("draft needs a title"),
                "{call}"
            );
        }
        if i == 2 {
            assert_eq!(input["request"]["answer"], "approved title");
            assert!(input["recovery"].to_string().contains("title?"));
        }
    }
    assert_eq!(result["data"]["status"]["state"], "succeeded");
    dir.cli(&switch, 2);
}

fn switch_programs(dir: &Sandbox) {
    let project = "version=2\n[execution]\nqueueWorkspace='local'\n[agents.old]\nexecutor='agy'\nmodel='A'\n[agents.new]\nexecutor='claude'\n[operations.'draft@1']\nkind='agent'\nagent='old'\ninstruction='write'\n";
    dir.write("autopilot.toml", project);
    dir.write(
        "workflows/one.toml",
        "version=1\n[[nodes]]\nid='write'\nuses='draft@1'",
    );
    let add = ["add", "--workflow", "one"];
    dir.cli(&["add", "--workflow", "one", "--dry-run"], 0);
    let run = dir.cli(&add, 0)["runId"].as_str().unwrap().to_owned();
    dir.cli(&add, 0);
    let cursor = || dir.cli(&["status", "--run", &run], 0)["data"]["cursor"].clone();
    let v = cursor();
    for args in [
        &["switch", "new"][..],
        &["switch", "--step", "J1"],
        &["switch", "unknown", "--step", "J1"],
        &["switch", "--reset", "new", "--step", "J1"],
        &["switch", "--reset", "--from", "unknown"],
        &["switch", "--reset", "--step", "J1", "--effort", "high"],
        &["switch", "--reset", "--step", "J3"],
        &["switch", "--reset", "--operation", "bad@1"],
        &["switch", "--step", "J1", "--model", "bad value"],
        &[
            "switch",
            "--operation",
            "draft@1",
            "--step",
            "J1",
            "--reset",
        ],
        &["switch", "new", "--from", "old", "--args", "extra"],
    ] {
        dir.cli(args, 2);
    }
    dir.cli(&["switch", "new", "--from", "new"], 1);
    assert_eq!(cursor(), v);
    fs::create_dir(dir.root.path().join("no-tools")).unwrap();
    let provider = concat!(
        include_str!("common/provider.pl"),
        r#"
my $q=decode_json(do {local $/;<STDIN>})->{request};
print encode_json({type=>"result",session_id=>$q->{attemptId},structured_output=>{status=>"blocked",message=>"ok?"}}),"\n";
"#
    );
    install_provider(dir, "claude", provider);
    install_provider(dir, "agy", provider);
    let warning = || dir.start(&["plan"]).streams(0).1;
    let changed = project.replace("model='A'", "model='B'");
    dir.write(
        "autopilot.toml",
        &format!("{project}\n[agents.unused]\nexecutor='codex'"),
    );
    assert!(warning().is_empty());
    dir.write("autopilot.toml", &changed);
    let note = warning();
    assert!(
        note.contains("ap switch old --from old") && !note.contains("cancel"),
        "{note}"
    );
    dir.cli(&["switch", "old", "--from", "old", "--model", "C"], 0);
    assert!(warning().is_empty());
    dir.write(
        "autopilot.toml",
        &format!("{changed}\n[packages.bad]\nrev=42\n"),
    );
    dir.cli(
        &["switch", "--from", "old", "--effort", "max", "--dry-run"],
        0,
    );
    let tune = dir.cli(&["switch", "--from", "old", "--effort", "max"], 0);
    dir.write("autopilot.toml", &changed);
    dir.write(
        "autopilot.toml",
        &changed.replace("[agents.old]\nexecutor='agy'\nmodel='B'\n", ""),
    );
    assert!(warning().is_empty());
    let reset = dir.cli(&["switch", "--reset", "--step", "J1"], 0);
    assert_eq!(reset["data"]["steps"][0]["after"]["model"], "A");
    dir.write("autopilot.toml", &changed);
    let replace = dir.cli(&["switch", "new", "--step", "J1"], 0);
    let schema = dir.cli(&["get", "switch"], 0);
    for change in [&tune, &reset, &replace] {
        validate(&schema["data"]["resultSchema"], change);
    }
    assert_eq!(
        tune["data"]["change"],
        json!({"settings":{"agent":"old","effort":"max"}})
    );
    assert_eq!(reset["data"]["change"], json!({"reset":true}));
    let events = dir.start(&["events", "--run", &run, "--json"]).wait(0);
    let schema = dir.cli(&["get", "events"], 0);
    let mut changes = Vec::new();
    for line in events.lines() {
        let r: Value = serde_json::from_str(line).unwrap();
        validate(&schema["data"]["resultSchema"], &r);
        if r["data"]["event"]["type"] == "switch" {
            changes.push(r["data"]["event"].clone());
        }
    }
    assert_eq!(changes.len(), 4);
    for (event, reply) in changes[1..].iter().zip([&tune, &reset, &replace]) {
        for field in ["scope", "change"] {
            assert_eq!(event[field], reply["data"][field]);
        }
    }
    fs::remove_file(dir.root.path().join("no-tools/agy")).unwrap();
    assert_eq!(dir.cli(&["run"], 1)["error"]["code"], "missing_tool");
    dir.cli(&["switch", "new", "--step", "J2"], 0);
    let plan = dir.cli(&["plan"], 0);
    validate(&dir.cli(&["get", "plan"], 0)["data"]["resultSchema"], &plan);
    assert!(
        dir.start(&["inspect", "J2"])
            .wait(0)
            .contains("new (claude)")
    );
    assert_eq!(
        plan["data"]["nodes"]["J2/write"]["nextAgent"]["name"],
        "new"
    );
    dir.write(
        "autopilot.toml",
        &changed.replace("[agents.new]\nexecutor='claude'\n", ""),
    );
    assert!(warning().is_empty());
    dir.cli(&["run"], 3);
    let before = cursor();
    dir.cli(&["add", "--workflow", "one", "--dry-run"], 0);
    assert_eq!(dir.cli(&add, 1)["error"]["code"], "missing_tool");
    assert_eq!(cursor(), before);
    assert_eq!(
        dir.cli(&["queue"], 0)["data"]["jobs"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    install_provider(dir, "agy", provider);
    terminal::switch(dir, &run);
}

// A new job needs the programs of open assignments, including the individual
// agents of expanded lists. A completed job no longer owns any runnable calls.
fn switch_preflight(dir: &Sandbox) {
    fs::create_dir(dir.root.path().join("no-tools")).unwrap();
    dir.write(
        "autopilot.toml",
        r#"version=2
[execution]
queueWorkspace="local"
[agents.first]
executor="claude"
[agents.group]
executor="codex"
[agents.member]
executor="agy"
[operations.'one@1']
kind="agent"
agent="first"
instruction="one"
[operations.'list@1']
kind="external"
argv=["/usr/bin/perl","-e","local $/; my $r=<STDIN>; print $ARGV[0]",'{"status":"completed","message":"list","outputs":{"items":["a","b"]}}']
outputs.items={type="array",items={type="string"}}
[operations.'work@1']
kind="agent"
agent="group"
instruction="read"
inputs.item={type="string"}
"#,
    );
    dir.write(
        "workflows/first.toml",
        "version=1\n[[nodes]]\nid='first'\nuses='one@1'",
    );
    dir.write("workflows/list.toml","version=1\n[[nodes]]\nid='list'\nuses='list@1'\n[[nodes]]\nid='read'\nuses='work@1'\nforeach={from='list.items',as='item'}");
    dir.write(
        "workflows/more.toml",
        "version=1\n[[nodes]]\nid='more'\nuses='work@1'\ninputs.item={value='c'}",
    );
    let program = concat!(
        include_str!("common/provider.pl"),
        r#"
my $q=decode_json(do {local $/;<STDIN>})->{request};
my $id=$q->{attemptId};
if ($codex) {
    my $result={response=>{status=>"blocked",message=>"ready?"}};
    print encode_json($_),"\n" for {type=>"thread.started",thread_id=>$id},
        {type=>"item.completed",item=>{type=>"agent_message",text=>encode_json($result)}},
        {type=>"turn.completed"};
} else {
    print encode_json({type=>"result",session_id=>$id,structured_output=>{status=>"completed",message=>"done",outputs=>{}}}),"\n";
}
"#
    );
    for name in ["claude", "codex", "agy"] {
        install_provider(dir, name, program);
    }
    for name in ["first", "list"] {
        dir.cli(&["add", "--workflow", name], 0);
    }
    dir.cli(&["run"], 3);
    dir.cli(&["switch", "member", "--step", "J2/read/0"], 0);
    let more = ["add", "--workflow", "more"];
    fs::remove_file(dir.root.path().join("no-tools/agy")).unwrap();
    assert_eq!(dir.cli(&more, 1)["error"]["code"], "missing_tool");
    install_provider(dir, "agy", program);
    fs::remove_file(dir.root.path().join("no-tools/claude")).unwrap();
    dir.cli(&more, 0);
}
