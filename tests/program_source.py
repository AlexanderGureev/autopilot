"""External program source streams, process groups and interruption."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time

cli = Path(sys.argv[1]).resolve()


def ap(*args, code=0):
    proc = subprocess.run([cli, *args, "--json"], cwd=project, env=env, capture_output=True, timeout=120)
    assert proc.returncode == code, (args, proc.returncode, proc.stdout[:800], proc.stderr[-400:])
    return json.loads(proc.stdout)


def project_for(name):
    global project
    project = base / name
    (project / "workflows").mkdir(parents=True)
    (project / "inbox").mkdir()
    return project / "inbox"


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
if ($mode eq 'term-group') { $SIG{TERM} = 'IGNORE'; kill TERM => 0; select undef, undef, undef, 0.1 }
if ($mode eq 'terminated') { kill KILL => 0; sleep 600 }
if ($mode =~ /hang|helper|detached/) {
    # The helper has to leave the group before the program exits, because
    # the rest of the group ends with it.
    pipe my $left, my $leaving or die;
    my $child = fork() // die;
    if (!$child) { setsid() if $mode =~ /detached/; close $leaving; sleep 600; exit }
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
    argv = ["./issues", "ready", "literal 'q' \"$HOME\"; *", "a  b", ""]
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
    reply(*records, mode="detached")
    assert len(ap("available", "--source", "jira")["data"]["items"]) == 3
    os.kill(int(pids.read_text().split()[1]), signal.SIGKILL)
    # A program may signal its own group, the guardian included.
    reply(*records, mode="term-group")
    assert len(ap("available", "--source", "jira")["data"]["items"]) == 3
    reply(*records, mode="terminated")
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
    reply(("N-1", "new"), mode="detached-hang")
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


with tempfile.TemporaryDirectory() as tmp:
    base = Path(tmp).resolve()
    home = base / "home"
    home.mkdir()
    state = home / ".local/state/autopilot"
    env = dict(
        HOME=str(home),
        PATH="/usr/bin:/bin",
        TMPDIR=str(base),
        TEST_SECRET="private",
        GIT_CONFIG_NOSYSTEM="1",
        GIT_ALLOW_PROTOCOL="",
    )
    program_source()
    print("Program source OK")
