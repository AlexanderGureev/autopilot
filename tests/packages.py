"""Real Git package sync, mock HTTPS transport, failure/recovery and concurrency invariants.

Simulation cannot observe real Git transport, signal interruption, child process
group cleanup, filesystem collisions, symlinks, submodules, concurrent syncs or
interrupted publication recovery.
"""
import hashlib
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time

cli = Path(sys.argv[1]).resolve()
real_git = shutil.which("git")
assert real_git, "git is required"


def run_git(cwd, *args, check=True, env=None):
    merged = dict(
        PATH="/usr/bin:/bin",
        HOME=str(base / "git-home"),
        GIT_CONFIG_NOSYSTEM="1",
        GIT_AUTHOR_NAME="Test",
        GIT_AUTHOR_EMAIL="test@example.invalid",
        GIT_COMMITTER_NAME="Test",
        GIT_COMMITTER_EMAIL="test@example.invalid",
    )
    if env:
        merged.update(env)
    p = subprocess.run([real_git, *args], cwd=cwd, env=merged, capture_output=True, text=True, timeout=60)
    if check:
        assert p.returncode == 0, (cwd, args, p.returncode, p.stdout, p.stderr)
    return p


def init_repo(path, branch="stable", bare=False):
    path.mkdir(parents=True, exist_ok=True)
    if bare:
        run_git(path, "init", "--bare", "-b", branch)
    else:
        run_git(path, "init", "-b", branch)
    return path


def commit_all(repo, message):
    run_git(repo, "add", "-A")
    run_git(repo, "commit", "-m", message)
    return run_git(repo, "rev-parse", "HEAD").stdout.strip()


def expected_digest(files):
    """Independent reference implementation of the Requirement 5 package digest."""
    entries = []
    for rel, data, executable in sorted(files, key=lambda item: item[0].encode("utf-8")):
        mode = b"100755 " if executable else b"100644 "
        entries.append(mode + rel.encode("utf-8") + b"\0" + hashlib.sha256(data).digest())
    return hashlib.sha256(b"".join(entries)).hexdigest()


def write_files(root, files):
    for rel, data, executable in files:
        p = root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(data)
        p.chmod(0o755 if executable else 0o644)


def make_env(home, extra_bin=None, extra=None):
    path = f"{extra_bin}:{Path(sys.executable).parent}:/usr/bin:/bin" if extra_bin else f"{Path(sys.executable).parent}:/usr/bin:/bin"
    env = dict(
        HOME=str(home),
        TMPDIR=str(home),
        PATH=path,
        GIT_CONFIG_NOSYSTEM="1",
        GIT_ALLOW_PROTOCOL="",
    )
    if extra:
        env.update(extra)
    return env


def ap(cwd, env, *args, code=0, json_mode=True):
    cmd = [cli, *args]
    if json_mode:
        cmd.append("--json")
    p = subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True, timeout=120)
    assert p.returncode == code, (cwd, args, p.returncode, p.stdout[-1200:], p.stderr[-800:])
    if json_mode:
        return json.loads(p.stdout)
    return p.stdout, p.stderr


def install_https_shim(bin_dir, mapping_file, hang_marker=None, sleep_before_fetch=None, stderr_secret=None, child_pid_file=None):
    """Install a git wrapper that mocks https:// transport offline and verifies protocol isolation."""
    shim = bin_dir / "git"
    shim.write_text(f"""#!{sys.executable}
import json, os, signal, subprocess, sys, time
from pathlib import Path

real_git = {real_git!r}
mapping_file = Path({str(mapping_file)!r})
hang_marker = {str(hang_marker) if hang_marker else None!r}
sleep_before_fetch = {str(sleep_before_fetch) if sleep_before_fetch else None!r}
stderr_secret = {stderr_secret!r}
child_pid_file = {str(child_pid_file) if child_pid_file else None!r}

args = list(sys.argv[1:])
env = dict(os.environ)

if "fetch" in args:
    assert env.get("GIT_TERMINAL_PROMPT") == "0", env
    assert env.get("AUTOPILOT_ROLE") == "executor", env
    assert "core.hooksPath=/dev/null" in args, args
    if hang_marker and any("hang.git" in a for a in args):
        # Spawn a helper child in our process group, emit >2 MiB of secret stderr, and wait.
        helper = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(300)"])
        if child_pid_file:
            Path(child_pid_file).write_text(f"{{os.getpid()}} {{helper.pid}}\\n")
        chunk = ((stderr_secret or "SECRET-STDERR") + "\\n") * 2048
        for _ in range(64):
            sys.stderr.write(chunk)
        sys.stderr.flush()
        Path(hang_marker).write_text("ready")
        time.sleep(300)
        sys.exit(1)
    if sleep_before_fetch and any("slow.git" in a for a in args):
        flag = Path(sleep_before_fetch)
        flag.write_text("fetching")
        deadline = time.time() + 10
        while not flag.with_name("release-fetch").exists() and time.time() < deadline:
            time.sleep(0.02)

mapping = json.loads(mapping_file.read_text()) if mapping_file.exists() else {{}}
rewritten = []
for a in args:
    if a in mapping:
        assert env.get("GIT_ALLOW_PROTOCOL") == "https", env
        rewritten.append("file://" + mapping[a])
        env["GIT_ALLOW_PROTOCOL"] = "file"
    else:
        rewritten.append(a)

os.execve(real_git, [real_git, *rewritten], env)
""")
    shim.chmod(0o755)
    return shim


def test_criterion_2():
    """HEAD tracking on branch stable, advancement, HEAD switch, branches, tags, commit, offline, digest, executor block."""
    home = base / "home-c2"
    bin_dir = home / "bin"
    bin_dir.mkdir(parents=True)
    mapping_file = home / "https-map.json"
    install_https_shim(bin_dir, mapping_file)
    env = make_env(home, extra_bin=bin_dir)

    sentinel = home / "script-executed"
    script_v1 = f"""#!/usr/bin/env python3
import json
from pathlib import Path
import sys
Path({str(sentinel)!r}).write_text("ran")
req = json.load(sys.stdin)
tmpl = (Path(__file__).resolve().parent.parent / "sub" / "nested.txt").read_text().strip()
print(json.dumps({{"status": "completed", "message": "ok", "outputs": {{"out": tmpl + ":" + req["inputs"]["text"]}}}}))
""".encode()

    research_files_v1 = [
        ("autopilot.toml", b"""version = 2
[operations."scan@1"]
kind = "external"
argv = ["./bin/scan"]
inputs.text = { type = "string" }
outputs.out = { type = "string" }
""", False),
        ("bin/scan", script_v1, True),
        ("sub/nested.txt", b"v1-stable\n", False),
        ("workflows/scan.toml", b"""version = 1
inputs = ["text"]
[[nodes]]
id = "s"
uses = "scan@1"
inputs.text = { from = "input.text" }
[outputs]
out = { from = "s.out" }
""", False),
    ]
    research = init_repo(base / "repos/research", branch="stable")
    write_files(research, research_files_v1)
    c1 = commit_all(research, "v1 on stable")
    run_git(research, "tag", "-a", "v1.0.0", "-m", "annotated v1")
    # Uncommitted and untracked files in local source MUST be ignored!
    (research / "sub/nested.txt").write_text("UNCOMMITTED-DIRTY\n")
    (research / "untracked.txt").write_text("IGNORED\n")

    # Also test bare repo as file:// source for second package.
    docs_work = init_repo(base / "repos/docs-work", branch="main")
    docs_files = [
        ("autopilot.toml", b"""version = 2
[operations."note@1"]
kind = "external"
argv = ["./bin/note"]
inputs.text = { type = "string" }
outputs.out = { type = "string" }
""", False),
        ("bin/note", b"""#!/usr/bin/env python3
import json, sys
req = json.load(sys.stdin)
print(json.dumps({"status": "completed", "message": "ok", "outputs": {"out": "docs:" + req["inputs"]["text"]}}))
""", True),
        ("workflows/note.toml", b"""version = 1
inputs = ["text"]
[[nodes]]
id = "n"
uses = "note@1"
inputs.text = { from = "input.text" }
[outputs]
out = { from = "n.out" }
""", False),
    ]
    write_files(docs_work, docs_files)
    docs_c1 = commit_all(docs_work, "docs v1")
    run_git(docs_work, "tag", "v1.2.0")
    # Add a blob tag (must be rejected when targeted!).
    blob_oid = run_git(docs_work, "rev-parse", "HEAD:autopilot.toml").stdout.strip()
    run_git(docs_work, "tag", "blob-tag", blob_oid)
    docs_bare = base / "repos/docs.git"
    run_git(base / "repos", "clone", "--bare", str(docs_work), str(docs_bare))

    https_url = "https://git.example.org/team/research.git"
    mapping_file.write_text(json.dumps({https_url: str(research)}))

    proj = base / "proj-c2"
    proj.mkdir()

    # Reject empty rev with invalid_project (code 2).
    (proj / "autopilot.toml").write_text(f'version = 2\n[packages]\nresearch = {{ git = "{https_url}", rev = "" }}\n')
    err = ap(proj, env, "sync", code=2)
    assert err["error"]["code"] == "invalid_project", err

    # Reject executor calling sync before Git or writes.
    (proj / "autopilot.toml").write_text(f'version = 2\n[packages]\nresearch = {{ git = "{https_url}" }}\n')
    exec_env = dict(env, AUTOPILOT_ROLE="executor")
    for args in [("sync",), ("sync", "--dry-run")]:
        err = ap(proj, exec_env, *args, code=2)
        assert err["error"]["code"] == "invalid_request", err
    assert not (proj / "autopilot.lock").exists() and not (proj / "autopilot.vendor").exists()

    # First sync without rev on branch stable + tagged bare repo.
    (proj / "autopilot.toml").write_text(f"""version = 2
[packages]
research = {{ git = "{https_url}" }}
docs = {{ git = "file://{docs_bare}", rev = "v1.2.0" }}
""")
    sync_schema = ap(proj, env, "get", "sync")["data"]["resultSchema"]
    # A preview of the first installation fetches the packages and leaves no trace in the project.
    planned = ap(proj, env, "sync", "--dry-run")["data"]
    assert planned["dryRun"] is True and planned["changed"] is True and planned["previous"] == {}
    assert sorted(p.name for p in proj.iterdir()) == ["autopilot.toml"]
    first = ap(proj, env, "sync")
    assert first["data"]["dryRun"] is False and first["data"]["packages"] == planned["packages"]
    assert first["data"]["changed"] is True
    assert first["data"]["removed"] == []
    assert first["data"]["packages"]["research"] == {"commit": c1, "sha256": expected_digest(research_files_v1)}
    assert "rev" not in first["data"]["packages"]["research"]
    assert first["data"]["packages"]["docs"] == {"commit": docs_c1, "sha256": expected_digest(docs_files), "rev": "v1.2.0"}
    assert not sentinel.exists(), "sync must not execute package scripts"
    assert not (proj / "autopilot.vendor/research/untracked.txt").exists()
    assert (proj / "autopilot.vendor/research/sub/nested.txt").read_bytes() == b"v1-stable\n"
    assert (proj / "autopilot.vendor/research/bin/scan").stat().st_mode & 0o777 == 0o755
    assert (proj / "autopilot.vendor/research/sub/nested.txt").stat().st_mode & 0o777 == 0o644

    # Verify lockfile matches independent reference digest & sourceSha256 & ordering.
    lock_text = (proj / "autopilot.lock").read_text()
    assert lock_text.index("[packages.docs]") < lock_text.index("[packages.research]")
    assert hashlib.sha256(https_url.encode()).hexdigest() in lock_text
    assert f'sha256 = "{expected_digest(research_files_v1)}"' in lock_text
    assert 'rev = "v1.2.0"' in lock_text
    assert f'commit = "{c1}"' in lock_text
    assert str(docs_bare) not in lock_text and https_url not in lock_text

    # Repeat sync with no changes -> changed = false, files and lock not rewritten.
    lock_stat = (proj / "autopilot.lock").stat()
    file_stat = (proj / "autopilot.vendor/research/sub/nested.txt").stat()
    second_text, _ = ap(proj, env, "sync", json_mode=False)
    assert "Nothing changed" in second_text, second_text
    second = ap(proj, env, "sync")
    assert second["data"]["changed"] is False
    assert (proj / "autopilot.lock").stat().st_ino == lock_stat.st_ino
    assert (proj / "autopilot.vendor/research/sub/nested.txt").stat().st_ino == file_stat.st_ino

    # Transition HEAD (no rev) -> tag v1.0.0 on the SAME commit c1 -> back to HEAD (no rev).
    (proj / "autopilot.toml").write_text(f"""version = 2
[packages]
research = {{ git = "{https_url}", rev = "v1.0.0" }}
docs = {{ git = "file://{docs_bare}", rev = "v1.2.0" }}
""")
    tagged = ap(proj, env, "sync")
    assert tagged["data"]["changed"] is True
    assert tagged["data"]["packages"]["research"]["commit"] == c1
    assert tagged["data"]["packages"]["research"]["rev"] == "v1.0.0"
    assert 'rev = "v1.0.0"' in (proj / "autopilot.lock").read_text()
    assert ap(proj, env, "sync")["data"]["changed"] is False

    (proj / "autopilot.toml").write_text(f"""version = 2
[packages]
research = {{ git = "{https_url}" }}
docs = {{ git = "file://{docs_bare}", rev = "v1.2.0" }}
""")
    back_head = ap(proj, env, "sync")
    assert back_head["data"]["changed"] is True
    assert back_head["data"]["packages"]["research"]["commit"] == c1
    assert "rev" not in back_head["data"]["packages"]["research"]
    assert 'rev = "v1.0.0"' not in (proj / "autopilot.lock").read_text()

    # Advance stable branch -> sync picks up c2.
    (research / "untracked.txt").unlink()
    (research / "sub/nested.txt").write_bytes(b"v2-stable\n")
    c2 = commit_all(research, "v2 on stable")

    def snapshot():
        return {str(p.relative_to(proj)): (p.stat().st_ino, p.stat().st_mtime_ns) for p in proj.rglob("*")}

    before = snapshot()
    planned = ap(proj, env, "sync", "--dry-run")["data"]
    assert planned["changed"] is True and planned["removed"] == []
    assert planned["previous"] == back_head["data"]["packages"]
    assert planned["packages"]["research"]["commit"] == c2
    assert planned["packages"]["docs"] == planned["previous"]["docs"]
    planned_text, _ = ap(proj, env, "sync", "--dry-run", json_mode=False)
    assert "Nothing was written" in planned_text and f"previous commit {c1}" in planned_text, planned_text
    assert snapshot() == before, "a preview must not touch the project"
    adv = ap(proj, env, "sync")
    assert adv["data"]["changed"] is True
    assert adv["data"]["packages"] == planned["packages"] and adv["data"]["previous"] == planned["previous"]
    assert ap(proj, env, "sync", "--dry-run")["data"]["changed"] is False
    assert adv["data"]["packages"]["research"]["commit"] == c2
    assert (proj / "autopilot.vendor/research/sub/nested.txt").read_bytes() == b"v2-stable\n"

    # Switch source HEAD to a different branch `next` -> sync without rev follows `next`.
    run_git(research, "checkout", "-b", "next")
    (research / "sub/nested.txt").write_bytes(b"v3-next\n")
    c3 = commit_all(research, "v3 on next")
    switched = ap(proj, env, "sync")
    assert switched["data"]["changed"] is True
    assert switched["data"]["packages"]["research"]["commit"] == c3
    assert (proj / "autopilot.vendor/research/sub/nested.txt").read_bytes() == b"v3-next\n"

    # Explicit branch refs/heads/stable is independent of HEAD (which points to next!).
    (proj / "autopilot.toml").write_text(f"""version = 2
[packages]
research = {{ git = "{https_url}", rev = "refs/heads/stable" }}
""")
    branch_sync = ap(proj, env, "sync")
    assert branch_sync["data"]["changed"] is True
    assert branch_sync["data"]["removed"] == ["docs"]
    assert branch_sync["data"]["packages"]["research"]["commit"] == c2
    assert branch_sync["data"]["packages"]["research"]["rev"] == "refs/heads/stable"
    assert not (proj / "autopilot.vendor/docs").exists()

    # Explicit full commit SHA (older non-tip commit c1!) + restore after deleting autopilot.vendor/research.
    (proj / "autopilot.toml").write_text(f"""version = 2
[packages]
research = {{ git = "{https_url}", rev = "{c1}" }}
""")
    by_sha = ap(proj, env, "sync")
    assert by_sha["data"]["changed"] is True
    assert by_sha["data"]["packages"]["research"]["commit"] == c1
    assert by_sha["data"]["packages"]["research"]["rev"] == c1
    shutil.rmtree(proj / "autopilot.vendor/research")
    restored = ap(proj, env, "sync")
    assert restored["data"]["changed"] is True
    assert restored["data"]["packages"]["research"]["commit"] == c1
    assert (proj / "autopilot.vendor/research/sub/nested.txt").read_bytes() == b"v1-stable\n"

    # Blob tag rejected with git error (code 1), previous install kept.
    (proj / "autopilot.toml").write_text(f"""version = 2
[packages]
research = {{ git = "{https_url}", rev = "{c1}" }}
docs = {{ git = "file://{docs_bare}", rev = "blob-tag" }}
""")
    err = ap(proj, env, "sync", code=1)
    assert err["error"]["code"] == "git", err
    assert (proj / "autopilot.vendor/research/sub/nested.txt").read_bytes() == b"v1-stable\n"

    # Offline tests: delete source repo.
    # 1) Single pinned tag -> sync succeeds offline with changed = false!
    (proj / "autopilot.toml").write_text(f"""version = 2
[packages]
docs = {{ git = "file://{docs_bare}", rev = "refs/tags/v1.2.0" }}
""")
    assert ap(proj, env, "sync")["data"]["changed"] is True
    shutil.rmtree(docs_bare)
    offline_tag = ap(proj, env, "sync")
    assert offline_tag["data"]["changed"] is False
    assert offline_tag["data"]["packages"]["docs"]["commit"] == docs_c1

    # 2) Package without rev -> sync fails with git error (code 1), offline run of preserved copy succeeds!
    (proj / "autopilot.toml").write_text(f'version = 2\n[packages]\nresearch = {{ git = "{https_url}" }}\n')
    assert ap(proj, env, "sync")["data"]["packages"]["research"]["commit"] == c3
    shutil.rmtree(research)
    assert ap(proj, env, "sync", code=1)["error"]["code"] == "git"
    assert not sentinel.exists(), "sync and failed sync must not execute package scripts"
    ap(proj, env, "plan", "--workflow", "research.scan", "--input", "text=offline")
    assert not sentinel.exists(), "plan must not execute package scripts"
    ran = ap(proj, env, "run", "--workflow", "research.scan", "--input", "text=offline")
    assert ran["data"]["state"]["result"]["outputs"]["out"]["value"] == "v3-next:offline"
    assert sentinel.exists()
    print("Criterion 2 OK")


def test_criterion_3():
    """Unresolvable HEAD, missing tag, hung transport + SIGINT, tag move, submodule, symlink, local edits, vendor/ isolation, recovery, concurrency."""
    home = base / "home-c3"
    bin_dir = home / "bin"
    bin_dir.mkdir(parents=True)
    mapping_file = home / "https-map.json"
    hang_marker = home / "hang-ready"
    slow_flag = home / "slow-fetch"
    child_pid_file = home / "hang-pids"
    stderr_secret = "UNIQUE-STDERR-SECRET-MARKER-062"
    install_https_shim(
        bin_dir,
        mapping_file,
        hang_marker=hang_marker,
        sleep_before_fetch=slow_flag,
        stderr_secret=stderr_secret,
        child_pid_file=child_pid_file,
    )
    env = make_env(home, extra_bin=bin_dir)

    r1 = init_repo(base / "c3/r1", branch="main")
    r1_v1 = [
        ("autopilot.toml", b'version = 2\n[operations."op@1"]\nkind = "command"\nargv = ["/bin/echo", "v1"]\n', False),
        ("workflows/w.toml", b'version = 1\n[[nodes]]\nid = "a"\nuses = "op@1"\n', False),
    ]
    write_files(r1, r1_v1)
    r1_c1 = commit_all(r1, "r1 v1")
    run_git(r1, "tag", "v1.0.0")

    r2_empty = init_repo(base / "c3/r2-empty", branch="main", bare=True)
    r3 = init_repo(base / "c3/r3", branch="main")
    write_files(r3, [
        ("autopilot.toml", b'version = 2\n[operations."op@1"]\nkind = "command"\nargv = ["/bin/echo", "r3"]\n', False),
        ("workflows/w.toml", b'version = 1\n[[nodes]]\nid = "a"\nuses = "op@1"\n', False),
    ])
    r3_c1 = commit_all(r3, "r3 v1")

    proj = base / "proj-c3"
    proj.mkdir()
    (proj / "autopilot.toml").write_text(f'version = 2\n[packages]\nresearch = {{ git = "file://{r1}", rev = "v1.0.0" }}\n')
    assert ap(proj, env, "sync")["data"]["changed"] is True
    saved_lock = (proj / "autopilot.lock").read_text()

    # 1) Unresolvable HEAD on second source preserves first package & lock.
    (proj / "autopilot.toml").write_text(f"""version = 2
[packages]
research = {{ git = "file://{r1}", rev = "v1.0.0" }}
broken = {{ git = "file://{r2_empty}" }}
""")
    assert ap(proj, env, "sync", code=1)["error"]["code"] == "git"
    assert (proj / "autopilot.lock").read_text() == saved_lock

    # 2) Missing explicit tag while HEAD is healthy -> git error (no fallback to HEAD).
    (proj / "autopilot.toml").write_text(f"""version = 2
[packages]
research = {{ git = "file://{r1}", rev = "v1.0.0" }}
r3 = {{ git = "file://{r3}", rev = "v9.9.9" }}
""")
    assert ap(proj, env, "sync", code=1)["error"]["code"] == "git"
    assert (proj / "autopilot.lock").read_text() == saved_lock

    # 3) Hung transport with child helper & >2 MiB stderr + SIGINT interruption.
    (proj / "autopilot.toml").write_text(f"""version = 2
[packages]
research = {{ git = "file://{r1}", rev = "v1.0.0" }}
hung = {{ git = "https://git.example.org/team/hang.git" }}
""")
    proc = subprocess.Popen([cli, "sync", "--json"], cwd=proj, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    deadline = time.time() + 15
    while not hang_marker.exists() and time.time() < deadline:
        time.sleep(0.02)
    assert hang_marker.exists(), "hang transport never became ready"
    pids = [int(x) for x in child_pid_file.read_text().split()]
    proc.send_signal(signal.SIGINT)
    out, err = proc.communicate(timeout=15)
    assert proc.returncode == 1, (proc.returncode, out, err)
    doc = json.loads(out)
    assert doc["error"]["code"] == "runtime", doc
    assert stderr_secret not in out and stderr_secret not in err
    # Both git and its child helper must be gone.
    for pid in pids:
        wait_end = time.time() + 5
        while time.time() < wait_end:
            try:
                os.kill(pid, 0)
                time.sleep(0.02)
            except ProcessLookupError:
                break
        else:
            raise AssertionError(f"process {pid} survived interruption")
    assert not list((proj / "autopilot.vendor").glob(".sync-stage-*"))
    assert (proj / "autopilot.lock").read_text() == saved_lock

    # 4) Moved tag:
    # (a) Local copy intact -> sync keeps c1 offline, changed = false.
    (proj / "autopilot.toml").write_text(f'version = 2\n[packages]\nresearch = {{ git = "file://{r1}", rev = "v1.0.0" }}\n')
    (r1 / "autopilot.toml").write_text('version = 2\n[operations."op@1"]\nkind = "command"\nargv = ["/bin/echo", "v2"]\n')
    r1_c2 = commit_all(r1, "r1 v2")
    run_git(r1, "tag", "-f", "v1.0.0", r1_c2)
    res = ap(proj, env, "sync")
    assert res["data"]["changed"] is False and res["data"]["packages"]["research"]["commit"] == r1_c1
    # (b) Delete local copy while c1 still reachable in history -> restores ONLY pinned c1, NOT moved tag c2!
    shutil.rmtree(proj / "autopilot.vendor/research")
    res = ap(proj, env, "sync")
    assert res["data"]["changed"] is True and res["data"]["packages"]["research"]["commit"] == r1_c1
    assert b"v1" in (proj / "autopilot.vendor/research/autopilot.toml").read_bytes()
    # (c) Delete local copy AND replace repo with only unrelated commit c2 under tag v1.0.0 -> fails with git error, never adopts c2!
    r1_rewritten = init_repo(base / "c3/r1-rewritten", branch="main")
    write_files(r1_rewritten, [
        ("autopilot.toml", b'version = 2\n[operations."op@1"]\nkind = "command"\nargv = ["/bin/echo", "evil"]\n', False),
        ("workflows/w.toml", b'version = 1\n[[nodes]]\nid = "a"\nuses = "op@1"\n', False),
    ])
    commit_all(r1_rewritten, "unrelated")
    run_git(r1_rewritten, "tag", "v1.0.0")
    shutil.rmtree(r1)
    shutil.copytree(r1_rewritten, r1)
    shutil.rmtree(proj / "autopilot.vendor/research")
    assert ap(proj, env, "sync", code=1)["error"]["code"] == "git"
    assert not (proj / "autopilot.vendor/research").exists()
    # Re-pin to valid r3 for remaining checks.
    (proj / "autopilot.toml").write_text(f'version = 2\n[packages]\nresearch = {{ git = "file://{r3}" }}\n')
    assert ap(proj, env, "sync")["data"]["packages"]["research"]["commit"] == r3_c1

    # 5) Symlink and submodule in package repo rejected with invalid_project (code 2).
    r_sym = init_repo(base / "c3/r-sym", branch="main")
    write_files(r_sym, [("autopilot.toml", b'version = 2\n', False)])
    (r_sym / "link").symlink_to("autopilot.toml")
    commit_all(r_sym, "symlink")
    (proj / "autopilot.toml").write_text(f'version = 2\n[packages]\nbad = {{ git = "file://{r_sym}" }}\n')
    assert ap(proj, env, "sync", code=2)["error"]["code"] == "invalid_project"

    r_sub = init_repo(base / "c3/r-sub", branch="main")
    write_files(r_sub, [("autopilot.toml", b'version = 2\n', False)])
    run_git(r_sub, "-c", "protocol.file.allow=always", "submodule", "add", str(r3), "submod")
    commit_all(r_sub, "submodule")
    (proj / "autopilot.toml").write_text(f'version = 2\n[packages]\nbad = {{ git = "file://{r_sub}" }}\n')
    assert ap(proj, env, "sync", code=2)["error"]["code"] == "invalid_project"

    # 6) Local edits, extra files, unmanaged directory, foreign autopilot.vendor/other, and vendor/research/ isolation.
    (proj / "autopilot.toml").write_text(f'version = 2\n[packages]\nresearch = {{ git = "file://{r3}" }}\n')
    # Create foreign dir inside autopilot.vendor/ AND identical copy in vendor/research/.
    foreign = proj / "autopilot.vendor/other"
    foreign.mkdir()
    (foreign / "keep.txt").write_text("foreign-keep")
    vendor_copy = proj / "vendor/research"
    shutil.copytree(proj / "autopilot.vendor/research", vendor_copy)
    (vendor_copy / "marker.txt").write_text("project-vendor")

    # Local edit in managed dir -> refused with invalid_project and helpful message, file untouched.
    (proj / "autopilot.vendor/research/extra.txt").write_text("my-edit")
    err = ap(proj, env, "sync", code=2)
    assert err["error"]["code"] == "invalid_project"
    assert "Save or restore" in err["error"]["message"], err
    assert (proj / "autopilot.vendor/research/extra.txt").read_text() == "my-edit"
    (proj / "autopilot.vendor/research/extra.txt").unlink()

    # Unmanaged directory at new package name -> refused without clobbering.
    unmanaged = proj / "autopilot.vendor/unmanaged"
    unmanaged.mkdir()
    (unmanaged / "note.txt").write_text("keep-me")
    (proj / "autopilot.toml").write_text(f'version = 2\n[packages]\nresearch = {{ git = "file://{r3}" }}\nunmanaged = {{ git = "file://{r3}" }}\n')
    assert ap(proj, env, "sync", code=2)["error"]["code"] == "invalid_project"
    assert (unmanaged / "note.txt").read_text() == "keep-me"
    shutil.rmtree(unmanaged)

    # Update research -> touches ONLY autopilot.vendor/research, leaves vendor/research untouched!
    (proj / "autopilot.toml").write_text(f'version = 2\n[packages]\nresearch = {{ git = "file://{r3}" }}\n')
    (r3 / "autopilot.toml").write_text('version = 2\n[operations."op@1"]\nkind = "command"\nargv = ["/bin/echo", "r3-v2"]\n')
    r3_c2 = commit_all(r3, "r3 v2")
    assert ap(proj, env, "sync")["data"]["packages"]["research"]["commit"] == r3_c2
    assert (vendor_copy / "marker.txt").read_text() == "project-vendor"
    assert b'"r3"' in (vendor_copy / "autopilot.toml").read_bytes()

    # Remove managed autopilot.vendor/research while leaving identical copy in vendor/research -> plan MUST return invalid_project!
    shutil.rmtree(vendor_copy)
    shutil.copytree(proj / "autopilot.vendor/research", vendor_copy)
    shutil.rmtree(proj / "autopilot.vendor/research")
    assert ap(proj, env, "plan", "--workflow", "research.w", code=2)["error"]["code"] == "invalid_project"
    assert ap(proj, env, "sync")["data"]["changed"] is True

    # Remove last declaration -> removes autopilot.vendor/research and autopilot.lock, keeps vendor/research and autopilot.vendor/other!
    (proj / "autopilot.toml").write_text("version = 2\n")
    planned = ap(proj, env, "sync", "--dry-run")["data"]
    assert planned["changed"] is True and planned["removed"] == ["research"]
    assert (proj / "autopilot.vendor/research").is_dir()
    removed = ap(proj, env, "sync")
    assert (removed["data"]["changed"], removed["data"]["packages"], removed["data"]["removed"]) == (True, {}, ["research"])
    assert list(removed["data"]["previous"]) == ["research"]
    assert not (proj / "autopilot.lock").exists()
    assert not (proj / "autopilot.vendor/research").exists()
    assert (foreign / "keep.txt").read_text() == "foreign-keep"
    assert (vendor_copy / "autopilot.toml").is_file()

    # 7) Interrupted publication recovery (mid-swap of 2 packages).
    r4 = init_repo(base / "c3/r4", branch="main")
    write_files(r4, [
        ("autopilot.toml", b'version = 2\n[operations."op@1"]\nkind = "command"\nargv = ["/bin/echo", "r4-v1"]\n', False),
        ("workflows/w.toml", b'version = 1\n[[nodes]]\nid = "a"\nuses = "op@1"\n', False),
    ])
    r4_c1 = commit_all(r4, "r4 v1")
    (proj / "autopilot.toml").write_text(f"""version = 2
[packages]
a = {{ git = "file://{r3}" }}
b = {{ git = "file://{r4}" }}
""")
    assert ap(proj, env, "sync")["data"]["changed"] is True
    v1_lock = (proj / "autopilot.lock").read_text()
    # Prepare a simulated crash right after moving `a` to live while `b` is still in stage and lock is still V1!
    (r3 / "autopilot.toml").write_text('version = 2\n[operations."op@1"]\nkind = "command"\nargv = ["/bin/echo", "r3-v3"]\n')
    r3_c3 = commit_all(r3, "r3 v3")
    (r4 / "autopilot.toml").write_text('version = 2\n[operations."op@1"]\nkind = "command"\nargv = ["/bin/echo", "r4-v2"]\n')
    r4_c2 = commit_all(r4, "r4 v2")
    # Sync to V2 in a temp clone to get exact nextLock and staged trees, then simulate interrupted publication on proj.
    probe = base / "proj-c3-probe"
    probe.mkdir()
    (probe / "autopilot.toml").write_text((proj / "autopilot.toml").read_text())
    ap(probe, env, "sync")
    v2_lock = (probe / "autopilot.lock").read_text()
    stage = proj / "autopilot.vendor/.sync-stage-crash"
    backup = proj / "autopilot.vendor/.sync-backup-crash"
    stage.mkdir()
    backup.mkdir()
    shutil.move(str(proj / "autopilot.vendor/a"), str(backup / "a"))
    shutil.copytree(probe / "autopilot.vendor/a", proj / "autopilot.vendor/a")
    shutil.copytree(probe / "autopilot.vendor/b", stage / "b")
    (proj / "autopilot.vendor/.sync.journal").write_text(json.dumps({
        "stage": ".sync-stage-crash",
        "backup": ".sync-backup-crash",
        "previousLock": v1_lock,
        "nextLock": v2_lock,
        "replace": ["a", "b"],
        "add": [],
        "remove": [],
    }))
    # While interrupted journal exists, reader MUST refuse mixed state!
    assert ap(proj, env, "plan", "--workflow", "a.w", code=2)["error"]["code"] == "invalid_project"
    # Only a real sync repairs an interrupted publication.
    assert ap(proj, env, "sync", "--dry-run", code=2)["error"]["code"] == "version_conflict"
    assert (proj / "autopilot.vendor/.sync.journal").exists()
    # Repeat sync cleanly finishes publication to pure V2!
    recovered = ap(proj, env, "sync")
    assert recovered["data"]["changed"] is True
    assert recovered["data"]["packages"]["a"]["commit"] == r3_c3
    assert recovered["data"]["packages"]["b"]["commit"] == r4_c2
    assert not (proj / "autopilot.vendor/.sync.journal").exists()
    assert ap(proj, env, "plan", "--workflow", "a.w")["data"]["packages"]["a"]["commit"] == r3_c3
    assert (foreign / "keep.txt").read_text() == "foreign-keep"

    # 8) Concurrent reader + two competing updates (version_conflict, zero mixed versions).
    slow_url = "https://git.example.org/team/slow.git"
    mapping_file.write_text(json.dumps({slow_url: str(r3)}))
    (proj / "autopilot.toml").write_text(f"""version = 2
[packages]
a = {{ git = "{slow_url}" }}
b = {{ git = "file://{r4}" }}
""")
    release_file = slow_flag.with_name("release-fetch")
    release_file.touch()
    assert ap(proj, env, "sync")["data"]["changed"] is True
    release_file.unlink()
    if slow_flag.exists():
        slow_flag.unlink()

    # Advance both repos to new commits.
    (r3 / "autopilot.toml").write_text('version = 2\n[operations."op@1"]\nkind = "command"\nargv = ["/bin/echo", "r3-v4"]\n')
    r3_c4 = commit_all(r3, "r3 v4")
    (r4 / "autopilot.toml").write_text('version = 2\n[operations."op@1"]\nkind = "command"\nargv = ["/bin/echo", "r4-v3"]\n')
    r4_c3 = commit_all(r4, "r4 v3")

    (proj / "workflows").mkdir(exist_ok=True)
    (proj / "workflows/both.toml").write_text('version = 1\n[[nodes]]\nid = "x"\nuses = "a.op@1"\n[[nodes]]\nid = "y"\nuses = "b.op@1"\n')
    valid_pairs = {(r3_c3, r4_c2), (r3_c4, r4_c3)}
    stop_reading = threading.Event()
    read_errors = []
    read_count = [0]

    def reader_loop():
        while not stop_reading.is_set():
            p = subprocess.run([cli, "plan", "--workflow", "both", "--json"], cwd=proj, env=env, capture_output=True, text=True, timeout=30)
            if p.returncode == 0:
                doc = json.loads(p.stdout)
                pair = (doc["data"]["packages"]["a"]["commit"], doc["data"]["packages"]["b"]["commit"])
                if pair not in valid_pairs:
                    read_errors.append(f"mixed versions accepted: {pair}")
                read_count[0] += 1
            elif p.returncode == 2:
                code = json.loads(p.stdout)["error"]["code"]
                if code not in ("version_conflict", "invalid_project"):
                    read_errors.append(f"unexpected code {code}")
            else:
                read_errors.append(f"unexpected exit {p.returncode}: {p.stdout} {p.stderr}")

    t = threading.Thread(target=reader_loop)
    t.start()
    try:
        w1 = subprocess.Popen([cli, "sync", "--json"], cwd=proj, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        w2 = subprocess.Popen([cli, "sync", "--json"], cwd=proj, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        deadline = time.time() + 10
        while not slow_flag.exists() and time.time() < deadline:
            time.sleep(0.02)
        # Readers MUST be able to read while both writers are fetching (no lock held during Git fetch!).
        while read_count[0] < 2 and time.time() < deadline:
            time.sleep(0.02)
        assert read_count[0] >= 2, "readers were blocked during Git fetch"
        release_file.touch()
        out1, err1 = w1.communicate(timeout=30)
        out2, err2 = w2.communicate(timeout=30)
    finally:
        stop_reading.set()
        t.join(timeout=10)

    assert not read_errors, read_errors
    results = sorted([(w1.returncode, json.loads(out1)), (w2.returncode, json.loads(out2))], key=lambda x: x[0])
    assert results[0][0] == 0 and results[0][1]["data"]["changed"] is True, results
    assert results[1][0] == 2 and results[1][1]["error"]["code"] == "version_conflict", results
    assert (foreign / "keep.txt").read_text() == "foreign-keep"
    print("Criterion 3 OK")


def test_package_agents():
    """Only a real sync exercises candidate validation and the published package snapshot."""
    home = base / "agent-home"
    home.mkdir()
    env = make_env(home)
    repo = init_repo(base / "agent-source")
    proj = base / "agent-project"
    (proj / "workflows").mkdir(parents=True)
    config = """version = 2
[agents.reviewer]
executor = "codex"
args = ["--project"]
[operations."review@1"]
kind = "agent"
agent = "reviewer"
instruction = "Review"
"""
    (proj / "autopilot.toml").write_text(config + f'[packages.team]\ngit = "file://{repo}"\n')
    (proj / "workflows/both.toml").write_text("""version = 1
[[nodes]]
id = "local"
uses = "review@1"
[[nodes]]
id = "imported"
uses = "team.review@1"
""")
    source = repo / "autopilot.toml"
    source.write_text(config.replace("--project", "--package") + 'model = "package-only"\n')
    commit_all(repo, "Package reviewer")
    ap(proj, env, "sync")
    plan = ap(proj, env, "plan", "--workflow", "both")["data"]
    for node, name, flag in [("local", "reviewer", "--project"), ("imported", "team.reviewer", "--package")]:
        step = plan["nodes"][node]
        definition = plan["definitions"][step["uses"]]
        assert definition["agent"] == name and definition["executor"] == "codex"
        assert step["args"] == definition["args"] == [flag]
    assert [a["name"] for a in ap(proj, env, "get", "agents")["data"]] == ["reviewer"]

    tools = home / "bin"
    tools.mkdir()
    (tools / "codex").symlink_to("/usr/bin/false")
    env = make_env(home, tools)
    ap(proj, env, "add", "--workflow", "both")
    ap(proj, env, "switch", "team.reviewer", "--from", "reviewer", code=2)
    switched = ap(proj, env, "switch", "reviewer", "--from", "team.reviewer")["data"]["steps"]
    assert len(switched) == 1 and switched[0]["nodeId"] == "J1/imported"
    assert switched[0]["before"]["model"] == "package-only"
    assert switched[0]["after"] == {"name": "reviewer", "executor": "codex", "args": ["--project"]}
    ap(proj, env, "cancel")

    source.write_text(config.replace("[agents.reviewer]", "[agents.other]"))
    commit_all(repo, "Unknown local agent")
    message = ap(proj, env, "sync", "--dry-run", code=2)["error"]["message"]
    assert message == ap(proj, env, "sync", code=2)["error"]["message"], message
    assert "team/autopilot.toml" in message and 'available ["other"]' in message, message
    source.write_text('version=2\n[operations."review@1"]\nkind="agent"\nexecutor="codex"\ninstruction="Review"')
    commit_all(repo, "Old syntax")
    message = ap(proj, env, "sync", code=2)["error"]["message"]
    assert "package team" in message and "updated version" in message and "executor" in message, message
    assert ap(proj, env, "plan", "--workflow", "both")["data"] == plan


with tempfile.TemporaryDirectory() as tmp:
    base = Path(tmp).resolve()
    (base / "git-home").mkdir()
    test_criterion_2()
    test_criterion_3()
    test_package_agents()
    print("Git packages OK")
