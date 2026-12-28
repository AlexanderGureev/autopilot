"""Git worktree documents, filters, outputs and staging recovery."""
import hashlib
import json
import os
import pty
from pathlib import Path
import subprocess
import sys
import tempfile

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
    (project / "workflows").mkdir(parents=True)
    (project / "inbox").mkdir()
    return project / "inbox"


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
    config = config.replace('$request->{artifactDir}/result.bin', 'result.bin').replace(
        'my $data =', 'die if exists $request->{artifactDir}; my $data =')
    assert '"./result.bin"' in config
    (project / "autopilot.toml").write_text(config + """
[execution]
queueWorkspace='git'
[sources.tasks]
adapter='specs'
directory='spec/actual'
workflow='implement'
inputs.spec={from='path'}
[agents.codex]
executor='codex'
[implementation]
agent='codex'
[git]
verify=['/usr/bin/true']
""")
    marker = home / "filter"

    (project / ".gitignore").write_text("result.bin\n")
    git("init", "-q", "-b", "main")
    git("config", "user.name", "Fixture")
    git("config", "user.email", "a@example.invalid")
    git("config", "filter.probe.clean", 'touch "$HOME/filter"; cat')
    (project / ".gitattributes").write_text("*.md filter=probe\n")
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

    # Stop the writer at the last scope check with the whole batch staged.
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
    proc = subprocess.run([cli, *add, "--json"], env=dict(env, PATH=str(base) + ":" + env["PATH"]),
                          cwd=project, capture_output=True, timeout=60)
    assert proc.returncode == -9, proc
    stage, = state.glob(".new-*")
    assert not ap("history")["data"]["runs"]
    assert {p.name for p in (stage / "artifacts").iterdir()} == {
        hashlib.sha256((inbox / name).read_bytes()).hexdigest() for name in ["outside", "other"]
    }
    # The next writer must tolerate a second interruption during rollback.
    (stage / "work").rmdir()
    proc = subprocess.run([cli, *add, "--json"], env=dict(env, PATH=str(base) + ":" + env["PATH"]),
                          cwd=project, capture_output=True, timeout=60)
    assert proc.returncode == -9 and not stage.exists(), proc
    stage, = state.glob(".new-*")
    imported = ap(*add)
    assert not stage.exists()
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
    git_documents()
    for case in ["ignored", "untracked", "damaged", "lost-owner", "intent"]:
        git_outputs(case)
    print("Git document lifecycle OK")
