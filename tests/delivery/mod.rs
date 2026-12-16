use super::{PermissionsExt, Sandbox, Value, fs, until};
use std::process::Command;

fn git(s: &Sandbox, args: &[&str]) -> String {
    let out = Command::new("/usr/bin/git")
        .env_clear()
        .env("HOME", s.home.path())
        .env("PATH", "/usr/bin:/bin")
        .current_dir(s.root.path())
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim_end().into()
}

fn setup(s: &Sandbox) {
    s.copy("examples/development");
    fs::create_dir_all(s.root.path().join("spec/actual")).unwrap();
    fs::create_dir(s.root.path().join("no-tools")).unwrap();
    for (name, text) in [
        ("codex", include_str!("provider.pl")),
        ("claude", include_str!("provider.pl")),
        (
            "git",
            r#"#!/bin/sh
case " $* " in
  *" update-ref --no-deref --stdin "*)
    if [ -f "$HOME/divert" ]; then
       /bin/rm "$HOME/divert"
       /usr/bin/git switch diversion || exit 1
    fi;;
esac
/usr/bin/git "$@" || exit $?
case " $* " in
  *" read-tree -m -u "*)
     if [ -f "$HOME/crash-partial" ]; then
        /bin/rm "$HOME/crash-partial"
        kill -KILL "$PPID"
     fi;;
  *" update-ref refs/autopilot/"*)
     if [ -f "$HOME/crash-commit" ] && [ "$(/usr/bin/git cat-file -t "$7")" = commit ]; then
       /bin/rm "$HOME/crash-commit"
       kill -KILL "$PPID"
     fi;;
  *" update-ref --no-deref --stdin "*)
     if [ -f "$HOME/crash-delivery" ]; then
       /bin/rm "$HOME/crash-delivery"
       kill -KILL "$PPID"
     fi;;
esac
exit 0
"#,
        ),
    ] {
        let path = format!("no-tools/{name}");
        s.write(&path, text);
        fs::set_permissions(s.root.path().join(path), fs::Permissions::from_mode(0o755)).unwrap();
    }
    s.write(".gitignore", "no-tools/\n");
    s.write(
        "autopilot.toml",
        &include_str!("../../examples/development/autopilot.toml")
            .replace("[\"npm\", \"ci\"]", "[\"/usr/bin/true\"]")
            .replace(
                "[\"vp\", \"run\", \"verify\"]",
                "[\"/usr/bin/git\", \"rev-parse\", \"HEAD\"]",
            ),
    );
    for (id, slug) in [("010", "one"), ("020", "two")] {
        s.write(
            &format!("spec/actual/{id}-{slug}.md"),
            &format!("# {id}. task\n## Критерии готовности\n1. Код\n"),
        );
    }
    git(s, &["init", "-b", "main"]);
    git(s, &["config", "user.name", "Fixture"]);
    git(s, &["config", "user.email", "fixture@example.invalid"]);
    git(s, &["add", "."]);
    git(s, &["commit", "-m", "base"]);
}

// A virtual branch cannot show damage to the live index, an unrelated
// worktree or a local edit in the owner's checkout.
pub(super) fn route(s: &Sandbox) {
    setup(s);
    let base = git(s, &["rev-parse", "HEAD"]);
    git(s, &["switch", "-c", "AIS-20"]);
    let foreign = s.home.path().join("foreign");
    git(
        s,
        &["worktree", "add", "-b", "other", foreign.to_str().unwrap()],
    );
    fs::write(foreign.join("note"), "preserve").unwrap();
    let available = s.cli(&["available"], 0);
    assert_eq!(available["data"]["specs"].as_array().unwrap().len(), 2);
    let preview = s.cli(&["add", "one", "--dry-run"], 0);
    assert!(!s.home.path().join(".local").exists());
    let a = s.cli(&["add", "one"], 0);
    assert_eq!(preview["data"]["plan"], s.cli(&["plan"], 0)["data"]);
    let id = a["runId"].as_str().unwrap();
    s.cli(&["add", "two", "--workflow", "implement-heavy"], 0);
    let plan = s.cli(&["plan"], 0);
    assert_eq!(
        plan["data"]["queue"]["jobs"][1]["workflow"],
        "implement-heavy"
    );
    let graph = s.start(&["plan", "--graph"]).wait(0);
    assert!(graph.contains("refs/heads/AIS-20") && graph.contains("J2/architecture"));
    let mut run = s.start(&["run", "--json"]);
    until(|| {
        if run.child.try_wait().unwrap().is_some() {
            panic!("authors exited: {}", s.cli(&["inspect", "queue"], 0));
        }
        ["J1", "J2"]
            .iter()
            .all(|id| s.home.path().join(id).exists())
    });
    s.write(
        "spec/actual/030-three.md",
        "# 030. three\n## Зависимости\n- 010: first\n- 020: second\n",
    );
    git(s, &["add", "spec"]);
    git(s, &["commit", "-m", "owner"]);
    let owner = git(s, &["rev-parse", "HEAD"]);
    assert_eq!(
        s.cli(&["queue"], 0)["data"]["jobs"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let more = s.cli(&["add", "three"], 0);
    assert_eq!(more["runId"], id);
    assert_eq!(s.cli(&["run"], 3)["runId"], id);
    s.write("J1.txt", "owner content");
    s.write("unrelated", "draft");
    fs::write(s.home.path().join("go"), "").unwrap();
    let (stdout, stderr) = run.streams(3);
    assert!(stderr.contains("refs/heads/AIS-20"));
    let held: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(held["runId"], id);
    let why = s.cli(&["why", "J1/deliver"], 0);
    assert!(why.to_string().contains("J1.txt"), "{why}");
    assert_eq!(git(s, &["rev-parse", "HEAD"]), owner);
    let candidate = &held["data"]["state"]["nodes"]["J1/candidate"]["outputs"]["commit"]["value"];
    git(s, &["cat-file", "-e", candidate.as_str().unwrap()]);
    let work = fs::read_to_string(s.home.path().join("J1")).unwrap();
    assert!(git(s, &["-C", &work, "status", "--short"]).contains("010-one.md"));
    assert_eq!(
        fs::read_to_string(s.root.path().join("J1.txt")).unwrap(),
        "owner content"
    );
    fs::remove_file(s.root.path().join("J1.txt")).unwrap();
    let extra = format!("refs/autopilot/autopilot/{id}/J1-0/foreign");
    git(s, &["update-ref", &extra, &base]);
    git(s, &["add", "unrelated"]);
    let staged = s.cli(&["resume", "--run", id], 3);
    assert!(
        staged["data"]["status"]["attention"]
            .to_string()
            .contains("staged")
    );
    assert_eq!(git(s, &["diff", "--cached", "--name-only"]), "unrelated");
    git(s, &["restore", "--staged", "unrelated"]);
    git(s, &["branch", "diversion"]);
    fs::write(s.home.path().join("divert"), "").unwrap();
    s.cli(&["resume", "--run", id], 3);
    assert_eq!(
        git(s, &["rev-parse", "diversion"]),
        owner,
        "foreign checkout updated"
    );
    git(s, &["switch", "AIS-20"]);
    let done = s.cli(&["resume", "--run", id], 0);
    assert_eq!(
        done["data"]["state"]["nodes"]["J1/deliver"]["outputs"]["commit"]["value"],
        *candidate
    );
    let trace = done["data"]["history"].as_array().unwrap();
    for i in 1..=3 {
        let id = format!("J{i}");
        assert_eq!(
            fs::read_to_string(s.root.path().join(format!("{id}.txt"))).unwrap(),
            format!("session-{id}/impl")
        );
        assert_eq!(
            trace
                .iter()
                .filter(|r| r["event"]["diagnostics"]["session"] == format!("session-{id}/impl"))
                .count(),
            1
        );
        let sha =
            done["data"]["state"]["nodes"][format!("{id}/deliver")]["outputs"]["commit"]["value"]
                .as_str()
                .unwrap();
        assert_eq!(
            git(s, &["rev-list", "HEAD"])
                .lines()
                .filter(|line| line == &sha)
                .count(),
            1
        );
    }
    assert_eq!(git(s, &["rev-parse", "main"]), base);
    assert_eq!(git(s, &["rev-parse", "other"]), base);
    assert_eq!(git(s, &["rev-parse", &extra]), base);
    assert_eq!(
        git(s, &["rev-list", "--count", "--first-parent", "HEAD"]),
        "5"
    );
    git(s, &["merge-base", "--is-ancestor", &owner, "HEAD"]);
    assert_eq!(git(s, &["ls-files", "spec/archive"]).lines().count(), 6);
    assert!(git(s, &["diff", "--cached", "--name-only"]).is_empty());
    assert_eq!(git(s, &["status", "--porcelain"]), "?? unrelated");
    assert_eq!(
        fs::read_to_string(foreign.join("note")).unwrap(),
        "preserve"
    );
    assert_eq!(git(s, &["worktree", "list"]).lines().count(), 2);
    assert!(git(s, &["branch", "--list", "autopilot/*"]).is_empty());
    assert_eq!(s.cli(&["status"], 0)["data"]["state"], "succeeded");
}

// SQLite cannot atomically move Git refs. Kill after the real effect but
// before a receipt is available and race two new drivers on the same DB.
pub(super) fn crash(s: &Sandbox) {
    setup(s);
    for f in ["go", "crash-commit", "crash-partial"] {
        fs::write(s.home.path().join(f), "").unwrap();
    }
    let added = s.cli(&["add", "one"], 0);
    let id = added["runId"].as_str().unwrap();
    let mut active = s.start(&["run"]);
    until(|| active.child.try_wait().unwrap().is_some());
    assert!(!s.home.path().join("crash-commit").exists());
    assert_eq!(git(s, &["rev-list", "--count", "HEAD"]), "1");
    let resume = ["resume", "--run", id, "--json"];
    let mut partial = s.start(&resume);
    until(|| partial.child.try_wait().unwrap().is_some());
    assert!(!s.home.path().join("crash-partial").exists());
    assert_eq!(git(s, &["rev-list", "--count", "HEAD"]), "1");
    assert!(git(s, &["diff", "--cached", "--name-only"]).contains("J1.txt"));
    let held = s.cli(&["resume", "--run", id], 3);
    let request = held["data"]["status"]["attention"][0]["requestId"]
        .as_str()
        .unwrap();
    assert_eq!(
        s.cli(&["show", request, "--run", id], 0)["data"]["subject"],
        "finish-delivery"
    );
    s.cli(&["answer", request, "--approve", "--run", id], 0);
    fs::write(s.home.path().join("crash-delivery"), "").unwrap();
    let mut delivery = s.start(&resume);
    until(|| delivery.child.try_wait().unwrap().is_some());
    assert!(!s.home.path().join("crash-delivery").exists());
    let first = s.start(&resume);
    let second = s.start(&resume);
    for mut inv in [first, second] {
        until(|| inv.child.try_wait().unwrap().is_some());
        let code = inv.child.wait().unwrap().code().unwrap();
        assert!(matches!(code, 0 | 3));
        let status: Value = serde_json::from_str(&inv.wait(code)).unwrap();
        assert_eq!(status["runId"], id);
    }
    assert_eq!(s.cli(&["status"], 0)["data"]["state"], "succeeded");
    assert_eq!(git(s, &["rev-list", "--count", "--all"]), "2");
    assert_eq!(
        git(s, &["reflog", "show", "--format=%H", "main"])
            .lines()
            .count(),
        2
    );
    let history = s.start(&["events", "--run", id, "--json"]).wait(0);
    assert_eq!(history.matches("\"type\":\"reconciled\"").count(), 3);
    assert!(s.root.path().join("spec/archive/010-one-log.md").exists());
    assert_eq!(git(s, &["worktree", "list"]).lines().count(), 1);
}
