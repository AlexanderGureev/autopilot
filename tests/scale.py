"""Offline release measurements. Timers exist only in an isolated copy of the CLI."""
import argparse
import fcntl
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import runpy
import select
import shutil
import sqlite3
import statistics
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
Releases = runpy.run_path(str(ROOT / "tests/update.py"))["Releases"]


def build(source, dest):
    dest.mkdir(parents=True)
    shutil.copytree(source / "src", dest / "src")
    for path in ["examples", "locales", "scenarios", "tools", "tests"]:
        if (source / path).exists():
            (dest / path).symlink_to(source / path)
    for path in ["Cargo.toml", "Cargo.lock"]:
        shutil.copy(source / path, dest)

    def replace(file, old, new):
        path = dest / "src" / (file + ".rs")
        body = path.read_text()
        assert body.count(old) == 1, (file, old)
        path.write_text(body.replace(old, new))

    # The bench also builds earlier sources, where the same line reads differently.
    def present(file, *lines):
        body = (dest / "src" / (file + ".rs")).read_text()
        return next(line for line in lines if line in body)

    # Trace the boundaries, including time across exec. No tracing in the measured DB.
    def timer(file, begin, end, name, extra=""):
        replace(file, begin, begin + "\nlet timer = std::time::Instant::now();")
        replace(file, end, 'eprintln!("# ' + name + ' {}' + (' {}' if extra else '') +
                '", timer.elapsed().as_micros()' + extra + ');\n' + end)

    if "fn replay(" in (dest / "src/storage.rs").read_text():
        replace("storage", "verified.version = entry.version;",
                'eprintln!("# tail 0 {} {}", entry.version - after, entry.version); verified.version = entry.version;')
    load = [f"pub fn load(&self, id: &str) -> Result<Session, {error}> {{" for error in ("Message", "String")]
    timer("storage", present("storage", *load),
          "Ok(session)", "restore", ", session.history.len()")
    refresh = [f"fn refresh(&self, id: &str, session: &mut Session) -> Result<bool, {error}> {{"
               for error in ("Message", "String")]
    timer("storage", present("storage", *refresh),
          "Ok(active)", "refresh", ", session.history.len()")
    timer("storage", present("storage", "fn complete(db: &Connection) -> Result<(), Message> {",
          'let version: u32 = db\n            .pragma_query_value(None, "user_version", |r| r.get(0))\n            .map_err(error)?;'),
          "if damaged {", "checks")
    compiler = (dest / "src/core/compiler.rs").read_text()
    timer("core/compiler", "fn dependencies(&self, transitive: bool) -> Result<Map<Names>, String> {"
          if "fn dependencies(" in compiler else "pub(crate) fn predecessors(&self) -> Result<Map<Names>, String> {",
          "Ok(resolved)", "links")
    queue = (dest / "src/core/queue.rs").read_text()
    begin = queue.index("pub fn propose(")
    signature = queue[begin:queue.index("{", begin) + 1]
    timer("core/queue", signature, "Ok(Proposal { plan, review })" if "Proposal" in signature else "Ok(plan)", "propose")
    timer("main", "fn pin(&self, request: Selection, previous: Option<String>) -> Error {",
          "let target = Destination::New {", "pin")
    # The reader is a part of an expression in earlier sources, so it takes a block.
    now = "std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_micros()"
    forward = present("process/transfer", "match selected(path, target, handoff) {",
                      "match selected(path, target, lease) {")
    replace("process/transfer", forward, f'eprintln!("# forward {{}}", {now});\n' + forward)
    accept = "serde_json::from_str(data)"
    replace("process/transfer", accept, f'{{ eprintln!("# accept {{}}", {now}); {accept} }}')
    timer("git", "fn prepared(&self, commit: &str) -> Outcome {",
          "let series = if base == target {", "jobDiff")
    for action, line in [("add", 'git(self.root, &["worktree", "add", "--detach", dir, base])?;'),
                         ("remove", present("git",
                             'let removed = invoke(self.root, &["worktree", "remove", dir.to_str().unwrap()])?;',
                             'git(self.root, &["worktree", "remove", dir.to_str().unwrap()])?;'))]:
        replace("git", line, 'let start = std::time::Instant::now();' + line +
                'eprintln!("# ' + action + ' {}", start.elapsed().as_micros());')
    observe = present("app", "let monitor = observe(self);", "let interactive = observe(self);")
    replace("app", observe, 'eprintln!("# tick 0"); ' + observe)
    series = present("git", "stats(base)", "changes(self.root, base, commit)")
    replace("git", series, f"""let started = std::time::Instant::now();
        let counts = {series};
        eprintln!("# seriesDiff {{}}", started.elapsed().as_micros()); counts""")
    target = ROOT / "target/scale"
    for version in ["current", "0.0.1-nightly.1"]:
        if version != "current":
            for path in [dest / "Cargo.toml", dest / "Cargo.lock"]:
                text = path.read_text()
                i = text.index('version = "', text.index('name = "autopilot"'))
                path.write_text(text[:i] + f'version = "{version}"' + text[text.index("\n", i):])
        subprocess.run(["cargo", "build", "--locked", "--offline", "--release", "--target-dir", target],
                       cwd=dest, check=True)
        shutil.copy(target / "release/autopilot", dest.parent / version)


def sha(data):
    return hashlib.sha256(data).digest()


def samples(values):
    return dict(raw=values, median=round(statistics.median(values), 3),
                p95=sorted(values)[math.ceil(len(values) * .95) - 1])


def record(name, **values):
    result = {k: samples(v) if isinstance(v, list) else v for k, v in values.items() if v != []}
    print(json.dumps(dict(case=name, **result), separators=(",", ":")), flush=True)


def traces(log):
    data = {}
    for line in log.decode().splitlines():
        if line.startswith("# "):
            _, key, value, *extra = line.split()
            data.setdefault(key, []).append(int(value) / 1000)
            if key == "tail":
                data.setdefault("decoded", []).append(int(extra[0]))
                data.setdefault("checked", []).append(int(extra[1]))
            if key in ("refresh", "restore"):
                data.setdefault(key + "Rows", []).append(int(extra[0]))
    return data


def timing(data):
    metrics = {}
    for key in ["restore", "pin", "checks", "links", "propose", "restoreRows"]:
        if key in data:
            metrics[key] = round(sum(data[key]), 3)
    if "accept" in data and "forward" in data:
        metrics["handoff"] = round(data["accept"][0] - data["forward"][0], 3)
    return metrics


def measure(series, f):
    rows = [f(i) for i in range(series)]
    return {key: [v[key] for v in rows if key in v] for key in sorted(set().union(*rows))}


def size(folder):
    return sum(p.stat().st_size for p in folder.rglob("*") if p.is_file())


class Site:
    def __init__(self, base, name):
        self.root = base / name
        self.home = self.root / "home"
        self.path = self.root / "project"
        self.home.mkdir(parents=True)
        (self.path / "workflows").mkdir(parents=True)
        self.state = self.home / ".local/state/autopilot"
        self.db = self.state / "runs.sqlite3"
        self.env = dict(HOME=str(self.home), TMPDIR=str(self.home), PATH="/usr/bin:/bin",
                        GIT_CONFIG_NOSYSTEM="1", GIT_ALLOW_PROTOCOL="", LC_ALL="C")
        self.cli = base / "current"

    def write(self, path, body):
        file = self.path / path
        file.parent.mkdir(exist_ok=True, parents=True)
        file.write_text(body)
        if body.startswith("#!"):
            file.chmod(0o755)

    def start(self, *args, cli=None, **io):
        return subprocess.Popen([cli or self.cli, *args, "--json"], cwd=self.path, env=self.env,
                                stdin=subprocess.DEVNULL, **io)

    def ap(self, *args, code=0, cli=None):
        with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
            begin = time.monotonic_ns()
            p = self.start(*args, cli=cli, stdout=out, stderr=err)
            _, status, usage = os.wait4(p.pid, 0)
            elapsed = (time.monotonic_ns() - begin) / 1e6
            p.returncode = os.waitstatus_to_exitcode(status)
            out.seek(0)
            err.seek(0)
            self.trace = traces(err.read())
            assert p.returncode == code, (args[0], p.returncode, out.read(900))
            self.doc = json.load(out)
            rss = usage.ru_maxrss * (1 if sys.platform == "darwin" else 1024)
            return dict(ms=round(elapsed, 3), rss=rss, **timing(self.trace))

    def stats(self):
        with sqlite3.connect(self.db) as db:
            n, length = db.execute("SELECT count(*),sum(length(CAST(record AS BLOB))) FROM history").fetchone()
        return dict(events=n, history=length, db=self.db.stat().st_size, materials=size(self.state)-self.db.stat().st_size)

    def git(self, *args):
        return subprocess.check_output(["/usr/bin/git", *args], cwd=self.path, env=self.env).decode().strip()

    def commit(self):
        self.git("init", "-q", "-b", "main")
        for k, v in {"user.name": "Fixture", "user.email": "fixture@example.invalid",
                     "core.autocrlf": "false", "gc.auto": "0"}.items():
            self.git("config", k, v)
        self.git("add", ".")
        self.git("commit", "-qm", "base")


def idle_driver(base):
    def once(i):
        site = Site(base, f"idle{i}")
        site.write("autopilot.toml", """version=2
[operations."wait@1"]
kind="command"
argv=["/bin/sh","-c",'touch idle; exec /bin/sleep 60']
""")
        site.write("workflows/idle.toml", 'version=1\n[[nodes]]\nid="one"\nuses="wait@1"')
        with tempfile.TemporaryFile() as log:
            child = site.start("run", "--workflow", "idle", stderr=log, stdout=subprocess.DEVNULL)
            try:
                wait_for(lambda: (site.path / "idle").exists(), child)
                time.sleep(.2)
                start = log.tell()
                time.sleep(1.05)
                idle = os.pread(log.fileno(), log.tell() - start, start)
                stop = site.ap("stop")
                assert child.wait(timeout=15) == 3
                return dict(idle1050ms=len(traces(idle)["tick"]), stop=stop["ms"])
            finally:
                if child.poll() is None:
                    child.terminate()
                    child.wait(timeout=10)
    record("idle-driver", **measure(3, once))


def question(base, count):
    site = Site(base, "journal" + str(count))
    site.write("autopilot.toml", """version=2
[operations."ask@1"]
kind="external"
argv=["/bin/sh","ask"]
""")
    site.write("ask", """read -r line || :
echo '{"status":"blocked","message":"continue?"}'""")
    site.write("workflows/ask.toml", 'version=1\n[[nodes]]\nid="one"\nuses="ask@1"\n')
    site.ap("run", "--workflow", "ask", code=3)
    site.ap("pause")
    site.ap("resume", code=3)
    with sqlite3.connect(site.db) as db:
        rid, workspace, version, digest, created = db.execute(
            "SELECT id,workspace,build_version,sha256,created FROM runs").fetchone()
        addr = dict(id=rid, workspace=workspace, scope={"Direct": "ask"},
                    build=dict(version=version, sha256=digest))
        rows = [json.loads(r) for r, in db.execute("SELECT record FROM history ORDER BY seq")]
        assert [r["data"]["event"]["type"] for r in rows[-3:]] == ["pause", "resume", "wake"]
        # Replicate a real cycle with equal timestamps, then verify by the owner's full replay.
        stamp = rows[-1]["data"]["time"]
        for seq in range(len(rows)+1, count+1):
            row = rows[-3:][(seq-len(rows)-1) % 3]
            row["data"]["time"] = stamp
            text = json.dumps(row, separators=(",", ":"))
            db.execute("INSERT INTO history VALUES(?,?,?,?)", (rid, seq, text, sha(text.encode())))
        entry = dict(address=addr, version=count, closed=False, created=created)
        db.execute("UPDATE runs SET version=?,summary_digest=?",
                   (count, sha(json.dumps(entry, separators=(",", ":")).encode())))
    site.ap("status")
    assert site.doc["data"]["counts"]["requests"] == 1
    record(f"journal-{count}", **site.stats(), **measure(11, lambda _: site.ap("status")))
    # An idle driver lease keeps the same two observers attached while a different CLI writes.
    directory = os.open(site.state / rid, os.O_RDONLY)
    fcntl.flock(directory, fcntl.LOCK_EX)
    with tempfile.TemporaryFile() as log, tempfile.TemporaryFile() as other:
        watchers = [site.start("watch", stdout=subprocess.PIPE, stderr=dest) for dest in (log, other)]
        try:
            def read(cursor):
                for proc in watchers:
                    assert select.select([proc.stdout], [], [], 10)[0]
                    assert json.loads(proc.stdout.readline())["data"]["cursor"] == cursor
            read(count)
            start = [f.tell() for f in (log, other)]
            time.sleep(1.05)
            idle = b"".join(os.pread(f.fileno(), f.tell()-pos, pos) for f, pos in zip((log, other), start))
            delays = []

            def update(i):
                metrics = site.ap("pause" if i % 2 == 0 else "resume")
                t = time.monotonic_ns()
                read(count+i+1)
                delays.append(round((time.monotonic_ns()-t)/1e6, 3))
                return metrics

            controls = measure(12, update)
        finally:
            os.close(directory)
            for p in watchers:
                p.wait(timeout=10)
        log.seek(0)
        other.seek(0)
        trace = traces(log.read()+other.read())
        record(f"control-{count}", **controls, observed=delays,
               idle1050ms=len(traces(idle)["refresh"]), reads=trace.get("checked",trace["restoreRows"]),
               decoded=trace.get("decoded",trace["restoreRows"]),
               refresh=[v for v, n, prev in zip(trace["refresh"], trace["refreshRows"], [count]+trace["refreshRows"]) if n > prev])


def inputs(site, n, git=False, ship=False, length=8192):
    site.write("autopilot.toml", f"""version=2
[execution]
maxParallel=6
queueWorkspace="{'git' if git else 'local'}"
[sources.items]
adapter="files"
directory="inbox"
workflow="item"
inputs.text={{from="text"}}
[operations."run@1"]
kind="external"
inputs.text={{type="string"}}
outputs.file={{type="string",format="artifact"}}
argv=["/usr/bin/perl","-MJSON::PP","-e",'''
local $/;
my $request=decode_json(<STDIN>);
open my $file, ">", "result.bin" or die;
print $file $request->{{jobId}}, "x"x131072;
close $file;
while (-e "$ENV{{HOME}}/hold") {{ select undef,undef,undef,0.02; }}
select undef,undef,undef,0.12;
print encode_json({{status=>"completed",message=>"z"x32768,outputs=>{{file=>"result.bin"}}}});
''']
""" + ("""[git]
verify=["./verify"]
[operations."ship@1"]
kind="workflow"
workflow="git-delivery"
""" if ship else ""))
    site.write("workflows/item.toml", """version=1
inputs=["text"]
[[nodes]]
id="run"
uses="run@1"
inputs.text={from="input.text"}
""" + ("""
[[nodes]]
id="ship"
uses="ship@1"
after=["run"]
[outputs]
commit={from="ship.commit"}
""" if ship else '\n[outputs]\nfile={from="run.file"}\n'))
    for i in range(n):
        site.write(f"inbox/{i:03}", str(i).ljust(length, "x"))
    if git:
        site.commit()


def run_queue(site, name, n):
    with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
        t = time.monotonic()
        gate = site.home / "hold"
        gate.touch()
        child = site.start("run", stdout=stdout, stderr=stderr)
        while time.monotonic()-t < 30 and child.poll() is None:
            with sqlite3.connect(site.db) as db:
                if db.execute("SELECT version FROM runs").fetchone()[0] >= 28:
                    break
            time.sleep(.01)
        with tempfile.TemporaryFile() as events, tempfile.TemporaryFile() as other:
            monitors = [site.start("watch", stdout=subprocess.DEVNULL, stderr=dest) for dest in (events, other)]
            try:
                pause = site.ap("pause")
                resume = site.ap("resume")
                gate.unlink()
                _, status, usage = os.wait4(child.pid, 0)
                child.returncode = os.waitstatus_to_exitcode(status)
                elapsed = round((time.monotonic()-t)*1000, 3)
                stdout.seek(0)
                assert child.returncode == 0, (child.returncode, stdout.read(500))
                results = json.load(stdout)
                assert results["data"]["status"]["counts"]["jobs"] == n
                attempts = results["data"]["state"]["attempts"]
                assert len(attempts) == n and set(attempts.values()) == {1}
                assert all(p.wait(timeout=60) == 0 for p in monitors)
                events.seek(0)
                other.seek(0)
                trace = traces(events.read()+other.read())
                record(name, **site.stats(), ms=elapsed, rss=usage.ru_maxrss*(1 if sys.platform=="darwin" else 1024),
                       pause=pause, resume=resume, observerReads=trace.get("checked",trace["restoreRows"]),
                       decoded=trace.get("decoded",trace["restoreRows"]),
                       observerRefresh=trace["refresh"], attempts=len(attempts))
            finally:
                gate.unlink(missing_ok=True)
                for p in [child, *monitors]:
                    if p.poll() is None:
                        p.kill()
                        p.wait()


def queues(base, n, mode):
    ship = mode == "delivery"
    name = f"{mode}-{n}"
    site = Site(base, name)
    inputs(site, n, git=ship or mode == "manual", ship=ship)
    site.ap("add", "--all", "--dry-run")
    if mode in ("batch", "delivery"):
        record(name+"-preview", **measure(5, lambda _: site.ap("add", "--all", "--dry-run")))
        costs = {k: [v] for k, v in site.ap("add", "--all").items()}
    else:
        def add(i):
            if mode == "manual":
                return site.ap("add", "--workflow", "item", "--input", "text="+str(i).ljust(8192, "x"))
            return site.ap("add", f"{i:03}")
        costs = measure(n, add)
    site.ap("status")
    if mode in ("batch", "single"):
        jobs = site.doc["data"]["jobs"]
        assert [(j["jobId"], j["source"]["key"]) for j in jobs] == [
            (f"J{i+1}", f"{i:03}") for i in range(n)]
    record(name+"-import", inputs=n*8192, **site.stats(), **costs,
           total=round(sum(costs["ms"]), 3), peak=max(costs["rss"]))
    record(name+"-open", **measure(5, lambda _: site.ap("status")))
    moves = measure(20 if n >= 50 and mode != "manual" else 1,
                    lambda i: site.ap("move", f"J{n-i}", "--first"))
    record(name+"-move", **site.stats(), **moves)
    record(name+"-reopen", **measure(5, lambda _: site.ap("status")))
    if mode == "batch" and n >= 50:
        run_queue(site, name+"-run", n)


def limits(base):
    for length in (4093, 4094, 4095):
        site = Site(base, "inline"+str(length))
        inputs(site, 1, length=length)
        site.ap("add", "--all")
        with sqlite3.connect(site.db) as db:
            stored, = db.execute("SELECT record FROM history").fetchone()
            assert bool(json.loads(stored)["references"]) == (length+2 >= 4096)
        record(f"inline-{length}", **site.stats(), **site.ap("status"))
    site = Site(base, "limits")
    inputs(site, 64, length=131072)
    exact = site.ap("add", "--all")
    site.write("inbox/064", "x")
    site.ap("add", "064", code=2)
    assert "8388608" in site.doc["error"]["message"]
    site.write("inbox/064", "x"*131073)
    site.ap("add", "064", code=2)
    assert "131072" in site.doc["error"]["message"]
    record("limits", **site.stats(), **exact)
    site = Site(base, "artifact")
    shutil.copytree(ROOT / "examples/documents", site.path, dirs_exist_ok=True)
    site.write("inbox/large", "x"*8388609)
    site.ap("add", "--all")
    result = site.ap("run")
    site.ap("inspect","J1")
    assert any(a["sizeBytes"] == 8388609 for a in site.doc["data"]["artifacts"])
    record("artifact", **site.stats(), **result)


def versions(base):
    site = Site(base, "versions")
    inputs(site, 1)
    alternate = base / "0.0.1-nightly.1"
    record("local-first", **site.ap("add", "--all", cli=alternate))
    rid = site.doc["runId"]
    root = base / "installed"
    root.mkdir()
    releases = Releases(root, {"Darwin": "macos", "Linux": "linux"}[platform.system()] +
                        "-" + {"arm64": "arm64", "aarch64": "arm64", "x86_64": "x86_64"}[platform.machine()])
    releases.install(releases.publish(site.cli))
    site.ap("run", cli=alternate)
    record("local-again", **site.ap("add", "--all", cli=alternate))
    site.ap("run", cli=alternate)
    # Use a real installed entry point alongside both pinned releases.
    shutil.copytree(releases.home, site.home, symlinks=True, dirs_exist_ok=True)
    installed = site.home / ".local/bin/ap"
    for path in installed, installed.with_name("autopilot"):
        if path.is_symlink():
            target = os.readlink(path)
            path.unlink()
            path.symlink_to(target.replace(str(releases.home), str(site.home)))
    record("installed-create", **site.ap("add", "--all", cli=installed))
    site.ap("run", cli=installed)
    for name, cli in [("installed", installed), ("local", site.cli)]:
        for command in [("history",), ("clean", "--dry-run"), ("status", "--run", rid), ("status",)]:
            site.ap(*command, cli=cli)
            if command[0] == "history":
                assert len(site.doc["data"]["runs"]) == 3 and not any(r.get("reason") for r in site.doc["data"]["runs"])
            record(name+"-"+command[0]+("-foreign" if len(command)==3 else ""),
                   **measure(5, lambda _: site.ap(*command, cli=cli)))


def wait_for(done, child, timeout=90):
    start = time.monotonic()
    while not done():
        assert time.monotonic()-start < timeout and child.poll() is None, child.returncode
        time.sleep(.01)


def git_project(base):
    site = Site(base, "git")
    shutil.copytree(ROOT / "examples/generate", site.path, dirs_exist_ok=True)
    config = (site.path / "autopilot.toml").read_text()
    site.write("autopilot.toml", config.replace("[execution]", "[execution]\nmaxParallel=6")+"""
[operations."sleep@1"]
kind="command"
argv=["/bin/sh","-c",'echo $$ > "$HOME/pid"; exec /bin/sleep 60']
""")
    site.write("workflows/slow.toml", """version=1
[[nodes]]
id="slow"
uses="sleep@1"
timeout="3s"
""")
    site.write("tools/generate", r"""#!/bin/sh
set -eu
n=$(basename "$(dirname "$PWD")" | cut -c2)
touch "$HOME/author$n"
while ! test -f "$HOME/go"; do sleep .05; done
if test -f "$HOME/shared"; then
    /usr/bin/sed "s/^row${n}0$/edit$n/" common > tmp
    mv tmp common
else
    echo "edit$n" > "changed$n"
fi
""")
    site.write("tools/check", r"""#!/bin/sh
set -eu
echo "$PWD" >> "$HOME/checks"
cat data/* | /usr/bin/wc -c | /usr/bin/grep -q 8388608
""")
    site.write("common", "".join(f"row{i}\n" for i in range(100)))
    for i in range(1024):
        site.write(f"data/{i:04}", str(i).ljust(8192, "x"))
    site.commit()
    return site


def git_series(site, n, shared):
    home = site.home
    for path in [*home.glob("author?"),home/"checks", home/"go", home/"shared"]:
        path.unlink(missing_ok=True)
    if shared:
        (home/"shared").touch()
    for _ in range(n):
        site.ap("add", "--workflow", "generate")
    disk = lambda: int(subprocess.check_output(["/usr/bin/du", "-sk", site.state], env=site.env).split()[0])*1024
    initial = disk()
    with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
        child = site.start("run", stdout=out, stderr=err)
        try:
            wait_for(lambda: len(list(home.glob("author?"))) == n, child)
            peak = disk()
            (home/"go").touch()
            assert child.wait(timeout=240) == 0, child.returncode
            out.seek(0)
            err.seek(0)
            trace = traces(err.read())
            doc = json.load(out)["data"]
        finally:
            if child.poll() is None:
                child.kill()
                child.wait()
    phases, start, elapsed, ready = {}, {}, {}, {}
    waits, commits = [], []
    for row in doc["history"]:
        t = row["time"]
        event = row["event"]
        for a in row["actions"]:
            if a["type"] == "start":
                phases[a["attemptId"]] = a["work"]["phase"], a["jobId"]
        if event["type"] not in ["admit","finished"]:
            continue
        key = event["attemptId"]
        phase, job = phases[key]
        if event["type"] == "admit":
            start[key] = t
            if phase == "integrate":
                waits.append(t-ready[job])
        else:
            elapsed.setdefault(phase, []).append(t-start[key])
            # The checked copy of the author commit makes the job ready.
            if phase == "acceptCopy":
                ready[job] = t
            if phase == "checkTarget":
                commits.append(job)
    trees = site.git("worktree","list","--porcelain").count("worktree ")-1
    checks = len((home/"checks").read_text().splitlines())
    result = doc["gitResult"]["resultSha"]
    # Independent jobs are accepted as they become ready. Earlier builds report their planned order.
    # Only the first accepted commit needs no merge and no second check.
    assert checks == 2*n-1 and trees == 0 and len(commits) == n, (checks,trees,commits,elapsed)
    assert set(commits) == {f"J{i+1}" for i in range(n)} and commits == doc["status"]["order"], commits
    if shared:
        assert all(f"edit{i+1}\n" in site.git("show", result+":common") for i in range(n))
    else:
        assert all(site.git("show",result+f":changed{i+1}") == f"edit{i+1}" for i in range(n))
    # The author, the clean copy of the commit and the integration.
    assert len(trace["add"]) == len(trace["remove"]) == n * 3
    record(f"git-{n}-"+("shared" if shared else "independent"), checks=checks, delivered=len(commits),
           worktreeAdd=trace["add"], worktreeRemove=trace["remove"],
           remaining=trees, diskAtBarrier=peak-initial, diskAfter=disk()-initial, integrationWait=waits,
           jobDiff=trace["jobDiff"], seriesDiff=trace.get("seriesDiff", []), **elapsed)


def busy_git(site):
    home = site.home
    gate = home/"git"
    gate.write_text("""#!/bin/sh
case " $* " in
  *" worktree add "*"/J2-"*)
     touch "$HOME/busy"
     while ! test -f "$HOME/release"; do sleep .05; done ;;
esac
exec /usr/bin/git "$@"
""")
    gate.chmod(0o755)
    site.env["PATH"] = str(home)+":/usr/bin:/bin"
    site.ap("add","--workflow","slow")
    site.ap("add","--workflow","generate")
    with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
        child = site.start("run",stdout=out,stderr=err)
        try:
            wait_for(lambda: (home/"busy").exists() and (home/"pid").exists(),child)
            status = measure(5,lambda _:site.ap("status"))
            site.ap("wait","--for","completed","--timeout","1s",code=1)
            assert site.doc["error"]["code"]=="wait_timeout"

            def timeout():
                with sqlite3.connect(site.db) as db:
                    return db.execute("select 1 from history where record like '%attempt_timeout%'").fetchone()

            wait_for(timeout,child,10)
            t = time.monotonic()
            stop = site.start("stop",stdout=subprocess.DEVNULL,stderr=err)
            def stopped():
                site.ap("status")
                return site.doc["data"]["mode"]=="stopped"
            wait_for(stopped,child,10)
            posted = (time.monotonic()-t)*1000
        finally:
            (home/"release").touch()
            child.wait(timeout=60)
        assert stop.wait(timeout=30)==0
        record("git-busy", posted=round(posted,3), completed=round((time.monotonic()-t)*1000,3), **status)


def git_load(base):
    site = git_project(base)
    for n in [1,6]:
        for shared in [False, True]:
            git_series(site,n,shared)
    busy_git(site)


def compare_control(source, original):
    with tempfile.TemporaryDirectory() as temp:
        base = Path(temp).resolve()
        for label, tree in [("before", original), ("after", source)]:
            build(tree, base / label / "src")
        for index, label in enumerate(("before", "after", "after", "before")):
            with tempfile.TemporaryDirectory() as work:
                run = Path(work).resolve()
                cli = base / label / "current"
                shutil.copy(cli, run / "current")
                record(label, repeat=index + 1, cli=sha(cli.read_bytes()).hex())
                question(run, 9999)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=ROOT)
    parser.add_argument("--compare-control", type=Path, metavar="ORIGINAL")
    args = parser.parse_args()
    if args.compare_control:
        compare_control(args.source.resolve(), args.compare_control.resolve())
        sys.exit(0)
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp).resolve()
        build(args.source.resolve(), base / "src")
        record("environment", os=platform.platform(), python=platform.python_version(),
               sqlite=sqlite3.sqlite_version, seed=42, readers=2,
               git=subprocess.check_output(["/usr/bin/git","--version"],text=True).strip(),
               rustc=subprocess.check_output(["rustc","--version"],text=True).strip(),
               cli=sha((base/"current").read_bytes()).hex())
        idle_driver(base)
        for n in [999, 4998, 9999]:
            question(base, n)
        for mode, counts in [("batch", [16,50,100]), ("delivery",[50,100]),
                             ("single",[16,50,100]), ("manual",[16,32])]:
            for n in counts:
                queues(base,n,mode)
        limits(base)
        versions(base)
        git_load(base)
