"""Real file identities, child effects, Git filters and the SQLite publication boundary."""
import fcntl
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

cli = Path(sys.argv[1]).resolve()
examples = Path(__file__).resolve().parents[1] / "examples"


def ap(*args, code=0):
    proc = subprocess.run([cli, *args, "--json"], cwd=project, env=env, capture_output=True, timeout=30)
    assert proc.returncode == code, (args, proc.returncode, proc.stdout[:800], proc.stderr[-400:])
    return json.loads(proc.stdout)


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
    preview = ap("clean", "--run", rid, "--dry-run")["data"]["runs"][0]
    assert len(preview["artifacts"]) == 2
    with (state / (rid + ".access")).open("rb") as reader:
        fcntl.flock(reader, fcntl.LOCK_SH)
        ap("clean", "--run", rid, code=2)
        assert archive.read_bytes() == raw
    ap("clean", "--run", rid)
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
    ap("clean", "--run", rid)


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

    def git(*args):
        return subprocess.check_output(["/usr/bin/git", "-c", "user.name=Fixture",
                                        "-c", "user.email=a@example.invalid", *args],
                                       env=env, cwd=project).decode().strip()

    # Only clean trees are released. The project declares its generated file.
    (project / ".gitignore").write_text("result.bin\n")
    git("init", "-q", "-b", "main")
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
                          cwd=project, capture_output=True, timeout=20)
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
                          cwd=project, capture_output=True, timeout=20)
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
    ap("clean", "--run", rid)


with tempfile.TemporaryDirectory() as tmp:
    base = Path(tmp).resolve()
    home = base / 'home'
    home.mkdir()
    state = home / '.local/state/autopilot'
    env = dict(HOME=str(home), PATH='/usr/bin:/bin', TMPDIR=str(base), GIT_CONFIG_NOSYSTEM='1', GIT_ALLOW_PROTOCOL='')
    for mode in ["unstarted", "inside", "outside"]:
        failed_document(mode)
    binary_documents()
    git_documents()
    lost_repair()
    repeated_text()
    print("Document lifecycle OK")
