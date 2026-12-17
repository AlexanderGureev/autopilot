"""Process, TTY and SQLite invariants that the virtual runtime cannot observe."""
import fcntl
import hashlib
import json
import os
from pathlib import Path
import platform
import pty
import runpy
import select
import shutil
import sqlite3
import struct
import subprocess
import sys
import tarfile
import tempfile
import termios
import time

helpers = runpy.run_path(str(Path(__file__).with_name("update.py")))
ROOT, Releases, wait, check = (helpers[key] for key in ("ROOT", "Releases", "wait", "check"))


def variant(root, cli, version):
    # Only in this copy, make the serialized history incompatible in BOTH
    # directions and leave a trace from the actual private child launcher.
    source = root / "fixture"
    source.mkdir()
    shutil.copytree(ROOT / "src", source / "src")
    for path in ("examples", "scenarios", "tools"):
        (source / path).symlink_to(ROOT / path)
    for path in ("Cargo.toml", "Cargo.lock"):
        data = (ROOT / path).read_text()
        pos = data.index('version = "', data.index('name = "autopilot"'))
        data = data[:pos] + f'version = "{version}"' + data[data.index("\n", pos):]
        if path == "Cargo.toml":
            data = data.replace('[[bin]]\nname = "autopilot"', '[[bin]]\nname = "ap-fixture"')
        (source / path).write_text(data)
    model = source / "src/core/model.rs"
    text = model.read_text()
    for name in ("Begin", "Revise"):
        text = text.replace(f"    {name} {{", f'    #[serde(rename="other{name}")]\n    {name} {{')
    model.write_text(text)
    launcher = source / "src/process.rs"
    body = launcher.read_text()
    start = body.index("        let mut go =", body.index("pub(crate) fn launch("))
    launcher.write_text(body[:start] + """
        let trace = PathBuf::from(std::env::var_os("HOME").unwrap()).join("launcher");
        writeln!(File::options().append(true).create(true).open(trace)?, "{}", env!("CARGO_PKG_VERSION"))?;
""" + body[start:])
    subprocess.run([os.environ["CARGO"], "build", "--offline", "--locked", "--bin", "ap-fixture",
                    "--target-dir", cli.parent.parent], cwd=source, check=True)
    return cli.with_name("ap-fixture")


def git(project, *args):
    subprocess.run(["/usr/bin/git", "-c", "user.name=fixture", "-c", "user.email=local@example.org",
                    *args], env=site.env, cwd=project, check=True, stdout=subprocess.PIPE)


def project(name, queue=False):
    path = root / name
    shutil.copytree(ROOT / "examples/checks", path)
    with (path / "autopilot.toml").open("a") as out:
        out.write("""
[operations."ask@1"]
kind="external"
argv=["/bin/sh","ask"]
[operations."block@1"]
kind="command"
argv=["/bin/sh","block"]
""")
    (path / "ask").write_text("""
read -r line || :
case "$line" in
    *'"answer":"continue"'*) echo done >> "$HOME/effects"; echo '{"status":"completed","message":"ok"}' ;;
    *) echo ask >> "$HOME/effects"; echo '{"status":"blocked","message":"continue?"}' ;;
esac
""")
    (path / "block").write_text("""
echo first >> "$HOME/effects"
while [ ! -f "$HOME/go" ]; do sleep .02; done
""")
    for name in ("ask", "second", "block"):
        step = 'ask' if name != 'block' else name
        (path / f"workflows/{name}.toml").write_text(f'version=1\n[[nodes]]\nid="one"\nuses="{step}@1"\n')
    (path / "workflows/block.toml").open("a").write('\n[[nodes]]\nid="two"\nuses="project.test@1"\nafter=["one"]\n')
    if queue:
        git(path, "init", "-q", "-b", "main")
        git(path, "add", ".")
        git(path, "commit", "-qm", "fixture")
    return path


def start(path, *args, cli=None, env=None):
    return subprocess.Popen([cli or site.ap, *args, "--json"], cwd=path, env=env or site.env,
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)


def run(path, *args, code=0, data=None, **kwargs):
    doc, _ = check(start(path, *args, **kwargs), code, data)
    assert doc["command"] == args[0]
    return doc


def switch(to):
    previous = site.version()
    channel = site.channel(to)
    return site.updated(site.update(channel), previous, to, previous != to)


def free(run_id):
    with (site.state / f"{run_id}.access").open("rb") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return False
        return True


def watch(path, run_id, version):
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 110, 0, 0))
    process = subprocess.Popen([site.ap, "watch", "--run", run_id], cwd=path,
                               env=dict(site.env, TERM="xterm"), stdin=slave, stdout=slave, stderr=slave)
    os.close(slave)
    deadline = time.monotonic() + 15
    seen = b""
    while version.encode() not in seen:
        assert select.select([master], [], [], max(0, deadline - time.monotonic()))[0], seen
        seen += os.read(master, 16384)
    return process, master


def blocked_catalog(path, *args):
    config = path / "autopilot.toml"
    source = config.read_bytes()
    config.unlink()
    os.mkfifo(config)
    child = start(path, *args)
    deadline = time.monotonic() + 20
    while True:
        try:
            writer = os.open(config, os.O_WRONLY | os.O_NONBLOCK)
            break
        except OSError as error:
            assert error.errno == 6 and time.monotonic() < deadline and child.poll() is None
            time.sleep(.01)
    config.unlink()
    config.write_bytes(source)
    os.write(writer, source)
    return child, writer


def first_commit():
    path = project("first")
    held = site.cli.resolve()
    reader, pipe = blocked_catalog(path, "plan", "--workflow", "checks")
    switch(new)
    assert held.exists() and not site.database.exists()
    reader.kill()
    reader.wait(timeout=10)
    os.close(pipe)

    # Pause the collector between locking the binary and reading SQLite.
    # A file added during that interval must survive at its original path.
    run(path, "run", "--workflow", "missing", code=2)
    with sqlite3.connect(site.database) as db, held.open("rb") as binary:
        def collecting():
            try:
                fcntl.flock(binary, fcntl.LOCK_SH | fcntl.LOCK_NB)
                fcntl.flock(binary, fcntl.LOCK_UN)
            except BlockingIOError:
                return True
            return False

        db.execute("BEGIN EXCLUSIVE")
        update = site.update()
        wait(collecting)
        foreign = held.with_name("unrelated")
        foreign.write_text("keep")
        db.rollback()

    assert os.fsencode(held.parent) in site.updated(update, new, new, False)
    assert foreign.read_text() == "keep" and held.is_file()
    foreign.unlink()
    switch(new)
    assert not held.exists()
    switch(old)

    # Both clients have selected a vacant scope, on different binaries.
    args = ("run", "--workflow", "ask")
    a, left = blocked_catalog(path, *args)
    switch(new)
    b, right = blocked_catalog(path, *args)
    assert held.exists()
    os.close(left)
    os.close(right)
    results = [check(p, (1, 3))[0] for p in (a,b)]
    assert sorted(p.returncode for p in (a,b)) == [1,3], results
    with sqlite3.connect(site.database) as db:
        [(chosen,)] = db.execute("SELECT id FROM runs WHERE closed=0")
    assert {p.stem for p in site.state.glob("*.access")} == {chosen}
    assert {p.name for p in site.state.iterdir() if p.is_dir()} == {chosen}
    assert (site.home / "effects").read_text() == "ask\n"
    assert run(path,"status")["runId"] == chosen
    run(path,"stop","--abandon","--run",chosen,code=4)
    switch(old)
    (site.home / "launcher").write_text("")
    (site.home / "effects").unlink()


def direct():
    global owner, old_path
    path = project("direct")
    old_path = site.cli.resolve()
    ready = site.home / "effects"
    driver = start(path, "run", "--workflow", "block")
    wait(ready.exists)
    owner = run(path, "status")["runId"]
    a, ma = watch(path, owner, old)
    assert not free(owner)
    switch(new)
    b, mb = watch(path, owner, old)
    assert run(path, "run", "--workflow", "block", code=3)["runId"] == owner
    assert run(path, "stop", "--abandon", code=2)["error"]["code"] == "invalid_request"
    os.write(ma,b"p")
    wait(lambda: run(path,"status")["data"]["mode"] == "paused")
    assert run(path, "pause")["runId"] == owner
    assert run(root, "resume", "--run", owner, code=2)["error"]["code"] == "invalid_request"
    assert run(path, "resume", "--run", owner)["runId"] == owner
    (site.home / "go").touch()
    assert check(driver)[0]["runId"] == owner
    assert (site.home / "launcher").read_text().splitlines() == [old, old]
    assert ready.read_text() == "first\n"
    assert not free(owner)
    os.write(ma, b"q")
    assert a.wait(timeout=10) == 0 and not free(owner)
    b.kill()
    b.wait(timeout=10)
    os.close(ma)
    os.close(mb)
    assert free(owner)

    current = run(path, "run", "--workflow", "block")
    assert current["runId"] != owner and current["data"]["status"]["build"]["version"] == new
    first = run(root, "status", "--run", owner)["data"]
    assert first["build"] == dict(version=old, sha256=hashlib.sha256(old_path.read_bytes()).hexdigest())
    assert first["state"] == "succeeded"
    other = site.state / current["runId"]
    folder = site.state / owner
    observer, terminal = watch(path, owner, old)
    folder.rename(root / "backup")
    other.rename(folder)
    assert observer.wait(timeout=10) == 1 and free(owner)
    os.close(terminal)
    assert run(path, "status", "--run", owner, code=1)["error"]["code"] == "storage"
    folder.rename(other)
    (root / "backup").rename(folder)
    # Attempt trees cannot be exchanged independently of the run root.
    (folder / "attempts").rename(root / "backup")
    (other / "attempts").rename(folder / "attempts")
    assert run(path, "status", "--run", owner, code=1)["error"]["code"] == "storage"
    (folder / "attempts").rename(other / "attempts")
    (root / "backup").rename(folder / "attempts")
    for flow in ["ask", "second"]:
        run(path, "run", "--workflow", flow, code=3)
    switch(old)
    assert "select --run" in run(path, "status", code=2)["error"]["message"]
    for flow in ["ask", "second"]:
        run(path, "stop", "--abandon", "--run", run(path, "status", "--workflow", flow)["runId"], code=4)


def queue():
    path = project("queue", True)
    effects = site.home / "effects"
    effects.write_text("")
    job = run(path, "add", "--workflow", "ask")
    run_id = job["runId"]
    switch(new)
    run(path, "stop", "--abandon", code=2)
    for args in (["add", "--workflow", "checks", "--dry-run"], ["plan"], ["simulate"]):
        assert run(path, *args, code=(0, 3))["runId"] == run_id
    assert run(path, "queue")["data"]["cursor"] == 1
    assert run(path, "add", "--workflow", "checks")["runId"] == run_id
    assert run(path, "remove", "J2")["runId"] == run_id
    assert run(path, "run", code=3)["runId"] == run_id
    run(path, "stop", "--abandon", code=2)
    assert run(path, "pause")["runId"] == run_id
    assert not run(path, "status")["data"]["live"]
    switch(old)
    switch(new)
    q = run(path, "inbox")["data"][0]["requestId"]
    assert run(path, "answer", q, "--file", "-", data=b"continue")["runId"] == run_id
    result = run(path, "resume")["data"]["status"]
    assert result["runId"] == run_id and result["build"]["version"] == old
    assert effects.read_text().splitlines() == ["ask", "done"]

    pending = run(path, "add", "--workflow", "ask")["runId"]
    run(path, "remove", "J1")
    switch(old)
    assert run(path, "add", "--workflow", "ask")["runId"] == pending
    run(path, "remove", "J2")
    config = path / "autopilot.toml"
    source = config.read_text()
    config.write_text("broken")
    for _ in range(2):
        cancelled = run(path, "stop", "--abandon", "--run", pending, code=4)
        assert cancelled["runId"] == pending and len(cancelled["data"]["history"]) == 5
    for cmd in ("queue", "status", "watch"):
        status = run(path, cmd)["data"]
        assert status["state"] == "cancelled" and status["startedAt"]["status"] == "notApplicable"
        assert status["counts"]["attempts"] == 0 and "nextStep" not in status
    run(path, "resume", "--run", pending, code=4)
    assert not list((site.state / pending / "work").iterdir())
    config.write_text(source)
    race = run(path, "add", "--workflow", "ask")["runId"]
    assert race != pending and run(path, "status", "--run", pending)["data"]["build"]["version"] == new
    begin = start(path, "run")
    cancel = start(path, "stop", "--abandon", "--run", race)
    assert check(cancel, 4)[0]["runId"] == race
    check(begin, (1, 2, 3, 4))
    assert run(path, "status", "--run", race)["data"]["state"] == "cancelled"
    with sqlite3.connect(site.database) as db:
        rows = db.execute("SELECT record FROM history WHERE run=? ORDER BY seq", (race,))
        events = [json.loads(record)["event"]["type"] for record, in rows]
        assert events.count("cancel") == 1 and "otherBegin" not in events[events.index("cancel"):]


def transfer():
    # Delay the second Git scope probe (in the owner) with the exact ID
    # already in transit. No product-only test hook or public selector.
    path = project("transfer", True)
    shim = root / "git"
    shim.write_text("""#!/bin/sh
case "$*" in
  *--show-toplevel*)
    if [ -e "$HOME/second" ]; then
        mv "$HOME/second" "$HOME/held"
        while [ -e "$HOME/held" ]; do sleep .01; done
    elif [ -e "$HOME/first" ]; then mv "$HOME/first" "$HOME/second"; fi ;;
esac
exec /usr/bin/git "$@"
""")
    shim.chmod(0o755)
    held = site.home / "held"

    # A local CLI pins itself via exec on the first add. A branch change
    # between the two real Git probes must not redirect that creation.
    (site.home / "first").touch()
    create = start(path, "add", "--workflow", "checks", cli=cli)
    wait(held.exists)
    git(path, "checkout", "-qb", "changed")
    held.unlink()
    assert check(create, 2)[0]["error"]["code"] == "invalid_request"
    assert run(path, "status")["data"]["state"] == "absent"
    git(path, "checkout", "-q", "main")

    selected = run(path, "add", "--workflow", "checks")["runId"]
    (site.home / "first").touch()
    reader = start(path, "queue", cli=cli)
    wait(held.exists)
    assert not free(selected)
    reader.kill()
    reader.wait(timeout=10)
    try:
        # Git is still waiting. Only the dead reader could own the lease.
        assert free(selected)
    finally:
        held.unlink()
    reader.communicate(timeout=10)

    # Block the first run after selection and before it acquires the driver.
    begin, pipe = blocked_catalog(path, "run")
    assert run(path, "add", "--workflow", "ask")["runId"] == selected
    os.close(pipe)
    assert "version conflict" in check(begin, (1, 2))[0]["error"]["message"]
    pending = run(path, "queue")["data"]
    assert pending["state"] == "queued" and pending["counts"]["attempts"] == 0
    run(path, "stop", "--abandon", "--run", selected, code=4)

    for target in (new, old):
        for command in (["queue"], ["remove", "J1"], ["run"]):
            selected = run(path, "add", "--workflow", "checks")["runId"]
            switch(target)
            (site.home / "first").touch()
            inflight = start(path, *command)
            wait(held.exists)
            assert not free(selected)
            run(path, "stop", "--abandon", "--run", selected, code=4)
            replacement = run(path, "add", "--workflow", "checks")["runId"]
            held.unlink()
            read = command == ["queue"]
            doc = check(inflight, 0 if read else 2)[0]
            assert doc["runId"] == selected
            if read:
                assert doc["data"]["state"] == "cancelled"
            active = run(path, "queue")["data"]
            assert active["cursor"] == 1 and active["jobs"][0]["jobId"] == "J1"
            assert active["runId"] == replacement and active["state"] == "queued"
            run(path, "stop", "--abandon", "--run", replacement, code=4)
            if command != ["run"]:
                switch(old if target == new else new)
    shim.unlink()


def safety():
    switch(new)
    assert old_path.is_file()
    original = root / "saved"
    old_path.rename(original)
    for fake in (False, True):
        if fake:
            old_path.symlink_to(site.cli)
        message = run(root, "status", "--run", owner, code=1)["error"]["message"]
        assert old in message and owner in message and hashlib.sha256(original.read_bytes()).hexdigest() in message
        if fake:
            old_path.unlink()
    # Recover only the missing file from the immutable verified archive.
    archive = root / f"v{old}" / site.archive
    assert hashlib.sha256(archive.read_bytes()).hexdigest() in (archive.parent / "install.sh").read_text()
    with tarfile.open(archive) as tar:
        old_path.write_bytes(tar.extractfile("autopilot").read())
    old_path.chmod(0o455)
    if not os.access(old_path, os.X_OK):
        message = run(root, "status", "--run", owner, code=1)["error"]["message"]
        assert owner in message and old in message and "get update" in message
    old_path.chmod(0o555)
    assert run(root, "status", "--run", owner)["data"]["state"] == "succeeded"
    assert site.version() == new

    # An open driver protects its inode. Losing the name between steps
    # must not let a different child launcher run the second step.
    path = project("binary")
    gate = site.home / "go"
    gate.unlink()
    (site.home / "effects").write_text("")
    trace = site.home / "launcher"
    trace.write_text("")
    driver = start(path, "run", "--workflow", "block")
    wait(lambda: (site.home / "effects").read_text() == "first\n")
    active = site.cli.resolve()
    saved = root / "active"
    active.rename(saved)
    try:
        shutil.copy(old_path, active)
        gate.touch()
        rejected, _ = check(driver, 1)
    finally:
        saved.replace(active)
    assert not trace.read_text()
    rid = rejected["runId"]
    outcome = rejected["data"]["history"][-1]["event"]["outcome"]
    assert outcome["status"] == "unstarted"
    message = outcome["message"]
    assert rid in message and new in message and "get update" in message
    assert hashlib.sha256(active.read_bytes()).hexdigest() in message
    run(path, "stop", "--abandon", "--run", rid, code=4)

    # A child has access to its output directory. Completing the attempt
    # must consume the original pipes even if both filenames were replaced.
    path = project("streams")
    (site.home / "foreign").write_text("unrelated-output")
    (path / "block").write_text("""
echo original-out
echo original-err >&2
for name in stdout stderr; do
    rm "$AUTOPILOT_OUTPUT_DIR/$name"
    ln -s "$HOME/foreign" "$AUTOPILOT_OUTPUT_DIR/$name"
done
""")
    result = run(path, "run", "--workflow", "block")
    text = json.dumps(result["data"]["history"])
    assert "original-out" in text and "original-err" in text and "unrelated-output" not in text

    # Only real files can collide with publication of a content-addressed output.
    with (path / "autopilot.toml").open("a") as stream:
        stream.write("""
[operations."save@1"]
kind="external"
argv=["/bin/sh","save"]
outputs.file={type="string",format="artifact"}
""")
    (path / "workflows/save.toml").write_text('version=1\n[[nodes]]\nid="save"\nuses="save@1"\n')
    digest = hashlib.sha256(b"original").hexdigest()
    for contents, code in [("foreign", 1), ("original", 0)]:
        (path / "save").write_text("""set -eu
cat >/dev/null
printf original > safe
printf %s > "$AUTOPILOT_OUTPUT_DIR/../../artifacts/%s"
echo '{"status":"completed","message":"done","outputs":{"file":"safe"}}'
""" % (contents, digest))
        result = run(path, "run", "--workflow", "save", code=code)
        rid = result["runId"]
        assert (site.state / rid / "artifacts" / digest).read_text() == contents
        if code:
            run(path, "stop", "--abandon", "--run", rid, code=4)

    foreign = site.versions / "foreign"
    foreign.symlink_to(original)
    with sqlite3.connect(site.database) as db:
        db.execute("PRAGMA user_version=4")
    assert run(root, "status", code=1)["error"]["code"] == "storage"
    assert b"SQLite" in switch(new) and old_path.is_file()
    with sqlite3.connect(site.database) as db:
        db.execute("PRAGMA user_version=5")
    queue_path = project("missing-queue", True)
    queued = run(queue_path, "add", "--workflow", "checks")["runId"]
    original_db = site.database.read_bytes()
    with sqlite3.connect(site.database) as db:
        db.execute("PRAGMA foreign_keys=OFF")
        db.execute("DELETE FROM runs")
    assert run(path, "run", "--workflow", "block", code=1)["error"]["code"] == "storage"
    assert b"index" in switch(new) and old_path.is_file()
    site.database.write_bytes(original_db)

    # No attempts exist for a lost queue. Its creation number and orphan
    # directory still indicate a missing record.
    with sqlite3.connect(site.database) as db:
        db.execute("DELETE FROM history WHERE run=?", (queued,))
        db.execute("DELETE FROM runs WHERE id=?", (queued,))
    assert run(queue_path, "add", "--workflow", "checks", code=1)["error"]["code"] == "storage"
    site.database.write_bytes(original_db)

    # Restoring the empty initial database loses even the creation counter.
    # SQLite still considers the remaining database consistent.
    with sqlite3.connect(site.database) as db:
        db.execute("DELETE FROM deliveries")
        db.execute("DELETE FROM history")
        db.execute("DELETE FROM runs")
        db.execute("DELETE FROM sqlite_sequence WHERE name='runs'")
        assert db.execute("PRAGMA integrity_check").fetchone() == ("ok",)
    assert b"index" in switch(new) and old_path.is_file()
    assert run(path, "run", "--workflow", "block", code=1)["error"]["code"] == "storage"
    site.database.write_bytes(original_db)

    with sqlite3.connect(site.database) as db:
        db.execute("UPDATE runs SET closed=0 WHERE id=?", (owner,))
    assert run(root, "status", code=1)["error"]["code"] == "storage"
    assert b"index" in switch(new) and foreign.is_symlink() and original.exists()


with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp).resolve()
    osname = "macos" if sys.platform == "darwin" else "linux"
    arch = "arm64" if platform.machine() in ("arm64", "aarch64") else "x86_64"
    site = Releases(root, f"{osname}-{arch}")
    cli = Path(sys.argv[1]).resolve()
    new = site.publish(cli)
    old = site.publish(variant(root, cli, "0.0.1" if "-nightly." in new else "0.0.1-nightly.1"))
    site.install(old)
    first_commit()
    direct()
    queue()
    transfer()
    safety()
    print("Pinned runs OK", old, new)
