"""Process, TTY and SQLite invariants that the virtual runtime cannot observe."""
import errno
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
import signal
import socket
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
    # Only in this copy, make the serialized history, summary details and
    # private receipts incompatible in BOTH directions, and also build a second
    # executable of the exact same version with different bytes.
    source = root / "fixture"
    source.mkdir()
    shutil.copytree(ROOT / "src", source / "src")
    # The older demo reads another key and has its own tool requirements.
    shutil.copytree(ROOT / "examples", source / "examples")
    tasks = source / "examples/feature/tasks"
    (tasks / "010-json.txt").rename(tasks / "old-json.txt")
    demos = source / "src/app/demo/catalog.rs"
    demos.write_text(demos.read_text().replace("010-json.txt", "old-json.txt")
                     .replace('tools: &["python3"]', 'tools: &["python3", "sh"]', 1))
    for path in ("locales", "scenarios", "tools", "tests"):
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
    # Its plans have the former version, and its summaries name the planned
    # order when the series is empty and rename a non-shared detail field.
    assert text.count("PLAN_VERSION: u8 = 3;") == 1
    model.write_text(text.replace("PLAN_VERSION: u8 = 3;", "PLAN_VERSION: u8 = 2;"))
    view = source / "src/app/view.rs"
    text = view.read_text()
    assert text.count("order: self.accepted(),") == 1
    assert text.count("    pub waits: Map<Vec<WaitReason>>,") == 1
    text = text.replace(
        "order: self.accepted(),",
        "order: { let a = self.accepted(); if a.is_empty() { queue.map_or_else(Vec::new, |q| q.jobs.iter().map(|j| j.job_id.clone()).collect()) } else { a } },",
    )
    text = text.replace(
        "    pub waits: Map<Vec<WaitReason>>,",
        '    #[serde(rename = "waitDetails")]\n    pub waits: Map<Vec<WaitReason>>,',
    )
    view.write_text(text)

    # Incompatible private delivery receipts in SQLite.
    storage = source / "src/storage.rs"
    text = storage.read_text()
    old_read = 'serde_json::from_str(&text).map_err(error)?,'
    old_write = 'let text = serde_json::to_string(delivery).map_err(error)?;'
    assert text.count(old_read) == 1 and text.count(old_write) == 1
    text = text.replace(
        old_read,
        '{ #[derive(serde::Deserialize)] struct Alt { v2: Delivery } serde_json::from_str::<Alt>(&text).map_err(error)?.v2 },',
    )
    text = text.replace(
        old_write,
        '#[derive(serde::Serialize)] struct Alt<\'a> { v2: &\'a Delivery } let text = serde_json::to_string(&Alt { v2: delivery }).map_err(error)?;',
    )
    storage.write_text(text)

    # A setting of the project that this build does not know.
    settings = source / "src/core/source.rs"
    text = settings.read_text()
    assert text.count("    pub milestones: Vec<Milestone>,") == 1
    settings.write_text(text.replace(
        "    pub milestones: Vec<Milestone>,",
        '    #[serde(rename = "otherMilestones")]\n    pub milestones: Vec<Milestone>,',
    ))

    # Incompatible private process receipts under attempts/*/result.
    receipt_rs = source / "src/app/receipt.rs"
    text = receipt_rs.read_text()
    old_pub = 'publish(&dir.join("result"), &(run, saved)).map_err(|e| e.to_string())'
    old_rec = 'let Some((id, result)) = read::<(String, Event)>(&dir.join("result"))'
    assert text.count(old_pub) == 1 and text.count(old_rec) == 1
    text = text.replace(
        old_pub,
        'publish(&dir.join("result"), &(run, "alt-process-receipt", saved)).map_err(|e| e.to_string())',
    )
    text = text.replace(
        old_rec,
        'let Some((id, _tag, result)) = read::<(String, String, Event)>(&dir.join("result"))',
    )
    receipt_rs.write_text(text)

    # Incompatible private Git action receipt payload under git/<hash>, keeping
    # the shared outer (run, attempt, payload) ownership header.
    git_rs = source / "src/git.rs"
    text = git_rs.read_text()
    old_git_pub = '&(&self.run, &a.attempt_id, (ctx.scope.work.phase, &result)),'
    old_git_rec = 'if let Some((run, attempt, (phase, result))) =\n            receipt::read::<(String, String, (Phase, Outcome))>(&ctx.receipt()).map_err(error)?'
    assert text.count(old_git_pub) == 1 and text.count(old_git_rec) == 1
    text = text.replace(
        old_git_pub,
        '&(&self.run, &a.attempt_id, serde_json::json!({"altPhase": ctx.scope.work.phase, "altOutcome": &result})),',
    )
    text = text.replace(
        old_git_rec,
        '#[derive(serde::Deserialize)] #[serde(rename_all = "camelCase")] struct AltGit { alt_phase: Phase, alt_outcome: Outcome }\n        if let Some((run, attempt, AltGit { alt_phase: phase, alt_outcome: result })) =\n            receipt::read::<(String, String, AltGit)>(&ctx.receipt()).map_err(error)?',
    )
    git_rs.write_text(text)

    primary = cli.with_name("ap-fixture")
    clone = cli.with_name("ap-fixture-clone")
    # Build once without the feature for a same-version executable with
    # different bytes, then once with pinned-fixture for the primary binary.
    subprocess.run(["/usr/bin/nice", "-n", "19", os.environ["CARGO"], "build", "--offline", "--locked",
                    "--bin", "ap-fixture",
                    "--target-dir", cli.parent.parent], cwd=source, check=True)
    shutil.move(primary, clone)
    subprocess.run(["/usr/bin/nice", "-n", "19", os.environ["CARGO"], "build", "--offline", "--locked",
                    "--features", "pinned-fixture", "--bin", "ap-fixture",
                    "--target-dir", cli.parent.parent], cwd=source, check=True)
    assert hashlib.sha256(primary.read_bytes()).hexdigest() != hashlib.sha256(clone.read_bytes()).hexdigest()
    return primary, clone


def git(project, *args):
    subprocess.run(["/usr/bin/git", *args], env=site.env, cwd=project, check=True, stdout=subprocess.PIPE)


# The queue commits as well. Without its own author the repository would
# depend on the account and the host name of the machine.
def init(project):
    git(project, "init", "-q", "-b", "main")
    git(project, "config", "user.name", "fixture")
    git(project, "config", "user.email", "local@example.org")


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
        with (path / "autopilot.toml").open("a") as out:
            out.write('\n[execution]\nqueueWorkspace="git"\n')
        init(path)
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


def unlocked(path):
    fd = os.open(path, os.O_RDONLY)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        return True
    except BlockingIOError:
        return False
    finally:
        os.close(fd)


def free(run_id):
    return unlocked(site.state / f"{run_id}.access")


def watch(path, run_id, expected, columns=110, keys=b""):
    return screen(path, ["watch", "--run", run_id], expected, columns, keys)


def screen(path, args, expected, columns=110, keys=b"", env=None):
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 30, columns, 0, 0))
    process = subprocess.Popen([site.ap, *args], cwd=path,
                               env=dict(env or site.env, TERM="xterm"), stdin=slave, stdout=slave, stderr=slave)
    os.close(slave)
    deadline = time.monotonic() + 60
    seen = b""
    while expected.encode() not in seen:
        assert select.select([master], [], [], max(0, deadline - time.monotonic()))[0], seen
        seen += os.read(master, 16384)
        os.write(master, keys)
        keys = b""
    return process, master


def blocked_catalog(path, *args):
    config = path / ("workflows/checks.toml" if args == ("run",) else "autopilot.toml")
    source = config.read_bytes()
    config.unlink()
    os.mkfifo(config)
    child = start(path, *args)
    deadline = time.monotonic() + 60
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


# A virtual execution cannot see actual cwd, argv, inode substitution,
# registered worktrees, or which bytes a second process opens after a crash.
def workspaces():
    path = project("workspaces")
    config = path / "autopilot.toml"
    with config.open("a") as out:
        out.write("""
[operations."inspect@1"]
kind="external"
argv=["./tool","./literal"]
inputs.text={type="string"}
inputs.file={type="string",format="artifact"}
outputs.cwd={type="string"}
""")
    (path / "workflows/item.toml").write_text("""version=1
inputs=["text","file"]
outputs.cwd={from="read.cwd"}
[[nodes]]
id="read"
uses="inspect@1"
inputs.text={from="input.text"}
inputs.file={from="input.file"}
""")
    tool = path / "tool"
    tool.write_text(r'''#!/usr/bin/perl
use Cwd qw(getcwd);
use JSON::PP;
my $data=decode_json(do {local $/; <STDIN>});
my $cwd=getcwd();
die unless $data->{version}==1 && $data->{workspace} eq $cwd && $ARGV[0] eq "./literal";
die unless $data->{inputs}->{text} eq ("a"x8192);
open my $file,"<",$data->{inputs}->{file} or die;
die unless <$file> eq "original";
unless (-e ".git") {
open my $marker,">>","observed" or die;
print $marker $data->{jobId},"\n";
close $marker;
}
while (-e "$ENV{HOME}/hold-item") { select undef,undef,undef,0.01; }
if (-e "$ENV{HOME}/ask-me" && !exists $data->{answer}) {
    print encode_json({status=>"blocked",message=>"continue?"});
} else {
    print encode_json({status=>"completed",message=>"ok", outputs=>{cwd=>$cwd}});
}
''')
    tool.chmod(0o755)
    payload = path / "document"
    payload.write_text("original")
    args = ("--workflow", "item", "--input", "text=" + "a"*8192, "--input", "file=document")
    isolated = dict(site.env, PATH=str(path / "no-git"))

    def local(*args, **kw):
        return run(path, *args, env=isolated, **kw)

    # Nesting inside a saved action must not change the JSON type or depth.
    with config.open("a") as out:
        out.write(r"""
[operations."json@1"]
kind="external"
argv=["/usr/bin/perl","-e",'local $/; <STDIN>; open(my $f,"<","$ENV{HOME}/reply") or die; print <$f>']
inputs.obj={type="object",const={"$serde_json::private::Number"="1",nested={"$serde_json::private::Number"="1"}}}
inputs.seq={type="array"}
inputs.n={type="number",minimum=0.25}
outputs.obj={type="object"}
outputs.seq={type="array"}
outputs.n={type="number"}
""")
    (path/"workflows/json.toml").write_text("""version=1
inputs=["obj","seq","n"]
[[nodes]]
id="echo"
uses="json@1"
inputs.obj={from="input.obj"}
inputs.seq={from="input.seq"}
inputs.n={from="input.n"}
[[nodes]]
id="again"
uses="json@1"
inputs.obj={from="echo.obj"}
inputs.seq={from="echo.seq"}
inputs.n={from="echo.n"}
when={from="echo.obj",eq={"$serde_json::private::Number"="1",nested={"$serde_json::private::Number"="1"}}}
""")
    (path/"workflows/literal.toml").write_text("""version=1
[[nodes]]
id="literal"
uses="json@1"
inputs.obj={value={"$serde_json::private::Number"="1",nested={"$serde_json::private::Number"="1"}}}
inputs.n={value=0.25}
inputs.seq={value=[]}
""")
    key="$serde_json::private::Number"
    item={key:"1", "nested":{key:"1"}}
    seq="["*127+"1"+"]"*127
    values=("--workflow","json","--input","obj="+json.dumps(item),"--input","seq="+seq,"--input")
    assert local("add",*values,"n="+json.dumps({key:"1"}),code=2)["error"]["code"]=="invalid_request"
    too_deep = [v.replace(seq, "["+seq+"]") for v in values]
    assert local("add", *too_deep, "n=1", code=2)["error"]["code"] == "invalid_request"
    number="12345678901234567890.123456789"
    rid=local("add",*values,"n="+number)["runId"]
    observed=local("plan")["data"]["inputs"]
    assert observed["J1/obj"]==item and observed["J1/seq"]==json.loads(seq)
    # SQLite, the attempt receipt and a downstream request add nesting around
    # arbitrary JSON. Each port must survive with its original type and keys.
    output = dict(obj=item, seq=json.loads(seq), n=123456789012345678901234567890)
    reply = site.home / "reply"
    reply.write_text(json.dumps(dict(status="completed", message="ok", outputs=output)))
    local("run")
    def issued_inputs(node):
        attempts = local("inspect", node, "--run", rid)["data"]["nodes"][node]["attemptIds"]
        return local("inspect", "--run", rid, "--attempt", attempts[-1])["data"]["inputs"]
    passed = issued_inputs("J1/again")
    assert {key: port["value"] for key, port in passed.items()} == output
    observed = issued_inputs("J1/echo")
    assert observed["obj"]["value"]==item and observed["seq"]["value"]==json.loads(seq)
    local("clean","--run",rid)

    rid = local("run", "--workflow", "literal")["runId"]
    literal = issued_inputs("literal")
    assert literal["obj"]["value"] == item and literal["n"]["value"] == 0.25
    local("clean", "--run", rid)

    output["n"] = {key: "123"}
    reply.write_text(json.dumps(dict(status="completed", message="ok", outputs=output)))
    failed = local("run", *values, "n=5", code=1)
    assert "outputs.n" in failed["data"]["state"]["nodes"]["echo"]["reason"]
    assert "again" not in failed["data"]["state"]["attempts"]
    rejected = failed["runId"]
    local("cancel", "--run", rejected)
    local("clean", "--run", rejected)
    reply.unlink()

    direct = local("run", *args)
    assert direct["data"]["state"]["result"]["outputs"]["cwd"]["value"] == str(path)
    assert (path / "observed").read_text() == "1\n"
    preview = local("add", *args, "--dry-run")
    rid = local("add", *args)["runId"]
    assert local("plan")["data"] == preview["data"]["plan"]
    with sqlite3.connect(site.database) as db:
        assert db.execute("pragma user_version").fetchone() == (8,)
        assert db.execute("select count(*) from cleanups").fetchone() == (0,)
        data, = db.execute("select record from history where run=?", (rid,)).fetchone()
        assert 'a'*8192 not in data

    # Another plan format must not be admitted, even when a later revision
    # would supersede the unsupported initial plan.
    for table, column, predicate, run_id in [
        ("runs", "plan", "id=?", direct["runId"]),
        ("runs", "plan", "id=?", rid),
        ("history", "record", "run=? AND seq=1", rid),
    ]:
        with sqlite3.connect(site.database) as db:
            text, = db.execute(f"SELECT {column} FROM {table} WHERE {predicate}", (run_id,)).fetchone()
            record = json.loads(text)
            plan = record["data"] if table == "runs" else record["data"]["event"]["plan"]
            assert plan["version"] == 3
            plan["version"] = 2
            changed = json.dumps(record, separators=(",", ":"))
            update = f"UPDATE {table} SET {column}=? WHERE {predicate}"
            db.execute(update, (changed, run_id))
        error = local("status", "--run", run_id, code=1)["error"]
        assert error["code"] == "storage" and "plan version 2" in error["message"]
        with sqlite3.connect(site.database) as db:
            db.execute(update, (text, run_id))
        assert local("status", "--run", run_id)["data"]["planVersion"] == 3

    # A rejected edit may not publish its large text as an unreferenced input.
    with sqlite3.connect(site.database) as db:
        db.execute("BEGIN IMMEDIATE")
        saved = set((site.state/rid/"artifacts").iterdir())
        rejected = local("add", *[arg.replace("a"*8192,"b"*8192) for arg in args], code=2)
        assert rejected["error"]["code"] == "version_conflict"
        db.rollback()
    assert set((site.state/rid/"artifacts").iterdir()) == saved
    local("remove", "J1")
    original = config.read_text()
    config.write_text(original.replace("./tool", "./absent"))
    local("add", *args)
    local("add", *args)
    saved = local("plan")["data"]
    assert saved["version"] == 3 and saved["queue"]["revision"] == 4
    assert saved["definitions"]["inspect@1"]["argv"][0] == "./tool"
    assert [j["jobId"] for j in saved["queue"]["jobs"]] == ["J2", "J3"]
    assert saved["inputs"]["J2/text"] == "a"*8192
    assert local("run",*args,code=1)["error"]["code"] == "missing_tool"

    folder=site.state / rid
    value=folder / "artifacts" / hashlib.sha256(b'"'+b'a'*8192+b'"').hexdigest()
    correct = value.read_bytes()
    value.unlink()
    assert local("plan",code=1)["error"]["code"]=="storage"
    value.write_bytes(b"damaged")
    assert local("run",code=1)["error"]["code"]=="storage"
    assert not list((folder/"work").iterdir())
    value.write_bytes(correct)
    assert local("plan")["data"] == saved
    payload.write_text("changed")
    (site.home / "ask-me").touch()
    marker=folder / "work" / "J2-0" / "observed"
    # The first process has published its receipt, but SQLite cannot accept it yet.
    barrier=site.home / "hold-item"
    barrier.touch()
    child=start(path, "run", env=isolated)
    wait(marker.exists)
    with sqlite3.connect(site.database) as db:
        db.execute("begin immediate")
        barrier.unlink()
        wait(lambda: list(folder.glob("attempts/*/result")))
        child.kill()
        child.communicate(timeout=60)
        db.rollback()
    assert local("resume","--run",rid,code=3)["runId"]==rid
    assert marker.read_text()=="J2\n"
    (site.home / "ask-me").unlink()
    config.unlink()
    for question in local("inbox","--run",rid)["data"]:
        local("answer",question["requestId"],"--run",rid,"--file","-",data=b"yes")
    marker.parent.rename(root/"lost")
    lost = local("resume","--run",rid,code=1)
    assert "job directory" in lost["error"]["message"] and not marker.parent.exists()
    (root/"lost").rename(marker.parent)
    result=local("resume","--run",rid)["data"]["state"]["nodes"]
    assert marker.read_text()=="J2\nJ2\n"
    for key in ("J2","J3"):
        cwd = Path(result[key]["outputs"]["cwd"]["value"])
        assert cwd == folder / "work" / f"{key}-0" and not (cwd / "tool").exists()
    other=project("other-root")
    another=run(other,"add","--workflow","checks",env=isolated)["runId"]
    assert another!=rid and local("history")["data"]["runs"][0]["runId"]==rid
    assert run(other,"resume","--run",rid,code=2,env=isolated)["error"]["code"]=="invalid_request"
    local("clean","--run",rid)
    assert not folder.exists() and (site.state/another).is_dir() and (path/"observed").exists()

    config.write_text(original)
    payload.write_text("original")
    init(path)
    # Parent repository discovery must not select a Git queue.
    inside=local("add", *args)["runId"]
    local("run")
    local("clean","--run",inside)
    config.write_text(original+'\n[execution]\nqueueWorkspace="git"\n')
    git(path,"add",".")
    git(path,"commit","-qm","original")
    def read(*args):
        return subprocess.check_output(["/usr/bin/git", *args], cwd=path,env=site.env).decode().strip()
    base=read("rev-parse","HEAD")
    run(path,"add",*args,"--dry-run")
    assert read("for-each-ref","refs/autopilot")==""
    # Change inputs, definitions or the selected branch after staging, before the CAS.
    shim = root / "git"
    frozen = config.read_text()
    for change in ['echo changed > document', 'echo "# updated" >> autopilot.toml',
                   '/usr/bin/git switch -qc late']:
        shim.write_text("""#!/bin/sh
case "$*" in
  *--show-toplevel*)
    for dir in "$HOME"/.local/state/autopilot/.new-*/artifacts; do
        if [ -d "$dir" ]; then
            """ + change + """ || exit 1
        fi
    done ;;
esac
exec /usr/bin/git "$@"
""")
        shim.chmod(0o755)
        assert run(path,"add",*args,code=2)["error"]["code"]=="version_conflict"
        shim.unlink()
        assert not list(site.state.glob(".new-*")) and read("for-each-ref","refs/autopilot")==""
        config.write_text(frozen)
        payload.write_text("original")
    git(path,"switch","-q","main")
    first=run(path,"add",*args)["runId"]
    ref=f"refs/autopilot/bases/{first}"
    assert read("rev-parse",ref)==base
    # A saved address still needs Git to verify its repository. Missing
    # tools and failed probes are distinct from a changed repository below.
    assert local("stop","--run",first,code=1)["error"]["code"]=="missing_tool"
    shim.write_text("#!/bin/sh\nexit 7\n")
    shim.chmod(0o755)
    assert run(path,"stop","--run",first,code=1)["error"]["code"]=="git"
    shim.unlink()
    run(path,"remove","J1")
    tool.write_text("#!/bin/sh\nexit 42\n")
    git(path,"commit","-qam","other program")
    other=read("rev-parse","HEAD")
    git(path,"replace",base,other)
    tool.unlink()
    assert run(path,"add",*args)["runId"]==first
    assert run(path,"plan")["data"]["queue"]["target"]["base"]==base
    (path/".git").rename(root/"original-repository")
    shutil.copytree(root/"original-repository",path/".git")
    assert run(path,"run",code=2)["error"]["code"]=="version_conflict"
    shutil.rmtree(path/".git")
    (root/"original-repository").rename(path/".git")
    git(path,"update-ref",ref,other,base)
    assert run(path,"run",code=2)["error"]["code"]=="version_conflict" and read("rev-parse",ref)==other
    git(path,"update-ref",ref,base,other)
    assert run(path,"run")["data"]["status"]["state"]=="succeeded"
    assert read("rev-parse",ref)==base and read("rev-parse","HEAD")==other
    run(path,"clean","--run",first)
    assert read("for-each-ref",ref)=="" and read("replace","-l")==base


# A commit in a different project advances SQLite's connection counter
# without invalidating a proposal for this queue.
def concurrent_projects():
    path = project("writing", True)
    other = project("unrelated")
    with (path / "autopilot.toml").open("a") as config:
        config.write('\n[operations."large@1"]\nkind="external"\nargv=["/bin/sh","ask"]\ninputs.text={type="string"}\n')
    (path / "workflows/large.toml").write_text(
        'version=1\ninputs=["text"]\n[[nodes]]\nid="one"\nuses="large@1"\ninputs.text={from="input.text"}'
    )
    first = run(path, "add", "--workflow", "large", "--input", "text="+"a"*8192)["runId"]
    shim = root / "git"
    shim.write_text("""#!/bin/sh
case " $* " in
  *--show-toplevel*)
      if test -f "$HOME/selected"; then
          touch "$HOME/validating"
          while ! test -f "$HOME/proceed"; do sleep .02; done
      fi
      touch "$HOME/selected" ;;
esac
exec /usr/bin/git "$@"
""")
    shim.chmod(0o755)
    def edit(during, code):
        for name in ("selected","validating","proceed"):
            (site.home / name).unlink(missing_ok=True)
        editing = start(path, "add", "--workflow", "checks")
        try:
            wait(lambda: (site.home / "validating").exists())
            during()
        finally:
            (site.home / "proceed").touch()
        doc, _ = check(editing, code)
        if code:
            assert doc["error"]["code"] == "storage"
        else:
            assert doc["runId"] == first

    # Changing the saved closed state outside a decision must fail the write.
    def header(closed):
        with sqlite3.connect(site.database) as db:
            db.execute("UPDATE runs SET closed=? WHERE id=?", (closed, first))
    edit(lambda: header(True), 1)
    header(False)

    value, = (site.state / first / "artifacts").iterdir()
    contents = value.read_bytes()
    edit(lambda: value.write_bytes(b"changed"), 1)
    value.write_bytes(contents)
    edit(lambda: run(other, "run", "--workflow", "checks"), 0)
    shim.unlink()
    assert [j["jobId"] for j in run(path, "queue")["data"]["jobs"]] == ["J1", "J2"]


# Only a second SQLite connection can commit a receipt without moving the
# event cursor or rewrite a previously verified row under a live reader.
def journal_changes():
    path = project("journal-changes")
    # The regular, structured text renderer must survive a closed stdout too.
    read_end, write_end = os.pipe()
    os.close(read_end)
    with os.fdopen(write_end, "wb") as closed:
        subprocess.run([site.ap, "get", "commands"], cwd=path, env=site.env,
                       stdout=closed, check=True, timeout=60)
    with (path / "autopilot.toml").open("a") as config:
        config.write('\n[notifications]\nchannels=["terminal"]\n')
    with sqlite3.connect(site.database) as db:
        db.execute("""CREATE TRIGGER deny_admit BEFORE INSERT ON history WHEN NEW.seq=2
                      BEGIN SELECT RAISE(ABORT, 'write refused'); END""")
    failed = run(path, "run", "--workflow", "ask", code=1)
    assert failed["error"]["code"] == "storage" and not (site.home / "effects").exists()
    rid = failed["runId"]
    with sqlite3.connect(site.database) as db:
        assert db.execute("SELECT version FROM runs WHERE id=?", (rid,)).fetchone() == (1,)
        db.execute("DROP TRIGGER deny_admit")
        db.execute("""CREATE TRIGGER deny_receipt BEFORE INSERT ON deliveries
                      BEGIN SELECT RAISE(ABORT, 'write refused'); END""")
    run(path,"resume","--run",rid,code=3)
    assert (site.home / "effects").read_text() == "ask\n"
    directory = os.open(site.state / rid, os.O_RDONLY)
    fcntl.flock(directory, fcntl.LOCK_EX)
    observer = start(path, "watch", "--run", rid)
    def read():
        assert select.select([observer.stdout], [], [], 60)[0]
        return json.loads(observer.stdout.readline())["data"]
    try:
        unknown = read()
        assert unknown["notifications"][0]["delivery"]["status"] == "unknown"
        cursor = unknown["cursor"]
        # A quiet journal has no future write to reveal a closed pipe. Conversely
        # losing the driver lease changes what a live reader should do, with no event.
        detached = start(path, "watch", "--run", rid)
        assert json.loads(detached.stdout.readline())["data"]["live"]
        detached.stdout.close()
        assert detached.wait(timeout=60) == 0
        fcntl.flock(directory, fcntl.LOCK_UN)
        lost = read()
        assert lost["cursor"] == cursor and not lost["live"]
        assert observer.wait(timeout=60) == 0
        fcntl.flock(directory, fcntl.LOCK_EX)
        observer = start(path, "watch", "--run", rid)
        assert read()["live"]
        with sqlite3.connect(site.database) as db:
            db.execute("DROP TRIGGER deny_receipt")
            receipt = '{"status":"delivered"}'
            db.execute("INSERT INTO deliveries VALUES(?,?,?)",
                       (rid, f"{cursor}:0:terminal", receipt))
        late = read()
        assert late["cursor"] == cursor and late["notifications"][0]["delivery"]["status"] == "delivered"
        for command in ["pause", "resume"]:
            run(path, command, "--run", rid)
            current = read()
            full = run(path, "status", "--run", rid)["data"]
            # The wall clock continues while the single question is open.
            assert current.pop("durationMs") <= full.pop("durationMs")
            assert current == full, {k: (v, full.get(k)) for k, v in current.items() if full.get(k) != v}
    finally:
        os.close(directory)
        if observer.poll() is None:
            observer.kill()
            observer.wait()
    with sqlite3.connect(site.database) as db:
        row = db.execute("SELECT * FROM history WHERE run=? AND seq=2", (rid,)).fetchone()
        db.execute("DELETE FROM history WHERE run=? AND seq=2", (rid,))
    for command in ["resume", "status"]:
        assert run(path, command, "--run", rid, code=1)["error"]["code"] == "storage"
    with sqlite3.connect(site.database) as db:
        db.execute("INSERT INTO history VALUES(?,?,?)", row)
    run(path, "cancel", "--run", rid)
    assert (site.home / "effects").read_text() == "ask\n"
    run(path, "clean", "--run", rid)


# Only a real process can leave a live workspace directory across driver death
# or fail to remove it after publishing the result receipt.
def reused_artifacts():
    path = project("reuse")
    with (path / "autopilot.toml").open("a") as config:
        config.write("""
[operations."save@1"]
kind="external"
argv=["./save"]
reuse=true
inputs.text={type="string"}
outputs.file={type="string",format="artifact"}
[operations."confirm@1"]
kind="approval"
""")
    graph = """version=1
inputs=["text"]
outputs.file={from="save.file"}
[[nodes]]
id="save"
uses="save@1"
inputs.text={from="input.text"}
"""
    (path / "workflows/save.toml").write_text(graph)
    (path / "workflows/confirm.toml").write_text(graph + """
[[nodes]]
id="confirm"
uses="confirm@1"
inputs.subject={from="save.file"}
inputs.question={value="Keep this file?"}
""")
    (path / "save").write_text("""#!/usr/bin/perl
use JSON::PP;
my $req=decode_json(do {local $/; <STDIN>});
open my $file, ">", "$req->{artifactDir}/result" or die;
print $file uc($req->{inputs}{text});
close $file or die;
open my $seen, ">>", "$ENV{HOME}/saved" or die;
print $seen "$req->{runId}\\n";
close $seen or die;
print encode_json({status=>"completed", message=>"saved", outputs=>{file=>"result"}});
""")
    (path / "save").chmod(0o755)
    calls = site.home / "saved"
    args = ("--workflow", "save", "--input", "text=original")
    other = root / "another"
    shutil.copytree(path, other)
    # The fixture's private launcher opens this trace before program release.
    gate = site.home / "launcher"
    os.mkfifo(gate)
    rid = run(path, "add", *args)["runId"]
    driver = start(path, "run")
    try:
        wait(lambda: list((site.state / rid / "attempts").glob("*/pid")))
        pid, = (site.state / rid / "attempts").glob("*/pid")
        group = int(pid.read_text())
        data = run(path, "inspect", "--run", rid, "--attempt", "J1:J1/save:1")["data"]
        assert data["site"] and "decision" not in data["diagnostics"]["reuse"]
        driver.kill()
        driver.wait(timeout=60)
        # The guardian may already have stopped the writer.
        os.close(os.open(gate, os.O_RDONLY | os.O_NONBLOCK))
    finally:
        gate.unlink()
        if driver.poll() is None:
            driver.kill()
            driver.wait()
    def stopped():
        try:
            os.killpg(group, 0)
        except ProcessLookupError:
            return True
        except PermissionError as error:
            # macOS can report EPERM until the last zombie is reaped.
            if sys.platform != "darwin" or error.errno != errno.EPERM:
                raise
        return False

    wait(stopped)
    run(path, "resume", "--run", rid, code=3)
    data = run(path, "inspect", "--run", rid, "--attempt", "J1:J1/save:1")["data"]
    assert data["programStart"] == "notStarted" and "decision" not in data["diagnostics"]["reuse"]
    assert not calls.exists()
    retry, = run(path, "inbox", "--run", rid)["data"]
    run(path, "answer", retry["requestId"], "--approve", "--run", rid)
    run(path, "resume", "--run", rid)
    # A retry is not a source. This fresh call is, but only for its own root.
    fresh = run(path, "run", *args)["runId"]
    one = run(other, "run", *args)["runId"]
    switch(new)
    source = run(other, "run", *args)["runId"]
    assert calls.read_text().splitlines() == [rid, fresh, one, source]
    item, = run(other, "inspect", "1", "--run", source)["data"]["artifacts"]
    saved = Path(item["path"])
    assert saved.read_bytes() == b"ORIGINAL"
    receiver = run(other, "add", "--workflow", "confirm", "--input", "text=original")["runId"]
    for sequence, field in [(1, "runId"), (2, "site.program")]:
        with sqlite3.connect(site.database) as db:
            record, = db.execute("SELECT record FROM history WHERE run=? AND seq=?", (source, sequence)).fetchone()
            db.execute("UPDATE history SET record=json_set(record, ?, 'other') WHERE run=? AND seq=?",
                       ("$.data.event." + field, source, sequence))
        command = ["run"] if sequence == 1 else ["resume", "--run", receiver]
        assert run(other, *command, code=1)["error"]["code"] == "storage"
        with sqlite3.connect(site.database) as db:
            db.execute("UPDATE history SET record=? WHERE run=? AND seq=?", (record, source, sequence))
    saved.unlink()
    for _ in range(2):
        error = run(other, "resume", "--run", receiver, code=1)
        assert error["error"]["code"] == "storage", error
        assert item["sha256"] in error["error"]["message"]
        saved.write_bytes(b"damaged")
    saved.write_bytes(b"ORIGINAL")

    # Keep publication of the verified copy pending. The source has shared
    # access but no transaction, so clean must refuse and inspect can read.
    store = site.state / receiver / "artifacts"
    before = set(store.iterdir())
    lock = os.open(store, os.O_RDONLY)
    fcntl.flock(lock, fcntl.LOCK_EX)
    driver = start(other, "resume", "--run", receiver)
    try:
        wait(lambda: set(store.iterdir()) != before or driver.poll() is not None)
        assert driver.poll() is None and not free(source)
        run(other, "clean", "--run", source, code=2)
        node = run(other, "inspect", "J1", "--run", receiver)["data"]["nodes"]["J1/save"]
        interrupted = node["attemptIds"][-1]
        assert node["state"]["status"] == "running"
    finally:
        if driver.poll() is None:
            driver.kill()
            driver.wait()
        os.close(lock)
    assert free(source)
    run(other, "resume", "--run", receiver, code=3)
    first = run(other, "inspect", "--attempt", interrupted, "--run", receiver)["data"]
    assert "decision" not in first["diagnostics"]["reuse"] and first["site"] is None
    node = run(other, "inspect", "J1", "--run", receiver)["data"]["nodes"]["J1/save"]
    policy = node["diagnostics"]["reuse"]
    assert policy["decision"] == "reused" and policy["runId"] == source
    prompt(other, b"yes\n", rid=source)
    assert not saved.exists()
    run(other, "resume", "--run", receiver, code=3)
    question, = run(other, "inbox", "--run", receiver)["data"]
    run(other, "answer", question["requestId"], "--approve", "--run", receiver)
    run(other, "resume", "--run", receiver)
    data = run(other, "inspect", "J1", "--run", receiver)["data"]
    assert data["nodes"]["J1/save"]["attemptIds"] == node["attemptIds"]
    row, = data["artifacts"]
    assert Path(row["path"]).read_bytes() == b"ORIGINAL" and calls.read_text().splitlines() == [rid, fresh, one, source]
    prompt(other, b"yes\n", rid=receiver)
    recomputed = run(other, "run", *args)["runId"]
    assert calls.read_text().splitlines()[-1] == recomputed

    # A blocked copy must leave the driver free to enforce another deadline.
    with (other / "autopilot.toml").open("a") as config:
        config.write("""
[execution]
maxParallel=2
[operations."slow@1"]
kind="command"
argv=["/bin/sh","-c","touch active && sleep 3 && touch late"]
[operations."wait@1"]
kind="command"
argv=["/bin/sh","-c","while [ ! -f active ]; do sleep .01; done"]
""")
    (other / "workflows/timed.toml").write_text(graph.replace('id="save"', '''id="save"
after=["wait"]''') + """
[[nodes]]
id="slow"
uses="slow@1"
timeout="1s"
[[nodes]]
id="wait"
uses="wait@1"
""")
    timed = run(other, "add", "--workflow", "timed", "--input", "text=original")["runId"]
    target = site.state / timed / "artifacts"
    initial = set(target.iterdir())
    lock = os.open(target, os.O_RDONLY)
    fcntl.flock(lock, fcntl.LOCK_EX)
    driver = start(other, "run")
    try:
        wait(lambda: set(target.iterdir()) != initial or driver.poll() is not None)
        assert driver.poll() is None
        late = site.state / timed / "work/J1-0/late"
        def timed_out():
            return run(other, "inspect", "--run", timed, "--attempt", "J1:J1/slow:1")["data"].get("stopReason") == "attempt_timeout"
        wait(lambda: late.exists() or timed_out())
        assert timed_out() and not late.exists()
    finally:
        os.close(lock)
        driver.communicate(timeout=60)
    run(other, "cancel", "--run", timed)


def attempt_artifacts():
    path = project("attempt-artifacts")
    with (path / "autopilot.toml").open("a") as config:
        config.write("""
[operations."save@1"]
kind="external"
argv=["/usr/bin/perl","save"]
outputs.file={type="string",format="artifact"}
""")
    (path / "workflows/save.toml").write_text("""version=1
outputs.file={from="save.file"}
[[nodes]]
id="save"
uses="save@1"
""")
    (path / "save").write_text("""use JSON::PP;
my $req=decode_json(do {local $/; <STDIN>});
my $dir=$req->{artifactDir};
open my $file, ">", "$dir/result" or die;
print $file $req->{attemptId};
close $file or die;
symlink "../owner", "$dir/link" or die;
open my $seen, ">>", "calls" or die;
print $seen "$dir\\n";
close $seen or die;
until (-e "$ENV{HOME}/finish-save") { select undef,undef,undef,0.01; }
print encode_json({status=>"completed", message=>"saved", outputs=>{file=>"result"}});
""")
    owner = path / "owner"
    owner.write_text("keep")
    calls = path / "calls"
    finish = site.home / "finish-save"
    args = ("run", "--workflow", "save")
    if os.geteuid() != 0:
        path.chmod(0o500)
        try:
            refused = run(path, *args, code=1)
        finally:
            path.chmod(0o700)
        assert "1:save:1: prepare artifact directory" in refused["data"]["state"]["nodes"]["save"]["reason"]
        fact = run(path, "inspect", "--run", refused["runId"], "--attempt", "1:save:1")["data"]["diagnostics"]
        assert fact["programStart"] == "notStarted" and fact["groupStopped"] and not calls.exists()
        run(path, "cancel", "--run", refused["runId"])
        run(path, "clean", "--run", refused["runId"])

    child = start(path, *args)
    try:
        wait(lambda: calls.exists() and calls.read_text().endswith("\n"))
        name = calls.read_text().strip()
        live = path / name
        assert (live / "result").read_text() == "1:save:1"
        rid = run(path, "status")["runId"]
        child.kill()
        child.wait()
        assert live.is_dir()
        reservation, = (site.state / rid / "attempts").glob("*.artifacts")
        saved = reservation.rename(path / "reservation")
        lost = run(path, "resume", "--run", rid, code=1)
        assert "missing reservation" in lost["error"]["message"] and live.is_dir()
        saved.rename(reservation)
        held = run(path, "resume", "--run", rid, code=3)["data"]["status"]
        assert held["unknown"]["save"] == "1:save:1" and not live.exists()
        assert calls.read_text().splitlines() == [name]
        run(path, "cancel", "--run", rid)
        assert run(path, "clean", "--run", rid, code=3)["data"]["pending"][0]["unknown"]
        prompt(path, b"yes\n", rid=rid)
        assert not (site.state / rid).exists() and owner.read_text() == "keep"
    finally:
        if child.poll() is None:
            child.kill()
            child.wait()

    if os.geteuid() == 0:
        return
    child = start(path, *args)
    try:
        wait(lambda: len(calls.read_text().splitlines()) == 2)
        live = path / calls.read_text().splitlines()[1]
        rid = run(path, "status")["runId"]
        path.chmod(0o500)
        finish.touch()
        failed, _ = check(child, 1)
        assert "1:save:1: clean up artifact directory" in failed["error"]["message"] and live.exists()
    finally:
        path.chmod(0o700)
        if child.poll() is None:
            child.kill()
            child.wait()
    run(path, "resume", "--run", rid)
    assert not live.exists() and len(calls.read_text().splitlines()) == 2
    item, = run(path, "inspect", "1", "--run", rid)["data"]["artifacts"]
    assert Path(item["path"]).read_text() == "1:save:1"
    prompt(path, b"yes\n", rid=rid)
    assert not (site.state / rid).exists() and owner.read_text() == "keep"


# Only a second SQLite connection can change an acknowledged notification
# between the driver's last read and the commit of the final result.
def commit_receipt():
    path = project("receipt-at-commit")
    with (path / "autopilot.toml").open("a") as config:
        config.write('\n[notifications]\nchannels=["terminal"]\nlongRunningAfter="1s"\n')
    (path / "workflows/hold.toml").write_text('version=1\n[[nodes]]\nid="one"\nuses="block@1"')
    (path / "block").write_text('echo once >> effects; until test -f finish; do sleep .02; done')
    child = start(path, "run", "--workflow", "hold")
    try:
        wait(lambda: (path / "effects").exists())
        with sqlite3.connect(site.database) as db:
            rid, = db.execute("SELECT id FROM runs WHERE workspace=?", (str(path),)).fetchone()
            wait(lambda: db.execute("SELECT 1 FROM deliveries WHERE run=?", (rid,)).fetchone())
            db.execute("BEGIN IMMEDIATE")
            receipt, = db.execute("SELECT receipt FROM deliveries WHERE run=?", (rid,)).fetchone()
            (path / "finish").touch()
            wait(lambda: list((site.state / rid).glob("attempts/*/result")))
            changed = '{"status":"failed","message":"changed"}'
            db.execute("UPDATE deliveries SET receipt=? WHERE run=?", (changed, rid))
        failed, signals = check(child, 1)
        signals = signals.decode()
        assert failed["error"]["code"] == "storage" and "Completed" not in signals
        assert "Step one has been running longer than 1 s · hold · receipt-at-commit" in signals
        with sqlite3.connect(site.database) as db:
            assert db.execute("SELECT closed FROM runs WHERE id=?", (rid,)).fetchone() == (0,)
            db.execute("UPDATE deliveries SET receipt=? WHERE run=?", (receipt, rid))
        assert run(path, "resume", "--run", rid)["data"]["status"]["state"] == "succeeded"
        assert (path / "effects").read_text() == "once\n"
    finally:
        if child.poll() is None:
            child.kill()
            child.wait()


# Only a real stderr descriptor can be full at the same time as a
# delivery receipt is refused. Neither failure may hold the deadline.
def partial_terminal(deny=False):
    if sys.platform != "darwin":
        return
    path = project("partial-terminal-denied" if deny else "partial-terminal")
    with (path / "autopilot.toml").open("a") as config:
        config.write('\n[notifications]\nchannels=["terminal"]\nlongRunningAfter="6s"\n')
    graph = path / "workflows/block.toml"
    graph.write_text(graph.read_text().replace('uses="block@1"', 'uses="block@1"\ntimeout="12s"'))
    (path / "block").write_text("touch started; exec /bin/sleep 300")
    reader, writer = socket.socketpair()
    with reader, writer:
        writer.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 8192)
        writer.setsockopt(socket.SOL_SOCKET, socket.SO_SNDLOWAT, 1)
        driver = subprocess.Popen([site.ap,"run","--workflow","block","--json"],env=site.env,
                                  cwd=path,stdout=subprocess.PIPE,stderr=writer)
        try:
            wait(lambda: (path / "started").exists())
            if deny:
                with sqlite3.connect(site.database) as db:
                    db.execute("""CREATE TRIGGER deny_delivery BEFORE INSERT ON deliveries
                                  BEGIN SELECT RAISE(ABORT, 'write refused'); END""")
            writer.setblocking(False)
            try:
                while writer.send(b"x"*4096):
                    pass
            except BlockingIOError:
                pass
            writer.setblocking(True)
            assert reader.recv(1)
            assert select.select([], [writer], [], 0)[1]
            out, _ = driver.communicate(timeout=60)
            assert driver.returncode == 3 and os.get_blocking(writer.fileno())
            data = json.loads(out)["data"]
            assert any(r["event"]["type"] == "attempt_timeout" for r in data["history"])
            assert data["status"]["notifications"][0]["delivery"]["status"] == ("unknown" if deny else "failed")
        finally:
            if deny:
                with sqlite3.connect(site.database) as db:
                    db.execute("DROP TRIGGER IF EXISTS deny_delivery")
            if driver.poll() is None:
                driver.kill()
                driver.wait()


# Only a real second process can show that the answer client releases
# its pipes while the receiver is still waiting and owns its receipt.
def approval_notifications(live, stopped=False):
    if sys.platform != "darwin":
        return
    path = project("approval-live" if live else "approval-stopped" if stopped else "approval-idle")
    with (path / "autopilot.toml").open("a") as config:
        config.write("""
[notifications]
channels=["desktop","terminal"]
[operations."make@1"]
kind="external"
argv=["/bin/sh","make"]
outputs.text={type="string"}
[operations."approve@1"]
kind="approval"
""")
    (path / "make").write_text("""read -r line || :
echo '{"status":"completed","message":"ok","outputs":{"text":"SECRET"}}'
""")
    (path / "workflows/approve.toml").write_text("""version=1
[[nodes]]
id="make"
uses="make@1"
[[nodes]]
id="ok"
uses="approve@1"
inputs.subject={from="make.text"}
inputs.question={value="SECRET?"}
""")
    receiver = site.home / "receiver"
    calls = site.home / "approval-calls"
    release = site.home / "allow-receiver"
    for item in (calls, release):
        item.unlink(missing_ok=True)
    receiver.write_text("""#!/bin/sh
cd "$(dirname "$0")"
echo "$*" >> approval-calls
case "$*" in
    *Completed*) while ! test -e allow-receiver; do /bin/sleep .02; done ;;
    *) if test -f hold-question; then exec /bin/sleep 300; fi ;;
esac
""")
    receiver.chmod(0o755)
    if live:
        (site.home / "hold-question").touch()
    driver = start(path, "run", "--workflow", "approve")
    try:
        wait(lambda: calls.exists() and "An answer is needed" in calls.read_text())
        if not live:
            check(driver, 3)
        saved = run(path, "status", "--workflow", "approve")
        assert saved["data"]["live"] == live
        rid = saved["runId"]
        if stopped:
            assert run(path, "stop", "--run", rid)["data"]["mode"] == "stopped"
        q, = run(path, "inbox", "--run", rid)["data"]
        args = ("answer", q["requestId"], "--run", rid, "--approve")
        started = time.monotonic()
        result, lines = check(start(path, *args))
        assert result["data"]["accepted"] and lines.decode().count(f"Completed · approve · {path.name}") == 1
        elapsed = time.monotonic() - started
        assert elapsed < 6, "answer waited for desktop"
        wait(lambda: "Completed" in calls.read_text())
        def desktop():
            status = run(path, "status", "--run", rid)["data"]
            return next(n["delivery"]["status"] for n in status["notifications"]
                        if n["notice"]["kind"] == "completed" and n["channel"] == "desktop")
        assert desktop() == "unknown"
        run(path, *args)
        release.touch()
        wait(lambda: desktop() == "delivered")
        if live:
            check(driver)
        assert calls.read_text().count("Completed") == 1 and "SECRET" not in calls.read_text()
        print(f"Answer acknowledged with live={live} in {elapsed*1000:.1f} ms before receiver release")
    finally:
        release.touch()
        (site.home / "hold-question").unlink(missing_ok=True)
        if driver.poll() is None:
            driver.kill()
            driver.wait()


# Only real process recovery can show whether the final receiver gets
# reaped before it has a chance to acknowledge the notification.
def recovered_notification():
    if sys.platform != "darwin":
        return
    path = project("recovered-notification")
    with (path / "autopilot.toml").open("a") as config:
        config.write('\n[notifications]\nchannels=["desktop","terminal"]\n')
    (path / "workflows/last.toml").write_text('version=1\n[[nodes]]\nid="last"\nuses="block@1"')
    (path / "block").write_text("echo start >> actions; while ! test -f done; do sleep .02; done")
    receiver = site.home / "receiver"
    receiver.write_text('#!/bin/sh\n/bin/sleep .1\necho "$*" >> "$0.recovered"\n')
    receiver.chmod(0o755)
    child = start(path, "run", "--workflow", "last")
    try:
        wait(lambda: (path / "actions").exists())
        with sqlite3.connect(site.database) as db:
            db.execute("BEGIN IMMEDIATE")
            rid, = db.execute("SELECT id FROM runs WHERE workspace=?", (str(path),)).fetchone()
            (path / "done").touch()
            wait(lambda: list((site.state / rid).glob("attempts/*/result")))
            child.kill()
            child.wait()
            db.rollback()
    finally:
        if child.poll() is None:
            child.kill()
            child.wait()
    final = run(path, "resume", "--run", rid)["data"]
    assert final["history"][-1]["event"]["type"] == "reconciled"
    assert (path / "actions").read_text() == "start\n"
    assert {n["channel"]: n["delivery"]["status"] for n in final["status"]["notifications"]} == {
        "desktop": "delivered", "terminal": "delivered"}
    assert (site.home / "receiver.recovered").read_text().count("Completed") == 1


def receivers():
    path = project("receivers")
    with (path / "autopilot.toml").open("a") as config:
        config.write('\n[notifications]\nchannels=["desktop","terminal"]\nlongRunningAfter="1s"\n')

    def statuses(status):
        return {(n["channel"], n["delivery"]["status"]) for n in status["notifications"]}

    absent = run(path, "run", "--workflow", "checks")["data"]["status"]
    assert statuses(absent) == {("desktop","failed"), ("terminal","delivered")}
    receiver = site.home / "receiver"
    receiver.write_text("""#!/bin/sh
echo "$$ $*" >> "$0.calls"
exec /bin/sleep 300
""")
    receiver.chmod(0o755)
    calls = site.home / "receiver.calls"
    driver = start(path, "run", "--workflow", "block")
    wait(lambda: calls.exists() and "running longer" in calls.read_text())
    pid = int(calls.read_text().split()[0])
    with sqlite3.connect(site.database, timeout=.2) as db:
        db.execute("BEGIN IMMEDIATE")
        db.rollback()
    run(path, "stop")
    stopped, _ = check(driver, 3)
    assert stopped["data"]["status"]["mode"] == "stopped"
    assert ("desktop","unknown") in statuses(stopped["data"]["status"])
    try:
        os.kill(pid, 0)
        raise AssertionError("receiver survived stop")
    except ProcessLookupError:
        pass

    calls.unlink()
    (path / "ask").write_text((path / "ask").read_text().replace('continue?', 'SECRET?'))
    driver = start(path, "run", "--workflow", "ask")
    wait(lambda: calls.exists() and "An answer is needed" in calls.read_text())
    rid = run(path,"status","--workflow","ask")["runId"]
    question, = run(path, "inbox", "--run", rid)["data"]
    run(path, "answer", question["requestId"], "--run", rid, "--file", "-", data=b"continue")
    final, stderr = check(driver)
    assert final["data"]["state"]["attempts"]["one"] == 2
    assert b"SECRET" not in stderr and "SECRET" not in calls.read_text()
    assert statuses(final["data"]["status"]) == {("desktop","unknown"),("terminal","delivered")}
    before = calls.read_text()
    assert before.count("An answer is needed") == before.count("Completed") == 1
    run(path, "status", "--run", rid)
    assert calls.read_text() == before


def first_commit():
    path = project("first")
    held = site.cli.resolve()
    reader, pipe = blocked_catalog(path, "plan", "--workflow", "checks")
    switch(new)
    assert held.exists() and not site.database.exists()
    reader.kill()
    reader.wait(timeout=60)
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

    # Only the real SQLite write lock can delay Begin after the preflight
    # plan was printed. The interrupted writer must roll back its own files.
    with sqlite3.connect(site.database) as db:
        db.execute("BEGIN IMMEDIATE")
        child = start(path, "run", "--workflow", "checks")
        assert select.select([child.stderr], [], [], 60)[0]
        assert b"checks" in child.stderr.readline()
        assert not db.execute("SELECT id FROM runs").fetchall()
        child.send_signal(signal.SIGTERM)
        db.rollback()
        result, _ = check(child, 1)
        assert result["error"]["code"] == "runtime" and "runId" not in result
        assert not db.execute("SELECT id FROM runs").fetchall()

        # Ctrl+C must reach the driver before Begin even when the raw
        # terminal's input loop cannot run until SQLite lets go.
        def take_terminal():
            os.setsid()
            fcntl.ioctl(0, termios.TIOCSCTTY, 0)

        db.execute("BEGIN IMMEDIATE")
        master, slave = pty.openpty()
        saved = termios.tcgetattr(master)
        child = subprocess.Popen(
            [site.ap, "run", "--workflow", "checks"], cwd=path, env=dict(site.env, TERM="xterm"),
            stdin=slave, stdout=slave, stderr=slave, preexec_fn=take_terminal,
        )
        try:
            assert select.select([master], [], [], 60)[0]
            assert b"\x1b[?1049h" in os.read(master, 8192)
            assert os.tcgetpgrp(master) == child.pid
            os.write(master, b"\x03")
            # The launcher passes the signal on, and nothing outside shows when
            # the driver has it. Hold the lock within its wait of 5 s. Losing the
            # lock to that limit ends the same way, without a run.
            time.sleep(3)
            db.rollback()
            # The terminal session leader can wait for the last frame to
            # drain on exit, even when its own writes are nonblocking.
            deadline = time.monotonic() + 60
            while child.poll() is None:
                assert time.monotonic() < deadline
                if select.select([master], [], [], .1)[0]:
                    os.read(master, 8192)
            assert child.returncode == 1
            assert not db.execute("SELECT id FROM runs").fetchall()
            assert termios.tcgetattr(master) == saved
        finally:
            os.close(slave)
            os.close(master)
            if child.poll() is None:
                child.kill()
                child.wait(timeout=60)
    assert not list(site.state.glob("*.access")) and not list(site.state.glob(".new-*"))

    # Both clients have selected a vacant scope, on different binaries.
    # The losing publisher must also remove its privately staged input.
    with (path / "autopilot.toml").open("a") as out:
        out.write('\n[operations."large@1"]\nkind="external"\nargv=["/bin/sh","ask"]\ninputs.text={type="string"}\n')
    (path / "workflows/large.toml").write_text(
        'version=1\ninputs=["text"]\n[[nodes]]\nid="one"\nuses="large@1"\ninputs.text={from="input.text"}'
    )
    args = ("run", "--workflow", "large", "--input", "text=" + "a"*8192)
    a, left = blocked_catalog(path, *args)
    switch(new)
    b, right = blocked_catalog(path, *args)
    assert held.exists()
    os.close(left)
    os.close(right)
    results = [check(p, (2, 3))[0] for p in (a,b)]
    assert sorted(p.returncode for p in (a,b)) == [2,3], results
    assert [r["error"]["code"] for r in results if "error" in r] == ["version_conflict"]
    with sqlite3.connect(site.database) as db:
        [(chosen,)] = db.execute("SELECT id FROM runs WHERE closed=0")
    assert {p.stem for p in site.state.glob("*.access")} == {chosen}
    assert {p.name for p in site.state.iterdir() if p.is_dir()} == {chosen}
    assert (site.home / "effects").read_text() == "ask\n"
    assert run(path,"status")["runId"] == chosen
    run(path,"cancel","--run",chosen)
    switch(old)
    (site.home / "launcher").write_text("")
    (site.home / "effects").unlink()


def gallery():
    # The prepared queue and its sources belong to the old installation.
    saved = site.cli.resolve()
    tty, master = screen(root, ["demo"], "Checked plan", keys=b"p")
    os.write(master, b"\x1b")
    try:
        wait(lambda: select.select([master], [], [], 0.1)[0] and b"Live demos" in os.read(master, 16384))
        os.write(master, b"q")
        assert tty.wait(timeout=60) == 0
    finally:
        os.close(master)
    [path] = (site.versions.parent / "demos/feature").iterdir()
    queued = run(path, "status")
    rid = queued["runId"]
    assert queued["data"]["state"] == "queued" and queued["data"]["build"]["version"] == old
    assert queued["data"]["jobs"][0]["source"]["key"] == "old-json.txt"
    assert run(root, "get", "demo")["data"]["demos"]["feature"]["tools"] == ["python3", "sh"]
    switch(new)
    assert run(root, "demo", "feature", code=2)["runId"] == rid
    # The direct workflow has no queued ID before run. Distinct builds
    # have different workspaces but must share a single open decision.
    clients = [start(root, "demo", "newsroom", cli=exe) for exe in (saved, site.ap)]
    replies = [check(child, (2, 3))[0] for child in clients]
    assert sorted(child.returncode for child in clients) == [2, 3], replies
    assert replies[0]["runId"] == replies[1]["runId"]
    running, = (reply for reply in replies if reply["command"] == "run")
    run(Path(running["data"]["status"]["workspace"]), "cancel", "--run", running["runId"])

    unavailable = saved.with_suffix(".away")
    saved.rename(unavailable)
    try:
        failed = subprocess.run([site.ap, "status", "--run", rid, "--json"], cwd=root, env=site.env,
                                capture_output=True, timeout=60)
        assert failed.returncode == 1 and rid in json.loads(failed.stdout)["error"]["message"]
        tty, master = screen(root, ["demo"], rid)
        os.write(master, b"q")
        assert tty.wait(timeout=60) == 0
        os.close(master)
    finally:
        unavailable.rename(saved)
    tty, master = screen(root, ["demo", "feature"], "implement")
    os.write(master, b"q")
    assert tty.wait(timeout=60) == 0
    os.close(master)
    wait(lambda: run(path, "status")["data"]["state"] == "succeeded")
    assert run(path, "status")["runId"] == rid
    current, _ = check(start(root, "demo", "feature"))
    assert current["command"] == "run" and current["runId"] != rid
    assert current["data"]["status"]["build"]["version"] == new
    assert Path(current["data"]["status"]["workspace"]) != path
    assert run(path, "status", "--run", rid)["data"]["build"]["version"] == old

    # An agents demo prepared on the old build stays bound to its pinned build's
    # local simulator across an update, even with a canary claude and proxy/API
    # key markers in the caller environment.
    canary_log = site.home / "pinned-canary-claude.log"
    canary = root / "claude"
    canary.write_text(f"#!/bin/sh\necho \"$*\" >> '{canary_log}'\nexit 99\n")
    canary.chmod(0o755)
    dirty_env = dict(
        site.env,
        PATH=f"{root}:{site.env['PATH']}",
        HTTPS_PROXY="http://proxy.invalid:8080",
        ANTHROPIC_API_KEY="dummy-pinned-secret",
    )
    switch(old)
    started, _ = check(start(root, "demo", "agents", env=dirty_env), 3)
    agents_id = started["runId"]
    agents_root = Path(started["data"]["status"]["workspace"])
    assert started["data"]["status"]["build"]["version"] == old
    assert started["data"]["state"]["attempts"] == {"J1/author": 1}
    assert not canary_log.exists()
    switch(new)
    [q_item] = run(agents_root, "inbox", "--run", agents_id, env=dirty_env)["data"]
    run(agents_root, "answer", q_item["requestId"], "--run", agents_id, "--text", "Pinned Clay", env=dirty_env)
    tty, master = screen(root, ["demo", "agents"], "r Resume", env=dirty_env)
    os.write(master, b"r")
    try:
        wait(lambda: run(agents_root, "status", "--run", agents_id)["data"]["state"] == "succeeded")
        os.write(master, b"q")
        assert tty.wait(timeout=60) == 0
    finally:
        os.close(master)
    final_agents = run(agents_root, "status", "--run", agents_id)["data"]
    assert final_agents["build"]["version"] == old
    assert final_agents["counts"]["attempts"] == 5
    [flyer] = run(agents_root, "inspect", "J1", "--run", agents_id)["data"]["artifacts"]
    assert "# Pinned Clay\n" in Path(flyer["path"]).read_text(encoding="utf-8")
    canary.unlink()
    assert not canary_log.exists()


def direct():
    global owner, old_path
    path = project("direct")
    old_path = site.cli.resolve()
    ready = site.home / "effects"
    driver = start(path, "run", "--workflow", "block")
    wait(ready.exists)
    owner = run(path, "status")["runId"]
    a, ma = watch(path, owner, old, keys=b"h")
    assert not free(owner)
    switch(new)
    assert run(path, "get")["data"].startswith("Autopilot " + new + "\n")
    build = run(path, "status", "--run", owner)["data"]["build"]
    assert build["version"] == old
    assert build["sha256"] == hashlib.sha256(old_path.read_bytes()).hexdigest()
    b, mb = watch(path, owner, old, keys=b"h")
    assert run(path, "run", "--workflow", "block", code=3)["runId"] == owner
    assert run(root, "cancel", "--run", owner, code=2)["error"]["code"] == "invalid_request"
    os.write(ma,b"\x1bp")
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
    assert a.wait(timeout=60) == 0 and not free(owner)
    b.kill()
    b.wait(timeout=60)
    os.close(ma)
    os.close(mb)
    assert free(owner)

    current = run(path, "run", "--workflow", "block")
    assert current["runId"] != owner and current["data"]["status"]["build"]["version"] == new
    first = run(root, "status", "--run", owner)["data"]
    assert first["build"] == dict(version=old, sha256=hashlib.sha256(old_path.read_bytes()).hexdigest())
    assert first["state"] == "succeeded"
    for flow in ["ask", "second"]:
        run(path, "run", "--workflow", flow, code=3)
    switch(old)
    assert "select --run" in run(path, "status", code=2)["error"]["message"]
    for flow in ["ask", "second"]:
        run(path, "cancel", "--run", run(path, "status", "--workflow", flow)["runId"])


def queue():
    path = project("queue", True)
    effects = site.home / "effects"
    effects.write_text("")
    job = run(path, "add", "--workflow", "ask")
    run_id = job["runId"]
    switch(new)
    for args in (["add", "--workflow", "checks", "--dry-run"], ["plan"], ["simulate"]):
        assert run(path, *args, code=(0, 3))["runId"] == run_id
    assert run(path, "status", "--run", run_id)["data"]["cursor"] == 1
    assert run(path, "add", "--workflow", "checks")["runId"] == run_id
    assert run(path, "remove", "J2")["runId"] == run_id
    assert run(path, "run", code=3)["runId"] == run_id
    assert run(path, "pause")["runId"] == run_id
    assert not run(path, "status")["data"]["live"]
    switch(old)
    switch(new)
    q = run(path, "inbox")["data"][0]["requestId"]
    assert run(path, "answer", q, "--file", "-", data=b"continue")["runId"] == run_id

    # Extend a status probe until resume contends for the driver lease.
    # A second reader must still see an idle run, and one resume must suffice.
    directory = site.state / run_id
    reader = os.open(directory, os.O_RDONLY)
    try:
        fcntl.flock(reader, fcntl.LOCK_SH)
        resume = start(path, "resume")
        wait(lambda: resume.poll() is not None or not unlocked(directory / "attempts"))
        observed = run(path, "status", "--run", run_id)["data"]
    finally:
        os.close(reader)
    resumed = check(resume)[0]["data"]
    assert not observed["live"], "status mistook a reader for the driver"
    assert "status" in resumed, "resume returned a snapshot instead of driving the run"
    result = resumed["status"]
    assert result["runId"] == run_id and result["build"]["version"] == old
    assert effects.read_text().splitlines() == ["ask", "done"]

    # The new CLI has chosen the run, so its older owner needs no setting of today.
    config = path / "autopilot.toml"
    source = config.read_text()
    config.write_text(source + '\n[[milestones]]\nevery=2\nworkflow="checks"\n')
    for cmd in ("status", "inbox"):
        assert run(path, cmd)["runId"] == run_id
    config.write_text(source)

    pending = run(path, "add", "--workflow", "ask")["runId"]
    run(path, "remove", "J1")
    switch(old)
    assert run(path, "add", "--workflow", "ask")["runId"] == pending
    run(path, "remove", "J2")
    config.write_text("broken")
    for _ in range(2):
        cancelled = run(path, "cancel", "--run", pending)
        assert cancelled["runId"] == pending and cancelled["data"]["status"]["cursor"] == 5
    for cmd in ("queue", "status", "watch"):
        assert run(path, cmd, code=2)["error"]["code"]=="invalid_project"
    assert run(path, "status", "--run", pending)["data"]["state"]=="cancelled"
    config.write_text(source)
    for cmd in ("queue", "status", "watch"):
        status = run(path, cmd)["data"]
        assert status["state"] == "cancelled" and "nextStep" not in status
        if cmd != "queue":
            assert status["startedAt"]["status"] == "notApplicable" and status["counts"]["attempts"] == 0
    run(path, "resume", "--run", pending, code=4)
    assert not list((site.state / pending / "work").iterdir())
    config.write_text(source)
    race = run(path, "add", "--workflow", "ask")["runId"]
    assert race != pending and run(path, "status", "--run", pending)["data"]["build"]["version"] == new
    begin = start(path, "run")
    cancel = start(path, "cancel", "--run", race)
    assert check(cancel, 0)[0]["runId"] == race
    check(begin, (1, 2, 3, 4))
    assert run(path, "status", "--run", race)["data"]["state"] == "cancelled"
    with sqlite3.connect(site.database) as db:
        rows = db.execute("SELECT record FROM history WHERE run=? ORDER BY seq", (race,))
        events = [json.loads(record)["data"]["event"]["type"] for record, in rows]
        assert events.count("cancel") == 1 and "otherBegin" not in events[events.index("cancel"):]


def transfer():
    # Delay the owner's repository check after selection. A command forwarded
    # by ID checks the saved base without looking up the branch again.
    path = project("transfer", True)
    shim = root / "git"
    shim.write_text("""#!/bin/sh
case "$*" in
  *--git-common-dir*)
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
    assert check(create, 2)[0]["error"]["code"] == "version_conflict"
    assert run(path, "status")["data"]["state"] == "absent"
    git(path, "checkout", "-q", "main")

    selected = run(path, "add", "--workflow", "checks")["runId"]
    (site.home / "first").touch()
    reader = start(path, "queue", cli=cli)
    wait(held.exists)
    assert not free(selected)
    reader.kill()
    reader.wait(timeout=60)
    try:
        # Git is still waiting. Only the dead reader could own the lease.
        assert free(selected)
    finally:
        held.unlink()
    reader.communicate(timeout=60)

    # Block the first run after selection and before it acquires the driver.
    begin, pipe = blocked_catalog(path, "run")
    assert run(path, "add", "--workflow", "ask")["runId"] == selected
    os.close(pipe)
    assert check(begin, 2)[0]["error"]["code"] == "version_conflict"
    pending = run(path, "queue")["data"]
    assert pending["state"] == "queued" and run(path, "status", "--run", selected)["data"]["counts"]["attempts"] == 0

    # Only a real exec can separate index selection from replay by the owner.
    # A repeated run must report progress made during that transfer.
    assert run(path, "run", code=3)["runId"] == selected
    (site.home / "first").touch()
    repeat = start(path, "run", cli=cli)
    wait(held.exists)
    try:
        run(path, "pause", "--run", selected)
    finally:
        held.unlink()

    report = check(repeat, 3)[0]
    assert report["runId"] == selected and report["data"]["status"]["mode"] == "paused"
    run(path, "cancel", "--run", selected)

    for target in (new, old):
        for command in (["queue"], ["remove", "J1"], ["run"]):
            selected = run(path, "add", "--workflow", "checks")["runId"]
            switch(target)
            (site.home / "first").touch()
            inflight = start(path, *command)
            wait(held.exists)
            assert not free(selected)
            run(path, "cancel", "--run", selected)
            replacement = run(path, "add", "--workflow", "checks")["runId"]
            held.unlink()
            read = command == ["queue"]
            doc = check(inflight, 0 if read else 2)[0]
            assert doc["runId"] == selected
            if read:
                assert doc["data"]["state"] == "cancelled"
            active = run(path, "queue")["data"]
            assert run(path, "status", "--run", replacement)["data"]["cursor"] == 1 and active["jobs"][0]["jobId"] == "J1"
            assert active["runId"] == replacement and active["state"] == "queued"
            run(path, "cancel", "--run", replacement)
            if command != ["run"]:
                switch(old if target == new else new)
    # Success after selection but before the pinned client can append Cancel.
    selected = run(path, "add", "--workflow", "checks")["runId"]
    (site.home / "first").touch()
    inflight = start(path, "cancel", "--clean", cli=cli)
    wait(held.exists)
    try:
        assert run(path, "run")["data"]["status"]["state"] == "succeeded"
        replacement = run(path, "add", "--workflow", "checks")["runId"]
    finally:
        held.unlink()
    refused = check(inflight, 2)[0]
    assert refused["runId"] == selected and "succeeded" in refused["error"]["message"]
    assert run(path, "queue")["runId"] == replacement
    assert run(path, "status", "--run", selected)["data"]["state"] == "succeeded"
    shim.unlink()


def safety():
    switch(new)
    # Refusal of a symlink precedes any attempt to open SQLite.
    home = root / "linked-state"
    state = home / ".local/state/autopilot"
    state.parent.mkdir(parents=True)
    state.symlink_to(site.state)
    error = run(root, "history", env=dict(site.env, HOME=str(home)), code=1)["error"]
    assert error["code"] == "storage" and "symlink" in error["message"] and "SQLite" not in error["message"]

    assert old_path.is_file()
    original = root / "saved"
    old_sha = hashlib.sha256(old_path.read_bytes()).hexdigest()
    old_path.rename(original)
    for fake in (False, True):
        if fake:
            old_path.symlink_to(site.cli)
        error = run(root, "status", "--run", owner, code=1)
        assert error["error"]["code"] == "build" and error["runId"] == owner
        message = error["error"]["message"]
        assert old in message and owner in message and old_sha in message and "get update" in message
        if fake:
            old_path.unlink()

    # Replacing the pinned binary with a regular executable of the same version
    # and different bytes (unchanged owner marker) must be refused both from
    # another build AND when that tampered copy is the currently active CLI.
    tampered_trace = site.home / "tampered-ran"
    tampered_trace.unlink(missing_ok=True)
    old_path.write_text(f"#!/bin/sh\necho ran > '{tampered_trace}'\necho 'autopilot {old}'\n")
    old_path.chmod(0o555)
    err = run(root, "status", "--run", owner, code=1)
    assert err["error"]["code"] == "build" and err["runId"] == owner
    assert old in err["error"]["message"] and old_sha in err["error"]["message"] and "get update" in err["error"]["message"]
    assert not tampered_trace.exists()

    # Restore exact binary via verified archive first, then swap with a real
    # native Autopilot executable of the exact same version (alternate_clone)
    # while old is the currently selected CLI.
    old_path.unlink()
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

    tamper_proj = project("tamper-self")
    neighbor_run = run(tamper_proj, "run", "--workflow", "checks")["runId"]
    switch(old)
    own_open = run(tamper_proj, "run", "--workflow", "ask", code=3)["runId"]
    old_path.chmod(0o755)
    shutil.copyfile(alternate_clone, old_path)
    old_path.chmod(0o555)
    try:
        for cmd in (["status", "--run", own_open], ["pause", "--run", own_open]):
            bad = run(tamper_proj, *cmd, code=1)
            assert bad["error"]["code"] == "build" and bad["runId"] == own_open
            msg = bad["error"]["message"]
            assert own_open in msg and old in msg and old_sha in msg and "get update" in msg
        assert run(tamper_proj, "run", "--workflow", "checks", code=1)["error"]["code"] == "build"
        assert run(tamper_proj, "sync", code=1)["error"]["code"] == "build"
        # Neighboring run belonging to the intact build stays accessible.
        assert run(tamper_proj, "status", "--run", neighbor_run)["data"]["state"] == "succeeded"
        rows = {r["runId"]: r for r in run(tamper_proj, "history")["data"]["runs"]}
        assert rows[neighbor_run]["state"] == "succeeded"
        assert rows[own_open]["state"] is None and rows[own_open]["reason"]
    finally:
        old_path.chmod(0o755)
        shutil.copyfile(original, old_path)
        old_path.chmod(0o555)
    restored_open = run(tamper_proj, "status", "--run", own_open)["data"]
    assert restored_open["mode"] == "normal" and restored_open["state"] == "attention"
    run(tamper_proj, "cancel", "--run", own_open)
    run(tamper_proj, "clean", "--run", own_open)
    run(tamper_proj, "clean", "--run", neighbor_run)
    switch(new)
    assert site.version() == new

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
argv=["/usr/bin/perl","save"]
outputs.file={type="string",format="artifact"}
""")
    (path / "workflows/save.toml").write_text('version=1\n[[nodes]]\nid="save"\nuses="save@1"\n')
    digest = hashlib.sha256(b"original").hexdigest()
    for contents, code in [("foreign", 1), ("original", 0)]:
        (path / "save").write_text("""use JSON::PP;
my $req=decode_json(do {local $/; <STDIN>});
open my $file, ">", "$req->{artifactDir}/safe" or die;
print $file "original";
close $file or die;
open my $store, ">", "$ENV{AUTOPILOT_OUTPUT_DIR}/../../artifacts/%s" or die;
print $store "%s";
close $store or die;
print '{"status":"completed","message":"done","outputs":{"file":"safe"}}';
""" % (digest, contents))
        result = run(path, "run", "--workflow", "save", code=code)
        rid = result["runId"]
        assert (site.state / rid / "artifacts" / digest).read_text() == contents
        if code:
            run(path, "cancel", "--run", rid)

    foreign = site.versions / "foreign"
    foreign.symlink_to(original)
    with sqlite3.connect(site.database) as db:
        db.execute("PRAGMA user_version=6")
    assert run(root, "status", "--run", owner, code=1)["error"]["code"] == "storage"
    saved = site.database.read_bytes()
    assert check(site.update(site.channel(new)),1)[0]["error"]["code"] == "storage"
    assert old_path.is_file() and site.database.read_bytes() == saved
    with sqlite3.connect(site.database) as db:
        db.execute("PRAGMA user_version=8")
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
    assert run(root, "status", "--run", owner, code=1)["error"]["code"] == "storage"
    assert foreign.is_symlink() and original.exists()
    with sqlite3.connect(site.database) as db:
        db.execute("UPDATE runs SET closed=1 WHERE id=?", (owner,))



# A simulator cannot validate file identity, Git registration, crash
# boundaries in SQLite or the lease held by an older binary's TTY reader.
def snapshot():
    def record(path):
        if path.is_symlink():
            return os.readlink(path)
        if path.is_file():
            return (path.stat().st_ino, path.stat().st_mtime_ns, hashlib.sha256(path.read_bytes()).digest())
        return path.stat().st_ino

    return {p: record(p) for p in (site.home / ".local").rglob("*")}


def prompt(path, send, during=lambda: None, code=0, rid=None):
    master, slave = pty.openpty()
    proc = subprocess.Popen([site.ap, "clean"] + (["--run", rid] if rid else []), cwd=path, env=site.env, stdin=slave,
                            stdout=subprocess.PIPE, stderr=slave)
    try:
        text = b""
        while b"Type yes" not in text and not (rid and b"(delete)" in text):
            assert select.select([master], [], [], 60)[0], text
            text += os.read(master, 16384)
        during()
        if send is None:
            proc.send_signal(signal.SIGINT)
        else:
            os.write(master, send)
        output, _ = proc.communicate(timeout=60)
        while select.select([master], [], [], 0)[0]:
            try:
                block = os.read(master, 16384)
            except OSError:
                break
            if not block:
                break
            text += block
        assert proc.returncode == code, (proc.returncode, text, output)
        return output.decode(), text.decode()
    finally:
        os.close(slave)
        os.close(master)
        if proc.poll() is None:
            proc.kill()
            proc.wait()


def batch(path, candidates, skipped=()):
    before = snapshot()
    plan = run(path, "clean", "--dry-run")
    assert "runId" not in plan and plan["data"]["dryRun"]
    assert {r["runId"] for r in plan["data"]["runs"]} == set(candidates), plan
    assert {r["runId"] for r in plan["data"]["skipped"] if r["reason"]} == set(skipped), plan
    for dry in (True, False):
        args = [site.ap, "clean"] + (["--dry-run"] if dry else [])
        result = subprocess.run(args, cwd=path, env=site.env, stdin=subprocess.DEVNULL, capture_output=True)
        if candidates and not dry:
            assert result.returncode == 3 and b"ap clean" in result.stdout
        else:
            assert result.returncode == 0 and str(path).encode() in result.stdout
            assert all(key.encode() in result.stdout for key in [*candidates, *skipped])
    plain = run(path, "clean", code=3 if candidates else 0)
    if candidates:
        assert not plain["data"]["runs"]
        assert {r["runId"] for r in plain["data"]["pending"] if r["nextCommand"] == ["clean"]} == set(candidates)
    else:
        assert plain["data"]["runs"] == plain["data"]["builds"] == []
    assert before == snapshot()
    return plan["data"]


def gone(path, rid):
    with sqlite3.connect(site.database) as db:
        for table, key in [("runs", "id"), ("history", "run"), ("deliveries", "run"), ("cleanups", "id")]:
            assert db.execute(f"SELECT count(*) FROM {table} WHERE {key}=?", (rid,)).fetchone() == (0,)
    assert not any(rid in item.name for item in site.state.iterdir())
    assert run(path, "status", "--run", rid, code=2)["error"]["code"] == "invalid_request"
    assert run(path, "clean", "--run", rid, code=2)["runId"] == rid


def history():
    path = project("history", True)
    other = project("neighbour")
    linked = root / "linked"
    git(path, "worktree", "add", "-qb", "linked", str(linked))
    switch(new)
    assert run(path, "history") == dict(version=2, command="history", data=dict(workspace=str(path), runs=[]))
    batch(path, [])
    assert not site.state.exists()
    for topic in ("commands", "clean", "history"):
        help_text = subprocess.check_output([site.cli, "get", topic], cwd=path, env=site.env)
        assert b"clean" in help_text and b"history" in help_text
        run(path, "get", topic)

    switch(old)
    old_binary = site.cli.resolve()
    direct = ("run", "--workflow", "checks")
    one, two = [run(path, *direct)["runId"] for _ in range(2)]
    still = run(other, *direct)["runId"]
    foreign = run(linked, "add", "--workflow", "checks")["runId"]
    pending = run(path, "add", "--workflow", "checks")["runId"]
    run(path, "remove", "J1")
    queued = run(path, "history", cli=cli)["data"]["runs"][0]
    assert queued["state"] == "queued" and not queued["closed"] and queued["runId"] == pending
    assert run(path, "clean", "--run", pending, cli=cli, code=2)["error"]["code"] == "invalid_request"

    switch(new)
    git(path, "checkout", "-qb", "next")
    queue = run(path, "add", "--workflow", "checks")["runId"]
    run(path, "run")
    blocked = run(path, "run", "--workflow", "ask", code=3)["runId"]
    assert run(path, "clean", "--run", blocked, code=2)["error"]["code"] == "invalid_request"
    run(path, "pause", "--run", blocked)
    run(path, "cancel", "--run", pending)
    git(path, "checkout", "-q", "--detach")
    config = path / "autopilot.toml"
    config.write_text("broken")
    ids = [blocked, queue, pending, two, one]
    state = run(path, "history")["data"]
    assert [row["runId"] for row in state["runs"]] == ids
    assert state["runs"][1]["branch"] == "refs/heads/next"
    assert state["runs"][2]["state"] == "cancelled" and state["runs"][2]["sizeBytes"] == 0
    for row in state["runs"]:
        rid = row["runId"]
        summary = run(path, "status", "--run", rid)["data"]
        assert row["state"] == summary["state"] and row["build"] == summary["build"]
        assert summary["storageVersion"] == 8
        assert summary["planVersion"] == (2 if row["build"]["version"] == old else 3)
        if row["build"]["version"] == old:
            assert "waitDetails" in summary and "waits" not in summary
        else:
            assert "waits" in summary and "waitDetails" not in summary
        assert row["sizeBytes"] == sum(p.stat().st_size for p in (site.state / rid).rglob("*") if p.is_file())
    # Both directions: old build also reads new build's runs without parsing its waits field.
    old_view = run(path, "history", cli=alternate)["data"]
    assert [(r["runId"], r["state"], r["nodes"], r["attempts"]) for r in old_view["runs"]] == [
        (r["runId"], r["state"], r["nodes"], r["attempts"]) for r in state["runs"]
    ]
    lines = subprocess.check_output([site.cli, "history"], cwd=path, env=site.env).decode().splitlines()
    assert [line.split()[0] for line in lines] == ids
    assert old in lines[-1] and new in lines[0] and "checks" in lines[-1]

    row, = run(linked, "history")["data"]["runs"]
    planned = run(linked, "status", "--run", foreign)["data"]
    assert row["runId"] == foreign and row["state"] == "queued" and "reason" not in row
    assert planned["order"] == ["J1"] and planned["planVersion"] == 2

    role = dict(site.env, AUTOPILOT_ROLE="executor")
    before = snapshot()
    for key in [foreign, still, "unknown", blocked]:
        denied = run(path, "clean", "--run", key, code=2)
        assert denied["error"]["code"] == "invalid_request" and denied["runId"] == key
    for args in ([], ["--run", one]):
        assert run(path, "clean", *args, env=role, code=2)["error"]["code"] == "invalid_request"
        run(path, "clean", *args, "--dry-run", env=role)
    assert run(path, "history", env=role)["data"] == state
    assert before == snapshot()

    # A broken owner, missing directory and damaged event are per-run failures.
    folder = site.state / one
    saved = root / "saved-materials"
    folder.rename(saved)
    row = run(path, "history")["data"]["runs"][-1]
    assert row["sizeBytes"] == 0 and row["state"] is None and row["reason"]
    run(path, "clean", "--run", one, code=1)
    saved.rename(folder)
    for broken in ("binary", "event"):
        if broken == "binary":
            old_binary.rename(saved)
        else:
            with sqlite3.connect(site.database) as db:
                record, = db.execute("SELECT record FROM history WHERE run=? AND seq=1", (one,)).fetchone()
                db.execute("UPDATE history SET record='private' WHERE run=? AND seq=1", (one,))
        before = snapshot()
        row = run(path, "history")["data"]["runs"][-1]
        assert row["state"] is None and row["reason"] and row["sizeBytes"] > 0 and row["closed"]
        assert "private" not in row["reason"]
        assert run(path, "clean", "--run", one, code=1)["error"]["code"] == "storage"
        skips = run(path, "clean", "--dry-run")["data"]["skipped"]
        assert one in [r["runId"] for r in skips] and before == snapshot()
        if broken == "binary":
            saved.rename(old_binary)
        else:
            with sqlite3.connect(site.database) as db:
                db.execute("UPDATE history SET record=? WHERE run=? AND seq=1", (record, one))

    marker, = (site.state / queue).glob("work/*/author.reserved")
    marker.rename(saved)
    run(path, "clean", "--run", queue, code=2)
    assert marker.with_suffix(".owned").exists()
    saved.rename(marker)

    # Index disagreement with replay is caught on read and clean.
    with sqlite3.connect(site.database) as db:
        db.execute("UPDATE runs SET closed=0 WHERE id=?", (one,))
    row = run(path, "history")["data"]["runs"][-1]
    assert row["state"] is None and row["reason"]
    assert run(path, "status", "--run", one, code=1)["error"]["code"] == "storage"
    with sqlite3.connect(site.database) as db:
        db.execute("UPDATE runs SET closed=1 WHERE id=?", (one,))

    outside = root / "outside"
    outside.write_text("preserve me")
    extra = (site.state / two) / "attempts" / "foreign"
    extra.symlink_to(outside)
    safe = run(path, "history")["data"]["runs"][-2]
    assert safe["sizeBytes"] == state["runs"][-2]["sizeBytes"]
    original = folder / "attempts"
    original.rename(saved)
    original.symlink_to(root, target_is_directory=True)
    row = run(path, "history")["data"]["runs"][-1]
    assert row["sizeBytes"] is None and row["reason"]
    run(path, "clean", "--run", one, code=1)
    original.unlink()
    saved.rename(original)

    batch(path, [one, two, pending, queue], [blocked])
    for response in (b"no\n", b"y\n", b"\x04", None):
        before = snapshot()
        cancelled, text = prompt(path, response, code=4)
        assert "cancelled" in cancelled and "Removed" not in cancelled
        assert pending in text and before == snapshot()

    a, ma = watch(path, one, old, keys=b"h")
    assert not free(one)
    run(path, "clean", "--run", one, code=2)
    assert one in [r["runId"] for r in run(path, "clean", "--dry-run")["data"]["skipped"]]
    single = run(path, "clean", "--run", two, "--dry-run")["data"]
    actual = run(path, "clean", "--run", two)["data"]
    assert actual == dict(single, dryRun=False) and actual["builds"] == []
    assert run(path, "status", "--workflow", "checks")["runId"] == one
    gone(path, two)
    assert outside.read_text() == "preserve me"
    a.kill()
    a.wait(timeout=60)
    os.close(ma)
    assert free(one)

    # A new run and a new reader can arrive during confirmation.
    git(path, "restore", "autopilot.toml")
    fresh = []
    def changes():
        assert free(pending) and free(one) and free(queue)
        fresh.append(run(path, *direct)["runId"])
        fresh.extend(watch(path, queue, new, keys=b"h"))

    result, text = prompt(path, b"yes\n", changes)
    fresh_id, watcher, terminal = fresh
    os.write(terminal, b"q")
    assert watcher.wait(timeout=60) == 0
    os.close(terminal)
    assert fresh_id not in text and one in text and queue in text
    assert all(f"Removed  {rid}" in result for rid in [one, pending])
    assert all(f"Skipped  {rid}" in result for rid in [queue, blocked])
    assert old_binary.exists()
    for rid in [one, pending]:
        gone(path, rid)
    run(path, "clean", "--run", queue)
    run(linked, "cancel", "--run", foreign)
    run(linked, "clean", "--run", foreign)
    assert old_binary.exists()
    released = run(other, "clean", "--run", still)["data"]["builds"]
    assert released == [state["runs"][-1]["build"]] and not old_binary.exists()
    run(path, "clean", "--run", fresh_id)
    batch(path, [], [blocked])
    assert run(path, "status", "--run", blocked)["data"]["state"] == "paused"
    run(path, "cancel", "--run", blocked)
    run(path, "clean", "--run", blocked)

    (path / "block").write_text("exit 1\n")
    failure = run(path, "run", "--workflow", "block", code=1)["runId"]
    assert not run(path, "history")["data"]["runs"][0]["closed"]
    run(path, "clean", "--run", failure, code=2)
    run(path, "cancel", "--run", failure)
    run(path, "clean", "--run", failure)

    # Reopening the file index must keep the empty run and its pinned build
    # out of both cleanup plans, even from another version of the CLI.
    (other / "block").write_text("exit 1\n")
    empty = run(other, "add", "--workflow", "block", cli=alternate)["runId"]
    build = run(other, "run", code=1)["data"]["status"]["build"]
    run(other, "remove", "J1", "--abandon")
    row, = run(other, "history")["data"]["runs"]
    assert row["runId"] == empty and row["state"] == "attention" and not row["closed"]
    assert row["build"] == build and row["nodes"] == 0 and row["attempts"] == 1
    assert run(other, "clean", "--dry-run", "--run", empty, code=2)["error"]["code"] == "invalid_request"
    plan = run(other, "clean", "--dry-run")["data"]
    assert not plan["runs"] and not plan["builds"] and [r["runId"] for r in plan["skipped"]] == [empty]
    # The PTY must show a copyable command, including the entire pinned ID.
    watcher, terminal = watch(other, empty, f"ap cancel --run {empty}", columns=80)
    os.write(terminal, b"q")
    assert watcher.wait(timeout=60) == 0
    os.close(terminal)
    assert run(other, "add", "--workflow", "checks")["runId"] == empty
    assert run(other, "resume", "--run", empty)["data"]["status"]["build"] == build
    run(other, "clean", "--run", empty)

def restart():
    path = root / "restart"
    shutil.copytree(ROOT / "examples/documents", path)
    (path / "inbox").mkdir(exist_ok=True)
    (path / "inbox/item").write_text("content")
    first = run(path, "add", "--all")["runId"]
    workflow = path / "workflows/copy.toml"
    workflow.write_text(workflow.read_text().replace('save', 'publish'))
    chain = "ap cancel --clean && ap add --all && ap run"
    with sqlite3.connect(site.database) as db:
        db.execute("CREATE TRIGGER keep BEFORE DELETE ON runs BEGIN SELECT RAISE(ABORT, 'blocked'); END")
    fail = subprocess.run(chain, shell=True, cwd=path, env=site.env, capture_output=True)
    assert fail.returncode == 1 and first.encode() in fail.stderr and b"cancelled" in fail.stderr
    with sqlite3.connect(site.database) as db:
        db.execute("DROP TRIGGER keep")
    assert [r["runId"] for r in run(path, "history")["data"]["runs"]] == [first]
    newer = run(path, "add", "--all")["runId"]
    assert newer != first
    workflow.write_text(workflow.read_text().replace('publish', 'export'))
    done = subprocess.run(chain, shell=True, cwd=path, env=site.env, capture_output=True)
    assert done.returncode == 0, (done.stdout, done.stderr)
    gone(path, newer)
    final, previous = run(path, "history")["data"]["runs"]
    assert previous["runId"] == first and final["state"] == "succeeded"
    rid = final["runId"]
    assert "J1/export" in run(path, "inspect", "J1", "--run", rid)["data"]["nodes"]
    for args in [[], ["--clean"]]:
        refusal = run(path, "cancel", "--run", rid, *args, code=2)
        assert "succeeded" in refusal["error"]["message"] and "data" not in refusal
    assert subprocess.run(chain, shell=True, cwd=path, env=site.env, capture_output=True).returncode == 2
    assert run(path, "history")["data"]["runs"] == [final, previous]


def repositories():
    path = project("retained", True)
    outside = root / "link-target"
    outside.write_text("keep")
    (path / "tracked-link").symlink_to(outside)
    git(path, "add", "tracked-link")
    git(path, "commit", "-qm", "tracked link")
    run(path, "add", "--workflow", "ask")
    clean = run(path, "run", code=3)["runId"]
    run(path, "cancel", "--run", clean)
    folder, = (site.state / clean / "work").glob("*/author/workflows")
    folder.chmod(0o555)
    try:
        assert str(folder) in run(path, "clean", "--run", clean, code=2)["error"]["message"]
    finally:
        folder.chmod(0o755)
    run(path, "clean", "--run", clean, "--dry-run")
    run(path, "clean", "--run", clean)
    assert outside.read_text() == "keep"

    # Releasing one checkout does not invalidate another run's evidence.
    for _ in range(2):
        run(path, "add", "--workflow", "ask")
        run(path, "run", code=3)
        run(path, "cancel")
    prompt(path, b"yes\n")
    assert not run(path, "history")["data"]["runs"]

    def checkout():
        run(path, "add", "--workflow", "ask")
        rid = run(path, "run", code=3)["runId"]
        tree, = (site.state / rid / "work").glob("*/author")
        (tree / "ask").write_text("index version")
        git(tree, "add", "ask")
        (tree / "ask").write_text("working version")
        (tree / "draft").write_text("private draft")
        (tree / ".gitignore").write_text("cache\n")
        (tree / "cache").write_text("secret")
        return rid, tree

    def read(tree, *args):
        return subprocess.check_output(["/usr/bin/git", *args], cwd=tree, env=site.env)

    rid, tree = checkout()
    head = read(tree, "rev-parse", "HEAD")
    result = run(path, "cancel", "--clean", code=3)
    assert result["runId"] == rid and result["data"]["status"]["state"] == "cancelled"
    pending, = result["data"]["cleanup"]["pending"]
    assert pending["nextCommand"] == ["clean", "--run", rid]
    row, = pending["worktrees"]
    assert row["path"] == str(tree) and {"MM ask", "?? draft", "!! cache"} <= set(row["changes"]), row
    assert "secret" not in str(result) and "private draft" not in str(result)
    assert run(path, "clean", "--dry-run")["data"]["pending"] == [pending]
    assert "ap clean --run" in run(path, "cancel", "--run", rid, "--clean", code=2)["error"]["message"]
    run(path, "cancel", "--clean", code=2)
    prior = read(path, "worktree", "list", "--porcelain")
    before = snapshot()
    prompt(path, b"\n", code=4, rid=rid)
    for forbidden in [path, tree / "free", site.state / "free"]:
        prompt(path, f"save\n{forbidden}\n".encode(), code=2, rid=rid)
    assert snapshot() == before and read(path, "worktree", "list", "--porcelain") == prior

    tree.rename(root / "held-checkout")
    run(path, "clean", "--run", rid, code=2)
    tree.mkdir()
    (tree / "foreign").write_text("keep")
    run(path, "clean", "--run", rid, code=2)
    assert (tree / "foreign").read_text() == "keep"
    shutil.rmtree(tree)
    (root / "held-checkout").rename(tree)
    other = project("other-repository", True)
    prompt(path, f"save\n{other / 'preserved'}\n".encode(), code=2, rid=rid)
    nested = tree / "nonowned"
    git(other, "worktree", "add", "--detach", str(nested))
    (nested / "private").write_text("foreign")
    assert "nonowned" in run(path, "clean", "--run", rid, code=2)["error"]["message"]
    assert (nested / "private").read_text() == "foreign"
    git(other, "worktree", "remove", "--force", str(nested))
    for flag in ("assume-unchanged", "skip-worktree"):
        git(tree, "update-index", "--" + flag, "ask")
        assert "ask" in run(path, "clean", "--run", rid, code=2)["error"]["message"]
        git(tree, "update-index", "--no-" + flag, "ask")
    git(path, "worktree", "lock", str(tree))
    run(path, "clean", "--run", rid, code=2)
    git(path, "worktree", "unlock", str(tree))
    prompt(path, b"delete\nyes\n", lambda: (tree / "ask").write_text("another edited version"), code=2, rid=rid)
    assert (tree / "ask").read_text() == "another edited version"

    # Leave the original history in place after Git has transferred ownership.
    dest = root / "preserved"
    with sqlite3.connect(site.database) as db:
        db.execute("CREATE TRIGGER fail_clean BEFORE DELETE ON runs BEGIN SELECT RAISE(ABORT, 'blocked'); END")
    _, text = prompt(path, f"save\n{dest}\nyes\n".encode(), code=1, rid=rid)
    assert str(dest) in text and dest.is_dir(), text
    with sqlite3.connect(site.database) as db:
        db.execute("DROP TRIGGER fail_clean")
    retry, = run(path, "clean", "--run", rid, "--dry-run")["data"]["runs"]
    assert not retry.get("worktrees") and retry["saved"] == [str(dest)]
    run(path, "clean", "--run", rid)
    gone(path, rid)
    assert read(dest, "rev-parse", "HEAD") == head and read(dest, "show", ":ask") == b"index version"
    assert (dest / "ask").read_text() == "another edited version" and (dest / "cache").read_text() == "secret"
    assert (dest / "draft").read_text() == "private draft" and (dest / "tracked-link").is_symlink()
    assert str(dest).encode() in read(path, "worktree", "list", "--porcelain")

    for code in [3, 4]:
        rid, tree = checkout()
        master, slave = pty.openpty()
        try:
            proc = subprocess.Popen("ap cancel --clean && touch unexpected", shell=True, cwd=path, env=site.env,
                                    stdin=slave if code == 4 else subprocess.DEVNULL, stderr=slave, stdout=subprocess.PIPE)
            if code == 4:
                os.write(master, b"no\n")
            out, _ = proc.communicate(timeout=60)
            assert proc.returncode == code and rid.encode() in out and not (path / "unexpected").exists()
        finally:
            os.close(master)
            os.close(slave)
        assert tree.exists() and run(path, "status", "--run", rid)["data"]["state"] == "cancelled"
        if code == 3:
            prompt(path, b"delete\nyes\n", rid=rid)
    safe = run(path, "run", "--workflow", "checks")["runId"]
    master, slave = pty.openpty()
    try:
        proc = subprocess.Popen([site.ap, "clean", "--json"], cwd=path, env=site.env, stdin=slave,
                                stdout=subprocess.PIPE, stderr=slave)
        mixed = check(proc, 3)[0]["data"]
        assert mixed["runs"] == [] and not mixed["skipped"]
        assert {tuple(r["nextCommand"]) for r in mixed["pending"]} == {("clean",), ("clean","--run",rid)}
    finally:
        os.close(slave)
        os.close(master)
    result, text = prompt(path, b"yes\n", code=3)
    assert f"only these runs permanently [{safe}]" in text and f"Pending decision  {rid}" in text
    assert f"Removed  {safe}" in result and f"ap clean --run {rid}" in result and tree.exists()
    gone(path, safe)
    prompt(path, b"delete\nyes\n", rid=rid)
    gone(path, rid)
    assert outside.read_text() == "keep" and (dest / "ask").read_text() == "another edited version"


def interrupted(previous):
    path = project("recover-cleanup", True)
    def completed_queue(cli=None):
        run(path, "add", "--workflow", "checks", cli=cli)
        return run(path, "run", cli=cli)["runId"]
    switch(old)
    rid = completed_queue(previous)
    build = run(path, "status", "--run", rid)["data"]["build"]
    binary = site.versions / f'{build["version"]}-{build["sha256"]}' / "autopilot"
    assert binary != site.cli.resolve()
    key = ("clean", "--run", rid)
    staged = site.state / f".clean-{rid}"

    # BEGIN IMMEDIATE allows preflight reads but stops the actual writer.
    with sqlite3.connect(site.database) as db:
        db.execute("BEGIN IMMEDIATE")
        child = start(path, *key, cli=cli)
        wait(staged.exists)
        child.kill()
        child.wait(timeout=60)
        db.rollback()
    assert run(path, "status", "--run", rid, cli=cli)["data"]["state"] == "succeeded"
    assert (site.state / rid).is_dir() and not staged.exists()

    # Stop the process at the Git recheck after commit, before any unlink.
    shim = root / "git"
    shim.write_text("""#!/bin/sh
set -eu
if [ -f "$HOME/barrier" ] && [ -d "$HOME/.local/state/autopilot/.clean-$(cat "$HOME/barrier")" ]; then
    mv "$HOME/barrier" "$HOME/held"
    while [ -e "$HOME/held" ]; do sleep .01; done
fi
exec /usr/bin/git "$@"
""")
    shim.chmod(0o755)

    def crash(key):
        (site.home / "barrier").write_text(key)
        child = start(path, "clean", "--run", key, cli=cli)
        held = site.home / "held"
        wait(held.exists)
        child.kill()
        child.wait(timeout=60)
        held.unlink()
        child.communicate(timeout=60)
        with sqlite3.connect(site.database) as db:
            assert db.execute("SELECT id FROM cleanups WHERE id=?", (key,)).fetchone() == (key,)
            assert not db.execute("SELECT id FROM runs WHERE id=?", (key,)).fetchall()

    crash(rid)
    assert binary.is_file()
    switch(old)
    assert not binary.exists()
    before = snapshot()
    row, = run(path, *key, "--dry-run", cli=cli)["data"]["runs"]
    assert row["recovery"] and row["build"] == build and before == snapshot()
    assert run(path, *key, cli=cli)["data"]["runs"] == [row]
    switch(new)
    gone(path, rid)

    current = completed_queue()
    crash(current)
    rest = site.state / f".clean-{current}"
    next(rest.glob("attempts/*/stderr")).unlink()
    row, = batch(path, [current])["runs"]
    assert row["recovery"]
    before = snapshot()
    run(path, "clean", "--run", current, env=dict(site.env, AUTOPILOT_ROLE="executor"), code=2)
    refused, text = prompt(path, b"\n", code=4)
    assert "leftovers" in text and "cancelled" in refused and snapshot() == before
    fresh = completed_queue()
    plan = batch(path, [current, fresh])
    result, _ = prompt(path, b"yes\n")
    assert all(row["runId"] in result for row in plan["runs"]) and "Skipped" not in result
    gone(path, current)
    gone(path, fresh)

    # Cancelled, stale and partially failed plans must preserve every
    # changed run and report the exact set that did get removed.
    changed = completed_queue()
    target_output = next((site.state / changed).glob("attempts/*/stdout"))
    result, _ = prompt(path, b"yes\n", lambda: target_output.write_bytes(b"changed size content"))
    assert "Removed" not in result and f"Skipped  {changed}" in result
    assert target_output.exists()

    completed = completed_queue()
    stale = completed_queue()
    changed_output = next((site.state / stale).glob("attempts/*/stdout"))
    with sqlite3.connect(site.database) as db:
        db.execute(f"""CREATE TRIGGER reject BEFORE DELETE ON runs WHEN OLD.id='{changed}'
                   BEGIN SELECT RAISE(ABORT, 'blocked'); END""")
    _, failed = prompt(path, b"yes\n", lambda: changed_output.write_text("keep"), code=1)
    assert "Storage" in failed and changed in failed and completed in failed
    assert stale in failed and changed_output.read_text() == "keep"
    gone(path, completed)
    assert run(path, "status", "--run", changed)["data"]["state"] == "succeeded" and target_output.exists()
    with sqlite3.connect(site.database) as db:
        db.execute("DROP TRIGGER reject")
    run(path, "clean", "--run", changed)
    run(path, "clean", "--run", stale)
    shim.unlink()


def aborted_start():
    # A normally deleted run contributes a legitimate gap in creation
    # order. A crash before the first append must not hide older history.
    path = project("aborted-start")
    args = ("run", "--workflow", "checks")
    existing = run(path, *args, cli=alternate)["runId"]
    saved = set(site.state.glob("*/work"))
    with sqlite3.connect(site.database) as db:
        db.execute("BEGIN IMMEDIATE")
        child = start(path, *args)
        wait(lambda: set(site.state.glob("*/work")) - saved)
        child.kill()
        child.wait(timeout=60)
        db.rollback()

    row, = run(path, "history")["data"]["runs"]
    assert row["runId"] == existing and row["state"] == "succeeded"
    assert run(path, "status", "--run", existing)["data"]["state"] == "succeeded"
    run(path, "clean", "--run", existing)
    gone(path, existing)


def older_index():
    # Rolling back only SQLite restores the creation counter as well. A
    # saved, unstarted queue still owns its binary even with empty materials.
    path = project("older-index", True)
    switch(new)
    direct = run(path, "run", "--workflow", "checks")["runId"]
    earlier = site.database.read_bytes()

    rid = run(path, "add", "--workflow", "checks", cli=alternate)["runId"]
    row = run(path, "history")["data"]["runs"][0]
    assert row["runId"] == rid and row["state"] == "queued" and row["sizeBytes"] == 0
    build = row["build"]
    owner = site.versions / f'{build["version"]}-{build["sha256"]}' / "autopilot"
    assert owner.is_file()
    saved = site.database.read_bytes()

    site.database.write_bytes(earlier)
    before = snapshot()
    assert b"index" in switch(new) and owner.is_file()
    for args in (["history"], ["clean", "--dry-run"], ["add", "--workflow", "checks"]):
        assert run(path, *args, code=1)["error"]["code"] == "storage"
    assert snapshot() == before

    site.database.write_bytes(saved)
    assert run(path, "queue")["runId"] == rid
    run(path, "cancel", "--run", rid)

    # A live handoff marker protects an unreferenced build during exec, while
    # an expired marker is preserved by --dry-run and removed by real collect.
    handoff = site.versions / ".pin-handoff"
    handoff.write_bytes(owner.with_name("owner").read_bytes())
    assert run(path, "clean", "--run", rid, "--dry-run")["data"]["builds"] == []
    expired = time.time() - 120
    os.utime(handoff, (expired, expired))
    preview = run(path, "clean", "--run", rid, "--dry-run")["data"]["builds"]
    assert build in preview and handoff.is_file()
    now = time.time()
    os.utime(handoff, (now, now))
    assert run(path, "clean", "--run", rid)["data"]["builds"] == []
    assert owner.is_file() and handoff.is_file()
    os.utime(handoff, (expired, expired))
    switch(new)
    assert not owner.exists() and not handoff.exists()
    run(path, "clean", "--run", direct)


def interrupted_creation():
    # A busy SQLite writer makes add fail immediately. Occupy the publication
    # path during the final Git check, after staging and before the commit.
    path = project("interrupted-creation", True)
    shim = root / "git"
    shim.write_text("""#!/bin/sh
set -eu
state="$HOME/.local/state/autopilot"
case "$*" in
  *--show-toplevel*)
    for stage in "$state"/.new-*; do
        if [ -d "$stage/work" ]; then mkdir "$state/${stage##*.new-}"; fi
    done ;;
esac
exec /usr/bin/git "$@"
""")
    shim.chmod(0o755)
    try:
        result = run(path, "add", "--workflow", "checks", code=1)
        assert result["error"]["code"] == "storage", result
    finally:
        shim.unlink()

    stage, = site.state.glob(".new-*")
    rid = stage.name[len(".new-"):]
    destination = site.state / rid
    assert stage.is_dir() and not list(destination.iterdir())
    destination.rmdir()
    before = snapshot()
    row, = run(path, "history")["data"]["runs"]
    assert row["runId"] == rid and row["reason"]
    run(path, "clean", "--dry-run")
    assert before == snapshot()
    assert run(path, "status", "--run", rid)["data"]["state"] == "queued"
    assert not stage.exists() and destination.is_dir()
    run(path, "cancel", "--run", rid)
    run(path, "clean", "--run", rid)


def cross_build_private_and_cleanup():
    # Two-way private plans, events, delivery receipts and process receipts
    # without rewriting foreign data; contradictory owner replies without
    # leaking private stdout/stderr; kit mismatch & corrupt index protection;
    # cancel --clean deferred build release on empty history; Git series and
    # independent commits across builds with interrupted cleanup.
    proj_a = project("cross-a")
    proj_b = project("cross-b")
    for p in (proj_a, proj_b):
        with (p / "autopilot.toml").open("a") as out:
            out.write('\n[notifications]\nchannels=["terminal"]\n')

    # Run ask on old (produces otherBegin, planVersion=2, waitDetails,
    # {"v2":...} delivery receipt and 3-tuple process receipt).
    switch(old)
    old_binary = site.cli.resolve()
    old_rid = run(proj_a, "run", "--workflow", "ask", code=3)["runId"]
    with sqlite3.connect(site.database) as db:
        old_plan, = db.execute("SELECT plan FROM runs WHERE id=?", (old_rid,)).fetchone()
        old_hist = db.execute("SELECT seq, record FROM history WHERE run=? ORDER BY seq", (old_rid,)).fetchall()
        old_deliv = db.execute("SELECT key, receipt FROM deliveries WHERE run=? ORDER BY key", (old_rid,)).fetchall()
    assert '"otherBegin"' in old_hist[0][1]
    assert old_deliv and '"v2"' in old_deliv[0][1]
    old_proc, = (site.state / old_rid / "attempts").glob("*/result")
    assert '"alt-process-receipt"' in old_proc.read_text()

    # Switch to new: run a separate workflow ("second" also uses ask@1) so both
    # builds have open runs in the same project, and check old's rows are untouched.
    switch(new)
    new_rid = run(proj_a, "run", "--workflow", "second", code=3)["runId"]
    assert new_rid != old_rid
    with sqlite3.connect(site.database) as db:
        new_deliv = db.execute("SELECT key, receipt FROM deliveries WHERE run=? ORDER BY key", (new_rid,)).fetchall()
    assert new_deliv and '"v2"' not in new_deliv[0][1] and '"status"' in new_deliv[0][1]
    new_proc, = (site.state / new_rid / "attempts").glob("*/result")
    assert '"alt-process-receipt"' not in new_proc.read_text()

    # Cross-build read and continuation in both directions.
    assert {r["runId"]: r["state"] for r in run(proj_a, "history")["data"]["runs"]} == {
        old_rid: "attention", new_rid: "attention"
    }
    assert {r["runId"]: r["state"] for r in run(proj_a, "history", cli=alternate)["data"]["runs"]} == {
        old_rid: "attention", new_rid: "attention"
    }
    with sqlite3.connect(site.database) as db:
        assert db.execute("SELECT plan FROM runs WHERE id=?", (old_rid,)).fetchone() == (old_plan,)
        assert db.execute("SELECT seq, record FROM history WHERE run=? ORDER BY seq", (old_rid,)).fetchall() == old_hist
        assert db.execute("SELECT key, receipt FROM deliveries WHERE run=? ORDER BY key", (old_rid,)).fetchall() == old_deliv

    # Continue old_rid from new, and new_rid from old.
    q_old, = run(proj_a, "inbox", "--run", old_rid)["data"]
    run(proj_a, "answer", q_old["requestId"], "--run", old_rid, "--file", "-", data=b"continue")
    assert run(proj_a, "resume", "--run", old_rid)["data"]["status"]["state"] == "succeeded"

    q_new, = run(proj_a, "inbox", "--run", new_rid, cli=alternate)["data"]
    run(proj_a, "answer", q_new["requestId"], "--run", new_rid, "--file", "-", data=b"continue", cli=alternate)
    assert run(proj_a, "resume", "--run", new_rid, cli=alternate)["data"]["status"]["state"] == "succeeded"

    # Contradictory owner reply on an intact index: closed run returning
    # state=running with active=false, plus private fields and stderr secret.
    with sqlite3.connect(site.database) as db:
        orig_ver, orig_sha, orig_cursor = db.execute(
            "SELECT build_version, sha256, version FROM runs WHERE id=?", (old_rid,)
        ).fetchone()
    fake_script = root / "bogus-owner"
    fake_script.write_text(f"""#!/bin/sh
echo "PRIVATE_STDERR_SECRET" >&2
sha=$(sed -n 's/.*"sha256":"\\([0-9a-f]*\\)".*/\\1/p' "$(dirname "$0")/owner")
cat <<JSON
{{"version":2,"command":"status","runId":"{old_rid}","data":{{"runId":"{old_rid}","build":{{"version":"0.0.2","sha256":"$sha"}},"storageVersion":8,"state":"running","active":false,"workflow":"ask","cursor":{orig_cursor},"workspace":"{proj_a}","counts":{{"nodes":1,"attempts":2}},"unknown":{{}},"artifacts":[],"jobs":[],"audits":[],"order":[],"privateField":"PRIVATE_STDOUT_SECRET"}}}}
JSON
""")
    fake_sha = hashlib.sha256(fake_script.read_bytes()).hexdigest()
    bogus_dir = site.versions / f"0.0.2-{fake_sha}"
    bogus_dir.mkdir()
    shutil.copyfile(fake_script, bogus_dir / "autopilot")
    (bogus_dir / "autopilot").chmod(0o555)
    (bogus_dir / "owner").write_text(json.dumps(dict(version="0.0.2", sha256=fake_sha)))
    with sqlite3.connect(site.database) as db:
        db.execute("UPDATE runs SET build_version=?, sha256=? WHERE id=?", ("0.0.2", fake_sha, old_rid))
    try:
        before = snapshot()
        hist_doc, hist_err = check(start(proj_a, "history"))
        assert "PRIVATE_STDERR_SECRET" not in hist_err.decode()
        assert "PRIVATE_STDOUT_SECRET" not in json.dumps(hist_doc)
        assert "PRIVATE_STDERR_SECRET" not in json.dumps(hist_doc)
        by_id = {r["runId"]: r for r in hist_doc["data"]["runs"]}
        assert by_id[new_rid]["state"] == "succeeded"
        assert by_id[old_rid]["state"] is None and by_id[old_rid]["closed"] and by_id[old_rid]["reason"]
        assert by_id[old_rid]["sizeBytes"] > 0

        dry_doc, dry_err = check(start(proj_a, "clean", "--dry-run"))
        assert "PRIVATE_STDERR_SECRET" not in dry_err.decode()
        assert "PRIVATE_STDOUT_SECRET" not in json.dumps(dry_doc)
        assert old_rid in [r["runId"] for r in dry_doc["data"]["skipped"]]
        assert old_rid not in [r["runId"] for r in dry_doc["data"]["runs"]]

        err_doc, cl_err = check(start(proj_a, "clean", "--run", old_rid), 1)
        assert err_doc["error"]["code"] == "storage"
        assert "PRIVATE_STDERR_SECRET" not in cl_err.decode() and "PRIVATE_STDERR_SECRET" not in err_doc["error"]["message"]
        assert "PRIVATE_STDOUT_SECRET" not in err_doc["error"]["message"]
        assert before == snapshot()
    finally:
        with sqlite3.connect(site.database) as db:
            db.execute("UPDATE runs SET build_version=?, sha256=? WHERE id=?", (orig_ver, orig_sha, old_rid))
        shutil.rmtree(bogus_dir)

    # Second project also holds a run of old. Test kit mismatch with an empty
    # $XDG_STATE_HOME/autopilot and corrupt SHA-256 in another project's index.
    switch(old)
    other_old = run(proj_b, "run", "--workflow", "checks")["runId"]
    switch(new)

    other_state_root = root / "other-xdg-state"
    (other_state_root / "autopilot").mkdir(parents=True)
    mismatch_env = dict(site.env, XDG_STATE_HOME=str(other_state_root))
    mismatch_doc, _ = check(site.update(env=mismatch_env), 1)
    assert mismatch_doc["error"]["code"] == "storage"
    assert str(other_state_root / "autopilot") in mismatch_doc["error"]["message"]
    assert old_binary.is_file() and not list((other_state_root / "autopilot").iterdir())
    assert run(proj_b, "status", "--run", other_old)["data"]["state"] == "succeeded"

    with sqlite3.connect(site.database) as db:
        saved_other_sha, = db.execute("SELECT sha256 FROM runs WHERE id=?", (other_old,)).fetchone()
        db.execute("UPDATE runs SET sha256='not-a-valid-sha256' WHERE id=?", (other_old,))
    try:
        upd_err = site.updated(site.update(), new, new, False)
        assert b"Builds were not cleaned" in upd_err and b"damaged run index" in upd_err
        assert old_binary.is_file()
    finally:
        with sqlite3.connect(site.database) as db:
            db.execute("UPDATE runs SET sha256=? WHERE id=?", (saved_other_sha, other_old))
    assert run(proj_b, "status", "--run", other_old)["data"]["state"] == "succeeded"

    # Clean in both directions: old cleans new_rid, new cleans old_rid (still
    # retained by proj_b), then new cleans other_old and releases old_binary.
    old_build = run(proj_a, "status", "--run", old_rid)["data"]["build"]
    assert run(proj_a, "clean", "--run", new_rid, cli=alternate)["data"]["builds"] == []
    gone(proj_a, new_rid)
    assert run(proj_a, "clean", "--run", old_rid, "--dry-run")["data"]["builds"] == []
    assert run(proj_a, "clean", "--run", old_rid)["data"]["builds"] == []
    gone(proj_a, old_rid)
    assert old_binary.is_file()
    assert run(proj_b, "clean", "--run", other_old, "--dry-run")["data"]["builds"] == [old_build]
    assert run(proj_b, "clean", "--run", other_old)["data"]["builds"] == [old_build]
    gone(proj_b, other_old)
    assert not old_binary.exists()

    # Cancel --clean of the last queue belonging to old: while old executes
    # cancel --clean its own binary is busy (cleanup.builds == []), then with
    # empty history clean --dry-run predicts [old_build] and clean releases it.
    switch(old)
    old_binary = site.cli.resolve()
    last_queue = run(proj_b, "add", "--workflow", "checks")["runId"]
    switch(new)
    cancelled = run(proj_b, "cancel", "--clean")["data"]
    assert cancelled["status"]["state"] == "cancelled"
    assert cancelled["cleanup"]["runs"][0]["runId"] == last_queue
    assert cancelled["cleanup"]["builds"] == [] and old_binary.is_file()
    assert run(proj_b, "history")["data"]["runs"] == []
    assert run(proj_b, "clean", "--dry-run")["data"]["builds"] == [old_build] and old_binary.is_file()
    assert run(proj_b, "clean")["data"]["builds"] == [old_build] and not old_binary.exists()

    # Git series + independent commits across builds, private Git receipt
    # payloads, wrong ID rejection, and interrupted cleanup before/after commit.
    git_proj = root / "git-cross"
    shutil.copytree(ROOT / "examples/generate", git_proj)
    (git_proj / "workflows/apart.toml").write_text("""version = 1

[[nodes]]
id = "edit"
uses = "project.edit@1"

[[nodes]]
id = "snapshot"
uses = "git.snapshot@1"
after = ["edit"]

[[nodes]]
id = "verify"
uses = "git.verify@1"
inputs.subject = { from = "snapshot.tree" }

[[nodes]]
id = "deliver"
uses = "git.deliver@1"
inputs.candidate = { from = "verify.commit" }

[outputs]
commit = { from = "deliver.commit" }
""")
    init(git_proj)
    git(git_proj, "add", ".")
    git(git_proj, "commit", "-qm", "init")

    switch(old)
    old_binary = site.cli.resolve()
    git_rid = run(git_proj, "add", "--workflow", "generate")["runId"]
    run(git_proj, "add", "--workflow", "apart")
    done_git = run(git_proj, "run")["data"]["status"]
    assert done_git["state"] == "succeeded"
    series_sha = done_git["gitResult"]["resultSha"]
    indep_sha = next(j["accepted"]["candidateSha"] for j in done_git["jobs"] if j["accepted"].get("independent"))
    assert series_sha and indep_sha and series_sha != indep_sha

    switch(new)
    git_receipts = sorted((site.state / git_rid / "git").iterdir())
    assert git_receipts and any('"altPhase"' in p.read_text() for p in git_receipts)

    preview = run(git_proj, "clean", "--run", git_rid, "--dry-run")["data"]
    pending_row, = preview["pending"]
    assert f"git branch NAME {series_sha}" in pending_row["preserve"]
    assert f"git branch NAME {indep_sha}" in pending_row["preserve"]
    assert preview["builds"] == [old_build]

    # Wrong run ID inside a Git receipt must be rejected.
    target_receipt = git_receipts[0]
    original_receipt = target_receipt.read_bytes()
    parsed = json.loads(original_receipt)
    parsed[0] = "999-999"
    target_receipt.write_text(json.dumps(parsed))
    assert run(git_proj, "clean", "--run", git_rid, "--dry-run", code=2)["error"]["code"] == "invalid_request"
    target_receipt.write_bytes(original_receipt)

    # Interrupt cleanup BEFORE commit: status restores access to run & materials.
    staged = site.state / f".clean-{git_rid}"
    with sqlite3.connect(site.database) as db:
        db.execute("BEGIN IMMEDIATE")
        master, slave = pty.openpty()
        child = subprocess.Popen([site.ap, "clean", "--run", git_rid], cwd=git_proj, env=site.env,
                                 stdin=slave, stdout=subprocess.PIPE, stderr=slave)
        try:
            text = b""
            while b"Type yes" not in text:
                assert select.select([master], [], [], 60)[0], text
                text += os.read(master, 16384)
            os.write(master, b"yes\n")
            wait(staged.exists)
            child.kill()
            child.wait(timeout=60)
        finally:
            os.close(slave)
            os.close(master)
        db.rollback()
    assert run(git_proj, "status", "--run", git_rid)["data"]["state"] == "succeeded"
    assert (site.state / git_rid).is_dir() and not staged.exists()

    # Interrupt cleanup AFTER commit: release old's binary via update, then
    # finish cleanup from the shared receipt with both commit warnings intact.
    shim = root / "git"
    shim.write_text("""#!/bin/sh
set -eu
if [ -f "$HOME/barrier" ] && [ -d "$HOME/.local/state/autopilot/.clean-$(cat "$HOME/barrier")" ]; then
    mv "$HOME/barrier" "$HOME/held"
    while [ -e "$HOME/held" ]; do sleep .01; done
fi
exec /usr/bin/git "$@"
""")
    shim.chmod(0o755)
    try:
        (site.home / "barrier").write_text(git_rid)
        master, slave = pty.openpty()
        child = subprocess.Popen([site.ap, "clean", "--run", git_rid], cwd=git_proj, env=site.env,
                                 stdin=slave, stdout=subprocess.PIPE, stderr=slave)
        try:
            text = b""
            while b"Type yes" not in text:
                assert select.select([master], [], [], 60)[0], text
                text += os.read(master, 16384)
            os.write(master, b"yes\n")
            held = site.home / "held"
            wait(held.exists)
            child.kill()
            child.wait(timeout=60)
            held.unlink()
        finally:
            os.close(slave)
            os.close(master)
    finally:
        shim.unlink()

    switch(new)
    assert not old_binary.exists()
    rec_row, = run(git_proj, "clean", "--run", git_rid, "--dry-run")["data"]["runs"]
    assert rec_row["recovery"]
    assert f"git branch NAME {series_sha}" in rec_row["preserve"]
    assert f"git branch NAME {indep_sha}" in rec_row["preserve"]
    run(git_proj, "clean", "--run", git_rid)
    gone(git_proj, git_rid)
    assert subprocess.check_output(["/usr/bin/git", "for-each-ref", "refs/autopilot"], cwd=git_proj, env=site.env) == b""

    # Reverse direction: new runs Git queue (2-tuple receipts), old previews & cleans it.
    new_git_rid = run(git_proj, "add", "--workflow", "generate")["runId"]
    run(git_proj, "add", "--workflow", "apart")
    new_done = run(git_proj, "run")["data"]["status"]
    assert new_done["state"] == "succeeded"
    new_series = new_done["gitResult"]["resultSha"]
    new_indep = next(j["accepted"]["candidateSha"] for j in new_done["jobs"] if j["accepted"].get("independent"))
    new_git_receipts = sorted((site.state / new_git_rid / "git").iterdir())
    assert new_git_receipts and all('"altPhase"' not in p.read_text() for p in new_git_receipts)
    switch(old)
    rev_pending, = run(git_proj, "clean", "--run", new_git_rid, "--dry-run")["data"]["pending"]
    assert f"git branch NAME {new_series}" in rev_pending["preserve"]
    assert f"git branch NAME {new_indep}" in rev_pending["preserve"]
    prompt(git_proj, b"yes\n", rid=new_git_rid)
    gone(git_proj, new_git_rid)
    switch(new)


with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp).resolve()
    osname = "macos" if sys.platform == "darwin" else "linux"
    arch = "arm64" if platform.machine() in ("arm64", "aarch64") else "x86_64"
    platform_name = f"{osname}-{arch}"
    site = Releases(root, platform_name)
    cli = Path(sys.argv[1]).resolve()
    new = site.publish(cli)
    alternate, alternate_clone = variant(root, cli, "0.0.1" if "-nightly." in new else "0.0.1-nightly.1")
    old = site.publish(alternate)
    site.install(old)
    history()
    cross_build_private_and_cleanup()
    older_index()
    interrupted_creation()
    repositories()
    interrupted(cli)
    aborted_start()
    restart()
    print("History and cleanup OK", old, new)


with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp).resolve()
    site = Releases(root, platform_name)
    new = site.publish(cli)
    old = site.publish(alternate)
    site.install(old)
    first_commit()
    direct()
    queue()
    transfer()
    safety()
    print("Pinned runs OK", old, new)


with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp).resolve()
    site = Releases(root, platform_name)
    site.publish(cli)
    site.install(site.publish(alternate))
    gallery()
    print("Pinned demo OK")


with tempfile.TemporaryDirectory() as tmp:
    root=Path(tmp).resolve()
    site=Releases(root,platform_name)
    site.install(site.publish(cli))
    workspaces()
    journal_changes()
    concurrent_projects()
    attempt_artifacts()
    commit_receipt()
    partial_terminal()
    partial_terminal(deny=True)
    print("Workspaces OK")

with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp).resolve()
    site = Releases(root, platform_name)
    site.install(site.publish(alternate))
    receivers()
    approval_notifications(True)
    approval_notifications(False)
    approval_notifications(False, stopped=True)
    recovered_notification()
    print("Notification receivers OK")


def sync_timeout(fixture_cli):
    """Criterion 3 timeout check using pinned-fixture's 2-second FETCH_LIMIT."""
    path = root / "sync-timeout"
    path.mkdir()
    shim_dir = root / "timeout-bin"
    shim_dir.mkdir()
    pid_file = root / "timeout-pids"
    secret = "TIMEOUT-STDERR-SECRET-062"
    shim = shim_dir / "git"
    shim.write_text(f"""#!{sys.executable}
import os, subprocess, sys, time
from pathlib import Path
if "fetch" in sys.argv:
    helper = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(300)"])
    Path({str(pid_file)!r}).write_text(f"{{os.getpid()}} {{helper.pid}}\\n")
    chunk = ({secret!r} + "\\n") * 2048
    for _ in range(64):
        sys.stderr.write(chunk)
    sys.stderr.flush()
    time.sleep(300)
    sys.exit(1)
os.execve("/usr/bin/git", ["/usr/bin/git", *sys.argv[1:]], os.environ)
""")
    shim.chmod(0o755)
    (path / "autopilot.toml").write_text('version = 2\n[packages]\nslow = { git = "https://git.example.org/slow.git" }\n')
    env = dict(site.env, PATH=f"{shim_dir}:{Path(sys.executable).parent}:/usr/bin:/bin")
    started = time.monotonic()
    proc = subprocess.run([fixture_cli, "sync", "--json"], cwd=path, env=env, capture_output=True, text=True, timeout=30)
    elapsed = time.monotonic() - started
    assert proc.returncode == 1 and elapsed < 15, (proc.returncode, elapsed, proc.stdout, proc.stderr)
    doc = json.loads(proc.stdout)
    assert doc["error"]["code"] == "git", doc
    assert secret not in proc.stdout and secret not in proc.stderr
    for pid in [int(x) for x in pid_file.read_text().split()]:
        wait(lambda p=pid: _pid_gone(p))
    assert not list((path / "autopilot.vendor").glob(".sync-stage-*"))


def _pid_gone(pid):
    try:
        os.kill(pid, 0)
        return False
    except ProcessLookupError:
        return True


def pinned_packages():
    """Criterion 4: open queue V1/V2 isolation, direct stopped on question, Git shadowing, no file:// leak, mid-run template damage."""
    marker = "UNIQUE-FILE-MARKER-062"
    repo = root / marker / "pkg"
    (repo / "bin").mkdir(parents=True)
    (repo / "templates").mkdir()
    (repo / "workflows").mkdir()
    (repo / "templates/version.txt").write_text("V1")
    runner = repo / "bin/run"
    runner.write_text("""#!/usr/bin/env python3
import json, os, sys, time
from pathlib import Path

req = json.load(sys.stdin)
op = sys.argv[1]
pkg_root = Path(__file__).resolve().parent.parent
if os.environ.get("WAIT_BARRIER"):
    Path(os.environ["WAIT_BARRIER"] + ".entered").write_text("yes")
    while not Path(os.environ["WAIT_BARRIER"] + ".go").exists():
        time.sleep(0.02)
version = (pkg_root / "templates/version.txt").read_text().strip()
has_repo_marker = Path("repo-marker.txt").is_file()
out = f"{op}:{version}:{has_repo_marker}:{req['inputs']['text']}"
print(json.dumps({"status": "completed", "message": "ok", "outputs": {"out": out}}))
""")
    runner.chmod(0o755)
    (repo / "autopilot.toml").write_text("""version = 2
[operations."op1@1"]
kind = "external"
reuse = true
argv = ["./bin/run", "op1"]
inputs.text = { type = "string" }
outputs.out = { type = "string" }
[operations."op2@1"]
kind = "external"
reuse = true
argv = ["./bin/run", "op2"]
inputs.text = { type = "string" }
outputs.out = { type = "string" }
[operations."op3@1"]
kind = "external"
argv = ["./bin/run", "op3"]
inputs.text = { type = "string" }
outputs.out = { type = "string" }
[operations."approve@1"]
kind = "approval"
""")
    (repo / "workflows/w1.toml").write_text("""version = 1
inputs = ["text"]
[[nodes]]
id = "step"
uses = "op1@1"
inputs.text = { from = "input.text" }
[outputs]
out = { from = "step.out" }
""")
    (repo / "workflows/w2.toml").write_text("""version = 1
inputs = ["text"]
[[nodes]]
id = "step"
uses = "op2@1"
inputs.text = { from = "input.text" }
[outputs]
out = { from = "step.out" }
""")
    (repo / "workflows/approval.toml").write_text("""version = 1
inputs = ["text"]
[[nodes]]
id = "first"
uses = "op1@1"
inputs.text = { from = "input.text" }
[[nodes]]
id = "gate"
uses = "approve@1"
inputs.subject = { from = "first.out" }
inputs.question = { value = "Proceed?" }
[[nodes]]
id = "second"
uses = "op2@1"
inputs.text = { from = "gate.subject" }
[outputs]
out = { from = "second.out" }
""")
    init(repo)
    git(repo, "add", ".")
    git(repo, "commit", "-qm", "V1")
    v1_commit = subprocess.run(["/usr/bin/git", "rev-parse", "HEAD"], cwd=repo, env=site.env, capture_output=True, text=True, check=True).stdout.strip()

    # Case A: Open queue at V1 -> sync to V2 -> delete source/vendor/lock -> add unused op2 -> old queue gets V1, new queue gets V2!
    qpath = root / "pkg-queue"
    qpath.mkdir()
    (qpath / "autopilot.toml").write_text(f'version = 2\n[packages]\npkg = {{ git = "file://{repo}" }}\n')
    sync_v1 = run(qpath, "sync")["data"]
    assert sync_v1["packages"]["pkg"]["commit"] == v1_commit

    rid_v1 = run(qpath, "add", "--workflow", "pkg.w1", "--input", "text=job1")["runId"]

    # Advance source to V2, sync, keep V2 backup for later, then DELETE source, vendor and lock!
    (repo / "templates/version.txt").write_text("V2")
    git(repo, "add", ".")
    git(repo, "commit", "-qm", "V2")
    v2_commit = subprocess.run(["/usr/bin/git", "rev-parse", "HEAD"], cwd=repo, env=site.env, capture_output=True, text=True, check=True).stdout.strip()
    sync_v2 = run(qpath, "sync")["data"]
    assert sync_v2["packages"]["pkg"]["commit"] == v2_commit

    v2_lock_saved = (qpath / "autopilot.lock").read_text()
    v2_vendor_saved = root / "saved-v2-vendor"
    shutil.copytree(qpath / "autopilot.vendor/pkg", v2_vendor_saved)

    shutil.rmtree(root / marker)
    shutil.rmtree(qpath / "autopilot.vendor")
    (qpath / "autopilot.lock").unlink()

    # Add Job J2 with previously unused pkg.op2@1 to the OPEN V1 queue!
    add_j2 = run(qpath, "add", "--workflow", "pkg.w2", "--input", "text=job2")
    assert add_j2["runId"] == rid_v1
    q_plan = run(qpath, "plan")
    q_run = run(qpath, "run")
    assert q_run["data"]["state"]["nodes"]["J1/step"]["outputs"]["out"]["value"] == "op1:V1:False:job1"
    assert q_run["data"]["state"]["nodes"]["J2/step"]["outputs"]["out"]["value"] == "op2:V1:False:job2"
    att = run(qpath, "inspect", "--run", rid_v1, "--attempt", "J2:J2/step:1")
    assert att["data"]["package"]["commit"] == v1_commit
    assert att["data"]["package"]["sha256"] == sync_v1["packages"]["pkg"]["sha256"]
    events = subprocess.run([site.ap, "events", "--run", rid_v1, "--json"], cwd=qpath, env=site.env, capture_output=True, text=True, check=True).stdout
    for blob in (json.dumps(q_plan), json.dumps(q_run), json.dumps(att), events):
        assert marker not in blob, "file:// URL marker leaked into JSON or events"
    with sqlite3.connect(site.database) as db:
        for table, col in (("runs", "plan"), ("history", "record")):
            for (text,) in db.execute(f"SELECT {col} FROM {table} WHERE {'id' if table == 'runs' else 'run'}=?", (rid_v1,)):
                assert marker not in text, f"file:// URL marker leaked into SQLite {table}"

    # Restore V2 on disk -> new queue gets V2!
    (qpath / "autopilot.vendor").mkdir()
    shutil.copytree(v2_vendor_saved, qpath / "autopilot.vendor/pkg")
    (qpath / "autopilot.lock").write_text(v2_lock_saved)
    rid_v2 = run(qpath, "add", "--workflow", "pkg.w2", "--input", "text=new")["runId"]
    assert rid_v2 != rid_v1
    assert run(qpath, "run")["data"]["state"]["nodes"]["J1/step"]["outputs"]["out"]["value"] == "op2:V2:False:new"

    # Independent cleanup of old V1 run keeps V2 run and project's autopilot.vendor intact!
    run(qpath, "clean", "--run", rid_v1)
    assert not (site.state / rid_v1).exists()
    assert (site.state / rid_v2 / "packages/pkg").is_dir()
    assert (qpath / "autopilot.vendor/pkg/templates/version.txt").read_text() == "V2"

    # Damaging a pinned package before run starts on an open queue must fail with storage (not missing_tool).
    pre_path = root / "pkg-preflight-damage"
    pre_path.mkdir()
    (pre_path / "autopilot.toml").write_text(f'version = 2\n[packages]\npkg = {{ git = "file://{repo}" }}\n')
    (pre_path / "autopilot.lock").write_text(v2_lock_saved)
    (pre_path / "autopilot.vendor").mkdir()
    shutil.copytree(v2_vendor_saved, pre_path / "autopilot.vendor/pkg")
    (pre_path / "workflows").mkdir()
    (pre_path / "workflows/plain.toml").write_text('version = 1\ninputs = ["text"]\n[[nodes]]\nid = "step"\nuses = "pkg.op3@1"\ninputs.text = { from = "input.text" }\n')
    pre_rid = run(pre_path, "add", "--workflow", "plain", "--input", "text=check")["runId"]
    (site.state / pre_rid / "packages/pkg/templates/version.txt").write_text("CORRUPT-BEFORE-RUN")
    pre_err = run(pre_path, "run", code=1)
    assert pre_err["error"]["code"] == "storage", pre_err
    assert pre_rid in pre_err["error"]["message"] and "pkg" in pre_err["error"]["message"], pre_err
    run(pre_path, "cancel", "--run", pre_rid)
    run(pre_path, "clean", "--run", pre_rid)

    # Case B: Direct run stopped on approval at V1 -> switch to V2 & delete source -> answer & resume gets V1, new run gets V2!
    repo_b = root / "repo-b"
    shutil.copytree(v2_vendor_saved, repo_b)
    (repo_b / "templates/version.txt").write_text("V1")
    init(repo_b)
    git(repo_b, "add", ".")
    git(repo_b, "commit", "-qm", "V1")
    dpath = root / "pkg-direct"
    dpath.mkdir()
    (dpath / "autopilot.toml").write_text(f'version = 2\n[packages]\npkg = {{ git = "file://{repo_b}" }}\n')
    run(dpath, "sync")
    stopped = run(dpath, "run", "--workflow", "pkg.approval", "--input", "text=dir", code=3)
    dir_rid = stopped["runId"]
    req_id = run(dpath, "inbox", "--run", dir_rid)["data"][0]["requestId"]
    (repo_b / "templates/version.txt").write_text("V2")
    git(repo_b, "add", ".")
    git(repo_b, "commit", "-qm", "V2")
    run(dpath, "sync")
    shutil.rmtree(repo_b)
    run(dpath, "answer", req_id, "--run", dir_rid, "--approve")
    resumed = run(dpath, "resume", "--run", dir_rid)["data"]
    assert resumed["state"]["result"]["outputs"]["out"]["value"] == "op2:V1:False:op1:V1:False:dir"
    fresh_direct = run(dpath, "run", "--workflow", "pkg.w2", "--input", "text=dir2")["data"]
    assert fresh_direct["state"]["result"]["outputs"]["out"]["value"] == "op2:V2:False:dir2"

    # Case C: Git queue with shadowed ./bin/run inside Git worktree!
    gpath = root / "pkg-git"
    (gpath / "bin").mkdir(parents=True)
    (gpath / "workflows").mkdir()
    shadow = gpath / "bin/run"
    shadow.write_text('#!/usr/bin/env python3\nimport json\nprint(json.dumps({"status":"completed","message":"shadow","outputs":{"out":"SHADOWED-WORKTREE"}}))\n')
    shadow.chmod(0o755)
    (gpath / "repo-marker.txt").write_text("present")
    (gpath / "autopilot.toml").write_text(f"""version = 2
[execution]
queueWorkspace = "git"
[git]
verify = ["/bin/true"]
[packages]
pkg = {{ git = "file://{repo_b}" }}
""")
    (gpath / "autopilot.lock").write_text((dpath / "autopilot.lock").read_text())
    shutil.copytree(dpath / "autopilot.vendor/pkg", gpath / "autopilot.vendor/pkg")
    (gpath / "workflows/usepkg.toml").write_text("""version = 1
inputs = ["text"]
[[nodes]]
id = "step"
uses = "pkg.op3@1"
inputs.text = { from = "input.text" }
[outputs]
out = { from = "step.out" }
""")
    init(gpath)
    git(gpath, "add", ".")
    git(gpath, "commit", "-qm", "consumer")
    head_before = subprocess.run(["/usr/bin/git", "rev-parse", "HEAD"], cwd=gpath, env=site.env, capture_output=True, text=True, check=True).stdout.strip()
    git_rid = run(gpath, "add", "--workflow", "usepkg", "--input", "text=gitjob")["runId"]
    git_res = run(gpath, "run")["data"]
    assert git_res["state"]["nodes"]["J1/step"]["outputs"]["out"]["value"] == "op3:V2:True:gitjob"
    head_after = subprocess.run(["/usr/bin/git", "rev-parse", "HEAD"], cwd=gpath, env=site.env, capture_output=True, text=True, check=True).stdout.strip()
    assert head_before == head_after
    run(gpath, "clean", "--run", git_rid)
    assert not (site.state / git_rid).exists()
    assert (gpath / "autopilot.vendor/pkg/templates/version.txt").read_text() == "V2"

    # Case D1: Modify saved template DURING execution (normal finish) -> rejected with failed + programStart=confirmed, names run & pkg, NOT reusable!
    cpath = root / "pkg-corrupt"
    cpath.mkdir()
    (cpath / "autopilot.toml").write_text(f'version = 2\n[execution]\nenv = ["WAIT_BARRIER"]\n[packages]\npkg = {{ git = "file://{repo_b}" }}\n')
    (cpath / "autopilot.lock").write_text((dpath / "autopilot.lock").read_text())
    shutil.copytree(dpath / "autopilot.vendor/pkg", cpath / "autopilot.vendor/pkg")

    barrier1 = root / "barrier1"
    env1 = dict(site.env, WAIT_BARRIER=str(barrier1))
    p1 = start(cpath, "run", "--workflow", "pkg.w1", "--input", "text=corrupt1", env=env1)
    try:
        wait(lambda: barrier1.with_name("barrier1.entered").exists())
        with sqlite3.connect(site.database) as db:
            corrupt_rid, = db.execute("SELECT id FROM runs WHERE workspace=? ORDER BY created DESC LIMIT 1", (str(cpath),)).fetchone()
        (site.state / corrupt_rid / "packages/pkg/templates/version.txt").write_text("TAMPERED")
        barrier1.with_name("barrier1.go").touch()
        doc1, _ = check(p1, 1)
    finally:
        if p1.poll() is None:
            p1.kill()
            p1.wait()
    att1 = run(cpath, "inspect", "--run", corrupt_rid, "--attempt", "1:step:1")["data"]
    assert att1["outcome"]["status"] == "failed", att1
    assert att1["programStart"] == "confirmed", att1
    assert corrupt_rid in att1["outcome"]["message"] and "pkg" in att1["outcome"]["message"], att1
    run(cpath, "cancel", "--run", corrupt_rid)

    # Case D2: Crash AFTER result receipt is written (before journal acceptance) + damaged template -> resume reconciles as failed + programStart=confirmed, NOT reusable!
    barrier2 = root / "barrier2"
    env2 = dict(site.env, WAIT_BARRIER=str(barrier2))
    p2 = start(cpath, "run", "--workflow", "pkg.w1", "--input", "text=corrupt2", env=env2)
    try:
        wait(lambda: barrier2.with_name("barrier2.entered").exists())
        with sqlite3.connect(site.database) as db:
            crash_rid, = db.execute("SELECT id FROM runs WHERE workspace=? ORDER BY created DESC LIMIT 1", (str(cpath),)).fetchone()
            db.execute("BEGIN IMMEDIATE")
            barrier2.with_name("barrier2.go").touch()
            wait(lambda: list((site.state / crash_rid).glob("attempts/*/result")))
            p2.kill()
            p2.wait()
            db.rollback()
    finally:
        if p2.poll() is None:
            p2.kill()
            p2.wait()
    (site.state / crash_rid / "packages/pkg/templates/version.txt").write_text("TAMPERED-CRASH")
    resumed_crash = run(cpath, "resume", "--run", crash_rid, code=3)
    assert resumed_crash["data"]["status"]["state"] == "attention", resumed_crash
    att2 = run(cpath, "inspect", "--run", crash_rid, "--attempt", "1:step:1")["data"]
    assert att2["outcome"]["status"] == "failed", att2
    assert att2["programStart"] == "confirmed", att2
    assert crash_rid in att2["outcome"]["message"] and "pkg" in att2["outcome"]["message"], att2
    run(cpath, "cancel", "--run", crash_rid)

    # Neither damaged run may be reused by a subsequent clean run with the same input!
    clean_run = run(cpath, "run", "--workflow", "pkg.w1", "--input", "text=corrupt1")
    clean_att = run(cpath, "inspect", "--run", clean_run["runId"], "--attempt", "1:step:1")["data"]
    assert clean_att["diagnostics"]["reuse"]["decision"] == "executed", clean_att
    assert clean_run["data"]["state"]["result"]["outputs"]["out"]["value"] == "op1:V2:False:corrupt1"
    clean_run2 = run(cpath, "run", "--workflow", "pkg.w1", "--input", "text=corrupt2")
    clean_att2 = run(cpath, "inspect", "--run", clean_run2["runId"], "--attempt", "1:step:1")["data"]
    assert clean_att2["diagnostics"]["reuse"]["decision"] == "executed", clean_att2
    assert clean_run2["data"]["state"]["result"]["outputs"]["out"]["value"] == "op1:V2:False:corrupt2"


with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp).resolve()
    site = Releases(root, platform_name)
    site.publish(cli)
    site.publish(alternate)
    site.install(old)
    reused_artifacts()
    site.install(new)
    sync_timeout(alternate)
    pinned_packages()
    print("Reused artifacts and pinned packages OK")
