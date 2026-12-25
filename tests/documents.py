"""Real file identities, child effects, Git filters and the SQLite publication boundary."""
import fcntl
import hashlib
import json
import os
import pty
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time

cli = Path(sys.argv[1]).resolve()
examples = Path(__file__).resolve().parents[1] / "examples"


def ap(*args, code=0):
    proc = subprocess.run([cli, *args, "--json"], cwd=project, env=env, capture_output=True, timeout=120)
    assert proc.returncode == code, (args, proc.returncode, proc.stdout[:800], proc.stderr[-400:])
    return json.loads(proc.stdout)


def discard(rid):
    pending, = ap("clean", "--run", rid, code=3)["data"]["pending"]
    assert pending["artifacts"] and pending["nextCommand"] == ["clean", "--run", rid]
    master, slave = pty.openpty()
    try:
        proc = subprocess.Popen([cli, "clean", "--run", rid], cwd=project, env=env,
                                stdin=slave, stderr=slave, stdout=subprocess.PIPE)
        os.write(master, b"yes\n")
        out, _ = proc.communicate(timeout=60)
        assert proc.returncode == 0 and rid.encode() in out
    finally:
        os.close(master)
        os.close(slave)


def project_for(name):
    global project
    project = base / name
    (project / 'workflows').mkdir(parents=True)
    (project / 'inbox').mkdir()
    return project / 'inbox'


def failed_document(effect):
    inbox = project_for(effect)
    program = project / "process"
    program.write_text("""#!/usr/bin/perl
use JSON::PP;
local $/;
my $input = decode_json(<STDIN>)->{inputs}{prompt};
open my $copy, '>', 'seen' or die $!;
print $copy $input;
close $copy;
if ($input ne "fixed") {
    if ($input eq "outside") {
        open my $target, '>', "$ENV{HOME}/effect" or die $!;
        print $target "external";
    }
    exit 17;
}
print encode_json({status=>"completed", message=>"ok", outputs=>{}});
""")
    program.chmod(0o755)
    (project / "autopilot.toml").write_text(f"""version=2
[sources.tasks]
adapter='files'
directory='inbox'
workflow='read'
inputs.prompt={{from='text'}}
[operations.'process@1']
kind='external'
argv=['{program}']
inputs.prompt={{type='string'}}
""")
    graph = """version=1
inputs=['prompt']
[[nodes]]
id='process'
uses='process@1'
inputs.prompt={from='input.prompt'}
"""
    for name in ["read", "also"]:
        (project / f"workflows/{name}.toml").write_text(graph)
    key = inbox / 'J1'
    key.write_text(effect)
    ap("add", "--all", "--source", "tasks", "--dry-run")
    rid = ap("add", "--all")["runId"]
    root = state / rid
    if effect == "unstarted":
        good = program.read_bytes()
        program.write_text("#!/missing/interpreter\n")
    ap("run", code=1)
    if effect == "unstarted":
        program.write_bytes(good)
    else:
        assert (root / "work/J1-0/seen").read_text() == effect
        assert (home / 'effect').exists() == (effect == 'outside')
        attempt = ap('inspect', 'J1')['data']['nodes']['J1/process']
        assert attempt['diagnostics']['exitCode'] == 17, attempt
    key.write_text("fixed")
    replace = ('add', 'J1', '--source', 'tasks', '--replace')
    ap(*replace, code=2)
    ap("stop", "--run", rid)
    ap(*replace, "--workflow", "also", code=2)
    preview = ap(*replace, "--dry-run")["data"]
    assert not ap("inbox")["data"]
    if effect != "unstarted":
        assert preview["change"]["replacement"]["attempts"] == ["J1:J1/process:1"]
        request = ap(*replace)["data"]["request"]
        assert request["operation"] == "replace-assignment"
        assert request["replacement"] == preview["change"]["replacement"]
        assert ap(*replace)["data"]["request"] == request
        ap("answer", request["requestId"], "--reject")
        assert ap("queue")["data"]["jobs"][0]["generation"] == 0
        request = ap(*replace)["data"]["request"]
        ap("answer", request["requestId"], "--approve")
        assert not (root / "work/J1-1").exists()
    result = ap(*replace)["data"]
    assert result["queue"]["jobs"][0]["generation"] == 1, result
    assert not (root / "work/J1-1").exists()
    key.unlink()
    ap("resume", "--run", rid)
    assert (root / "work/J1-1/seen").read_text() == "fixed"
    assert ap("inspect", "J1", "--run", rid)["data"]["nodes"]["J1/process"]["attemptIds"] == ["J1:J1/process:2"]
    assert ap("inspect", "--attempt", "J1:J1/process:1", "--run", rid)["data"]
    ap("clean", "--run", rid)


def binary_documents():
    inbox = project_for("bytes")
    example = examples / "documents"
    config = (example / 'autopilot.toml').read_text().replace(
        "print encode_json", "unlink $data->{document} or die $!; print encode_json")
    (project / 'autopilot.toml').write_text(config)
    graph = (example / "workflows/copy.toml").read_text()
    first = graph[graph.index("[[nodes]]"):graph.index("[outputs]")]
    (project / "workflows/copy.toml").write_text(
        graph.replace("[outputs]", first.replace('"save"', '"other"') + "[outputs]") +
        'second={from="other.copy"}\n')
    assert ap("add", "--all").get("runId") is None
    assert not ap("history")["data"]["runs"]
    (inbox / "child").mkdir()
    (inbox / "child/no").write_text("nested")
    raw = bytes(range(256)) * 32769
    doc = inbox / "large.bin"
    doc.write_bytes(raw)
    digest = hashlib.sha256(raw).hexdigest()
    (inbox / "link").symlink_to(doc)
    os.mkfifo(inbox / "pipe")
    entries = ap("available")["data"]["items"]
    assert [i["key"] for i in entries] == ["large.bin", "link", "pipe"]
    assert all(i["problem"] for i in entries[1:])
    ap("add", "large.bin", "link", code=2)
    assert not ap("history")["data"]["runs"]
    accepted = ap("add", "--all")
    rid = accepted["runId"]
    assert set(accepted["data"]["change"]["excluded"]) == {"link", "pipe"}
    root = state / rid
    archive = root / "artifacts" / digest
    assert archive.read_bytes() == raw
    archive.write_bytes(b"corrupt")
    assert ap("run", code=1)["error"]["code"] == "storage"
    assert not list((root / "attempts").iterdir())
    archive.unlink()
    ap("run", code=1)
    assert not archive.exists() and doc.read_bytes() == raw
    archive.write_bytes(raw)
    doc.unlink()
    ap("run")
    for path in (root / "work/J1-0").glob("result.bin"):
        path.unlink()
    results = ap("inspect", "J1", "--run", rid)["data"]["artifacts"]
    assert [f["name"] for f in results] == ["document", "second"]
    for row in results:
        assert row["sizeBytes"] == len(raw) and row["sha256"] == digest
        assert Path(row["path"]).read_bytes() == raw
    preview = ap("clean", "--run", rid, "--dry-run")["data"]["pending"][0]
    assert len(preview["artifacts"]) == 2
    with (state / (rid + ".access")).open("rb") as reader:
        fcntl.flock(reader, fcntl.LOCK_SH)
        ap("clean", "--run", rid, code=2)
        assert archive.read_bytes() == raw
    discard(rid)
    assert not root.exists() and (inbox / "child/no").exists()


def repeated_text():
    inbox = project_for("text")
    text = b"# Task\r\n\n- 010: input\n\n"
    names = ["a.md", "b.md"]
    for name in names:
        (inbox / name).write_bytes(text)
    (project / "autopilot.toml").write_text("""version=2
[sources.tasks]
adapter="files"
directory="inbox"
workflow="write"
inputs.prompt={from="text"}
[operations.'write@1']
kind="external"
inputs.prompt={type="string"}
outputs.saved={type="string",format="artifact"}
argv=["/usr/bin/perl","-MJSON::PP","-e",'''
local $/;
my $req = decode_json(<STDIN>);
exit 17 if $req->{jobId} eq "J2" && ! -f "$ENV{HOME}/ready";
open my $f, ">", "saved" or die $!;
print $f $req->{inputs}{prompt};
close $f or die;
print encode_json({status=>"completed", message=>"ok", outputs=>{saved=>"saved"}});
''']
""")
    (project / "workflows/write.toml").write_text("""version=1
inputs=["prompt"]
[[nodes]]
id="write"
uses="write@1"
inputs.prompt={from="input.prompt"}
[outputs]
saved={from="write.saved"}
""")
    first = ap("add", "--all")
    rid = first["runId"]
    assert first["data"]["queue"] == ap("add", "--all")["data"]["queue"]
    jobs = ap("queue")["data"]["jobs"]
    assert [(j["jobId"], j["source"]["key"]) for j in jobs] == [("J1", "a.md"), ("J2", "b.md")]
    (inbox / names[0]).write_text("changed")
    ap("add", names[0], code=2)
    assert ap("available")["data"]["items"][0]["changed"]
    ap("run", code=1)
    for name in names:
        (inbox / name).unlink()
    ap("stop", "--run", rid)
    row, = ap("inspect", "J1", "--run", rid)["data"]["artifacts"]
    assert Path(row["path"]).read_bytes() == text
    ap("resume", "--run", rid, code=3)
    retry, = ap("inbox", "--run", rid)["data"]
    assert retry["retry"] and retry["jobId"] == "J2"
    ap("answer", retry["requestId"], "--approve", "--run", rid)
    (home / "ready").touch()
    ap("resume", "--run", rid)
    assert (state / rid / "work/J2-0/saved").read_bytes() == text
    assert ap("inspect", "J1", "--run", rid)["data"]["nodes"]["J1/write"]["attemptIds"] == ["J1:J1/write:1"]
    (inbox / names[0]).write_bytes(text)
    assert ap("add", "--all")["runId"] != rid
    discard(rid)


def lost_repair():
    inbox = project_for("repair")
    (inbox / "x").write_text("base")
    example = examples / "documents"
    (project / "autopilot.toml").write_text(
        (example / "autopilot.toml").read_text().replace("print encode_json",
            'open my $v, ">>", "result.bin" or die; print $v "v1"; close $v; print encode_json') +
        """
[operations."review@1"]
kind="external"
inputs.subject={type="string",format="artifact"}
outputs.accepted={type="boolean"}
argv=["/usr/bin/perl","-MJSON::PP","-MDigest::SHA=sha256_hex","-e",'''
local $/;
my $req = decode_json(<STDIN>);
my $hash = sha256_hex("basev1");
unlink "$ENV{HOME}/.local/state/autopilot/$req->{runId}/artifacts/$hash" or die;
print encode_json({status=>"completed",message=>"repair",outputs=>{accepted=>JSON::PP::false}});
''']
""")
    (project / "workflows/copy.toml").write_text(
        (example / "workflows/copy.toml").read_text().replace('id = "save"', 'id = "save"\nmaxRepairs=1') +
        """
[[nodes]]
id="review"
uses="review@1"
check=true
inputs.subject={from="save.copy"}
""")
    rid = ap("add", "--all")["runId"]
    failure = ap("run", code=1)
    assert ap("inspect", "J1", "--run", rid)["data"]["nodes"]["J1/save"]["attemptIds"] == ["J1:J1/save:1"]
    assert failure["error"]["code"] == "storage"


def gone(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return True
    return False


def until(ready):
    deadline = time.monotonic() + 60
    while not ready():
        assert time.monotonic() < deadline, "timed out"
        time.sleep(0.01)


def program_source():
    """A real program, its streams, its group and the calls it gets."""
    project_for("program")
    calls, pids = home / "calls", home / "pids"
    program = project / "issues"
    program.write_text("""#!/usr/bin/perl
use JSON::PP;
use Cwd;
use POSIX 'setsid';
$| = 1;
sub slurp { open my $f, '<:raw', shift or return ''; local $/; my $text = <$f>; $text }
my $stdin = do { local $/; <STDIN> } // '';
open my $log, '>>', "$ENV{HOME}/calls" or die;
print $log encode_json({argv=>[@ARGV], cwd=>getcwd(), stdin=>$stdin, env=>{%ENV}}), "\\n";
close $log;
my $mode = slurp('mode');
my $reply = slurp('reply');
if ($mode eq 'flood') { print STDERR 'never-record' x 1000 for 1..200 }
if ($mode eq 'endless') { print ' ' x 65536 while 1 }
if ($mode eq 'suicide') { $SIG{TERM} = 'IGNORE'; kill TERM => 0; select undef, undef, undef, 0.1 }
if ($mode eq 'killed') { kill KILL => 0; sleep 600 }
if ($mode =~ /hang|helper|escape/) {
    # The helper has to leave the group before the program exits, because
    # the rest of the group ends with it.
    pipe my $left, my $leaving or die;
    my $child = fork() // die;
    if (!$child) { setsid() if $mode =~ /escape/; close $leaving; sleep 600; exit }
    close $leaving; <$left>;
    open my $f, '>', "$ENV{HOME}/pids.new" or die;
    print $f "$$ $child"; close $f;
    rename "$ENV{HOME}/pids.new", "$ENV{HOME}/pids";
    if ($mode =~ /hang/) { select undef, undef, undef, 0.01 until -e 'release' }
}
print $reply;
exit($mode eq 'code' ? 7 : 0);
""")
    program.chmod(0o755)
    work = project / "work"
    work.write_text("""#!/bin/sh
cat > request
test ! -e "$HOME/fail" || exit 1
echo '{"status":"completed","message":"ok","outputs":{}}'
""")
    work.chmod(0o755)
    argv = ["./issues", "ready", "$HOME `id` *", "a  b", ""]
    config = f"""version=2
[sources.jira]
adapter='external'
argv={json.dumps(argv)}
workflow='fix'
inputs.issue={{from='key'}}
inputs.prompt={{from='text'}}
[sources.other]
adapter='external'
argv=['./never']
workflow='fix'
inputs.issue={{from='key'}}
inputs.prompt={{from='text'}}
[operations.'fix@1']
kind='external'
argv=['./work']
inputs.issue={{type='string'}}
inputs.prompt={{type='string',minLength=1}}
"""
    (project / "autopilot.toml").write_text(config)
    graph = """version=1
inputs=['issue','prompt']
[[nodes]]
id='fix'
uses='fix@1'
inputs.issue={from='input.issue'}
inputs.prompt={from='input.prompt'}
"""
    (project / "workflows/fix.toml").write_text(graph)
    (project / "workflows/other.toml").write_text(
        "version=1\ninputs=['one']\n[[nodes]]\nid='fix'\nuses='fix@1'\n"
        "inputs.issue={from='input.one'}\ninputs.prompt={from='input.one'}\n")

    def reply(*items, mode=""):
        records = [dict(key=key, text=text) for key, text in items]
        (project / "reply").write_text(json.dumps(dict(version=1, items=records), ensure_ascii=False))
        (project / "mode").write_text(mode)

    def called():
        rows = calls.read_text().splitlines() if calls.exists() else []
        calls.unlink(missing_ok=True)
        return [json.loads(row) for row in rows]

    def keys(answer):
        return [job["source"] and job["source"]["key"] for job in answer["data"]["queue"]["jobs"]]

    first = "Fix\r\n the \u00a0checkout\n"
    records = [("Z-101", first), ("A-20", "Fix search"), ("../a b", "x")]
    reply(*records, mode="flood")
    listed = ap("available", "--source", "jira")["data"]
    assert [item["key"] for item in listed["items"]] == ["Z-101", "A-20", "../a b"]
    assert listed["items"][0]["revision"] == hashlib.sha256(first.encode()).hexdigest()
    call, = called()
    assert call["argv"] == argv[1:] and call["stdin"] == "" and call["cwd"] == str(project)
    assert call["env"]["HOME"] == str(home) and call["env"]["AUTOPILOT_ROLE"] == "executor"
    assert call["env"]["TMPDIR"] == str(base) and "AUTOPILOT_OUTPUT_DIR" not in call["env"]
    assert "TEST_SECRET" not in call["env"]

    # Nothing but the chosen source is read, and only after the checks.
    for args in [("add", "--all"), ("add", "--all", "--source", "none"),
                 ("add", "--all", "--source", "jira", "--workflow", "other"),
                 ("add", "--source", "jira")]:
        assert ap(*args, code=2)["error"]["code"] == "invalid_request"
    ap("plan")
    ap("get", "workflows")
    ap("add", "--workflow", "fix", "--input", "issue=m", "--input", "prompt=m", "--dry-run")
    assert not called()
    one = ["--source", "jira", "--all"]
    preview = ap("add", *one, "--dry-run")["data"]["plan"]["queue"]
    assert len(called()) == 1 and not ap("history")["data"]["runs"]
    added = ap("add", *one)
    rid = added["runId"]
    assert keys(added) == ["Z-101", "A-20", "../a b"] and len(called()) == 1
    assert added["data"]["queue"]["jobs"] == preview["jobs"]

    # A bad reply is no reply. Its bytes do not leave the reader either.
    good = (project / "reply").read_bytes()
    text = b'{"version":1,"items":[%s]}'
    bad = {
        b"": "line 1", b"never-record": "line 1", good + b" 1": "trailing",
        b"\xef\xbb\xbf" + good: "line 1", b'{"version":1,"items":["never-record\xff"]}': "UTF-8 at byte 35",
        b"[]": "reply: expected object", b"null": "reply: expected object",
        b'{"version":1}': "missing field items", b'{"items":[]}': "missing field version",
        b'{"version":2,"items":[]}': "reply.version", b'{"version":1.0,"items":[]}': "reply.version",
        b'{"version":"1","items":[]}': "reply.version", b'{"version":1,"items":{}}': "reply.items",
        b'{"version":1,"items":[],"never-record":1}': "unexpected field",
        b'{"version":1,"version":1,"items":[]}': "reply.version: duplicate",
        text % b'["Z-101","never-record"]': "items[0]: expected object",
        text % b'{"key":"a"}': "items[0]: missing field text",
        text % b'{"key":"a","text":"b","never-record":1}': "items[0]: unexpected field",
        text % b'{"key":"a","text":"b","text":"never-record"}': "items[0].text: duplicate",
        text % b'{"key":1,"text":"never-record"}': "items[0]: expected strings",
        text % b'{"key":"a","text":null}': "items[0]: expected strings",
        text % b'{"key":"","text":"b"}': "items[0].key",
        text % b'{"key":"a\\u0000","text":"b"}': "items[0].key",
        text % b'{"key":"a","text":"\\ud800"}': "malformed",
        text % b'{"key":"a","text":"b"},{"key":"\\u0061","text":"never-record"}': "items[1].key: duplicate",
    }
    before = ap("queue")["data"]
    for body, reason in bad.items():
        (project / "reply").write_bytes(body)
        error = ap("add", *one, code=1)["error"]
        assert error["code"] == "runtime" and "Source jira" in error["message"], error
        assert reason in error["message"] and "never-record" not in error["message"], (body, error)
    assert len(called()) == len(bad)
    reply(("N-1", "new"), mode="code")
    error = ap("add", *one, code=1)["error"]
    assert error["code"] == "runtime" and "code 7" in error["message"], error
    reply(("N-1", "new"), mode="endless")
    error = ap("add", *one, code=1)["error"]
    assert error["code"] == "runtime" and "8388608" in error["message"], error
    # A bound of the whole reply, not of one record.
    reply(("N-1", "x" * (8 * 1024 * 1024 - 60)))
    left = 8 * 1024 * 1024 - (project / "reply").stat().st_size
    with (project / "reply").open("a") as out:
        out.write(" " * left)
    assert "limit 131072" in ap("available", "--source", "jira")["data"]["items"][0]["problem"]
    with (project / "reply").open("a") as out:
        out.write(" ")
    assert ap("available", "--source", "jira", code=1)["error"]["code"] == "runtime"
    assert ap("queue")["data"] == before
    called()

    # A helper that keeps the pipe cannot hold the reply or outlive it.
    reply(*records, mode="helper")
    ap("available", "--source", "jira")
    until(lambda: all(gone(int(pid)) for pid in pids.read_text().split()))
    # One that has left the group stays, but nobody waits for its pipe.
    reply(*records, mode="escape")
    assert len(ap("available", "--source", "jira")["data"]["items"]) == 3
    os.kill(int(pids.read_text().split()[1]), signal.SIGKILL)
    # A program may signal its own group, the guardian included.
    reply(*records, mode="suicide")
    assert len(ap("available", "--source", "jira")["data"]["items"]) == 3
    reply(*records, mode="killed")
    error = ap("available", "--source", "jira", code=1)["error"]
    assert error["code"] == "runtime" and "signal 9" in error["message"], error
    called()

    def reading(*args):
        pids.unlink(missing_ok=True)
        (project / "release").unlink(missing_ok=True)
        proc = subprocess.Popen([cli, *args, "--json"], cwd=project, env=env,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        until(pids.exists)
        return proc, [int(pid) for pid in pids.read_text().split()]

    reply(("N-1", "new"), mode="hang")
    for number in [signal.SIGINT, signal.SIGTERM, signal.SIGHUP, signal.SIGKILL]:
        for command in [["add", *one], ["available", "--source", "jira"]]:
            proc, group = reading(*command)
            proc.send_signal(number)
            out, _ = proc.communicate(timeout=60)
            until(lambda: all(gone(pid) for pid in group))
            if number != signal.SIGKILL:
                assert proc.returncode == 1 and json.loads(out)["error"]["code"] == "runtime", out
    reply(("N-1", "new"), mode="escape-hang")
    proc, (leader, helper) = reading("add", *one)
    proc.send_signal(signal.SIGINT)
    proc.communicate(timeout=60)
    assert proc.returncode == 1 and gone(leader) and not gone(helper)
    os.kill(helper, signal.SIGKILL)
    assert ap("queue")["data"] == before

    # The queue is free for others meanwhile. A stale reading is not repeated.
    # A listing writes nothing, so it has no reason to refuse.
    called()
    reply(("N-1", "new"), mode="hang")
    for command, move, code in [(["add", *one], ["J3", "--first"], 2),
                                (["available", "--source", "jira"], ["J1", "--first"], 0)]:
        proc, _ = reading(*command)
        ap("move", *move)
        (project / "release").touch()
        out, _ = proc.communicate(timeout=60)
        answer = json.loads(out)
        assert proc.returncode == code, out
        assert code == 0 or answer["error"]["code"] == "version_conflict", out
        assert len(called()) == 1
    ap("move", "J3", "--first")
    moved = ap("queue")["data"]
    assert [job["jobId"] for job in moved["jobs"]] == ["J3", "J1", "J2"]

    # The queue keeps its command. The file on the disk may name another one.
    (project / "autopilot.toml").write_text(config.replace('"ready"', '"later"'))
    reply(("N-1", "new"), *records)
    added = ap("add", *one)
    assert keys(added) == ["../a b", "Z-101", "A-20", "N-1"]
    call, = called()
    assert call["argv"][0] == "ready"

    # The run needs neither the program nor its service.
    (home / "fail").touch()
    kept = home / "issues"
    program.rename(kept)
    ap("run", code=1)
    ap("stop", "--run", rid)
    ap("status")
    (home / "fail").unlink()
    assert not called()
    request = json.loads((state / rid / "work/J1-0/request").read_text())
    assert request["inputs"] == dict(issue="Z-101", prompt=first)
    ap("cancel", "--run", rid)

    # A new queue takes its settings from the disk. They may change as well.
    shutil.copy(kept, program)
    reply(("N-1", "new"), mode="hang")
    proc, _ = reading("add", *one)
    (project / "autopilot.toml").write_text(config)
    (project / "release").touch()
    out, _ = proc.communicate(timeout=60)
    assert proc.returncode == 2 and json.loads(out)["error"]["code"] == "version_conflict", out
    assert len(called()) == 1 and len(ap("history")["data"]["runs"]) == 1
    error = ap("available", "--source", "other", code=1)["error"]
    assert error["code"] == "missing_tool" and "other" in error["message"], error
    (project / "never").write_text("#!/missing/interpreter\n")
    (project / "never").chmod(0o755)
    assert ap("available", "--source", "other", code=1)["error"]["code"] == "missing_tool"
    ap("clean", "--run", rid)


def git(*args):
    return subprocess.check_output(["/usr/bin/git", *args], env=env, cwd=project).decode().strip()


def git_outputs(case):
    """The workspace and the stored copy can change independently after a step."""
    project_for(case)
    original = b"saved\n"
    digest = hashlib.sha256(original).hexdigest()
    if case in ("ignored", "intent"):
        (project / ".gitignore").write_text("report.md\n")
    (project / "autopilot.toml").write_text("""version=2
[execution]
queueWorkspace="git"
[operations."save@1"]
kind="external"
outputs.file={type="string", format="artifact"}
argv=["/bin/sh","-ec",'''
cat >/dev/null
echo saved > report.md
echo '{"status":"completed","message":"ok","outputs":{"file":"report.md"}}'
''']
[operations."edit@1"]
kind="command"
argv=["/bin/sh","edit"]
""")
    (project / "workflows/save.toml").write_text("""version=1
[[nodes]]
id="save"
uses="save@1"
[[nodes]]
id="edit"
uses="edit@1"
after=["save"]
""")
    edit = {
        "lost-owner": 'mv ../author.owned "$HOME/lost-marker"',
        "damaged": f"echo edited > ../../../artifacts/{digest}",
        "intent": "git add -N -f report.md",
    }.get(case, "echo edited > report.md")
    (project / "edit").write_text(edit + "\n")
    git("init", "-q", "-b", "main")
    git("config", "user.name", "Fixture")
    git("config", "user.email", "a@example.invalid")
    git("add", ".")
    git("commit", "-qm", "base")
    rid = ap("add", "--workflow", "save")["runId"]
    root = state / rid
    file = root / "work/J1-0/author/report.md"
    if case in ("damaged", "lost-owner"):
        result = ap("run", code=1)["data"]
        reason = "damaged artifact" if case == "damaged" else "missing ownership"
        assert reason in result["state"]["nodes"]["@cleanup/J1"]["reason"], result["status"]
        assert file.read_bytes() == original
        assert ap("status", "--run", rid)["data"]["state"] == "attention"
    else:
        assert ap("run")["data"]["status"]["state"] == "succeeded"
        assert file.read_bytes() == (original if case == "intent" else b"edited\n")
        assert (root / "artifacts" / digest).read_bytes() == original
        ap("clean", "--run", rid, code=3)
    assert len(git("worktree", "list").splitlines()) == 2


def git_documents():
    inbox = project_for("project")
    example = examples / "documents"
    # The later writer sorts first. Release the checkout only on evidence
    # for its bytes, even though the job exports the original artifact.
    graph = (example / "workflows/copy.toml").read_text()
    (project / "workflows/copy.toml").write_text(graph + """
[[nodes]]
id="another"
uses="copy@1"
inputs.document={from="save.copy"}
inputs.label={value="revision"}
""")
    config = (example / "autopilot.toml").read_text().replace(
        "print encode_json", '''if ($data->{label} eq "revision") {
    open my $f, ">>", "result.bin" or die $!; print $f "!"; close $f;
}
print encode_json''').replace('copy=>"result.bin"', 'copy=>"./result.bin"')
    assert '"./result.bin"' in config
    (project / "autopilot.toml").write_text(config + """
[execution]
queueWorkspace='git'
[sources.tasks]
adapter='specs'
directory='spec/actual'
workflow='implement'
inputs.spec={from='path'}
[implementation]
executor='codex'
[git]
verify=['/usr/bin/true']
""")
    marker = home / "filter"

    (project / ".gitignore").write_text("result.bin\n")
    git("init", "-q", "-b", "main")
    git("config", "user.name", "Fixture")
    git("config", "user.email", "a@example.invalid")
    git("config", "filter.probe.clean", 'touch "$HOME/filter"; cat')
    (project / ".gitattributes").write_text('*.md filter=probe\n')
    header = "+++\nformat=1\ndepends=[]\nownerCriteria=[]\n+++\n"
    tasks = project / "spec/actual"
    tasks.mkdir(parents=True)
    (tasks / "010-a.md").write_text(header + "# 010. First\n")
    latest = tasks / "020-b.md"
    latest.write_text(header + "# 020. Second\n")
    (inbox / "outside").write_text("old")
    git("add", ".")
    git("commit", "-qm", "A")
    original = git("rev-parse", "HEAD")
    marker.unlink()
    latest.write_text(header + "# 020. Different\n")
    ap("available", code=2)
    assert ap("available", "--source", "tasks")["data"]["items"][-1]["problem"]
    ap("plan")
    ap("add", "--source", "tasks", "010", "--dry-run")
    ap("add", "--source", "tasks", "010", "020", "--dry-run", code=2)
    assert not marker.exists()
    git("add", "spec")
    marker.unlink()
    latest.write_text(header + "# 020. Second\n")
    ap("add", "--source", "tasks", "020", "--dry-run", code=2)
    assert not marker.exists()
    git("restore", "--staged", "spec")
    (inbox / "outside").write_text("new")
    (inbox / "other").write_text("not tracked")

    # Kill the writer at the last scope check with the whole batch staged.
    shim = base / "git"
    shim.write_text("""#!/bin/sh
case "$*" in
  *--show-toplevel*)
    for f in "$HOME"/.local/state/autopilot/.new-*/artifacts/*; do
      if test -f "$f" && test -d "${f%/artifacts/*}/work"; then kill -KILL "$PPID"; exit 1; fi
    done ;;
esac
exec /usr/bin/git "$@"
""")
    shim.chmod(0o755)
    add = ["add", "--source", "documents", "--all"]
    proc = subprocess.run([cli, *add, "--json"], env=dict(env, PATH=str(base)+":"+env["PATH"]),
                          cwd=project, capture_output=True, timeout=60)
    assert proc.returncode == -9, proc
    stage, = state.glob(".new-*")
    assert not ap("history")["data"]["runs"]
    assert {p.name for p in (stage / "artifacts").iterdir()} == {
        hashlib.sha256((inbox / name).read_bytes()).hexdigest() for name in ["outside", "other"]
    }
    # The next writer must tolerate a second interruption during rollback,
    # and must preserve a foreign entry in an unrelated staging directory.
    (stage / "work").rmdir()
    proc = subprocess.run([cli, *add, "--json"], env=dict(env, PATH=str(base)+":"+env["PATH"]),
                          cwd=project, capture_output=True, timeout=60)
    assert proc.returncode == -9 and not stage.exists(), proc
    stage, = state.glob(".new-*")
    foreign = stage / "artifacts/.tmp-foreign"
    foreign.write_text("unconfirmed")
    imported = ap(*add)
    assert foreign.read_text() == "unconfirmed"
    rid = imported["runId"]
    for job in imported["data"]["queue"]["jobs"]:
        data = (inbox / job["source"]["key"]).read_bytes()
        assert job["source"]["revision"] == hashlib.sha256(data).hexdigest()

    latest.write_text(header + "# 020. New head\n")
    git("commit", "-qam", "B")
    marker.unlink()
    preview = ap("add", "--source", "tasks", "020", "--dry-run")["data"]["plan"]["queue"]
    assert preview["target"]["base"] == original
    assert preview["editions"]["J3"]["text"] == header + "# 020. Second\n"
    assert not marker.exists()
    ap("run")
    assert len(git("worktree", "list").splitlines()) == 1
    assert ap("inspect", "J1", "--run", rid)["data"]["artifacts"]
    discard(rid)


def private_materials():
    """A program may do anything in its own directories. The run must stay removable."""
    inbox = project_for("private")
    outside = home / "outside"
    outside.write_text("preserve")
    program = project / "process"
    program.write_text(f"""#!/bin/sh
set -eu
cat >/dev/null
rm -rf ./* ./.[!.]*
mkdir -p env/bin cache/closed
ln -s "{outside}" env/bin/python
ln -s missing env/dangling
echo shared > one
ln one two
mkfifo pipe
printf x > "$(printf 'raw\\377')" 2>/dev/null || :
echo kept > cache/closed/file
chmod 500 cache
chmod 0 cache/closed
echo note > "$AUTOPILOT_OUTPUT_DIR/notes"
test "$PROJECT_TOKEN $LANG $HTTPS_PROXY" = "private-token C.UTF-8 http://proxy.invalid"
test -z "${{TEST_SECRET-}}${{UNSET_TOKEN-}}"
ln -s "{outside}" "$AUTOPILOT_OUTPUT_DIR/link"
printf '{{"status":"completed","message":"ok","outputs":{{}}}}'
""")
    program.chmod(0o755)
    (project / "autopilot.toml").write_text(f"""version=2
[execution]
env=['PROJECT_TOKEN','UNSET_TOKEN']
[sources.tasks]
adapter='files'
directory='inbox'
workflow='read'
inputs.prompt={{from='text'}}
[operations.'process@1']
kind='external'
argv=['{program}']
inputs.prompt={{type='string'}}
""")
    (project / "workflows/read.toml").write_text("""version=1
inputs=['prompt']
[[nodes]]
id='first'
uses='process@1'
inputs.prompt={from='input.prompt'}
[[nodes]]
id='second'
uses='process@1'
inputs.prompt={from='input.prompt'}
after=['first']
""")
    program.write_text(program.read_text().replace("rm -rf", "chmod -R u+rwx . ; rm -rf", 1))
    (inbox / "note").write_text("text")
    rid = ap("add", "--all", "--source", "tasks")["runId"]
    # The network, the language and what the project names reach a program.
    env.update(LANG="C.UTF-8", HTTPS_PROXY="http://proxy.invalid", PROJECT_TOKEN="value")
    try:
        ap("run", code=1)
        env["PROJECT_TOKEN"] = "private-token"
        ap("resume", "--run", rid, code=3)
        question = ap("inbox")["data"][0]["requestId"]
        ap("answer", question, "--approve")
        ap("resume", "--run", rid)
        for file in [state / "runs.sqlite3", *(state / rid / "attempts").glob("*/std*")]:
            assert b"private-token" not in file.read_bytes()
    finally:
        for name in ["LANG", "HTTPS_PROXY", "PROJECT_TOKEN"]:
            del env[name]
    work = state / rid / "work/J1-0"
    assert (work / "env/bin/python").is_symlink() and not (work / ".autopilot-owner").exists()
    preview = ap("clean", "--run", rid, "--dry-run")["data"]["runs"][0]
    assert preview["sizeBytes"] == ap("history")["data"]["runs"][0]["sizeBytes"]
    # Another directory at the same path is still not ours to delete.
    saved = base / "job"
    work.rename(saved)
    work.mkdir()
    ap("clean", "--run", rid, code=2)
    work.rmdir()
    saved.rename(work)
    ap("clean", "--run", rid)
    assert not (state / rid).exists() and not list(state.glob(".clean-*"))
    assert outside.read_text() == "preserve"


def standard_directories():
    """Dotfiles link ~/.local, and XDG moves it. Earlier runs keep their place."""
    project_for("linked")
    shutil.copytree(examples / "checks", project, dirs_exist_ok=True)
    usual, target = home, base / "dotfiles"
    owner = base / "owner"
    target.mkdir()
    owner.mkdir()
    (owner / ".local").symlink_to(target)
    moved = base / "moved"
    try:
        env["HOME"] = str(owner)
        first = ap("run", "--workflow", "checks")["runId"]
        assert (target / "state/autopilot/runs.sqlite3").is_file() and list(target.glob("share/autopilot/versions/*"))
        env["XDG_STATE_HOME"] = str(moved)
        assert ap("history")["data"]["runs"][0]["runId"] == first and not moved.exists()
        env["HOME"] = str(base / "fresh")
        (base / "fresh").mkdir()
        second = ap("run", "--workflow", "checks")["runId"]
        assert (moved / "autopilot" / second).is_dir() and not (base / "fresh/.local/state").exists()
        ap("clean", "--run", second)
        # Our own directory is never a link, wherever its parent is.
        (moved / "autopilot").rename(base / "real")
        (moved / "autopilot").symlink_to(base / "real")
        assert "symlink" in ap("history", code=1)["error"]["message"]
    finally:
        env["HOME"] = str(usual)
        env.pop("XDG_STATE_HOME", None)


with tempfile.TemporaryDirectory() as tmp:
    base = Path(tmp).resolve()
    home = base / 'home'
    home.mkdir()
    state = home / '.local/state/autopilot'
    env = dict(HOME=str(home), PATH='/usr/bin:/bin', TMPDIR=str(base), TEST_SECRET='private', GIT_CONFIG_NOSYSTEM='1', GIT_ALLOW_PROTOCOL='')
    for mode in ["unstarted", "inside", "outside"]:
        failed_document(mode)
    binary_documents()
    private_materials()
    standard_directories()
    git_documents()
    for case in ["ignored", "untracked", "damaged", "lost-owner", "intent"]:
        git_outputs(case)
    lost_repair()
    repeated_text()
    program_source()
    print("Document lifecycle OK")
