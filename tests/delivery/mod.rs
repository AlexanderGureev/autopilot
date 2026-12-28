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
    let provider = concat!(
        include_str!("../common/provider.pl"),
        include_str!("provider.pl")
    );
    for (name, text) in [
        ("codex", provider),
        ("claude", provider),
        (
            "git",
            r#"#!/bin/sh
if [ -f "$HOME/interrupt-release" ] && [ -f .venv/first ]; then
    # Simulate a crash with only part of the self-ignored cache gone.
    /bin/rm .venv/first "$HOME/interrupt-release" || exit 1
    kill -KILL "$PPID"; exit 1
fi
case " $* " in
  *" --attr-source="*)
    if [ -f "$HOME/no-attributes" ]; then
        echo 'unsupported --attr-source' >&2
        exit 129
    fi;;
  *" update-ref --no-deref refs/autopilot/bases/"*) ;;
  *" update-ref --no-deref refs/autopilot/"*)
    if [ -f "$HOME/before-ref" ]; then
        /bin/rm "$HOME/before-ref"
        kill -KILL "$PPID"
        exit 1
    fi;;
  *" for-each-ref "*)
    if [ -p "$HOME/hold-recovery" ] && [ ! -f "$HOME/recovering" ]; then
        echo blocked > "$HOME/recovering"
        read line < "$HOME/hold-recovery" || exit 2
    fi;;
  *" rev-parse --path-format=absolute --git-common-dir "*)
    if [ -f "$HOME/lookup" ] && [ ! -f "$HOME/git-waiting" ]; then
        read driver < "$HOME/lookup" || exit 2
        if [ "$driver" = "$PPID" ]; then
            echo blocked > "$HOME/git-waiting"
            read line < "$HOME/hold-second" || exit 2
        fi
    fi;;
  *" worktree add "*)
    if [ -f "$HOME/deny-checkout" ]; then
        /bin/rm "$HOME/deny-checkout"
        echo 'no space' >&2
        exit 128
    fi
    case " $* " in
      *"/J2-"*)
        if [ -p "$HOME/hold-second" ] && [ ! -f "$HOME/lookup" ]; then
          echo blocked > "$HOME/git-waiting"
          read line < "$HOME/hold-second" || exit 2
        fi;;
    esac
    if [ -p "$HOME/gate" ]; then
        if [ ! -f "$HOME/adds" ]; then
            echo add > "$HOME/adds"
            read line < "$HOME/gate" || exit 2
        else
            echo add >> "$HOME/adds"
        fi
    fi;;
  *" worktree remove "*)
    case " $* " in
      *"/M1-1-0/author "*)
        for tree do :; done
        test -f "$tree/.git" && test "$(/usr/bin/git -C "$tree" rev-parse --is-inside-work-tree)" = true || exit 1
        echo checked > "$HOME/audit-link";;
    esac
    if [ -f "$HOME/after-accept" ]; then
        /bin/rm "$HOME/after-accept"
        kill -KILL "$PPID"; exit 1
    fi;;
esac

/usr/bin/git "$@" || exit $?
printf . >> "$HOME/progress-$PPID" || exit 1

case " $* " in
  *" ls-files "*" --ignored "*)
     if [ -f "$HOME/swap-cache" ] && [ -f cache/generated ]; then
        /bin/mv cache "$HOME/original-cache" || exit 1
        /bin/ln -s "$HOME/external-cache" cache || exit 1
     fi;;
  *" cat-file --batch "*)
    if [ -f "$HOME/deny-read" ]; then
        echo 'never-record-901487' >&2
        exit 17
    fi;;
  *" worktree add "*)
     if [ -f "$HOME/crash-checkout" ]; then
        /bin/rm "$HOME/crash-checkout"
        kill -KILL "$PPID"
     fi;;
  *" update-ref --no-deref refs/autopilot/bases/"*) ;;
  *" update-ref --no-deref refs/autopilot/"*)
     if [ -f "$HOME/deny-commit" ] && [ "$(/usr/bin/git cat-file -t "$8")" = commit ]; then
       read location < "$HOME/deny-commit"
       /bin/mkdir "$location" || exit 1
       /bin/rm "$HOME/deny-commit"
     fi
     if [ -f "$HOME/crash-merge" ] && [ "$(/usr/bin/git cat-file -p "$8" | /usr/bin/grep -c '^parent ')" = 2 ]; then
       /bin/rm "$HOME/crash-merge"
       kill -KILL "$PPID"
     fi
     if [ -f "$HOME/crash-commit" ] && [ "$(/usr/bin/git cat-file -t "$8")" = commit ]; then
       /bin/rm "$HOME/crash-commit"
       kill -KILL "$PPID"
     fi;;
  *" update-ref --no-deref -d refs/autopilot/"*)
    if [ -f "$HOME/crash-clean" ]; then
        /bin/rm "$HOME/crash-clean"
        kill -KILL "$PPID"; exit 1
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
            &format!("+++\nformat=1\ndepends=[]\nownerCriteria=[]\n+++\n# {id}. task\n## Acceptance criteria\n1. Code\n"),
        );
    }
    git(s, &["init", "-b", "main"]);
    git(s, &["config", "user.name", "Fixture"]);
    git(s, &["config", "user.email", "fixture@example.invalid"]);
    git(s, &["add", "."]);
    git(s, &["commit", "-m", "base"]);
}

// A real Git child can block while a second SQLite client commits Stop.
// The FIFO holds it before worktree creation, with no timing assumptions.
pub(super) fn admission(s: &Sandbox, signal: bool) {
    use nix::{
        sys::signal::{Signal, kill},
        unistd::Pid,
    };

    setup(s);
    let home = s.home.path();
    let gate = home.join("gate");
    assert!(
        Command::new("/usr/bin/mkfifo")
            .env_clear()
            .arg(&gate)
            .status()
            .unwrap()
            .success()
    );

    let saved = s.cli(&["add", "010", "020"], 0);
    let id = saved["runId"].as_str().unwrap();
    let run = s.start(&["run", "--json"]);
    until(|| home.join("adds").exists());
    let status = || s.cli(&["status", "--run", id], 0)["data"].clone();
    assert_eq!(status()["running"].as_array().unwrap().len(), 2);

    let stop = if signal {
        let pid = Pid::from_raw(run.child.id() as i32);
        kill(pid, Signal::SIGHUP).unwrap();
        kill(pid, Signal::SIGTERM).unwrap();
        None
    } else {
        let stop = s.start(&["stop", "--run", id]);
        until(|| status()["mode"] == "stopped");
        Some(stop)
    };
    fs::write(gate, "go\n").unwrap();
    if let Some(stop) = stop {
        stop.wait(0);
    }

    let result: Value = serde_json::from_str(&run.wait(3)).unwrap();
    assert_eq!(result["data"]["status"]["mode"], "stopped");
    assert_eq!(result["data"]["status"]["state"], "paused");
    let history = result["data"]["history"].as_array().unwrap();
    assert_eq!(
        history
            .iter()
            .filter(|r| r["event"]["type"] == "stop")
            .count(),
        1
    );
    assert_eq!(fs::read_to_string(home.join("adds")).unwrap(), "add\n");
    assert_eq!(git(s, &["worktree", "list"]).lines().count(), 2);
    assert!(!home.join("J1").exists() && !home.join("J2").exists());

    let cancel = ["cancel", "--run", id, "--json"];
    let one = s.start(&cancel);
    let two = s.start(&cancel);
    for client in [one, two] {
        let report: Value = serde_json::from_str(&client.wait(0)).unwrap();
        assert_eq!(report["data"]["status"]["state"], "cancelled");
        assert_eq!(report["data"]["status"]["cursor"], history.len() + 1);
    }
    let plan = s.cli(&["clean", "--run", id], 3);
    super::validate(&s.cli(&["get", "clean"], 0)["data"]["resultSchema"], &plan);
    let pending = &plan["data"]["pending"][0];
    assert_eq!(
        pending["unknown"],
        s.cli(&["status", "--run", id], 0)["data"]["unknown"]
    );
    assert_eq!(pending["worktrees"][0]["changes"], serde_json::json!([]));
    super::terminal::clean(s, id, false);
    assert_eq!(git(s, &["worktree", "list"]).lines().count(), 1);
}

// A virtual branch cannot show damage to the live index, an unrelated
// worktree or a local edit in the owner's checkout.
// A preview from the current branch must leave a missing private ref
// missing, even after routing to the pinned binary and cancelling on a PTY.
pub(super) fn retry_preview(s: &Sandbox) {
    setup(s);
    super::install_provider(
        s,
        "codex",
        concat!(
            include_str!("../common/provider.pl"),
            r#"
print encode_json({type=>"turn.failed"}),"\n";
"#
        ),
    );
    let added = s.cli(&["add", "010"], 0);
    let id = added["runId"].as_str().unwrap();
    let failed = s.cli(&["run"], 1);
    let step = failed["data"]["status"]["attention"][0]["nodeId"]
        .as_str()
        .unwrap();
    assert!(step.ends_with("/impl"), "{step}");
    let reference = format!("refs/autopilot/bases/{id}");
    git(s, &["update-ref", "-d", &reference]);
    let probe = s.home.path().join("probe");
    super::install_provider(s, "codex", "#!/bin/sh\n: > \"$HOME/probe\"\nexit 1\n");
    let preview = s.cli(&["retry", step], 3);
    assert_eq!(preview["runId"], id);
    super::terminal::cancel_retry(s, step);
    git_fails(s, &["show-ref", "--verify", &reference]);
    assert!(!probe.exists());
    assert_eq!(
        s.cli(&["status", "--run", id], 0)["data"]["cursor"],
        preview["data"]["cursor"]
    );
}

pub(super) fn route(s: &Sandbox) {
    setup(s);
    s.write(
        "spec/actual/030-three.md",
        "+++\nformat=1\ndepends=['010']\nownerCriteria=[]\n+++\n# 030. three\n",
    );
    git(s, &["add", "spec"]);
    git(s, &["commit", "--amend", "--no-edit"]);
    let base = git(s, &["rev-parse", "HEAD"]);
    git(s, &["switch", "-c", "AIS-20"]);
    let foreign = s.home.path().join("foreign");
    git(
        s,
        &["worktree", "add", "-b", "other", foreign.to_str().unwrap()],
    );
    fs::write(foreign.join("note"), "preserve").unwrap();
    let empty = s.cli(&["queue"], 0);
    assert!(
        empty["data"]["runId"].is_null() && !s.start(&["queue"]).wait(0).contains("events --run")
    );
    let available = s.cli(&["available"], 0);
    assert_eq!(available["data"]["items"].as_array().unwrap().len(), 3);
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
    run.wait_until(|child| {
        if child.try_wait().unwrap().is_some() {
            panic!("authors exited: {}", s.cli(&["inspect", "queue"], 0));
        }
        ["J1", "J2"]
            .iter()
            .all(|id| s.home.path().join(id).exists())
    });

    super::observation::queue(s, id);
    s.write(
        "spec/actual/040-four.md",
        "+++\nformat=1\ndepends=['010','020']\nownerCriteria=[]\n+++\n# 040. four\n",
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
    s.cli(&["add", "four", "--dry-run"], 2);
    let preview = s
        .start(&["add", "three", "--after", "J2", "--dry-run"])
        .wait(0);
    assert!(preview.contains("J1, J2") && preview.contains("may dispatch"));
    let more = s.start(&["add", "three", "--after", "J2"]).wait(0);
    assert!(more.contains("The changes are written") && more.contains("may dispatch"));
    assert_eq!(s.cli(&["queue"], 0)["runId"], id);
    assert_eq!(s.cli(&["run"], 3)["runId"], id);
    git(s, &["switch", "-c", "diversion"]);
    s.write("J1.txt", "owner content");
    s.write("unrelated", "staged");
    git(s, &["add", "unrelated"]);
    s.write("unrelated", "draft");
    let index = git(s, &["write-tree"]);
    fs::write(s.home.path().join("go"), "").unwrap();
    let done: Value = serde_json::from_str(&run.wait(0)).unwrap();
    let status = &done["data"]["status"];
    let head = status["gitResult"]["resultSha"].as_str().unwrap();
    assert_eq!(status["gitResult"]["baseSha"], base);
    assert_eq!(status["gitResult"]["complete"], true);
    // Either of the first two can be ready first. The third needs both.
    assert_eq!(status["order"][2], "J3");
    let second = usize::from(status["order"][1] == "J2");
    assert_eq!(
        status["jobs"][2]["base"]["outputs"]["base"]["value"],
        status["jobs"][second]["accepted"]["candidateSha"]
    );
    for i in 1..=3 {
        assert_eq!(
            git(s, &["show", &format!("{head}:J{i}.txt")]),
            format!("session-J{i}/impl")
        );
        let node = format!("J{i}/impl");
        assert_eq!(done["data"]["state"]["attempts"][node], 1);
    }
    assert_eq!(
        git(s, &["ls-tree", "-r", "--name-only", head, "spec/archive"])
            .lines()
            .count(),
        6
    );
    assert_eq!(
        git(s, &["rev-list", "--count", "--first-parent", head]),
        "4"
    );
    assert_eq!(git(s, &["rev-parse", "main"]), base);
    assert_eq!(git(s, &["rev-parse", "other"]), base);
    for file in ["010-one.md", "020-two.md", "030-three.md"] {
        assert_eq!(
            git(s, &["rev-parse", &format!("{base}:spec/actual/{file}")]),
            git(s, &["rev-parse", &format!("{head}:spec/archive/{file}")])
        );
    }
    assert_eq!(git(s, &["rev-parse", "HEAD"]), owner);
    assert_eq!(git(s, &["branch", "--show-current"]), "diversion");
    assert_eq!(git(s, &["write-tree"]), index);
    assert_eq!(git(s, &["show", ":unrelated"]), "staged");
    assert_eq!(
        fs::read_to_string(s.root.path().join("unrelated")).unwrap(),
        "draft"
    );
    assert_eq!(
        fs::read_to_string(s.root.path().join("J1.txt")).unwrap(),
        "owner content"
    );
    assert_eq!(
        fs::read_to_string(foreign.join("note")).unwrap(),
        "preserve"
    );
    assert_eq!(git(s, &["worktree", "list"]).lines().count(), 2);
    assert!(git(s, &["branch", "--list", "autopilot/*"]).is_empty());
    git(s, &["switch", "AIS-20"]);

    let logs = s.cli(&["logs", "J1", "--tail", "2"], 0);
    let rows = logs["data"].as_array().unwrap();
    assert_eq!(
        rows.iter()
            .filter(|r| !matches!(r["kind"].as_str(), Some("gap" | "notice")))
            .count(),
        2
    );
    assert!(
        rows.iter()
            .any(|r| r["kind"] == "notice" && r["status"] == "notApplicable")
    );
    assert!(
        rows.iter()
            .all(|r| r["attemptId"].as_str().unwrap().starts_with("J1:"))
    );
    for name in ["J1", "J1/impl"] {
        assert_eq!(s.cli(&["inspect", name], 0)["data"]["jobId"], "J1");
    }

    assert_eq!(s.cli(&["status"], 0)["data"]["state"], "succeeded");
    super::terminal::completed_queue(s);
}

// Only real objects show the parents of a merge made in the reverse order.
// The driver dies between the ref of that merge and its record in SQLite.
pub(super) fn reversed(s: &Sandbox) {
    setup(s);
    for (file, criteria) in [("010-one", "1"), ("030-three", "")] {
        s.write(
            &format!("spec/actual/{file}.md"),
            &format!("+++\nformat=1\ndepends=[]\nownerCriteria=[{criteria}]\n+++\n# {file}\n## Acceptance criteria\n1. Code\n"),
        );
    }
    git(s, &["add", "spec"]);
    git(s, &["commit", "--amend", "--no-edit"]);
    let home = s.home.path();
    let a = git(s, &["rev-parse", "HEAD"]);
    let added = s.cli(&["add", "one", "two"], 0);
    let id = added["runId"].as_str().unwrap();
    assert_eq!(added["data"]["queue"]["order"], serde_json::json!([]));
    let status = || s.cli(&["status", "--run", id], 0)["data"].take();
    let mut run = s.start(&["run", "--json"]);
    run.wait_until(|child| {
        assert!(child.try_wait().unwrap().is_none());
        home.join("J1").exists() && home.join("J2").exists()
    });

    fs::write(home.join("go-J2"), "").unwrap();
    until(|| status()["order"] == serde_json::json!(["J2"]));
    let early = status();
    let b = early["gitResult"]["resultSha"].as_str().unwrap();
    assert_eq!(early["jobs"][0]["progress"]["nodeId"], "J1/impl");
    assert_eq!(early["jobs"][1]["accepted"]["candidateSha"], b);
    assert!(
        s.start(&["queue"])
            .wait(0)
            .contains("Accepted in order  J2")
    );

    fs::write(home.join("crash-merge"), "").unwrap();
    fs::write(home.join("go-J1"), "").unwrap();
    assert!(run.wait_for_exit().code().is_none());
    assert!(!home.join("crash-merge").exists());
    let lost = status();
    assert_eq!(lost["gitResult"]["resultSha"], b);
    assert_eq!(lost["order"], serde_json::json!(["J2"]));

    // The recovered integration stops at its owner. A ready neighbour waits and
    // can leave while the run goes on.
    s.cli(&["resume", "--run", id], 3);
    s.cli(&["add", "three"], 0);
    fs::write(home.join("go-J3"), "").unwrap();
    s.cli(&["resume", "--run", id], 3);
    let held = status();
    let wait = &held["waits"]["J3/candidate"][0];
    assert_eq!(wait["kind"], "barrier");
    assert_eq!(wait["nodeId"], "J1/deliver");
    assert_eq!(wait["state"], "blocked");
    assert_eq!(held["gitResult"]["resultSha"], b);
    super::terminal::stopped_integration(s);
    s.cli(&["remove", "J3", "--abandon"], 0);
    assert_eq!(status()["mode"], "normal");
    let question = s.cli(&["inbox"], 0);
    let key = question["data"][0]["requestId"].as_str().unwrap();
    s.cli(&["answer", key, "--approve"], 0);

    let done = s.cli(&["resume", "--run", id], 0);
    let last = &done["data"]["status"];
    let c = last["gitResult"]["resultSha"].as_str().unwrap();
    assert_eq!(last["order"], serde_json::json!(["J2", "J1"]));
    assert_eq!(last["gitResult"]["baseSha"], a);
    assert_eq!(last["jobs"][0]["base"]["outputs"]["base"]["value"], a);
    assert_eq!(last["jobs"][0]["accepted"]["baseSha"], b);
    let source = &done["data"]["state"]["nodes"]["J1/verify"]["outputs"]["commit"]["value"];
    let parents = git(s, &["rev-list", "--parents", "--max-count=1", c]);
    assert_eq!(parents, format!("{c} {b} {}", source.as_str().unwrap()));
    for side in [b, source.as_str().unwrap()] {
        assert_eq!(git(s, &["rev-parse", &format!("{side}^")]), a);
    }
    for job in ["J1", "J2"] {
        assert_eq!(
            git(s, &["show", &format!("{c}:{job}.txt")]),
            format!("session-{job}/impl")
        );
        assert_eq!(done["data"]["state"]["attempts"][format!("{job}/impl")], 1);
        let node = format!("{job}/deliver");
        let accepted = done["data"]["history"].as_array().unwrap().iter();
        let accepted = accepted.filter(|r| r["changes"][&node]["status"] == "succeeded");
        assert_eq!(accepted.count(), 1);
    }

    // The accepted commits survive a collection, the working branch is intact.
    git(s, &["gc", "--prune=now"]);
    let refs = git(
        s,
        &["for-each-ref", "--format=%(objectname)", "refs/autopilot"],
    );
    assert!([b, c].iter().all(|sha| refs.lines().any(|oid| oid == *sha)));
    assert_eq!(git(s, &["rev-parse", "HEAD"]), a);
    assert_eq!(git(s, &["branch", "--show-current"]), "main");
    assert!(git(s, &["status", "--porcelain"]).is_empty());
    // Only the removed job keeps its worktree until clean.
    let trees = git(s, &["worktree", "list"]);
    assert!(
        trees.lines().skip(1).all(|line| line.contains("/J3-0/")),
        "{trees}"
    );
    let row = &s.cli(&["history"], 0)["data"]["runs"][0];
    assert_eq!(row["state"], "succeeded", "{row}");
}

// The snapshot leaves an ignored file in the author's worktree. Only a real
// checkout of the commit shows that the project check relied on it.
pub(super) fn clean_copy(s: &Sandbox) {
    generate(s);
    let project = include_str!("../../examples/generate/autopilot.toml");
    let project = project.replace("[execution]", "[execution]\nmaxParallel=2");
    s.write("autopilot.toml", &project);
    s.write(".gitignore", "no-tools/\nlocal.txt\n");
    s.write(
        "tools/generate",
        r#"#!/bin/sh
set -eu
case "$PWD" in
*/J1-*) echo 'needs local.txt' > one.txt; echo cache > local.txt;;
*) echo plain > two.txt;;
esac
"#,
    );
    s.write(
        "tools/check",
        r#"#!/bin/sh
set -eu
echo "$(/usr/bin/git rev-parse HEAD) $PWD" >> "$HOME/checked"
if /usr/bin/grep -q needs one.txt 2>/dev/null; then test -f local.txt; fi
"#,
    );
    git(s, &["add", "-A"]);
    git(s, &["commit", "-m", "a check with an ignored input"]);
    let a = git(s, &["rev-parse", "HEAD"]);
    let added = s.cli(&["add", "--workflow", "generate"], 0);
    let id = added["runId"].as_str().unwrap();
    s.cli(&["add", "--workflow", "generate"], 0);
    let held = s.cli(&["run"], 3);
    let status = &held["data"]["status"];
    assert_eq!(status["order"], serde_json::json!(["J2"]));
    assert_eq!(status["attention"][0]["nodeId"], "J1/ship/snapshot");
    assert!(held["data"]["state"]["attempts"]["J1/ship/candidate"].is_null());
    let b = status["gitResult"]["resultSha"].as_str().unwrap();

    // The author's worktree is still there for the repair.
    let key = status["attention"][0]["requestId"].as_str().unwrap();
    let question = s.cli(&["show", key], 0);
    let author = std::path::Path::new(question["data"]["workspace"].as_str().unwrap());
    assert!(author.ends_with("author") && author.join("local.txt").exists());
    // The check ran elsewhere, and an edit there would be lost.
    let text = question["data"]["message"].as_str().unwrap();
    assert!(
        text.contains("checked copy: ")
            && text.contains("in the author's worktree (author), not in a copy"),
        "{text}"
    );
    crate::terminal::commit(s, id);
    fs::write(author.join("one.txt"), "plain\n").unwrap();
    s.cli(&["answer", key, "--approve"], 0);
    let done = s.cli(&["resume", "--run", id], 0);
    let status = &done["data"]["status"];
    let c = status["gitResult"]["resultSha"].as_str().unwrap();
    assert_eq!(status["order"], serde_json::json!(["J2", "J1"]));
    let source = &done["data"]["state"]["nodes"]["J1/ship/verify"]["outputs"]["commit"]["value"];
    let source = source.as_str().unwrap();
    assert_eq!(
        git(s, &["rev-list", "--parents", "--max-count=1", c]),
        format!("{c} {b} {source}")
    );
    assert_eq!(git(s, &["rev-parse", &format!("{source}^")]), a);

    // Every commit was checked where it was checked out, and a merge again.
    let checked = fs::read_to_string(s.home.path().join("checked")).unwrap();
    assert_eq!(checked.lines().count(), 4, "{checked}");
    assert!(!checked.contains("/author"), "{checked}");
    for sha in [b, source, c] {
        let runs = checked.lines().filter(|line| line.starts_with(sha));
        assert_eq!(runs.count(), 1, "{sha}: {checked}");
    }
}

// Real objects show what an independent commit is made of and whether it
// outlives its worktree, a collection and a cleanup that was cut short.
pub(super) fn independent(s: &Sandbox) {
    setup(s);
    let home = s.home.path();
    let spec = |file: &str, criteria: &str| {
        s.write(
            &format!("spec/actual/{file}.md"),
            &format!("+++\nformat=1\ndepends=[]\nownerCriteria=[{criteria}]\n+++\n# {file}\n## Acceptance criteria\n1. Code\n"),
        );
    };
    spec("030-three", "1");
    let config = fs::read_to_string(s.root.path().join("autopilot.toml")).unwrap();
    independent_workflow(
        s,
        &config.replace(
            r#"["/usr/bin/git", "rev-parse", "HEAD"]"#,
            r#"["log-check"]"#,
        ),
    );
    for (name, text) in [
        (
            "log-check",
            "#!/bin/sh\necho \"$(/usr/bin/git rev-parse HEAD) $PWD\" >> \"$HOME/checked\"\n",
        ),
        (
            "export-commit",
            r#"#!/usr/bin/perl
use strict; use warnings; use JSON::PP;
my $r = decode_json(do { local $/; <STDIN> });
exit 1 if -f "$ENV{HOME}/deny-export";
open(my $f, ">>", "$ENV{HOME}/exported") or die;
print $f "$r->{jobId} $r->{inputs}->{commit}\n";
close $f or die;
print encode_json({status => "completed", message => "ok", outputs => {}});
"#,
        ),
    ] {
        let path = format!("no-tools/{name}");
        s.write(&path, text);
        fs::set_permissions(s.root.path().join(path), fs::Permissions::from_mode(0o755)).unwrap();
    }
    git(s, &["add", "."]);
    git(s, &["commit", "--amend", "--no-edit"]);
    let a = git(s, &["rev-parse", "HEAD"]);
    let added = s.cli(&["add", "one"], 0);
    let id = added["runId"].as_str().unwrap();
    s.cli(&["add", "two", "--workflow", "fix"], 0);
    s.cli(&["add", "three", "--workflow", "fix", "--after", "J1"], 0);
    for name in ["go-J1", "go-J2", "go-J3", "crash-commit", "deny-export"] {
        fs::write(home.join(name), "").unwrap();
    }
    let status = || s.cli(&["status", "--run", id], 0)["data"].take();

    // The driver dies between the ref of a commit and its record. The commit
    // alone proves nothing. Meanwhile the owner moves the branch.
    assert!(s.start(&["run"]).wait_for_exit().code().is_none());
    assert!(!home.join("crash-commit").exists() && !home.join("checked").exists());
    let lost = status();
    assert_eq!(lost["order"], serde_json::json!([]));
    assert!(
        lost["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|j| j["accepted"].is_null())
    );
    git(s, &["commit", "--allow-empty", "-m", "owner"]);
    let owner = git(s, &["rev-parse", "HEAD"]);

    s.cli(&["resume", "--run", id], 3);
    let held = status();
    assert_eq!(held["order"], serde_json::json!(["J1"]));
    assert_eq!(held["jobs"][1]["progress"]["kind"], "failed");
    assert_eq!(held["jobs"][2]["base"]["outputs"]["base"]["value"], a);
    let exported = held["jobs"][1]["accepted"]["candidateSha"].clone();
    assert!(
        exported.is_string(),
        "a failed export lost the commit: {held}"
    );
    let inbox = s.cli(&["inbox"], 0);
    let key = inbox["data"][0]["requestId"].as_str().unwrap();
    let view = s.cli(&["show", key], 0)["data"].take();
    assert_eq!(view["subject"], "accept-criteria");
    assert_eq!(view["delivery"]["baseSha"], a);
    assert_eq!(view["delivery"]["independent"], true);
    let approved = view["delivery"]["candidateSha"].as_str().unwrap();

    // A ref of the job that names another object stops the acceptance.
    let refs = git(
        s,
        &[
            "for-each-ref",
            "--format=%(objectname) %(refname)",
            &format!("refs/autopilot/{id}/J3-0/"),
        ],
    );
    let line = refs
        .lines()
        .find(|line| line.starts_with(approved))
        .unwrap();
    let name = line.split_once(' ').unwrap().1;
    git(s, &["update-ref", name, &a, approved]);
    s.cli(&["answer", key, "--approve"], 0);
    let refused = s.cli(&["resume", "--run", id], 1);
    assert!(refused.to_string().contains("unconfirmed reference"));
    assert!(status()["jobs"][2]["accepted"].is_null());
    git(s, &["update-ref", name, approved, &a]);

    fs::remove_file(home.join("deny-export")).unwrap();
    s.cli(&["resume", "--run", id], 3);
    let inbox = s.cli(&["inbox"], 0);
    assert_eq!(inbox["data"][0]["nodeId"], "J2/export");
    let key = inbox["data"][0]["requestId"].as_str().unwrap();
    s.cli(&["answer", key, "--approve"], 0);
    let done = s.cli(&["resume", "--run", id], 0);
    let last = &done["data"]["status"];
    assert_eq!(last["order"], serde_json::json!(["J1"]));
    assert_eq!(last["jobs"][1]["accepted"]["candidateSha"], exported);
    assert_eq!(last["jobs"][2]["accepted"]["candidateSha"], approved);
    let commits: Vec<_> = (0..3)
        .map(|i| {
            last["jobs"][i]["accepted"]["candidateSha"]
                .as_str()
                .unwrap()
        })
        .collect();
    assert_eq!(last["gitResult"]["resultSha"], commits[0]);
    let mut published: Vec<_> = fs::read_to_string(home.join("exported"))
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    published.sort();
    assert_eq!(
        published,
        [format!("J2 {}", commits[1]), format!("J3 {}", commits[2])]
    );

    // Each commit has the base as its only parent and nothing of the others.
    git(s, &["gc", "--prune=now"]);
    let checked = fs::read_to_string(home.join("checked")).unwrap();
    assert!(
        !checked.contains("/author") && checked.lines().count() == 3,
        "{checked}"
    );
    for (i, (sha, file)) in commits
        .iter()
        .zip(["010-one", "020-two", "030-three"])
        .enumerate()
    {
        let job = format!("J{}", i + 1);
        assert_eq!(
            git(s, &["rev-list", "--parents", "--max-count=1", sha]),
            format!("{sha} {a}")
        );
        let mut changed = vec![
            format!("{job}.txt"),
            format!("spec/actual/{file}.md"),
            format!("spec/archive/{file}-log.md"),
            format!("spec/archive/{file}.md"),
        ];
        changed.sort();
        assert_eq!(
            git(s, &["diff", "--no-renames", "--name-only", &a, sha])
                .lines()
                .collect::<Vec<_>>(),
            changed
        );
        assert_eq!(checked.lines().filter(|l| l.starts_with(sha)).count(), 1);
        let node = format!("{job}/deliver");
        let accepted = done["data"]["history"].as_array().unwrap().iter();
        let accepted = accepted.filter(|r| r["changes"][&node]["status"] == "succeeded");
        assert_eq!(accepted.count(), 1);
    }
    assert_eq!(git(s, &["rev-parse", "HEAD"]), owner);
    assert_eq!(git(s, &["branch", "--show-current"]), "main");
    assert!(git(s, &["status", "--porcelain"]).is_empty());
    assert_eq!(git(s, &["worktree", "list"]).lines().count(), 1);
    let row = &s.cli(&["history"], 0)["data"]["runs"][0];
    assert_eq!(row["state"], "succeeded", "{row}");

    // The receipt names every commit after the history is gone.
    let preview = |key: &str| s.cli(&["clean", "--run", id, "--dry-run"], 0)["data"][key][0].take();
    let before = preview("pending");
    assert_eq!(
        s.cli(&["clean", "--run", id], 3)["data"]["pending"][0],
        before
    );
    let words = before["preserve"].as_str().unwrap();
    for (sha, job) in commits.iter().zip(["", "J2", "J3"]) {
        let line = words.lines().find(|line| line.ends_with(sha)).unwrap();
        assert!(
            line.contains("git branch NAME") && line.contains(job),
            "{line}"
        );
    }
    git(s, &["update-ref", "-d", name, approved]);
    let lost = s.cli(&["clean", "--run", id, "--dry-run"], 2);
    assert!(lost["error"]["message"].as_str().unwrap().contains(name));
    git(s, &["update-ref", name, approved, ""]);
    fs::write(home.join("crash-clean"), "").unwrap();
    super::terminal::clean(s, id, true);
    assert_eq!(
        s.cli(&["history"], 0)["data"]["runs"],
        serde_json::json!([])
    );
    let after = preview("runs");
    assert_eq!(after["recovery"], true);
    assert_eq!(after["preserve"], before["preserve"]);
    for (i, sha) in commits.iter().enumerate() {
        git(s, &["branch", &format!("saved-{i}"), sha]);
    }
    s.cli(&["clean", "--run", id], 0);
    assert!(git(s, &["for-each-ref", "refs/autopilot/"]).is_empty());
    git(s, &["gc", "--prune=now"]);
    for (i, sha) in commits.iter().enumerate() {
        assert_eq!(
            git(s, &["rev-parse", &format!("saved-{i}^{{commit}}")]),
            *sha
        );
    }
}

// Only the actual executable search path can expose a missing program.
pub(super) fn preflight(s: &Sandbox) {
    setup(s);
    // Only the real command adapter can leave this side effect before a
    // missing second executable is detected. Both run modes must preflight.
    let test = s.home.path().join("unexpected");
    let cfg = fs::read_to_string(s.root.path().join("autopilot.toml")).unwrap();
    s.write(
        "autopilot.toml",
        &format!(
            r#"{cfg}
[operations."marker@1"]
kind = "command"
argv = ["/usr/bin/touch", "{}"]
[operations."absent@1"]
kind = "command"
argv = ["missing-review-tool"]
"#,
            test.display()
        ),
    );
    s.write(
        "workflows/tools.toml",
        r#"version = 1
[[nodes]]
id = "first"
uses = "marker@1"
[[nodes]]
id = "last"
uses = "absent@1"
after = ["first"]
"#,
    );
    s.cli(&["add", "--workflow", "tools"], 0);
    for args in [&["run", "--workflow", "tools"][..], &["run"]] {
        let result = s.cli(args, 1);
        assert_eq!(result["error"]["code"], "missing_tool");
        assert!(!test.exists());
    }
    assert_eq!(s.cli(&["status"], 0)["data"]["counts"]["attempts"], 0);

    let open = s.cli(&["remove", "J1"], 0);
    s.cli(&["cancel", "--run", open["runId"].as_str().unwrap()], 0);
    let cfg = fs::read_to_string(s.root.path().join("autopilot.toml")).unwrap();
    fs::remove_file(s.root.path().join("no-tools/claude")).unwrap();
    s.write(
        "autopilot.toml",
        &cfg.replace(
            "kind = \"command\"\nargv = [\"missing-review-tool\"]",
            "kind = \"agent\"\nagent = \"claude\"\ninstruction = \"review\"",
        ),
    );
    let missing = s.cli(&["run", "--workflow", "tools"], 1);
    assert_eq!(missing["error"]["code"], "missing_tool");
    assert!(
        missing["error"]["message"]
            .as_str()
            .unwrap()
            .contains("claude")
    );
    assert!(!test.exists());

    s.write(
        "autopilot.toml",
        &cfg.replace("missing-review-tool", "./missing-review-tool"),
    );
    git(s, &["add", "."]);
    git(s, &["commit", "-m", "relative tool after prepare"]);
    s.cli(&["add", "--workflow", "tools"], 0);
    let failed = s.cli(&["run"], 1);
    assert_eq!(
        failed["data"]["status"]["attention"][0]["nodeId"],
        "J1/@base"
    );
    assert!(
        failed["data"]["status"]["attention"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("./missing-review-tool")
    );
    super::terminal::missing_tool(s);
    assert!(!test.exists());

    candidate_input(&Sandbox::new());
}

// Only a real checkout exposes a tracked file changed by prepare and
// restored by the verifier's exit trap. A post-check alone would pass.
fn candidate_input(s: &Sandbox) {
    generate(s);
    let home = s.home.path();
    s.write(".gitignore", "no-tools/\ncache\n");
    s.write(
        ".gitattributes",
        "result.txt text eol=crlf filter=fixture\n",
    );
    git(
        s,
        &[
            "config",
            "filter.fixture.clean",
            r#"if test -f "$HOME/prepared"; then echo ran > "$HOME/filter"; fi; /bin/cat"#,
        ],
    );
    s.write(
        "autopilot.toml",
        &include_str!("../../examples/generate/autopilot.toml").replace(
            "[git]",
            r#"[git]
prepare = ["/bin/sh", "-c", '''
echo cache > cache
if /usr/bin/git ls-files --error-unmatch result.txt 2>/dev/null; then
    pwd > "$HOME/prepared"
    test ! -f "$HOME/dirty" || echo prepared > result.txt
fi
''']"#,
        ),
    );
    s.write(
        "tools/check",
        r#"#!/bin/sh
if /usr/bin/git ls-files --error-unmatch result.txt 2>/dev/null; then
    if test -f "$HOME/interrupt"; then
        /bin/rm "$HOME/interrupt"
        echo prepared > result.txt
        kill -TERM "$$"
    fi
    echo started > "$HOME/recheck"
    trap '/usr/bin/git restore --worktree -- result.txt' EXIT
    /usr/bin/grep -Fxq prepared result.txt
fi
"#,
    );
    git(s, &["add", "-A"]);
    git(s, &["commit", "-m", "prepare changes the copy"]);
    fs::write(home.join("dirty"), "").unwrap();
    let added = s.cli(&["add", "--workflow", "generate"], 0);
    let resume = ["resume", "--run", added["runId"].as_str().unwrap()];
    let retry = || {
        let inbox = s.cli(&["inbox"], 0);
        let key = inbox["data"][0]["requestId"].as_str().unwrap();
        s.cli(&["answer", key, "--approve"], 0);
    };
    // The commit goes back before its integration and before its check.
    let held = s.cli(&["run"], 3);
    let issue = &held["data"]["status"]["attention"][0];
    assert_eq!(issue["nodeId"], "J1/ship/snapshot");
    let question = s.cli(&["show", issue["requestId"].as_str().unwrap()], 0);
    assert!(
        question["data"]["message"]
            .as_str()
            .unwrap()
            .contains("result.txt")
    );
    assert!(held["data"]["state"]["attempts"]["J1/ship/candidate"].is_null());
    assert!(!home.join("filter").exists() && !home.join("recheck").exists());

    // Interrupt verify after another edit. The owner's retry permits one
    // invocation on the same version only.
    for name in ["dirty", "prepared"] {
        fs::remove_file(home.join(name)).unwrap();
    }
    fs::write(home.join("interrupt"), "").unwrap();
    retry();
    s.cli(&resume, 3);
    assert!(!home.join("interrupt").exists());
    let prepared = fs::read_to_string(home.join("prepared")).unwrap();
    let path = std::path::Path::new(prepared.trim_end()).join("result.txt");
    retry();
    let failed = s.cli(&resume, 1);
    assert_eq!(
        failed["data"]["status"]["attention"][0]["nodeId"],
        "J1/ship/verify"
    );
    assert_eq!(
        failed["data"]["status"]["gitResult"]["resultSha"],
        Value::Null
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "prepared\n");
    assert!(!home.join("filter").exists() && !home.join("recheck").exists());
}

// Only real Git can show whether a linked checkout survives an interruption
// and whether removing its caches follows a link outside the worktree.
pub(super) fn release(s: &Sandbox) {
    setup(s);
    let home = s.home.path();
    fs::write(home.join("go"), "").unwrap();
    fs::write(home.join("outside"), "keep").unwrap();
    s.write(".gitignore", "no-tools/\n.env\nnode_modules/\n");
    let config = fs::read_to_string(s.root.path().join("autopilot.toml"))
        .unwrap()
        // Kill the driver during release without also interrupting the
        // audit writer, whose unknown effects would require a decision.
        .replace("maxParallel = 2", "maxParallel = 1")
        .replace("every = 4", "every = 1")
        .replace(r#"["/usr/bin/true"]"#, r#"["/bin/sh", "prepare"]"#)
        .replace(
            r#"["/usr/bin/git", "rev-parse", "HEAD"]"#,
            r#"["/bin/sh", "verify"]"#,
        );
    s.write(
        "autopilot.toml",
        &format!(
            r#"{config}
[operations."report@1"]
kind = "external"
argv = ["/bin/sh", "report"]
inputs.base = {{ type = "string" }}
inputs.head = {{ type = "string" }}
outputs.file = {{ type = "string", format = "artifact" }}
outputs.link = {{ type = "string", format = "artifact" }}
"#
        ),
    );
    s.write(
        "prepare",
        r#"set -eu
echo prepared > .env
/usr/bin/git init -q node_modules/pkg
echo data > node_modules/pkg/data
/bin/ln -s pkg/data node_modules/inside
/bin/ln -s "$HOME/outside" node_modules/outside
"#,
    );
    s.write(
        "verify",
        r#"set -eu
test -f .env
/bin/mkdir -p dist
echo verified > dist/check
echo interrupt > "$HOME/interrupt-release"
"#,
    );
    s.write(
        "workflows/audit.toml",
        r#"version = 1
inputs = ["base", "head"]
[[nodes]]
id = "write"
uses = "report@1"
inputs.base = { from = "input.base" }
inputs.head = { from = "input.head" }
[outputs]
report = { from = "write.file" }
"#,
    );
    s.write(
        "report",
        r#"set -eu
/bin/cat >/dev/null
test -f node_modules/pkg/data
echo reviewed > report.md
echo '{"status":"completed","message":"ok","outputs":{"file":"report.md","link":".git"}}'
"#,
    );
    git(s, &["add", "."]);
    git(s, &["commit", "-m", "prepare, build and audit"]);
    let added = s.cli(&["add", "010"], 0);
    let id = added["runId"].as_str().unwrap();
    assert!(s.start(&["run"]).wait_for_exit().code().is_none());
    let author = home
        .join(".local/state/autopilot")
        .join(id)
        .join("work/J1-0/author");
    assert!(!author.join(".venv/first").exists());
    assert!(author.join(".venv/last").is_file() && author.join("dist/build").is_file());
    let before = s.cli(&["status", "--run", id], 0);
    let accepted = before["data"]["gitResult"]["resultSha"].as_str().unwrap();
    let done = s.cli(&["resume", "--run", id], 0);
    assert_eq!(done["data"]["status"]["gitResult"]["resultSha"], accepted);
    assert_eq!(fs::read_to_string(home.join("outside")).unwrap(), "keep");
    let trees = git(s, &["worktree", "list"]);
    assert_eq!(trees.lines().count(), 1, "{trees}");
    assert!(home.join("audit-link").is_file());

    let status = s.cli(&["status", "--run", id], 0);
    let info = s.cli(&["inspect", "M1-1", "--run", id], 0);
    let clean = s.cli(&["clean", "--dry-run", "--run", id], 0);
    let hash = <sha2::Sha256 as sha2::Digest>::digest(b"reviewed\n");
    for row in [&status["data"], &info["data"], &clean["data"]["pending"][0]] {
        let files = row["artifacts"].as_array().unwrap();
        assert_eq!(files.len(), 1, "{files:?}");
        assert_eq!(files[0]["jobId"], "M1-1");
        assert_eq!(files[0]["name"], "report");
        assert_eq!(
            files[0]["sha256"],
            hash.iter().map(|b| format!("{b:02x}")).collect::<String>()
        );
    }
    let path = info["data"]["artifacts"][0]["path"].as_str().unwrap();
    assert_eq!(fs::read(path).unwrap(), b"reviewed\n");
    super::terminal::clean(s, id, false);
}

// A directory can become a link between Git listing the files and unlinking.
pub(super) fn swapped_cache(s: &Sandbox) {
    generate(s);
    let home = s.home.path();
    fs::write(home.join("swap-cache"), "").unwrap();
    fs::create_dir(home.join("external-cache")).unwrap();
    fs::write(home.join("external-cache/generated"), "outside").unwrap();
    s.write(".gitignore", "no-tools/\ncache/generated\n");
    s.write("tools/generate", "#!/bin/sh\nset -eu\n/bin/mkdir cache\necho cache > cache/generated\necho 'Generated by the project' > result.txt\n");
    git(s, &["add", "-A"]);
    git(s, &["commit", "-m", "cache"]);
    s.cli(&["add", "--workflow", "generate"], 0);
    s.cli(&["run"], 0);
    assert_eq!(
        fs::read_to_string(home.join("original-cache/generated")).unwrap(),
        "cache\n"
    );
    assert_eq!(
        fs::read_to_string(home.join("external-cache/generated")).unwrap(),
        "outside"
    );
}

// Submodule initialization and directory permissions affect Git removal
// independently of the commit and the clean index.
pub(super) fn retained_checkouts(s: &Sandbox) {
    generate(s);
    s.write(".gitignore", "no-tools/\ncache/\n");
    git(
        s,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            s.root.path().to_str().unwrap(),
            "module",
        ],
    );
    git(s, &["add", "-A"]);
    git(s, &["commit", "-m", "submodule"]);
    let add = s.cli(&["add", "--workflow", "review"], 0);
    let id = add["runId"].as_str().unwrap();
    let waiting = s.cli(&["run"], 3);
    let key = waiting["data"]["status"]["attention"][0]["requestId"]
        .as_str()
        .unwrap();
    let folder = s
        .home
        .path()
        .join(".local/state/autopilot")
        .join(id)
        .join("work/J1-0");
    let author = folder.join("author");
    git(
        s,
        &[
            "-C",
            author.to_str().unwrap(),
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "update",
            "--init",
        ],
    );
    fs::create_dir(author.join("cache")).unwrap();
    fs::write(author.join("cache/data"), "keep").unwrap();
    let info = s.cli(&["inspect", "J1/candidate"], 0);
    let workspace = info["data"]["nodes"]["J1/candidate"]["site"]["workspace"]
        .as_str()
        .unwrap();
    let cache = std::path::Path::new(workspace).join(".venv");
    let locked = cache.join("locked");
    // Removing the file is possible, removing its parent is not. Letting
    // Git try that final rmdir can lose the registration despite failure.
    fs::create_dir_all(locked.join("child")).unwrap();
    fs::write(cache.join(".gitignore"), "*\n").unwrap();
    fs::write(locked.join("child/data"), "cache").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();

    // Git warns about an unreadable directory but still returns success.
    let info = s.cli(&["inspect", "J1/verify"], 0);
    let workspace = info["data"]["nodes"]["J1/verify"]["site"]["workspace"]
        .as_str()
        .unwrap();
    let checked = std::path::Path::new(workspace);
    let hidden = checked.join("hidden");
    fs::create_dir(&hidden).unwrap();
    fs::write(hidden.join("draft"), "private").unwrap();
    fs::create_dir(checked.join("cache")).unwrap();
    fs::write(checked.join("cache/data"), "untouched").unwrap();
    fs::set_permissions(&hidden, fs::Permissions::from_mode(0o000)).unwrap();
    s.cli(&["answer", key, "--approve"], 0);
    let done = s.cli(&["resume", "--run", id], 0);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(&hidden, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        fs::read_to_string(checked.join("cache/data")).unwrap(),
        "untouched"
    );
    assert_eq!(fs::read_to_string(hidden.join("draft")).unwrap(), "private");
    assert_eq!(fs::read_to_string(cache.join(".gitignore")).unwrap(), "*\n");
    assert!(
        done["data"]["status"]["gitResult"]["complete"]
            .as_bool()
            .unwrap()
    );
    s.cli(&["clean", "--run", id], 2);
    assert_eq!(
        fs::read_to_string(author.join("cache/data")).unwrap(),
        "keep"
    );
    assert!(author.join("module/.git").is_file());
    assert!(locked.join("child").is_dir());
    assert_eq!(git(s, &["worktree", "list"]).lines().count(), 4);
}

// Only a real checkout can expose edits hidden by a clean filter and
// untracked files added between verification and acceptance.
pub(super) fn protected_checkout(s: &Sandbox) {
    setup(s);
    s.write(".gitignore", "no-tools/\nlocal.txt\n");
    s.write(".gitattributes", "J1.txt filter=strip-draft\n");
    git(
        s,
        &[
            "config",
            "filter.strip-draft.clean",
            r"/usr/bin/perl -0777 -pe 's/private draft\z//'",
        ],
    );
    git(s, &["add", ".gitattributes"]);
    s.write(
        "spec/actual/010-one.md",
        "+++\nformat=1\ndepends=[]\nownerCriteria=[1]\n+++\n# 010. task\n## Acceptance criteria\n1. Code\n",
    );
    git(s, &["commit", "-am", "manual delivery"]);
    let old = git(s, &["rev-parse", "HEAD"]);
    fs::write(s.home.path().join("go"), "").unwrap();

    let added = s.cli(&["add", "010"], 0);
    let run = added["runId"].as_str().unwrap();
    // An unrelated directory at the predicted path is not a checkout receipt.
    let slot = s
        .home
        .path()
        .join(".local/state/autopilot")
        .join(run)
        .join("work/J1-0/author");
    fs::create_dir_all(&slot).unwrap();
    fs::write(slot.join("foreign"), "preserve").unwrap();
    let collision = s.cli(&["run"], 3);
    assert!(
        collision["data"]["status"]["attention"]
            .to_string()
            .contains("collision")
    );
    assert_eq!(
        fs::read_to_string(slot.join("foreign")).unwrap(),
        "preserve"
    );
    fs::rename(&slot, s.home.path().join("foreign")).unwrap();
    s.cli(&["resume", "--run", run], 3);

    let inbox = s.cli(&["inbox"], 0);
    assert_eq!(inbox["data"][0]["subject"], "accept-criteria");
    let question = inbox["data"][0]["requestId"].as_str().unwrap();
    let info = s.cli(&["inspect", "J1/candidate"], 0);
    let workspace = &info["data"]["nodes"]["J1/candidate"]["site"]["workspace"];
    let candidate = std::path::Path::new(workspace.as_str().unwrap());
    fs::write(candidate.join("draft"), "private draft").unwrap();
    for dir in [&slot, candidate] {
        fs::write(dir.join("local.txt"), "cache").unwrap();
    }

    // In the author's tree a clean filter could hide an edit from the
    // index comparison, allowing restore to discard it before removal.
    let filtered = slot.join("J1.txt");
    let edited = fs::read_to_string(&filtered).unwrap() + "private draft";
    fs::write(&filtered, &edited).unwrap();
    s.write("J1.txt", "draft");
    s.cli(&["answer", question, "--approve"], 0);
    let done = s.cli(&["resume", "--run", run], 0);
    let head = done["data"]["status"]["gitResult"]["resultSha"]
        .as_str()
        .unwrap();
    assert_eq!(
        git(s, &["show", &format!("{head}:J1.txt")]),
        "session-J1/impl"
    );
    assert_eq!(git(s, &["rev-parse", "HEAD"]), old);
    assert_eq!(
        fs::read_to_string(s.root.path().join("J1.txt")).unwrap(),
        "draft"
    );
    assert!(s.root.path().join("spec/actual/010-one.md").exists());
    let pending = s.cli(&["clean", "--run", run], 3);
    assert!(
        pending["data"]["pending"][0]["worktrees"]
            .as_array()
            .unwrap()
            .len()
            >= 2
    );
    assert_eq!(
        fs::read_to_string(candidate.join("draft")).unwrap(),
        "private draft"
    );
    for dir in [&slot, candidate] {
        assert_eq!(fs::read_to_string(dir.join("local.txt")).unwrap(), "cache");
    }
    assert_eq!(fs::read_to_string(&filtered).unwrap(), edited);
}

fn independent_workflow(s: &Sandbox, config: &str) {
    s.write("autopilot.toml", &format!(
        "{config}\n[operations.'export@1']\nkind='external'\nargv=['export-commit']\ninputs.commit={{type='string'}}\n"
    ));
    s.write(
        "workflows/fix.toml",
        r#"version = 1
inputs = ["spec"]
[[nodes]]
id = "impl"
uses = "spec.author@1"
inputs.spec = { from = "input.spec" }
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
[[nodes]]
id = "export"
uses = "export@1"
inputs.commit = { from = "deliver.commit" }
[outputs]
base = { from = "deliver.base" }
commit = { from = "deliver.commit" }
"#,
    );
}

// Keep a live observer across a change of membership in the first group.
pub(super) fn regroup(s: &Sandbox) {
    setup(s);
    let project = fs::read_to_string(s.root.path().join("autopilot.toml")).unwrap();
    independent_workflow(s, &project.replace("every = 4", "every = 2"));
    git(s, &["add", "."]);
    git(s, &["commit", "-m", "alternate delivery"]);
    s.cli(&["add", "--all"], 0);
    s.cli(
        &[
            "add",
            "--workflow",
            "develop",
            "--input",
            "prompt=last",
            "--after",
            "J2",
        ],
        0,
    );
    s.cli(&["move", "J3", "--before", "J2"], 0);
    super::terminal::regroup(s);
}

// A killed driver can leave a commit pinned before its receipt exists.
// Only real refs, worktrees and the saved summary can prove recovery and clean.
pub(super) fn audits(s: &Sandbox) {
    setup(s);
    let home = s.home.path();
    fs::write(home.join("go"), "").unwrap();
    for id in ["030", "040"] {
        s.write(
            &format!("spec/actual/{id}-task.md"),
            "+++\nformat=1\ndepends=[]\nownerCriteria=[]\n+++\n",
        );
    }
    // Serialize the fixture to kill the driver at the first audit commit.
    let mut config = fs::read_to_string(s.root.path().join("autopilot.toml"))
        .unwrap()
        .replace("maxParallel = 2", "maxParallel = 1")
        .replace("every = 4", "every = 2")
        .replace(
            "workflow = \"audit\"",
            "workflow = 'security'\n[[milestones]]\nevery = 2\nworkflow = 'architecture'",
        );
    config.push_str("\n[operations.'ship@1']\nkind='workflow'\nworkflow='git-delivery'\n");
    for name in ["security", "architecture"] {
        config.push_str(&format!(
            "\n[operations.'{name}@1']\nkind='command'\nargv=['/bin/sh','report','{name}']\n"
        ));
        let workflow = format!(
            r#"version=1
[[nodes]]
id="write"
uses="{name}@1"
[[nodes]]
id="ship"
uses="ship@1"
after=["write"]
"#
        );
        s.write(&format!("workflows/{name}.toml"), &workflow);
    }
    s.write("autopilot.toml", &config);
    s.write(
        "report",
        r#"set -euC
head=$(/usr/bin/git rev-parse HEAD)
echo "$1" > "$1-$head.md"
echo "$1" >> "$HOME/reports"
if [ ! -f "$HOME/first" ]; then
    echo first > "$HOME/first"
    echo crash > "$HOME/crash-commit"
fi
"#,
    );
    git(s, &["add", "."]);
    git(s, &["commit", "-m", "schedule two audits"]);
    let base = git(s, &["rev-parse", "HEAD"]);
    let added = s.cli(&["add", "--all"], 0);
    let id = added["runId"].as_str().unwrap();
    assert!(s.start(&["run"]).wait_for_exit().code().is_none());
    let refs = format!("refs/autopilot/{id}");
    let interrupted = git(
        s,
        &[
            "for-each-ref",
            "--format=%(objecttype) %(objectname)",
            &format!("{refs}/M1-1-0"),
        ],
    );
    let commit = interrupted
        .lines()
        .find_map(|line| line.strip_prefix("commit "))
        .unwrap();
    s.cli(&["resume", "--run", id], 0);
    let status = &s.cli(&["status", "--run", id], 0)["data"];
    let result = &status["gitResult"];
    let head = result["resultSha"].as_str().unwrap();
    assert_eq!(status["audits"][0]["accepted"]["candidateSha"], commit);
    assert_eq!(
        fs::read_to_string(home.join("reports"))
            .unwrap()
            .lines()
            .count(),
        4
    );
    assert_eq!(
        s.cli(&["history"], 0)["data"]["runs"][0]["state"],
        "succeeded"
    );
    let history = git(
        s,
        &[
            "rev-list",
            "--first-parent",
            "--reverse",
            &format!("{base}..{head}"),
        ],
    );
    let order = status["order"].as_array().unwrap();
    assert_eq!(order.len(), 8);
    assert_eq!(history.lines().count(), 8);
    let mut parent = base.as_str();
    for (index, (entry, sha)) in order.iter().zip(history.lines()).enumerate() {
        let key = entry.as_str().unwrap();
        let table = if index % 4 < 2 { "jobs" } else { "audits" };
        let row = status[table]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["jobId"] == key)
            .unwrap();
        let accepted = &row["accepted"];
        assert_eq!(accepted["baseSha"], parent);
        assert_eq!(accepted["candidateSha"], sha);
        assert_eq!(
            s.cli(&["inspect", key, "--run", id], 0)["data"]["delivery"],
            *accepted
        );
        parent = sha;
    }
    assert_eq!(result["baseSha"], base);
    assert_eq!(result["save"], format!("git branch NAME {head}"));
    assert_eq!(result["apply"], format!("git merge --ff-only {head}"));
    let files = git(s, &["diff", "--no-renames", "--name-only", &base, head]);
    assert_eq!(result["filesChanged"], files.lines().count());
    git(s, &["merge", "--ff-only", head]);
    for n in 1..=4 {
        assert!(s.root.path().join(format!("J{n}.txt")).is_file());
    }
    for name in ["security", "architecture"] {
        let reports = files
            .lines()
            .filter(|path| path.starts_with(&format!("{name}-")))
            .collect::<Vec<_>>();
        assert_eq!(reports.len(), 2);
        for path in reports {
            assert_eq!(
                fs::read_to_string(s.root.path().join(path)).unwrap(),
                format!("{name}\n")
            );
        }
    }
    let owner = order.last().unwrap().as_str().unwrap();
    let dir = home
        .join(".local/state/autopilot")
        .join(id)
        .join(format!("work/{owner}-0/refs"));
    let marker = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|path| fs::read_to_string(path).unwrap() == head)
        .unwrap();
    let name = format!(
        "{refs}/{owner}-0/{}",
        marker.file_name().unwrap().to_str().unwrap()
    );
    git(s, &["update-ref", "-d", &name, head]);
    assert!(
        s.cli(&["clean", "--run", id], 2)["error"]["message"]
            .as_str()
            .unwrap()
            .contains(&name)
    );
    fs::remove_file(&marker).unwrap();
    let remaining = || git(s, &["for-each-ref", "refs/autopilot/"]);
    let before = remaining();
    assert_eq!(
        s.cli(&["clean", "--run", id], 1)["error"]["code"],
        "storage"
    );
    assert_eq!(remaining(), before);
    fs::write(marker, head).unwrap();
    git(s, &["update-ref", &name, head, ""]);
    assert_eq!(
        s.cli(&["status", "--run", id], 0)["data"]["order"],
        status["order"]
    );
    super::terminal::clean(s, id, false);
    assert!(remaining().is_empty());
}

// SQLite cannot atomically move Git refs. Kill after the real effect but
// before a receipt is available and race two new drivers on the same DB.
pub(super) fn crash(s: &Sandbox) {
    setup(s);
    for f in ["go", "crash-checkout", "crash-commit"] {
        fs::write(s.home.path().join(f), "").unwrap();
    }
    let added = s.cli(&["add", "one"], 0);
    let id = added["runId"].as_str().unwrap();
    let mut active = s.start(&["run"]);
    active.wait_for_exit();
    assert!(!s.home.path().join("crash-checkout").exists());
    assert!(s.home.path().join("crash-commit").exists());

    // A user's Git configuration can suppress untracked paths. Recovery
    // must not silently authorize overwriting such a file in a reserved tree.
    git(s, &["config", "status.showUntrackedFiles", "no"]);
    let folder = s
        .home
        .path()
        .join(".local/state/autopilot")
        .join(id)
        .join("work/J1-0/author");
    let draft = folder.join("J1.txt");
    fs::write(&draft, "owner").unwrap();
    let held = s.cli(&["resume", "--run", id], 3);
    assert_eq!(held["data"]["status"]["attention"][0]["nodeId"], "J1/@base");
    assert_eq!(fs::read_to_string(&draft).unwrap(), "owner");
    assert!(!s.home.path().join("J1").exists());
    fs::remove_file(&draft).unwrap();

    // A second registered worktree can share the same repository and SHA.
    // Swapping its .git pointer must not transfer ownership to the runner.
    let other = s.home.path().join("other");
    git(
        s,
        &[
            "worktree",
            "add",
            "--detach",
            other.to_str().unwrap(),
            "HEAD",
        ],
    );
    let pointer = folder.join(".git");
    let saved = fs::read(&pointer).unwrap();
    fs::copy(other.join(".git"), &pointer).unwrap();
    s.cli(&["resume", "--run", id], 3);
    assert!(!s.home.path().join("J1").exists());
    fs::write(pointer, saved).unwrap();
    git(s, &["worktree", "remove", other.to_str().unwrap()]);

    let mut checkout = s.start(&["resume", "--run", id]);
    checkout.wait_for_exit();
    assert!(!s.home.path().join("crash-commit").exists());
    assert_eq!(git(s, &["rev-list", "--count", "HEAD"]), "1");
    // Simulation does not read receipts from disk. A valid checksum alone
    // must not credit a result accidentally copied from a different action.
    let status = s.cli(&["status", "--run", id], 0);
    let attempt = status["data"]["running"][0].as_str().unwrap();
    let receipts = s
        .home
        .path()
        .join(".local/state/autopilot")
        .join(id)
        .join("git");
    let other = fs::read_dir(&receipts)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let hash = <sha2::Sha256 as sha2::Digest>::digest(attempt.as_bytes());
    let copy = receipts.join(hash.iter().map(|n| format!("{n:02x}")).collect::<String>());
    assert!(!copy.exists());
    fs::copy(other, &copy).unwrap();
    let mismatch = s.cli(&["resume", "--run", id], 1);
    assert!(
        mismatch["error"]["message"]
            .as_str()
            .unwrap()
            .contains("wrong Git action receipt")
    );
    assert_eq!(
        s.cli(&["status", "--run", id], 0)["data"]["cursor"],
        status["data"]["cursor"]
    );
    fs::remove_file(copy).unwrap();

    let unrelated = "no-tools/\n# unrelated owner draft\n";
    s.write(".gitignore", unrelated);
    let resume = ["resume", "--run", id, "--json"];
    let first = s.start(&resume);
    let second = s.start(&resume);
    for mut inv in [first, second] {
        let code = inv.wait_for_exit().code().unwrap();
        assert!(matches!(code, 0 | 3));
        let status: Value = serde_json::from_str(&inv.wait(code)).unwrap();
        assert_eq!(status["runId"], id);
    }
    assert_eq!(s.cli(&["status"], 0)["data"]["state"], "succeeded");
    assert!(!s.root.path().join(".git/index.lock").exists());
    let summary = s.cli(&["status"], 0);
    let result = summary["data"]["gitResult"]["resultSha"].as_str().unwrap();
    assert_eq!(git(s, &["rev-list", "--count", result]), "2");
    assert_eq!(git(s, &["rev-list", "--count", "HEAD"]), "1");
    assert_eq!(
        fs::read_to_string(s.root.path().join(".gitignore")).unwrap(),
        unrelated
    );
    assert_eq!(git(s, &["worktree", "list"]).lines().count(), 1);
    assert_eq!(
        git(s, &["show", &format!("{result}:J1.txt")]),
        "session-J1/impl"
    );
}

pub(super) fn diagnostics(s: &Sandbox) {
    setup(s);
    let source = fs::read_to_string(s.root.path().join("autopilot.toml")).unwrap();
    let project = source.replace(
        "inputs.topic = { type = \"string\" }",
        "inputs.topic = { type = \"string\", minLength = 40 }",
    );
    s.write("autopilot.toml", &project);
    git(s, &["commit", "-am", "fixture schema"]);
    s.cli(&["add", "010"], 0);
    super::terminal::queue_errors(s, &project);
}

// Only a blocked Git child and live descendants can demonstrate that
// neither the driver nor the attempt clock waits for the Git worker.
pub(super) fn timeout(s: &Sandbox, lookup: bool) {
    use nix::{errno::Errno, sys::signal::kill, unistd::Pid};
    setup(s);
    let home = s.home.path();
    let fifo = home.join("hold-second");
    assert!(
        Command::new("/usr/bin/mkfifo")
            .env_clear()
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );

    let cfg = fs::read_to_string(s.root.path().join("autopilot.toml")).unwrap();
    s.write(
        "autopilot.toml",
        &format!(
            r#"{}
[operations."hang@1"]
kind="command"
argv=["/usr/bin/perl","hang.pl"]
"#,
            cfg.replace("prepare = [\"/usr/bin/true\"]", "")
        ),
    );
    s.write(
        "workflows/slow.toml",
        "version=1\n[[nodes]]\nid='slow'\nuses='hang@1'\ntimeout='10s'",
    );
    s.write(
        "hang.pl",
        r#"
my $child=fork();
die unless defined $child;
if ($child) {
  open(my $f,">>","$ENV{HOME}/waiting") or die;
  print $f "$$ $child\n";
  close $f;
}
sleep 300;
"#,
    );
    git(s, &["add", "."]);
    git(s, &["commit", "-m", "concurrent work"]);
    let saved = s.cli(&["add", "--workflow", "slow"], 0);
    let run = saved["runId"].as_str().unwrap();
    if !lookup {
        s.cli(&["add", "010"], 0);
    }
    let running = s.start(&["run", "--json"]);
    let path = home.join("waiting");
    if lookup {
        // Admit the first program before reserving the second checkout.
        // Keep its site lookup blocked until Stop revokes the reservation.
        until(|| path.exists());
        fs::write(home.join("lookup"), format!("{}\n", running.child.id())).unwrap();
        s.cli(&["add", "010"], 0);
    }
    until(|| {
        home.join("git-waiting").exists()
            && fs::read_to_string(&path).is_ok_and(|s| s.ends_with('\n'))
    });
    let pids: Vec<_> = fs::read_to_string(&path)
        .unwrap()
        .split_whitespace()
        .map(|s| Pid::from_raw(s.parse().unwrap()))
        .collect();
    assert_eq!(pids.len(), 2);
    // Prove overlap with the blocked checkout before starting the observer.
    // Its own startup and wait can outlast the remaining attempt deadline.
    for p in &pids {
        kill(*p, None).unwrap();
    }

    let wait = s.cli(
        &[
            "wait",
            "--run",
            run,
            "--timeout",
            "1s",
            "--for",
            "completed",
        ],
        1,
    );
    assert_eq!(wait["error"]["code"], "wait_timeout");
    until(|| pids.iter().all(|p| kill(*p, None) == Err(Errno::ESRCH)));

    // The processes disappear before the driver records their receipt. Git is
    // still blocked here, so the receipt also has to arrive without it.
    let key = "J1:J1/slow:1";
    let mut info = Value::Null;
    until(|| {
        info = s.cli(&["inspect", "--attempt", key, "--run", run], 0)["data"].take();
        !info["resultKnown"].is_null()
    });
    assert_eq!(info["stopReason"], "attempt_timeout", "{info}");
    assert_eq!(info["programStart"], "confirmed");
    assert_eq!(info["groupStopped"], true);
    assert_eq!(info["resultKnown"], false);
    assert_eq!(info["nextRead"][0], "show");

    let stop = s.start(&["stop", "--run", run]);
    until(|| s.cli(&["status", "--run", run], 0)["data"]["mode"] == "stopped");
    fs::write(fifo, "go\n").unwrap();
    stop.wait(0);
    let report: Value = serde_json::from_str(&running.wait(3)).unwrap();
    let history = report["data"]["history"].as_array().unwrap();
    if lookup {
        assert!(!history.iter().any(|r| {
            r["event"]["type"] == "admit" && r["event"]["attemptId"] == "J2:J2/@base:1"
        }));
        assert_eq!(git(s, &["worktree", "list"]).lines().count(), 2);
    }
    assert_eq!(
        history
            .iter()
            .flat_map(|r| r["actions"].as_array().unwrap())
            .filter(|a| a["type"] == "stop" && a["attemptId"] == key)
            .count(),
        1
    );
    assert_eq!(fs::read_to_string(path).unwrap().lines().count(), 1);
}

// A virtual store cannot fail a filesystem receipt after update-ref has
// already installed the exact object that recovery needs to confirm.
pub(super) fn lost_receipt(s: &Sandbox) {
    setup(s);
    fs::write(s.home.path().join("go"), "").unwrap();
    let added = s.cli(&["add", "one"], 0);
    let id = added["runId"].as_str().unwrap();
    let key = "J1:J1/verify:1";
    let hash = <sha2::Sha256 as sha2::Digest>::digest(key.as_bytes());
    let path = s
        .home
        .path()
        .join(".local/state/autopilot")
        .join(id)
        .join("git")
        .join(hash.iter().map(|n| format!("{n:02x}")).collect::<String>());
    fs::write(
        s.home.path().join("deny-commit"),
        format!("{}\n", path.display()),
    )
    .unwrap();
    s.cli(&["run"], 1);
    assert!(path.is_dir());
    let detail = || s.cli(&["inspect", "--attempt", key, "--run", id], 0)["data"].take();
    assert_eq!(detail()["state"], "needsReconciliation");
    fs::remove_dir(&path).unwrap();

    // The marker proves update-ref already succeeded. Without the ref,
    // another commit would strand that marker and make clean impossible.
    let reference = format!(
        "refs/autopilot/{id}/J1-0/{}",
        path.file_name().unwrap().to_str().unwrap()
    );
    let commit = git(s, &["rev-parse", &reference]);
    git(s, &["update-ref", "-d", &reference, &commit]);
    let blocked = s.cli(&["resume", "--run", id], 1);
    assert!(
        blocked["error"]["message"]
            .as_str()
            .unwrap()
            .contains(&reference)
    );
    assert_eq!(
        s.cli(&["inbox", "--run", id], 0)["data"],
        serde_json::json!([])
    );
    git(s, &["update-ref", &reference, &commit, ""]);

    let result = s.cli(&["resume", "--run", id], 0);
    assert_eq!(result["data"]["status"]["gitResult"]["resultSha"], commit);
    assert_eq!(detail()["outcome"]["fact"]["candidate"]["commit"], commit);
    let phases: Vec<_> = result["data"]["history"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| r["actions"].as_array().unwrap())
        .filter(|a| a["nodeId"] == "J1/verify")
        .map(|a| a["work"]["phase"].as_str().unwrap())
        .collect();
    assert_eq!(
        phases,
        [
            "commit",
            "copy",
            "prepare",
            "inspect",
            "verify",
            "acceptCopy"
        ]
    );
    assert_eq!(git(s, &["rev-list", "--count", "HEAD"]), "1");
}

// Force recovery to consult real refs twice. The second read is behind
// a FIFO while a program in an unrelated worktree needs its group stopped.
pub(super) fn verify_timeout(s: &Sandbox) {
    use nix::{errno::Errno, sys::signal::kill, unistd::Pid};
    use std::time::{Duration, Instant};
    setup(s);
    let home = s.home.path();
    let cfg = fs::read_to_string(s.root.path().join("autopilot.toml")).unwrap();
    s.write(
        "autopilot.toml",
        &format!(
            r#"{cfg}
[operations."hang@1"]
kind="command"
argv=["/bin/sh","-c",'echo $$ > "$HOME/live"; exec /bin/sleep 300']
"#
        ),
    );
    s.write(
        "workflows/slow.toml",
        "version=1\n[[nodes]]\nid='slow'\nuses='hang@1'\ntimeout='10s'",
    );
    git(s, &["add", "."]);
    git(s, &["commit", "-m", "verify during timeout"]);
    fs::write(home.join("go"), "").unwrap();
    fs::write(home.join("before-ref"), "").unwrap();
    let added = s.cli(&["add", "one"], 0);
    let id = added["runId"].as_str().unwrap();
    let mut run = s.start(&["run"]);
    run.wait_for_exit();
    assert!(!home.join("before-ref").exists());
    s.cli(&["add", "--workflow", "slow"], 0);
    let active = s.start(&["resume", "--run", id, "--json"]);
    let live = home.join("live");
    until(|| fs::read_to_string(&live).is_ok_and(|s| s.ends_with('\n')));
    let pid = Pid::from_raw(fs::read_to_string(live).unwrap().trim().parse().unwrap());
    let inbox = s.cli(&["inbox", "--run", id], 0);
    let key = inbox["data"][0]["requestId"].as_str().unwrap();
    let fifo = home.join("hold-recovery");
    assert!(
        Command::new("/usr/bin/mkfifo")
            .env_clear()
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    s.cli(&["answer", key, "--approve", "--run", id], 0);
    until(|| home.join("recovering").exists());
    let before = Instant::now();
    while kill(pid, None) != Err(Errno::ESRCH) && before.elapsed() < super::PATIENCE {
        std::thread::sleep(Duration::from_millis(20));
    }
    let stopped = kill(pid, None) == Err(Errno::ESRCH);
    fs::write(fifo, "go\n").unwrap();
    let result: Value = serde_json::from_str(&active.wait(3)).unwrap();
    assert!(stopped, "Git recovery delayed timeout");
    assert_eq!(
        result["data"]["status"]["unknown"]["J2/slow"],
        "J2:J2/slow:1"
    );
    assert_eq!(result["data"]["state"]["attempts"]["J1/snapshot"], 2);
}

// Only the filesystem can replace the worktree name while the author
// still has its original current directory open.
pub(super) fn swapped(s: &Sandbox) {
    setup(s);
    s.cli(&["add", "one"], 0);
    let run = s.start(&["run", "--json"]);
    let marker = s.home.path().join("J1");
    until(|| fs::read_to_string(&marker).is_ok_and(|s| !s.is_empty()));
    let path = fs::read_to_string(marker).unwrap();
    fs::rename(&path, s.home.path().join("saved")).unwrap();
    fs::create_dir(&path).unwrap();
    fs::write(s.home.path().join("go"), "").unwrap();
    let result: Value = serde_json::from_str(&run.wait(1)).unwrap();
    assert!(
        result["error"]["message"]
            .as_str()
            .is_some_and(|s| s.contains("worktree changed")),
        "{}",
        result["error"]
    );
    assert!(fs::read_dir(path).unwrap().next().is_none());
}

// An identical external A → C reflog must not decide whether H → B was accepted.
// Interrupt on both sides of SQLite acceptance using real Git children.
pub(super) fn repro(s: &Sandbox) {
    for accepted in [false, true] {
        let other = Sandbox::new();
        let s = if accepted { &other } else { s };
        setup(s);
        let text =
            fs::read_to_string(s.root.path().join("workflows/implement-heavy.toml")).unwrap();
        s.write("workflows/implement-heavy.toml",&format!("{text}\n[[nodes]]\nid='optional'\nuses='project.report@1'\ninputs.topic={{value='note'}}\nwhen={{from='architecture.accepted',eq=true}}"));
        s.cli(
            &["add", "one", "--workflow", "implement-heavy", "--dry-run"],
            0,
        );
        let home = s.home.path();
        fs::write(home.join("go"), "").unwrap();
        fs::write(
            home.join(if accepted {
                "after-accept"
            } else {
                "crash-commit"
            }),
            "",
        )
        .unwrap();
        let cfg=fs::read_to_string(s.root.path().join("autopilot.toml")).unwrap().replace("maxRepairs = 2","maxRepairs = 0").replace(r#"["/usr/bin/git", "rev-parse", "HEAD"]"#,r#"["/bin/sh", "-c", 'test ! -f "$HOME/reject" && test x$(/usr/bin/git log -1 --format=%s | /usr/bin/cut -d" " -f1) != xexternal']"#);
        s.write("autopilot.toml", &cfg);
        let a = git(s, &["rev-parse", "HEAD"]);
        let add = s.cli(&["add", "one"], 0);
        let id = add["runId"].as_str().unwrap();
        let mut run = s.start(&["run", "--json"]);
        assert!(run.wait_for_exit().code().is_none());
        let b = git(s, &["rev-list", "--all", "--max-count=1", "--topo-order"]);
        assert_ne!(b, a);
        let c = git(
            s,
            &[
                "commit-tree",
                &format!("{b}^{{tree}}"),
                "-p",
                &b,
                "-m",
                "external C",
            ],
        );
        git(s, &["update-ref", "refs/heads/main", &c]);
        fs::write(home.join("reject"), "").unwrap();
        let status = s.cli(&["status", "--run", id], 0);
        assert_eq!(
            status["data"]["gitResult"]["resultSha"],
            if accepted {
                Value::String(b.clone())
            } else {
                Value::Null
            }
        );
        let p = s.cli(&["resume", "--run", id], if accepted { 0 } else { 1 });
        let series = &p["data"]["status"]["gitResult"];
        assert_eq!(
            series["resultSha"],
            if accepted {
                Value::String(b.clone())
            } else {
                Value::Null
            }
        );
        assert_eq!(series["baseSha"], a);
        assert_eq!(series["complete"], accepted);
        if accepted {
            assert_eq!(series["observedHead"], c);
            assert!(series["branchWarning"].is_string());
        }
        assert_eq!(git(s, &["rev-parse", "HEAD"]), c);
        assert_eq!(
            p["data"]["history"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|r| r["changes"]["J1/deliver"]["status"] == "succeeded")
                .count(),
            usize::from(accepted)
        );
    }
}

fn generate(s: &Sandbox) {
    setup(s);
    s.copy("examples/generate");
    for name in ["audit", "report", "implement-heavy"] {
        fs::remove_file(s.root.path().join(format!("workflows/{name}.toml"))).unwrap();
    }
    fs::create_dir(s.root.path().join("tools")).unwrap();
    for tool in ["generate", "check"] {
        let path = format!("tools/{tool}");
        fs::copy(
            format!("examples/generate/{path}"),
            s.root.path().join(path),
        )
        .unwrap();
    }
}

fn git_fails(s: &Sandbox, args: &[&str]) {
    assert!(
        !Command::new("/usr/bin/git")
            .env_clear()
            .env("HOME", s.home.path())
            .env("PATH", "/usr/bin:/bin")
            .current_dir(s.root.path())
            .args(args)
            .output()
            .unwrap()
            .status
            .success(),
        "{args:?}"
    );
}

// Git alone exposes unreachable tree collection and compare-and-delete refs.
pub(super) fn retention() {
    let old = &Sandbox::new();
    generate(old);
    git(old, &["add", "-A"]);
    git(old, &["commit", "-m", "without attributes"]);
    fs::write(old.home.path().join("no-attributes"), "").unwrap();
    old.cli(&["add", "--workflow", "generate"], 0);
    let done = old.cli(&["run"], 0);
    let pair = old.cli(&["inspect", "J1"], 0);
    let series = &done["data"]["gitResult"];
    assert_eq!(
        series["resultSha"],
        pair["data"]["delivery"]["candidateSha"]
    );
    for result in [series, &pair["data"]["delivery"]] {
        assert!(
            result["unavailable"]
                .as_str()
                .unwrap()
                .contains("--attr-source")
        );
        for field in [
            "filesChanged",
            "additions",
            "deletions",
            "binaryFiles",
            "diff",
        ] {
            assert_eq!(result.get(field), Some(&Value::Null));
        }
    }
    let view = old.start(&["status"]).wait(0);
    assert!(
        view.contains(series["resultSha"].as_str().unwrap())
            && view.contains("git branch NAME")
            && view.contains("git merge --ff-only")
    );

    for flow in ["generate", "review", "trees"] {
        let s = &Sandbox::new();
        generate(s);
        let body = include_str!("../../examples/generate/workflows/review.toml")
            .replace(
                "inputs.subject = { from = \"candidate.commit\" }",
                "inputs.subject = { from = \"snapshot.tree\" }",
            )
            .replace("id = \"verify\"", "id = \"verify\"\nafter=['approve']");
        s.write("workflows/trees.toml", &body);
        git(s, &["add", "-A"]);
        git(s, &["commit", "-m", "fixture"]);
        let a = git(s, &["rev-parse", "HEAD"]);
        let add = s.cli(&["add", "--workflow", flow], 0);
        let id = add["runId"].as_str().unwrap();
        let done = if flow == "generate" {
            fs::write(s.home.path().join("before-ref"), "").unwrap();
            assert!(s.start(&["run"]).wait_for_exit().code().is_none());
            s.cli(&["resume", "--run", id], 3);
            let inbox = s.cli(&["inbox"], 0);
            s.cli(
                &[
                    "answer",
                    inbox["data"][0]["requestId"].as_str().unwrap(),
                    "--approve",
                ],
                0,
            );
            s.cli(&["resume", "--run", id], 0)
        } else {
            let waiting = s.cli(&["run"], 3);
            let question = s.cli(&["inbox"], 0);
            let key = question["data"][0]["requestId"].as_str().unwrap();
            let tree = waiting["data"]["state"]["nodes"]["J1/snapshot"]["outputs"]["tree"]["value"]
                .as_str()
                .unwrap();
            if flow == "trees" {
                assert!(waiting["data"]["state"]["nodes"]["J1/verify"]["outputs"].is_null());
                let name = git(
                    s,
                    &[
                        "for-each-ref",
                        "--format=%(refname)",
                        &format!("refs/autopilot/{id}/"),
                    ],
                );
                assert_eq!(git(s, &["rev-parse", &name]), tree);
                git_fails(s, &["switch", &name]);
                git(s, &["gc", "--prune=now"]);
                let viewer = s.home.path().join("view");
                let view = viewer.to_str().unwrap();
                git(s, &["worktree", "add", "--detach", view, &a]);
                git(
                    s,
                    &[
                        "-C",
                        view,
                        "restore",
                        "--worktree",
                        "--source",
                        tree,
                        "--",
                        ".",
                    ],
                );
                assert_eq!(
                    fs::read_to_string(viewer.join("result.txt")).unwrap(),
                    "Generated by the project\n"
                );
                git(s, &["worktree", "remove", "--force", view]);
                git(s, &["update-ref", &name, &a, tree]);
                s.cli(&["answer", key, "--approve"], 0);
                let blocked = s.cli(&["resume", "--run", id], 1);
                assert!(blocked.to_string().contains("unconfirmed reference"));
                assert_eq!(
                    s.cli(&["status"], 0)["data"]["gitResult"]["resultSha"],
                    Value::Null
                );
                // A symbolic ref can resolve to exactly the approved tree.
                // Git must still confirm ownership of the direct ref itself.
                git(s, &["update-ref", "refs/tags/viewed", tree]);
                git(s, &["symbolic-ref", &name, "refs/tags/viewed"]);
                let blocked = s.cli(&["resume", "--run", id], 1);
                assert!(blocked.to_string().contains("unconfirmed reference"));
                git(s, &["update-ref", "--no-deref", &name, tree]);
            } else {
                s.cli(&["answer", key, "--approve"], 0);
            }
            s.cli(&["resume", "--run", id], 0)
        };
        let status = &done["data"]["status"];
        let b = status["gitResult"]["resultSha"].as_str().unwrap();
        assert_ne!(b, a);
        assert_eq!(git(s, &["rev-parse", "HEAD"]), a);
        assert_eq!(git(s, &["worktree", "list"]).lines().count(), 1);
        git(s, &["gc", "--prune=now"]);
        assert_eq!(git(s, &["diff", "--name-only", &a, b]), "result.txt");
        assert_eq!(
            git(s, &["show", &format!("{b}:result.txt")]),
            "Generated by the project"
        );
        assert_eq!(
            status["jobs"][0]["accepted"]["diff"],
            format!(
                "git --no-replace-objects --attr-source={b} diff --no-renames --no-ext-diff --no-textconv {a} {b} --"
            )
        );
        assert!(
            s.start(&["clean", "--run", id, "--dry-run"])
                .wait(0)
                .contains(&format!("git branch NAME {b}"))
        );
        git(s, &["branch", "saved", b]);
        // A ref and a matching marker can both point at the wrong commit.
        // Only the real Git namespace exposes that disagreement with replay.
        if flow == "generate" {
            let folder = s
                .home
                .path()
                .join(".local/state/autopilot")
                .join(id)
                .join("work/J1-0/refs");
            let marker = fs::read_dir(&folder)
                .unwrap()
                .map(|p| p.unwrap().path())
                .find(|path| fs::read_to_string(path).unwrap() == b)
                .unwrap();
            let name = format!(
                "refs/autopilot/{id}/J1-0/{}",
                marker.file_name().unwrap().to_str().unwrap()
            );
            git(s, &["update-ref", &name, &a, b]);
            fs::write(&marker, &a).unwrap();
            assert_eq!(
                s.cli(&["clean", "--run", id], 1)["error"]["code"],
                "storage"
            );
            assert_eq!(git(s, &["rev-parse", &name]), a);
            git(s, &["update-ref", &name, b, &a]);
            fs::write(&marker, b).unwrap();

            let other = "f".repeat(64);
            let renamed = format!("refs/autopilot/{id}/J1-0/{other}");
            git(s, &["update-ref", &renamed, b, ""]);
            git(s, &["update-ref", "-d", &name, b]);
            fs::rename(&marker, folder.join(&other)).unwrap();
            assert_eq!(
                s.cli(&["clean", "--run", id, "--dry-run"], 1)["error"]["code"],
                "storage"
            );
            assert_eq!(git(s, &["rev-parse", &renamed]), b);
            fs::rename(folder.join(&other), &marker).unwrap();
            git(s, &["update-ref", &name, b, ""]);
            git(s, &["update-ref", "-d", &renamed, b]);
        }
        if flow == "review" {
            git(s, &["commit", "--allow-empty", "-m", "independent"]);
            git_fails(s, &["merge", "--ff-only", b]);
        } else {
            git(s, &["merge", "--ff-only", b]);
            assert_eq!(git(s, &["rev-parse", "HEAD"]), b);
        }
        if flow == "trees" {
            fs::write(s.home.path().join("crash-clean"), "").unwrap();
            super::terminal::clean(s, id, true);
            git(s, &["gc", "--prune=now"]);
            assert_eq!(git(s, &["rev-parse", "saved"]), b);
            assert_eq!(
                git(s, &["show", "saved:result.txt"]),
                "Generated by the project"
            );
        }
        assert!(
            s.start(&["clean", "--run", id, "--dry-run"])
                .wait(0)
                .contains(&format!("git branch NAME {b}"))
        );
        if flow == "trees" {
            s.cli(&["clean", "--run", id], 0);
        } else {
            super::terminal::clean(s, id, false);
        }
        assert!(git(s, &["for-each-ref", "refs/autopilot/"]).is_empty());
        assert_eq!(git(s, &["rev-parse", "saved"]), b);
    }
}

// Git can fail after the directory of the author has been reserved. Nothing has
// used it yet, so the run stays both repeatable and removable.
pub(super) fn interrupted_checkout(s: &Sandbox) {
    setup(s);
    let deny = s.home.path().join("deny-checkout");
    for repeat in [false, true] {
        fs::write(&deny, "").unwrap();
        let added = s.cli(&["add", "010"], 0);
        let id = added["runId"].as_str().unwrap();
        s.cli(&["run"], 1);
        let work = s.home.path().join(".local/state/autopilot").join(id);
        let author = work.join("work/J1-0/author");
        assert!(!deny.exists() && fs::read_dir(&author).unwrap().next().is_none());
        if repeat {
            let failed = s.cli(&["resume", "--run", id], 3);
            let question = failed["data"]["status"]["attention"][0]["requestId"]
                .as_str()
                .unwrap();
            fs::write(s.home.path().join("go"), "").unwrap();
            s.cli(&["answer", question, "--approve"], 0);
            s.cli(&["resume", "--run", id], 0);
        } else {
            s.cli(&["cancel", "--run", id], 0);
        }
        if repeat {
            super::terminal::clean(s, id, false);
        } else {
            s.cli(&["clean", "--run", id], 0);
        }
        assert!(!work.exists());
    }
    assert_eq!(git(s, &["worktree", "list"]).lines().count(), 1);
}

// Only real Git runs external filters, keeps binary and linked files and
// leaves its own markers. The snapshot must accept what the project already
// keeps, and a check must not take a converted file for a foreign edit.
pub(super) fn materials(s: &Sandbox) {
    use std::os::unix::fs::symlink;
    generate(s);
    let home = s.home.path();
    let root = s.root.path();
    s.write(
        "autopilot.toml",
        &include_str!("../../examples/generate/autopilot.toml")
            .replace("[execution]", "[execution]\nmaxParallel=2"),
    );
    // A stand-in for Git LFS. The object is a pointer, the worktree has bytes.
    let filter = home.join("filter");
    fs::write(
        &filter,
        r#"#!/bin/sh
set -eu
case $1 in
    clean) /bin/cat > "$HOME/large.$$"
        key=$(/usr/bin/cksum < "$HOME/large.$$" | /usr/bin/tr ' ' -)
        /bin/mv "$HOME/large.$$" "$HOME/large-$key"; echo "pointer $key" ;;
    smudge) read -r word key; /bin/cat "$HOME/large-$key" ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&filter, fs::Permissions::from_mode(0o755)).unwrap();
    for part in ["clean", "smudge"] {
        git(
            s,
            &[
                "config",
                &format!("filter.large.{part}"),
                &format!("{} {part}", filter.display()),
            ],
        );
    }
    git(s, &["config", "filter.large.required", "true"]);
    s.write(".gitattributes", "*.bin filter=large\n");
    fs::create_dir(root.join("certs")).unwrap();
    let key = "-----BEGIN PRIVATE KEY-----\nfixture\n";
    s.write("certs/dev.pem", key);
    s.write("root.key", key);
    s.write("old.sqlite3", "stale");
    s.write("result.txt", "original\n");
    s.write("notes.md", "Title\n=======\n\ntext\n");
    fs::write(root.join("asset one.bin"), b"large\0one\n\n").unwrap();
    fs::write(root.join("asset two.bin"), b"large\0two").unwrap();
    fs::write(root.join("image.png"), b"\x89PNG\0original").unwrap();
    symlink("result.txt", root.join("link")).unwrap();
    s.write(
        "tools/generate",
        r#"#!/bin/sh
set -eu
case "$PWD" in */J1-*/author) edit=one;; *) edit=two;; esac
test "$(/bin/cat link)" = original
echo "$edit" > result.txt
printf 'Title\n=======\n\n%s\n' "$edit" > notes.md
printf '\211PNG\0%s\377' "$edit" > image.png
if test $edit = one; then
    /bin/rm old.sqlite3
    /bin/mkdir -p src/target
    echo module > src/target/mod.rs
    /bin/cp certs/dev.pem certs/next.pem
    /bin/cp root.key other.key
    /bin/ln -s ../result.txt src/link
    printf 'large\0new' > 'asset one.bin'
    echo TOKEN=never > .env
fi
echo "$PWD" > "$HOME/$edit"
while ! test -f "$HOME/go-$edit"; do /bin/sleep 0.05; done
"#,
    );
    // The clean copy of a commit has to hold the converted files.
    s.write(
        "tools/check",
        "#!/bin/sh\nset -eu\n/usr/bin/grep -q large 'asset two.bin'\n! /usr/bin/grep -q '<<<' notes.md\n",
    );
    git(s, &["add", "-A"]);
    git(s, &["commit", "-m", "materials"]);
    assert!(git(s, &["show", "HEAD:asset one.bin"]).starts_with("pointer "));

    let added = s.cli(&["add", "--workflow", "generate"], 0);
    let id = added["runId"].as_str().unwrap();
    s.cli(&["add", "--workflow", "generate"], 0);
    fs::write(home.join("go-one"), "").unwrap();
    let mut run = s.start(&["run", "--json"]);
    run.wait_until(|_| home.join("two").exists());
    until(|| !s.cli(&["inbox"], 0)["data"].as_array().unwrap().is_empty());
    let secret = s.cli(&["inbox"], 0)["data"][0].take();
    let key = secret["requestId"].as_str().unwrap();
    let request = s.cli(&["show", key], 0)["data"].take();
    assert!(
        request.to_string().contains(".env may hold a secret"),
        "{request}"
    );
    let author = fs::read_to_string(home.join("one")).unwrap();
    fs::remove_file(std::path::Path::new(author.trim()).join(".env")).unwrap();
    s.cli(
        &["answer", secret["requestId"].as_str().unwrap(), "--approve"],
        0,
    );
    until(|| s.cli(&["status", "--run", id], 0)["data"]["order"][0] == "J1");
    fs::write(home.join("go-two"), "").unwrap();
    let mut result: Value = serde_json::from_str(&run.wait(3)).unwrap();

    // Both sides kept the heading. Only what is left of the conflict counts.
    let merged = "Title\n=======\n\none two\n";
    for text in ["Title\n=======\n\none\n=======\ntwo\n", merged] {
        let requests = result["data"]["state"]["requests"].as_object().unwrap();
        let request = requests.values().next().unwrap();
        assert_eq!(request["subject"], "recheck-integration", "{request}");
        let dir = std::path::Path::new(request["workspace"].as_str().unwrap());
        fs::write(dir.join("result.txt"), "one two\n").unwrap();
        fs::write(dir.join("image.png"), b"\x89PNG\0merged\xff").unwrap();
        fs::write(dir.join("notes.md"), text).unwrap();
        s.cli(
            &[
                "answer",
                request["requestId"].as_str().unwrap(),
                "--approve",
            ],
            0,
        );
        result = s.cli(&["resume", "--run", id], if text == merged { 0 } else { 3 });
        if text != merged {
            let requests = result["data"]["state"]["requests"].as_object().unwrap();
            let message = requests.values().next().unwrap()["message"]
                .as_str()
                .unwrap();
            assert!(message.contains("unresolved notes.md") && message.contains("line 5"));
        }
    }
    let status = &result["data"]["status"];
    let sha = status["gitResult"]["resultSha"].as_str().unwrap();
    let files = git(s, &["ls-tree", "-r", "--name-only", sha]);
    for (name, kept) in [
        ("src/target/mod.rs", true),
        ("certs/next.pem", true),
        ("other.key", true),
        ("src/link", true),
        ("old.sqlite3", false),
        (".env", false),
    ] {
        assert_eq!(files.lines().any(|line| line == name), kept, "{name}");
    }
    assert_eq!(
        git(s, &["show", &format!("{sha}:notes.md")]),
        merged.trim_end()
    );
    assert_eq!(git(s, &["worktree", "list"]).lines().count(), 1);
    super::terminal::clean(s, id, false);
}

// The Git merge index and the final bytes on the verified SHA are real.
pub(super) fn conflicts() {
    for (automatic, mixed) in [(false, false), (true, false), (true, true)] {
        let s = &Sandbox::new();
        generate(s);
        let home = s.home.path();
        let mut project = include_str!("../../examples/generate/autopilot.toml")
            .replace("[execution]", "[execution]\nmaxParallel=2");
        if mixed {
            fs::write(home.join("mixed"), "").unwrap();
        }
        if automatic {
            project = project.replace("[git]", "[git]\nmaxRepairs=2");
            project.push_str("\n[integration]\nresolve='resolve@1'\n[agents.codex]\nexecutor='codex'\n[operations.'resolve@1']\nkind='agent'\nagent='codex'\ninstruction='resolve'");
        }
        s.write("autopilot.toml", &project);
        s.write("result.txt", "original\n");
        s.write(
            "tools/generate",
            r#"#!/bin/sh
set -eu
case "$PWD" in */J1-*/author) edit=one;; *) edit=two;; esac
echo "$edit" > result.txt
echo "$PWD" > "$HOME/$edit"
while ! test -f "$HOME/go-$edit"; do /bin/sleep 0.05; done
"#,
        );
        s.write(
            "tools/check",
            r#"#!/bin/sh
set -eu
if /usr/bin/git rev-parse --verify -q HEAD^2 >/dev/null; then
    echo "$(/usr/bin/git rev-parse HEAD)" >> "$HOME/checked"
    test "$(/bin/cat result.txt)" = 'one two'
else
    /usr/bin/grep -Eq '^(one|two)$' result.txt
fi
"#,
        );
        git(s, &["add", "-A"]);
        git(s, &["commit", "-m", "conflict"]);
        let a = git(s, &["rev-parse", "HEAD"]);
        let added = s.cli(&["add", "--workflow", "generate"], 0);
        let id = added["runId"].as_str().unwrap();
        s.cli(&["add", "--workflow", "generate"], 0);
        let mut run = s.start(&["run", "--json"]);
        run.wait_until(|child| {
            assert!(child.try_wait().unwrap().is_none());
            home.join("one").exists() && home.join("two").exists()
        });
        assert_ne!(
            fs::read_to_string(home.join("one")).unwrap(),
            fs::read_to_string(home.join("two")).unwrap()
        );
        fs::write(home.join("go-one"), "").unwrap();
        until(|| s.cli(&["status", "--run", id], 0)["data"]["order"][0] == "J1");
        fs::write(home.join("go-two"), "").unwrap();
        let result: Value =
            serde_json::from_str(&run.wait(if automatic && !mixed { 0 } else { 3 })).unwrap();
        let done = if mixed {
            let q = &s.cli(&["inbox"], 0)["data"][0];
            let key = q["requestId"].as_str().unwrap();
            let view = s.cli(&["show", key], 0);
            let directory = std::path::Path::new(view["data"]["workspace"].as_str().unwrap());
            assert_eq!(view["data"]["delivery"]["resolution"], "pending");
            fs::write(directory.join("result.txt"), "one two\n").unwrap();
            s.cli(&["answer", key, "--text", "agent"], 0);
            s.cli(&["resume", "--run", id], 0)
        } else if automatic {
            result
        } else {
            let h = &result["data"]["status"]["gitResult"]["resultSha"];
            assert_ne!(h, &a);
            let mut result = result.clone();
            for value in ["two", "one two"] {
                let request = result["data"]["state"]["requests"]
                    .as_object()
                    .unwrap()
                    .values()
                    .next()
                    .unwrap();
                assert_eq!(request["subject"], "recheck-integration");
                let dir = std::path::Path::new(request["workspace"].as_str().unwrap());
                assert_eq!(result["data"]["status"]["gitResult"]["resultSha"], *h);
                assert_eq!(
                    git(s, &["show", &format!("{}:result.txt", h.as_str().unwrap())]),
                    "one"
                );
                fs::write(dir.join("result.txt"), format!("{value}\n")).unwrap();
                s.cli(
                    &[
                        "answer",
                        request["requestId"].as_str().unwrap(),
                        "--approve",
                    ],
                    0,
                );
                result = s.cli(&["resume", "--run", id], if value == "two" { 3 } else { 0 });
            }
            result
        };
        let status = &done["data"]["status"];
        let b = status["gitResult"]["resultSha"].as_str().unwrap();
        let verified = fs::read_to_string(home.join("checked")).unwrap();
        let acceptance = &status["jobs"][1]["accepted"];
        assert_eq!(
            acceptance["resolution"],
            if automatic && !mixed {
                "agent"
            } else {
                "manual"
            }
        );
        assert_eq!(
            acceptance["conflictPaths"],
            serde_json::json!(["result.txt"])
        );
        if status["gitResult"]["unavailable"].is_null() {
            assert_eq!(status["gitResult"]["additions"], 1);
            assert_eq!(status["gitResult"]["deletions"], 1);
            assert_eq!(acceptance["filesChanged"], 1);
        }
        assert_eq!(verified.lines().count(), 2);
        assert_ne!(verified.lines().next().unwrap(), b);
        assert_eq!(verified.lines().last().unwrap(), b);
        assert_eq!(git(s, &["show", &format!("{b}:result.txt")]), "one two");
        assert_eq!(git(s, &["rev-parse", "HEAD"]), a);
        assert_eq!(git(s, &["worktree", "list"]).lines().count(), 1);
        assert_eq!(status["jobs"][1]["base"]["outputs"]["base"]["value"], a);
        assert_eq!(
            status["jobs"][1]["accepted"]["baseSha"],
            status["jobs"][0]["accepted"]["candidateSha"]
        );
        assert!(done["data"]["history"].to_string().contains("result.txt"));
    }
}

// Only an actual Git blob can carry a malformed Markdown byte sequence.
pub(super) fn invalid_log(s: &Sandbox) {
    setup(s);
    let home = s.home.path();
    // A Git child can fail after it has already written a complete document.
    fs::write(home.join("deny-read"), "").unwrap();
    let failed = s.cli(&["available"], 1);
    assert_eq!(failed["error"]["code"], "git");
    let reason = failed["error"]["message"].as_str().unwrap();
    assert!(reason.contains("cat-file") && reason.contains("17"));
    assert!(!reason.contains("Acceptance criteria"));
    fs::remove_file(home.join("deny-read")).unwrap();

    for name in ["go", "invalid-log"] {
        fs::write(home.join(name), "").unwrap();
    }
    let cfg = fs::read_to_string(s.root.path().join("autopilot.toml")).unwrap();
    s.write(
        "autopilot.toml",
        &cfg.replace("maxRepairs = 2", "maxRepairs = 0"),
    );
    s.cli(&["add", "one"], 0);
    let result = s.cli(&["run"], 1);
    let state = &result["data"]["state"];
    assert_eq!(state["attempts"]["J1/impl"], 1, "{result}");
    assert!(state["nodes"]["J1/impl"].to_string().contains("UTF-8"));
    assert!(state["attempts"]["J1/verify"].is_null());
}

fn setup_analyze(s: &Sandbox) {
    s.copy("examples/analyze");
    for dir in ["no-tools", "bin", "modules"] {
        fs::create_dir_all(s.root.path().join(dir)).unwrap();
    }
    let wrapper = r#"#!/bin/sh
if [ -f "$HOME/interrupt-group-release" ]; then
    case " $* " in
      *" worktree remove "*"/group-"*)
        /bin/rm "$HOME/interrupt-group-release" || exit 1
        kill -KILL "$PPID"; exit 1;;
    esac
fi
/usr/bin/git "$@" || exit $?
if [ -f "$HOME/interrupt-group-after-remove" ]; then
    case " $* " in
      *" worktree remove "*"/group-"*)
        /bin/rm "$HOME/interrupt-group-after-remove" || exit 1
        kill -KILL "$PPID"; exit 1;;
    esac
fi
exit 0
"#;
    s.write("no-tools/git", wrapper);
    fs::set_permissions(
        s.root.path().join("no-tools/git"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    s.write(".gitignore", ".prepared\nno-tools/\n");
    for (path, body) in [
        (
            "bin/analyze",
            include_str!("../../examples/analyze/bin/analyze"),
        ),
        (
            "bin/prepare",
            include_str!("../../examples/analyze/bin/prepare"),
        ),
        (
            "bin/verify",
            include_str!("../../examples/analyze/bin/verify"),
        ),
    ] {
        s.write(path, body);
        fs::set_permissions(s.root.path().join(path), fs::Permissions::from_mode(0o755)).unwrap();
    }
    for (path, body) in [
        (
            "modules/auth.txt",
            include_str!("../../examples/analyze/modules/auth.txt"),
        ),
        (
            "modules/billing.txt",
            include_str!("../../examples/analyze/modules/billing.txt"),
        ),
        (
            "modules/search.txt",
            include_str!("../../examples/analyze/modules/search.txt"),
        ),
    ] {
        s.write(path, body);
    }
}

// Only real Git worktrees and concurrent processes prove that two members share
// one temporary tree with isolated artifactDirs, leave dirty tracked and new
// files behind across a mid-run retry, and never leak those edits into the
// verified commit or leave a worktree registration behind.
pub(super) fn foreach_worktree(s: &Sandbox) {
    setup_analyze(s);
    let home = s.home.path();
    fs::remove_file(s.root.path().join("modules/auth.txt")).unwrap();
    fs::remove_file(s.root.path().join("modules/billing.txt")).unwrap();
    fs::remove_file(s.root.path().join("modules/search.txt")).unwrap();
    s.write("modules/alpha.txt", "alpha base\n");
    s.write("modules/beta.txt", "beta base\n");
    s.write("modules/shared.txt", "pinned base content\n");
    s.write(
        "bin/prepare",
        "#!/bin/sh\nset -eu\nprintf '%s\\n' \"$PWD\" >> \"$HOME/prepares\"\nprintf 'prepared\\n' > .prepared\n",
    );
    s.write(
        "bin/analyze",
        r##"#!/usr/bin/perl
use strict;
use warnings;
use Cwd qw(getcwd);
use File::Path qw(make_path);
use JSON::PP qw(decode_json encode_json);
use Time::HiRes qw(sleep);

my $mode = shift @ARGV or die "expected mode\n";
my $request = decode_json(do { local $/; <STDIN> });
my $inputs = $request->{inputs} // {};
my $home = $ENV{HOME};

sub slurp {
    my ($path) = @_;
    open my $fh, '<:raw', $path or die "open $path: $!\n";
    local $/;
    return <$fh>;
}
sub spew {
    my ($path, $data) = @_;
    open my $fh, '>:raw', $path or die "write $path: $!\n";
    print {$fh} $data;
    close $fh or die "close $path: $!\n";
}

if ($mode eq 'discover') {
    print encode_json({
        status  => 'completed',
        message => 'Found alpha and beta',
        outputs => { modules => ['alpha', 'beta'] },
    }), "\n";
} elsif ($mode eq 'analyze') {
    -f '.prepared' or die "missing .prepared\n";
    !-e 'owner_note.txt' or die "owner draft leaked into group worktree\n";
    my $module = $inputs->{module};
    my $scope = $inputs->{scope};
    my $dir = $request->{artifactDir} // die "missing artifactDir\n";
    my $shared = slurp('modules/shared.txt');
    $shared !~ /owner dirty/ or die "owner edit leaked into group worktree\n";

    open my $trace, '>>', "$home/trace" or die $!;
    print {$trace} join("\t", $module, $request->{attemptId}, getcwd(), $dir), "\n";
    close $trace or die $!;

    if (!-f "$home/beta-failed") {
        spew("$home/seen-$module", "1\n");
        my $other = $module eq 'alpha' ? 'beta' : 'alpha';
        my $waited = 0;
        while (!-f "$home/seen-$other" && $waited < 50) {
            sleep(0.05);
            $waited++;
        }
        -f "$home/seen-$other" or die "sibling $other did not run concurrently\n";
    }

    # Leave tracked, untracked and workspace-root report.md dirt outside artifactDir.
    spew('modules/shared.txt', "dirty tracked from $module\n");
    spew("dirty-$module.tmp", "untracked from $module\n");
    spew('report.md', "WRONG ROOT\n");

    if ($module eq 'beta' && !-f "$home/beta-failed") {
        spew("$home/beta-failed", "1\n");
        die "simulated failure of beta\n";
    }

    my $source = slurp("modules/$module.txt");
    chomp $source;
    spew("$dir/report.md", "report:$module:$scope:$source\n");
    print encode_json({
        status  => 'completed',
        message => "Analysed $module",
        outputs => { report => 'report.md' },
    }), "\n";
} elsif ($mode eq 'write') {
    my $modules = $inputs->{modules};
    my $reports = $inputs->{reports};
    make_path('reports');
    my @lines = ("# Summary\n");
    for my $i (0 .. $#$modules) {
        my $name = $modules->[$i];
        my $body = slurp($reports->[$i]);
        spew("reports/$name.md", $body);
        push @lines, "$name=$body";
    }
    spew('reports/summary.md', join('', @lines));
    print encode_json({
        status  => 'completed',
        message => 'Wrote reports',
        outputs => { summary => 'reports/summary.md' },
    }), "\n";
} else {
    die "unknown mode $mode\n";
}
"##,
    );
    for bin in ["bin/analyze", "bin/prepare", "bin/verify"] {
        fs::set_permissions(s.root.path().join(bin), fs::Permissions::from_mode(0o755)).unwrap();
    }
    git(s, &["init", "-b", "main"]);
    git(s, &["config", "user.name", "Fixture"]);
    git(s, &["config", "user.email", "fixture@example.invalid"]);
    git(s, &["add", "."]);
    git(s, &["commit", "-m", "base"]);
    let base = git(s, &["rev-parse", "HEAD"]);

    // Owner's uncommitted edits must never leak into the temporary group tree.
    s.write("modules/shared.txt", "owner dirty edit\n");
    s.write("owner_note.txt", "owner draft\n");

    let added = s.cli(
        &["add", "--workflow", "analyze", "--input", "scope=security"],
        0,
    );
    let id = added["runId"].as_str().unwrap();

    // First run fails on beta while alpha succeeds in parallel; group tree survives for retry.
    let failed = s.cli(&["run"], 1);
    assert_eq!(failed["data"]["status"]["state"], "attention");
    assert!(
        git(s, &["worktree", "list"]).contains("/group-"),
        "expected temporary group worktree preserved for retry"
    );

    // Resume asks approval to retry J1/analyze/1; approve and complete.
    let paused = s.cli(&["resume", "--run", id], 3);
    let key = paused["data"]["status"]["attention"][0]["requestId"]
        .as_str()
        .unwrap();
    s.cli(&["answer", key, "--run", id, "--approve"], 0);
    let done = s.cli(&["resume", "--run", id], 0);
    let sha = done["data"]["status"]["gitResult"]["resultSha"]
        .as_str()
        .unwrap();

    // Verify shared group workspace, distinct artifactDirs, single group prepare.
    let trace = fs::read_to_string(home.join("trace")).unwrap();
    let rows: Vec<Vec<&str>> = trace.lines().map(|l| l.split('\t').collect()).collect();
    assert_eq!(rows.len(), 3, "{trace}");
    let shared_ws = rows[0][2];
    assert!(shared_ws.contains("/work/J1-0/group-"), "{shared_ws}");
    assert!(rows.iter().all(|r| r[2] == shared_ws), "{trace}");
    let dirs: std::collections::BTreeSet<&str> = rows.iter().map(|r| r[3]).collect();
    assert_eq!(
        dirs.len(),
        3,
        "expected distinct artifactDir per attempt: {trace}"
    );

    let prepares = fs::read_to_string(home.join("prepares")).unwrap();
    assert_eq!(
        prepares.lines().filter(|l| *l == shared_ws).count(),
        1,
        "expected exactly one prepare in shared group tree: {prepares}"
    );
    assert!(
        prepares.lines().any(|l| l.ends_with("/author")),
        "expected separate prepare in author worktree: {prepares}"
    );

    // Verify accepted report bytes and absence of dirty edits in verified commit.
    assert_eq!(
        git(s, &["show", &format!("{sha}:reports/alpha.md")]),
        "report:alpha:security:alpha base"
    );
    assert_eq!(
        git(s, &["show", &format!("{sha}:reports/beta.md")]),
        "report:beta:security:beta base"
    );
    assert_eq!(
        git(s, &["show", &format!("{sha}:modules/shared.txt")]),
        "pinned base content"
    );
    let files = git(s, &["ls-tree", "-r", "--name-only", sha]);
    for forbidden in [
        "dirty-alpha.tmp",
        "dirty-beta.tmp",
        "report.md",
        "owner_note.txt",
    ] {
        assert!(
            !files.lines().any(|f| f == forbidden),
            "forbidden file {forbidden} entered commit: {files}"
        );
    }

    // Owner checkout and HEAD are intact, and no worktree registration remains.
    assert_eq!(git(s, &["rev-parse", "HEAD"]), base);
    assert_eq!(git(s, &["branch", "--show-current"]), "main");
    assert_eq!(
        fs::read_to_string(s.root.path().join("modules/shared.txt")).unwrap(),
        "owner dirty edit\n"
    );
    assert_eq!(
        fs::read_to_string(s.root.path().join("owner_note.txt")).unwrap(),
        "owner draft\n"
    );
    assert_eq!(git(s, &["worktree", "list"]).lines().count(), 1);
    super::terminal::clean(s, id, false);
}

// Exercise real crash recovery during group worktree release, exported
// artifacts without a commit, lost ownership refusal, preserved author
// protection, and remove --abandon (both clean release and obstacle visibility).
pub(super) fn foreach_release(s: &Sandbox) {
    setup_analyze(s);
    let home = s.home.path();
    s.write(
        "bin/analyze",
        r##"#!/usr/bin/perl
use strict;
use warnings;
use JSON::PP qw(decode_json encode_json);

my $mode = shift @ARGV or die "expected mode\n";
my $request = decode_json(do { local $/; <STDIN> });
my $inputs = $request->{inputs} // {};
my $home = $ENV{HOME};

sub slurp {
    my ($path) = @_;
    open my $fh, '<:raw', $path or die "open $path: $!\n";
    local $/;
    return <$fh>;
}
sub spew {
    my ($path, $data) = @_;
    open my $fh, '>:raw', $path or die "write $path: $!\n";
    print {$fh} $data;
    close $fh or die "close $path: $!\n";
}

if ($mode eq 'discover') {
    opendir my $dh, 'modules' or die $!;
    my @modules = sort map { s/\.txt\z//r } grep { /\.txt\z/ } readdir $dh;
    closedir $dh;
    print encode_json({
        status  => 'completed',
        message => 'Found modules',
        outputs => { modules => \@modules },
    }), "\n";
} elsif ($mode eq 'analyze') {
    -f '.prepared' or die "missing .prepared\n";
    my $module = $inputs->{module};
    my $scope = $inputs->{scope};
    my $dir = $request->{artifactDir} // die "missing artifactDir\n";
    spew("dirty-$module.tmp", "dirty\n");
    spew('modules/auth.txt', "modified in group\n");
    if ($module eq 'billing' && -f "$home/fail-billing") {
        unlink "$home/fail-billing" or die $!;
        die "fail billing once\n";
    }
    my $source = slurp("modules/$module.txt");
    chomp $source;
    spew("$dir/report.md", "# $module ($scope)\n$source\n");
    if ($module eq 'search' && -f "$home/lose-owner") {
        use Cwd qw(getcwd);
        my $ws = getcwd();
        my $owned = "$ws.owned";
        spew("$home/saved-owned", slurp($owned));
        spew("$home/lost-group-ws", $ws);
        spew("preserve.txt", "keep-me");
        unlink $owned or die $!;
        unlink "$home/lose-owner" or die $!;
    }
    print encode_json({
        status  => 'completed',
        message => "Analysed $module",
        outputs => { report => 'report.md' },
    }), "\n";
} else {
    die "unknown mode $mode\n";
}
"##,
    );
    fs::set_permissions(
        s.root.path().join("bin/analyze"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    git(s, &["init", "-b", "main"]);
    git(s, &["config", "user.name", "Fixture"]);
    git(s, &["config", "user.email", "fixture@example.invalid"]);
    git(s, &["add", "."]);
    git(s, &["commit", "-m", "base"]);

    // 1. Interrupted release before and after `git worktree remove`, reopen,
    //    and verify exported artifacts survive without a commit.
    let added = s.cli(
        &["add", "--workflow", "reports", "--input", "scope=audit"],
        0,
    );
    let id1 = added["runId"].as_str().unwrap().to_owned();
    fs::write(home.join("interrupt-group-release"), "").unwrap();
    assert!(s.start(&["run"]).wait_for_exit().code().is_none());
    assert!(!home.join("interrupt-group-release").exists());
    let crashed = s.cli(&["status", "--run", &id1], 0);
    assert_eq!(crashed["data"]["live"], false);
    assert!(git(s, &["worktree", "list"]).contains("/group-"));

    fs::write(home.join("interrupt-group-after-remove"), "").unwrap();
    assert!(
        s.start(&["resume", "--run", &id1])
            .wait_for_exit()
            .code()
            .is_none()
    );
    assert!(!home.join("interrupt-group-after-remove").exists());
    let done = s.cli(&["resume", "--run", &id1], 0);
    assert_eq!(done["data"]["status"]["state"], "succeeded");
    assert!(done["data"]["status"].get("gitResult").is_none());
    assert_eq!(git(s, &["worktree", "list"]).lines().count(), 1);

    let info = s.cli(&["inspect", "J1", "--run", &id1], 0);
    let status = s.cli(&["status", "--run", &id1], 0);
    let clean = s.cli(&["clean", "--dry-run", "--run", &id1], 0);
    for row in [&status["data"], &info["data"], &clean["data"]["pending"][0]] {
        let files = row["artifacts"].as_array().unwrap();
        assert_eq!(files.len(), 3, "{files:?}");
        for (idx, file) in files.iter().enumerate() {
            assert_eq!(file["jobId"], "J1");
            assert_eq!(file["name"], "reports");
            assert_eq!(file["index"], idx);
        }
    }
    let first_path = info["data"]["artifacts"][0]["path"].as_str().unwrap();
    let first_bytes = fs::read(first_path).unwrap();
    assert!(
        String::from_utf8_lossy(&first_bytes).starts_with("# auth (audit)\n"),
        "{first_bytes:?}"
    );
    let digest = <sha2::Sha256 as sha2::Digest>::digest(&first_bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    assert_eq!(info["data"]["artifacts"][0]["sha256"], digest);
    super::terminal::clean(s, &id1, false);

    // 2. Refusal to delete temporary group tree on lost ownership, while
    //    preserving strict protection of the author worktree on unexpected edits.
    fs::write(home.join("lose-owner"), "").unwrap();
    let added = s.cli(
        &["add", "--workflow", "reports", "--input", "scope=audit"],
        0,
    );
    let id2 = added["runId"].as_str().unwrap().to_owned();
    let blocked = s.cli(&["run"], 3);
    let group_ws = fs::read_to_string(home.join("lost-group-ws")).unwrap();
    let group_path = std::path::Path::new(&group_ws);
    let owned_marker = group_path.with_extension("owned");
    let saved_owned = fs::read(home.join("saved-owned")).unwrap();
    let author_path = group_path.parent().unwrap().join("author");
    fs::write(
        author_path.join("modules/auth.txt"),
        "unexpected author edit\n",
    )
    .unwrap();

    let obstacle = &blocked["data"]["status"]["attention"][0];
    let obstacle_node = obstacle["nodeId"].as_str().unwrap();
    let obstacle_reason = obstacle["reason"].as_str().unwrap();
    assert!(
        obstacle_node.starts_with("J1/analyze/@release/")
            && obstacle_reason.contains("lost worktree ownership marker")
            && obstacle_reason.contains(&group_ws),
        "{obstacle}"
    );
    assert_eq!(
        fs::read_to_string(group_path.join("preserve.txt")).unwrap(),
        "keep-me"
    );
    assert!(git(s, &["worktree", "list"]).contains(&group_ws));

    // Restore ownership marker -> group tree releases cleanly, author tree stays protected!
    fs::write(&owned_marker, &saved_owned).unwrap();
    let done = s.cli(&["resume", "--run", &id2], 0);
    assert_eq!(done["data"]["status"]["state"], "succeeded");
    let list = git(s, &["worktree", "list"]);
    assert!(!list.contains("/group-"), "{list}");
    assert!(
        list.contains("/author"),
        "author worktree was not protected: {list}"
    );
    assert_eq!(
        fs::read_to_string(author_path.join("modules/auth.txt")).unwrap(),
        "unexpected author edit\n"
    );
    let pending = s.cli(&["clean", "--run", &id2], 3);
    let trees = pending["data"]["pending"][0]["worktrees"]
        .as_array()
        .unwrap();
    assert_eq!(trees.len(), 1, "{trees:?}");
    assert!(trees[0]["path"].as_str().unwrap().ends_with("/author"));
    assert!(
        trees[0]["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c.as_str().unwrap().contains("modules/auth.txt")),
        "{trees:?}"
    );

    // 3a. Stop, reconcile, remove --abandon -> temporary group tree releases cleanly.
    fs::write(home.join("fail-billing"), "").unwrap();
    let added = s.cli(
        &["add", "--workflow", "reports", "--input", "scope=audit"],
        0,
    );
    let id3 = added["runId"].as_str().unwrap().to_owned();
    s.cli(&["run"], 1);
    s.cli(&["stop", "--run", &id3], 0);
    assert_eq!(
        s.cli(&["status", "--run", &id3], 0)["data"]["mode"],
        "stopped"
    );
    s.cli(&["remove", "J1", "--abandon"], 0);
    assert!(
        s.cli(&["queue"], 0)["data"]["jobs"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let after_abandon = s.cli(&["resume", "--run", &id3], 3);
    assert_eq!(after_abandon["data"]["status"]["state"], "attention");
    let list = git(s, &["worktree", "list"]);
    assert!(
        !list.contains("/group-"),
        "group worktree registration leaked after remove --abandon: {list}"
    );
    s.cli(&["cancel", "--run", &id3], 0);
    let clean3 = s.cli(&["clean", "--dry-run", "--run", &id3], 0);
    let trees3 = clean3["data"]["pending"][0]["worktrees"]
        .as_array()
        .unwrap();
    assert!(
        trees3
            .iter()
            .all(|t| !t["path"].as_str().unwrap().contains("/group-")),
        "group worktree leaked into clean preview: {trees3:?}"
    );

    // 3b. Stop, reconcile, remove --abandon with obstacle (index changed) ->
    //     doubtful tree preserved, reason and path visible in CLI status and inspect.
    fs::write(home.join("fail-billing"), "").unwrap();
    let added = s.cli(
        &["add", "--workflow", "reports", "--input", "scope=audit"],
        0,
    );
    let id4 = added["runId"].as_str().unwrap().to_owned();
    s.cli(&["run"], 1);
    let member_info = s.cli(&["inspect", "J1/analyze/0", "--run", &id4], 0);
    let group_ws = member_info["data"]["nodes"]["J1/analyze/0"]["site"]["workspace"]
        .as_str()
        .unwrap()
        .to_owned();
    s.cli(&["stop", "--run", &id4], 0);
    s.cli(&["remove", "J1", "--abandon"], 0);
    git(s, &["-C", &group_ws, "add", "modules/auth.txt"]);

    let held = s.cli(&["resume", "--run", &id4], 3);
    let item = &held["data"]["status"]["attention"][0];
    let rel_node = item["nodeId"].as_str().unwrap();
    let why = item["reason"].as_str().unwrap();
    assert!(
        rel_node.starts_with("J1/analyze/@release/")
            && why.contains("unexpected worktree index changes")
            && why.contains(&group_ws),
        "{item}"
    );
    let status_text = s.start(&["status", "--run", &id4]).wait(0);
    assert!(
        status_text.contains(rel_node)
            && status_text.contains("unexpected worktree index changes")
            && status_text.contains(&group_ws),
        "{status_text}"
    );
    let inspect_text = s.start(&["inspect", rel_node, "--run", &id4]).wait(0);
    assert!(
        inspect_text.contains("unexpected worktree index changes")
            && inspect_text.contains(&group_ws),
        "{inspect_text}"
    );
    assert!(git(s, &["worktree", "list"]).contains(&group_ws));

    // Cancel while the release obstacle persists must NOT silently close as cancelled:
    // it preserves the doubtful worktree and keeps the obstacle visible in status.
    s.cli(&["cancel", "--run", &id4], 1);
    let cancel_status = s.cli(&["status", "--run", &id4], 0);
    assert_eq!(cancel_status["data"]["mode"], "abandon");
    assert_eq!(cancel_status["data"]["active"], true);
    let cancel_item = &cancel_status["data"]["attention"][0];
    assert!(
        cancel_item["nodeId"] == rel_node
            && cancel_item["reason"]
                .as_str()
                .unwrap()
                .contains("unexpected worktree index changes")
            && cancel_item["reason"].as_str().unwrap().contains(&group_ws),
        "{cancel_status}"
    );
    assert!(git(s, &["worktree", "list"]).contains(&group_ws));

    // Once the index obstacle is cleared, repeating cancel releases the tree and closes.
    git(s, &["-C", &group_ws, "reset", "--quiet", "HEAD"]);
    let cancelled = s.cli(&["cancel", "--run", &id4], 0);
    assert_eq!(cancelled["data"]["status"]["state"], "cancelled");
    assert!(!git(s, &["worktree", "list"]).contains(&group_ws));
}
