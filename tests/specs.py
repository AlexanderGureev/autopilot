"""Git checkout bytes, worktree identity and real external/agent continuations."""
import fcntl
import hashlib
import json
import os
import pty
import select
import termios
import time
from pathlib import Path
import shutil
import signal
import struct
import subprocess
import sys
import tempfile

cli = Path(sys.argv[1]).resolve()
examples = Path(__file__).resolve().parents[1] / "examples"
task = "spec/actual/010-label.md"
archive = task.replace("actual", "archive")
report = archive.replace(".md", "-log.md")
original = (examples / "specs" / task).read_bytes()


def write(where, text):
    where.parent.mkdir(parents=True, exist_ok=True)
    where.write_text(text)
    where.chmod(0o755)


def ap(*args, code=0):
    process = subprocess.run([cli, *args, "--json"], env=env, cwd=root, capture_output=True, timeout=120)
    assert process.returncode == code, (args, process.returncode, process.stdout[:1200], process.stderr[:500])
    return json.loads(process.stdout) if code >= 0 else None


def git(*args):
    return subprocess.check_output(["/usr/bin/git", *args], env=env, cwd=root).strip().decode()


def project(case):
    global root, home, env
    root = base / case
    home = base / ("home-" + case)
    home.mkdir()
    env = dict(HOME=str(home), TMPDIR=str(home), PATH=str(home / "bin") + ":/usr/bin:/bin",
               GIT_CONFIG_NOSYSTEM="1", GIT_ALLOW_PROTOCOL="")
    shutil.copytree(examples / "specs", root)
    git("init", "-q", "-b", "main")
    git("config", "user.name", "Fixture")
    git("config", "user.email", "fixture@example.invalid")


def commit():
    git("add", ".")
    git("commit", "-qm", "A")
    return git("rev-parse", "HEAD")


def edit(path, old, new):
    p = root / path
    assert old in p.read_text()
    p.write_text(p.read_text().replace(old, new))


def request(rid):
    [item] = ap("inbox", "--run", rid)["data"]
    return ap("show", item["requestId"], "--run", rid)["data"]


# Only a real PTY shows clipping and mode restoration across a decision.
def compare_screen(rid, q):
    pair = q["delivery"]
    saved = ap("status", "--run", rid)["data"]
    assert ap("inspect", q["jobId"], "--run", rid)["data"]["delivery"] == pair
    expected = [pair["baseSha"][:8], pair["candidateSha"][:8]]
    if pair["filesChanged"] is not None:
        expected.append(f'Files {pair["filesChanged"]} · +{pair["additions"]} −{pair["deletions"]}')
    else:
        expected.append("Statistics are unavailable")
    text = subprocess.check_output([cli, "show", q["requestId"], "--run", rid], env=env, cwd=root).decode()
    assert all(word in text for word in expected)
    assert "diff --git" not in text and "<<<<<<<" not in text
    master, slave = pty.openpty()
    try:
        def resize(rows, cols):
            fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))

        resize(38, 76)
        mode = termios.tcgetattr(slave)
        with subprocess.Popen([cli, "watch", "--run", rid], cwd=root, env=dict(env, NO_COLOR="1", TERM="xterm"),
                              stdin=slave, stdout=slave, stderr=slave) as child:
            try:
                def read_until(words, start=""):
                    deadline = time.monotonic() + 60
                    data = b""
                    while not all(word.encode() in data[data.find(start.encode()):] for word in words):
                        ready = select.select([master], [], [], max(0, deadline - time.monotonic()))[0]
                        assert ready, (words, data[-3000:])
                        data += os.read(master, 16384)
                    return data
                read_until(["Quit"])
                os.write(master, b"?")
                seen = read_until(expected)
                assert b"diff --git" not in seen and b"<<<<<<<" not in seen
                resize(12, 29)
                os.write(master, b"jj")
                # The rest of the previous frame may still be in the terminal. A new
                # size clears the screen, and a low one gives the footer to the next step.
                read_until(["Open questions 1", "Answer only"], start="\x1b[2J")
                os.write(master, b"q")
                assert child.wait(timeout=60) == 0
            finally:
                if child.poll() is None:
                    child.kill()
        # A canonical read clears Darwin's transient PENDIN flag.
        os.write(master, b"check\n")
        assert select.select([slave], [], [], 60)[0] and os.read(slave, 128) == b"check\n"
        assert termios.tcgetattr(slave) == mode
    finally:
        os.close(master)
        os.close(slave)
    assert ap("status", "--run", rid)["data"]["cursor"] == saved["cursor"]
    assert question_id(rid) == q["requestId"]
    return pair


def question_id(rid):
    return ap("inbox", "--run", rid)["data"][0]["requestId"]


def approve(rid, a):
    q = request(rid)
    assert q["subject"] == "accept-criteria", q
    b = q["delivery"]["candidateSha"]
    assert all(x in q["message"] for x in ["[2]", archive, report, a, b])
    assert git("rev-parse", a + ":" + task) == git("rev-parse", b + ":" + archive)
    assert git("ls-tree", b, archive).split()[0] == git("ls-tree", a, task).split()[0]
    assert git("ls-tree", "-r", "--name-only", b, "spec/actual", "spec/archive").splitlines() == [report, archive]
    assert "completed" in git("show", b + ":" + report)
    ap("answer", q["requestId"], "--approve", "--run", rid)
    done = ap("resume", "--run", rid)["data"]
    assert done["status"]["gitResult"]["resultSha"] == b
    return done


def checkout():
    for crlf in [True, False]:
        project("crlf" if crlf else "substitute")
        if crlf:
            (root / ".gitattributes").write_text("*.md text eol=crlf\n")
        prepare = 'echo prepare >> "$HOME/ran"'
        if not crlf:
            prepare += "; echo changed >> " + task
        edit("autopilot.toml", "[git]", "[git]\nprepare=['/bin/sh','-c','" + prepare + "']")
        edit("bin/label", "local $/;", 'open(my $out, ">", "$ENV{HOME}/author") or die; local $/;')
        commit()
        rid = ap("add", "010")["runId"]
        result = ap("run", code=1)
        assert "assigned bytes or mode" in str(result["data"]["state"])
        actual = home / ".local/state/autopilot" / rid / "work/J1-0/author" / task
        assert actual.read_bytes() == (original.replace(b"\n", b"\r\n") if crlf else original + b"changed\n")
        assert (home / "ran").exists() != crlf
        assert not (home / "author").exists() and not ap("inbox")["data"]


def external():
    project("external")
    # The first submission omits the log. A second call must use the original path.
    edit("bin/label", "print encode_json", 'unlink $log unless exists $request->{repair};\nprint encode_json')
    (root / "spec/draft").mkdir()
    (root / "spec/draft/010-label.md").write_bytes(b"\xff")
    a = commit()
    rid = ap("add", "010")["runId"]
    run = ap("run", code=3)
    assert run["data"]["state"]["attempts"]["J1/write"] == 2
    assert run["data"]["state"]["attempts"]["J1/ship/snapshot"] == 2
    git("switch", "-qc", "other")
    (root / task).write_text("outside the queue")
    commit()
    approve(rid, a)
    assert (root / task).read_text() == "outside the queue"


def author(case):
    project(case)
    shutil.rmtree(root / "workflows")
    shutil.copy(examples / "implement/autopilot.toml", root)
    edit("autopilot.toml", "[git]", "[git]\nmaxRepairs = 1")
    (root / task).chmod(0o755)
    write(home / "bin/codex", "#!" + sys.executable + "\n" + r'''
import json, os, sys
from pathlib import Path
if "--help" in sys.argv:
    print("Usage: codex exec resume [SESSION_ID]" if sys.argv[2] == "resume" else "Commands:\n  resume\nOptions:\n  --json\n  --output-schema <FILE>")
    sys.exit()
home = Path(os.environ["HOME"])
with (home / "starts").open("a") as starts:
    print(Path.cwd(), file=starts)
data = json.load(sys.stdin)
r = data["request"]
p = Path(r["inputs"]["spec"])
assert str(p) == "spec/actual/010-label.md"
assert "ownerCriteria" in data["assignment"]["instruction"]
dst = Path("spec/archive") / p.name
log = dst.with_name("010-label-log.md")
if "resume" in sys.argv:
    assert "author-session" in sys.argv
    assert dst.is_file() and not p.exists() and (r.get("repair") or r.get("answer"))
    assert Path.cwd() == Path((home / "workspace").read_text())
else:
    (home / "workspace").write_text(str(Path.cwd()))
    dst.parent.mkdir()
    p.rename(dst)
result = dict(status="completed", message="ready", outputs={})
log.write_text("+++\nformat=1\nstate='completed'\n+++\n" + ("Revised" if "resume" in sys.argv else "First"))
if (home / "blocked").exists() and "answer" not in r:
    result = dict(status="blocked", message="Choose")
if (home / "broken").exists() and "repair" not in r:
    log.unlink()
for item in [dict(type="thread.started",thread_id="author-session"),
             dict(type="item.completed",item=dict(type="agent_message",text=json.dumps(dict(response=result)))),
             dict(type="turn.completed")]:
    print(json.dumps(item))
''')
    # Exercise the real check script without recursively building the project.
    (root / "tools").mkdir()
    shutil.copy(examples.parent / "tools/check", root / "tools/check")
    write(root / "tools/landing", "#!/bin/sh\n")
    (root / ".gitignore").write_text("/target/\n")
    write(home / "bin/cargo", """#!/bin/sh
set -eu
/usr/bin/grep -q completed spec/archive/010-label-log.md
out=${CARGO_TARGET_DIR:-target}
mkdir -p "$out"
if test -f "$out/built"; then exit 0; fi
touch "$out/built"
(cd "$out" && pwd -P) >> "$HOME/checks"
if test -f "$HOME/interrupt"; then
    /bin/mv "$HOME/interrupt" "$HOME/failed"
    exit 17
fi
""")
    # The first Git operation after verify's failure is admission of the repair.
    write(home / "bin/git", """#!/bin/sh
if test -f "$HOME/failed"; then
    /bin/mv "$HOME/failed" "$HOME/interrupted"
    kill -KILL "$PPID"
    exit 1
fi
exec /usr/bin/git "$@"
""")
    (home / case).touch()
    a = commit()
    rid = ap("add", "010")["runId"]
    if case == "interrupt":
        ap("run", code=-signal.SIGKILL)
        assert (home / "interrupted").exists()
        ap("resume", "--run", rid, code=3)
    elif case == "blocked":
        ap("run", code=3)
        q = request(rid)
        assert q["message"] == "Choose"
        (home / "reply").write_text("**yes** | 1.\n[owner] private")
        ap("answer", q["requestId"], "--file", str(home / "reply"))
        ap("resume", "--run", rid, code=3)
    else:
        ap("run", code=3)
    done = approve(rid, a)
    # A reservation interrupted before admission has no corresponding child.
    assert (home / "starts").read_text().splitlines() == [(home / "workspace").read_text()] * 2
    b = done["status"]["gitResult"]["resultSha"]
    text = git("show", b + ":" + report)
    assert "Revised" in text and "private" not in text
    targets = (home / "checks").read_text().splitlines()
    # Without a merge the author commit is checked once.
    assert len(targets) == (2 if case == "interrupt" else 1)
    assert all(not Path(target).exists() for target in targets), targets



def program_inputs(workspace):
    return f"""version=2
[execution]
queueWorkspace="{workspace}"
maxParallel=2
[sources.backlog]
adapter="specs"
directory="spec/actual"
workflow="read"
inputs.spec={{from="path"}}
inputs.body={{from="text"}}
inputs.copy={{from="file"}}
[operations.'read@1']
kind="external"
argv=['{sys.executable}', '-I', '{root / "author.py"}']
inputs.spec={{type="string"}}
inputs.body={{type="string"}}
inputs.copy={{type="string",format="artifact"}}
"""


def setup_inputs(workspace, workflow):
    (root / "autopilot.toml").write_text(program_inputs(workspace).replace('workflow="read"', f'workflow="{workflow}"'))
    (root / "workflows/publish.toml").unlink()
    (root / "workflows/read.toml").unlink()
    (root / f"workflows/{workflow}.toml").write_text("""version=1
inputs=['spec','body','copy']
[[nodes]]
id='writer'
uses='read@1'
inputs.spec={from='input.spec'}
inputs.body={from='input.body'}
inputs.copy={from='input.copy'}
""")
    (root / "author.py").write_text("""import json, sys, os
from pathlib import Path
q=json.load(sys.stdin)
i=q["inputs"]
src=Path(i['spec'])
home=Path(os.environ['HOME'])
assert i['body'].encode()==Path(i['copy']).read_bytes()
""")


def local():
    project("local")
    setup_inputs("local", "read")
    config = root / "autopilot.toml"
    saved = config.read_text()
    other = saved[saved.index("[sources."):saved.index("[operations.")].replace("backlog", "other")
    for directory in ["spec/archive/more", "SPEC/actual"]:
        if directory == "SPEC/actual" and not (root / directory).exists():
            continue
        config.write_text(saved + other.replace("spec/actual", directory))
        assert ap("available", "--source", "other", code=2)["error"]["code"] == "invalid_project"
    config.write_text(saved)
    if sys.platform == "linux":
        (root / "spec/archive").mkdir()
        (root / "spec/archive" / os.fsdecode(b"099-\xff.md")).write_bytes(b"old")
        assert [item["key"] for item in ap("available")["data"]["items"]] == ["010"]
        assert "UTF-8" in ap("add", "099", "--dry-run", code=2)["error"]["message"]
    with (root / "author.py").open("a") as f:
        f.write("""assert not src.exists()
(home/'seen').write_text(i['body'])
print(json.dumps({'status':'completed','message':str(src)}))
""")
    rid = ap("add", "010")["runId"]
    (root / task).write_bytes(b"unrelated draft")
    ap("run")
    assert (home / "seen").read_bytes() == original
    assert (root / task).read_bytes() == b"unrelated draft"
    assert ap("status", "--run", rid)["data"]["state"] == "succeeded"


def series():
    project("series")
    for key in ["009a", "012"]:
        content = original.replace(b"[2]", b"[]")
        if key == "012":
            content = content.replace(b"depends = []", b'depends = ["009a", "010"]') + b"\nSee 009a and 010.\n"
        (root / task.replace("010", key)).write_bytes(content.replace(b"010.", key.encode() + b".", 1))
    edit("autopilot.toml", 'workflow = "publish"', 'workflow = "implement"')
    with (root / "autopilot.toml").open("a") as f:
        f.write('\n[agents.codex]\nexecutor="codex"\n[implementation]\nagent="codex"\n')
    commit()
    read = ap("add", "012", "--workflow", "read", "--with-deps", "--dry-run")["data"]["plan"]
    assert [j["workflow"] for j in read["queue"]["jobs"]] == ["read"] * 3
    assert not read["queue"]["chains"] and "spec.author@1" not in read["definitions"]
    assert not ap("history")["data"]["runs"]

    setup_inputs("git", "publish")
    with (root / "autopilot.toml").open("a") as f:
        f.write("""
[git]
verify=['./tools/verify']
[operations.'approve@1']
kind='approval'
""")
    with (root / "workflows/publish.toml").open("a") as f:
        graph = (examples / "generate/workflows/review.toml").read_text()
        f.write(graph[graph.index("[[nodes]]\nid = \"snapshot\""):].replace('"edit"', '"writer"').replace("project.approve", "approve"))
    with (root / "author.py").open("a") as f:
        f.write("""assert src.read_bytes()==i['body'].encode()
key=src.name.split('-')[0]
if key=='012':
    for predecessor in ['009a', '010']:
        assert Path(f'spec/archive/{predecessor}-label-log.md').exists()
    assert Path('value').read_text()=='both'
else:
    Path('value').write_text(key)
with (home/'authors').open('a') as f:
    print(key,file=f)
dst=Path('spec/archive') / src.name
dst.parent.mkdir(exist_ok=True)
src.rename(dst)
dst.with_name(src.stem+'-log.md').write_text("+++\\nformat=1\\nstate='completed'\\n+++\\nReady")
print(json.dumps({'status':'completed','message':'ok'}))
""")
    (root / "value").write_text("initial")
    # Exercise the repository's merge policy with real commit parents.
    (root / "tools").mkdir()
    shutil.copy(examples.parent / "tools/verify", root / "tools/verify")
    write(root / "tools/check", """#!/bin/sh
set -eu
/usr/bin/git rev-parse HEAD >> "$HOME/verified"
test "$(/bin/cat value)" = both
""")
    a = commit()
    items = ap("available")["data"]["items"]
    assert [r["key"] for r in items] == ["009a", "010", "012"]
    assert items[-1]["references"] == ["009a", "010"]
    preview = ap("add", "012", "--with-deps", "--dry-run")["data"]["plan"]
    rid = ap("add", "012", "--with-deps")["runId"]
    assert ap("plan")["data"] == preview
    ap("run", code=3)
    assert set((home / "authors").read_text().splitlines()) == {"009a", "010"}

    def answer(choice="--approve", code=3):
        current = request(rid)
        ap("answer", current["requestId"], choice)
        return ap("resume", "--run", rid, code=code)

    assert request(rid)["nodeId"] == "J2/approve"
    answer()
    q = request(rid)
    assert q["subject"] == "recheck-integration", q
    tree = Path(q["workspace"])
    (tree / "value").write_text("bad")
    (tree / report).unlink()
    answer()
    q = request(rid)
    assert q["subject"] == "recheck-integration" and report in q["message"], q
    assert not (home / "verified").exists()
    (tree / report).write_text("+++\nformat=1\nstate='completed'\n+++\nUpdated")
    answer()
    assert request(rid)["subject"] == "recheck-integration"
    counts = ap("status", "--run", rid)["data"]["counts"]
    (tree / "value").write_text("both")
    answer()
    checked = (home / "verified").read_text().splitlines()
    assert len(checked) == 2 and checked[0] != checked[1]
    q = request(rid)
    assert q["nodeId"] == "J3/approve" and q["inputs"]["subject"]["value"] == checked[-1]
    current = ap("status", "--run", rid)["data"]["counts"]
    assert counts["nodes"] == current["nodes"] and current["attempts"] > counts["attempts"]
    detail = ap("inspect", "J3/candidate", "--run", rid)["data"]
    attempts = [ap("inspect", "--attempt", key, "--run", rid)["data"]
                for key in detail["nodes"]["J3/candidate"]["attemptIds"]]
    versions = [x["delivery"] for x in attempts if x["phase"] == "recheck"]
    assert [v["candidateSha"] for v in versions] == checked
    assert versions[0]["stage"] == "historical"
    prior = compare_screen(rid, q)
    assert prior["baseSha"] != a and prior["candidateSha"] == checked[-1]
    answer()
    q = request(rid)
    assert q["subject"] == "accept-criteria" and checked[-1] in q["message"]
    assert compare_screen(rid, q) == prior
    answer("--reject")
    assert ap("status")["data"]["gitResult"]["resultSha"] != checked[-1]
    assert len((home / "authors").read_text().splitlines()) == 2
    assert request(rid)["subject"] == "accept-criteria"
    answer()
    assert request(rid)["nodeId"] == "J1/approve"
    done = answer(code=0)
    b = done["data"]["status"]["gitResult"]["resultSha"]
    assert (home / "verified").read_text().splitlines() == checked
    assert sorted((home / "authors").read_text().splitlines()) == ["009a", "010", "012"]
    saved = ap("inspect", "J3", "--run", rid)["data"]["delivery"]
    assert saved["stage"] == "included"
    for k in ["candidateSha", "baseSha", "filesChanged", "additions", "deletions", "diff"]:
        assert saved[k] == prior[k]
    assert b != checked[-1]
    git("commit", "--allow-empty", "-qm", "Independent")
    assert ap("inspect", "J3", "--run", rid)["data"]["delivery"] == saved
    assert ap("status", "--run", rid)["data"]["gitResult"] == done["data"]["gitResult"]
    for row in items:
        dst = row["path"].replace("/actual/", "/archive/")
        assert git("rev-parse", a + ":" + row["path"]) == git("rev-parse", b + ":" + dst)
        assert row["revision"] == hashlib.sha256((root / row["path"]).read_bytes()).hexdigest()


def protect():
    # A real Git rename with valid headers must still be denied outside the
    # assigned source, including a files record pointing at the same document.
    for manual in [False, True]:
        project("manual" if manual else "files")
        (root / "spec/draft").mkdir()
        (root / "spec/draft/010-example.md").write_bytes(b"\xff")
        with (root / "autopilot.toml").open("a") as f:
            f.write("""
[agents.codex]
executor='codex'
[implementation]
agent='codex'
[sources.other]
adapter='files'
directory='spec/actual'
workflow='develop'
inputs.prompt={from='text'}
""")
        edit("autopilot.toml", "maxRepairs = 1", "maxRepairs = 0")
        edit("workflows/publish.toml", "maxRepairs = 1", "maxRepairs = 0")
        write(home / "bin/codex", "#!" + sys.executable + "\n" + r'''
import json, sys
from pathlib import Path
if "--help" in sys.argv:
    print("Usage: codex exec resume [SESSION_ID]" if sys.argv[2] == "resume" else "Commands:\n  resume\nOptions:\n  --json\n  --output-schema <FILE>")
    sys.exit()
prompt = json.load(sys.stdin)["request"]["inputs"]["prompt"]
if prompt == "draft":
    Path("spec/draft/010-example.md").write_text("updated")
else:
    assert "ownerCriteria" in prompt
    Path("spec/archive").mkdir()
    Path("spec/actual/010-label.md").rename("spec/archive/010-label.md")
    Path("spec/archive/010-label-log.md").write_text("+++\nformat=1\nstate='completed'\n+++\n")
print(json.dumps(dict(type="thread.started",thread_id="author-session")))
print(json.dumps(dict(type="item.completed",item=dict(type="agent_message",text='{"status":"completed","message":"ok","outputs":{}}'))))
print(json.dumps(dict(type="turn.completed")))
''')
        commit()
        if manual:
            ap("add", "--workflow", "develop", "--input", "prompt=draft")
        else:
            ap("add", "--source", "other", "010-label.md")
        result = ap("run", code=1)["data"]
        assert "protected path" in str(result["state"]), result["state"]
        assert "J1/verify" not in result["state"]["attempts"]
        assert result["status"]["gitResult"]["resultSha"] is None


with tempfile.TemporaryDirectory() as tmp:
    base = Path(tmp).resolve()
    protect()
    local()
    series()
    checkout()
    external()
    for mode in ["broken", "blocked", "interrupt"]:
        author(mode)
    print("Specs delivery OK")
