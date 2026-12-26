"""Local document lifecycle, artifact storage and standard directories."""
import fcntl
import hashlib
import json
import os
import pty
from pathlib import Path
import shutil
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
    key = inbox / "J1"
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
        assert (home / "effect").exists() == (effect == "outside")
        attempt = ap("inspect", "J1")["data"]["nodes"]["J1/process"]
        assert attempt["diagnostics"]["exitCode"] == 17, attempt
    key.write_text("fixed")
    replace = ("add", "J1", "--source", "tasks", "--replace")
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


def parallel_documents(queued):
    inbox = project_for("parallel-queue" if queued else "parallel-direct")
    (inbox / "task").write_text("left")
    owner = project / "result.txt"
    owner.write_text("owner")
    (project / "autopilot.toml").write_text("""version=2
[execution]
maxParallel=2
[sources.tasks]
adapter="files"
directory="inbox"
workflow="pair"
inputs.text={from="text"}
[operations."write@1"]
kind="external"
inputs.text={type="string"}
outputs.file={type="string",format="artifact"}
argv=["/usr/bin/perl","-MJSON::PP","-e",'''
local $/;
my $req = decode_json(<STDIN>);
my $side = $req->{inputs}{text};
alarm 15;
if ($side eq "right") { until (-e "left") { select undef,undef,undef,0.01; } }
my $dir = $req->{artifactDir};
opendir my $entries, $dir or die $!;
die if grep { $_ ne "." && $_ ne ".." } readdir $entries;
open my $out, ">", "$dir/result.txt" or die $!;
print $out $side;
close $out or die;
open my $ready, ">", $side or die $!;
close $ready;
until (-e "right") { select undef,undef,undef,0.01; }
print encode_json({status=>"completed",message=>"ok",outputs=>{file=>"result.txt"}});
''']
""")
    (project / "workflows/pair.toml").write_text("""version=1
inputs=["text"]
[[nodes]]
id="left"
uses="write@1"
inputs.text={from="input.text"}
[[nodes]]
id="right"
uses="write@1"
inputs.text={value="right"}
[outputs]
left={from="left.file"}
right={from="right.file"}
""")
    before = set(project.iterdir())
    args = ("--workflow", "pair", "--input", "text=left")
    if queued:
        ap("add", "--all", "--dry-run")
        assert set(project.iterdir()) == before
        ap("add", "--all")
        args = ()
    else:
        ap("plan", *args)
        ap("simulate", *args, code=3)
        assert set(project.iterdir()) == before
    rid = ap("run", *args)["runId"]
    job = "J1" if queued else "1"
    rows = ap("inspect", job, "--run", rid)["data"]["artifacts"]
    actual = {r["name"]: Path(r["path"]).read_text() for r in rows}
    assert actual == {"left": "left", "right": "right"}, actual
    assert owner.read_text() == "owner"
    workspace = state / rid / "work/J1-0" if queued else project
    assert not list(workspace.glob(".autopilot-*"))
    if not queued:
        config = project / "autopilot.toml"
        config.write_text(config.read_text().replace("$dir/result.txt", "result.txt"))
        failed = ap("run", *args, code=1)
        assert not failed["data"]["status"]["artifacts"]
        assert "capture artifact file" in failed["data"]["state"]["nodes"]["left"]["reason"]


def file_list():
    inbox = project_for("file-list")
    original = [b"second", b"first"]
    for i, value in enumerate(original):
        (inbox / str(i)).write_bytes(value)
    shutil.copy(examples / "documents/workflows/copy.toml", project / "workflows")
    config = (examples / "documents/autopilot.toml").read_text()
    (project / "autopilot.toml").write_text(config + """
[execution]
maxParallel=2
[operations."consume@1"]
kind="external"
inputs.files={type="array",items={type="string",format="artifact"}}
outputs.text={type="string"}
argv=["/usr/bin/perl","-MJSON::PP","-e",'''
local $/;
my $req = decode_json(<STDIN>);
my @contents;
for my $path (@{$req->{inputs}{files}}) {
    open my $file, "<", $path or die $!;
    push @contents, scalar <$file>;
    unlink $path or die $!;
}
print encode_json({status=>"completed",message=>"ok",outputs=>{text=>join(",",@contents)}});
''']
""")
    (project / "workflows/list.toml").write_text("""version=1
inputs=["docs"]
[[nodes]]
id="read"
uses="copy@1"
foreach={from="input.docs",as="document"}
inputs.label={value="copy"}
[[nodes]]
id="left"
uses="consume@1"
inputs.files={from="read.copy"}
[[nodes]]
id="right"
uses="consume@1"
inputs.files={from="read.copy"}
[outputs]
files={from="read.copy"}
left={from="left.text"}
right={from="right.text"}
""")
    args = ("--workflow", "list", "--input", 'docs=["inbox/0","inbox/1"]')
    (inbox / "link").symlink_to(inbox / "0")
    ap("add", *args[:-1], 'docs=["inbox/0","inbox/link"]', "--dry-run", code=2)
    ap("add", *args, "--dry-run")
    assert not ap("history")["data"]["runs"]
    rid = ap("add", *args)["runId"]
    for i in range(2):
        (inbox / str(i)).write_text("changed")
    before = ap("plan")["data"]
    hashes = [hashlib.sha256(value).hexdigest() for value in original]
    assert before["inputArtifacts"] == {f"J1/docs/{i}": h for i, h in enumerate(hashes)}
    ap("add", *args, "--dry-run")
    root = state / rid
    saved = root / "artifacts" / hashes[1]
    saved.write_bytes(b"damaged")
    assert ap("run", code=1)["error"]["code"] == "storage"
    assert not list((root / "attempts").iterdir())
    saved.write_bytes(original[1])
    ap("run")
    data = ap("inspect", "J1", "--run", rid)["data"]
    outputs = data["result"]["outputs"]
    files = outputs["files"]
    assert files["value"] == ["result.bin", "result.bin"]
    assert outputs["left"]["value"] == outputs["right"]["value"] == "second,first"
    assert [m["source"] for m in files["members"]] == ["J1/read/0.copy", "J1/read/1.copy"]
    assert [m["artifact"] for m in files["members"]] == hashes
    assert len({m["attemptId"] for m in files["members"]}) == 2
    assert len(data["artifacts"]) == 2
    for i, row in enumerate(data["artifacts"]):
        assert row["index"] == i and row["name"] == "files" and row["sha256"] == hashes[i]
        assert row["version"] == files["members"][i]["version"]
        assert Path(row["path"]).read_bytes() == original[i]
    assert not list((root / "work/J1-0").glob(".autopilot-*"))
    discard(rid)
    assert not root.exists() and (inbox / "0").read_text() == "changed"

    # A zero-length call must not require a program at preflight.
    config_file = project / "autopilot.toml"
    config_file.write_text(config_file.read_text().replace("/usr/bin/perl", "absent-reader", 1))
    empty = ap("run", "--workflow", "list", "--input", "docs=[]")
    assert empty["data"]["state"]["result"]["outputs"]["files"]["members"] == []

    # A 127-deep reply fits alone. The extra array must not break journal replay.
    config_file.write_text(config_file.read_text() + """
[operations."deep@1"]
kind="external"
inputs.depth={type="integer"}
outputs.nested={type="array"}
argv=["/usr/bin/perl","-MJSON::PP","-e",'''
local $/;
my $n = decode_json(<STDIN>)->{inputs}{depth};
print q|{"status":"completed","message":"ok","outputs":{"nested":|, '[' x $n, '4', ']' x $n, '}}';
''']
""")
    (project / "workflows/deep.toml").write_text("""version=1
inputs=["depths"]
[[nodes]]
id="read"
uses="deep@1"
foreach={from="input.depths",as="depth"}
[outputs]
data={from="read.nested"}
""")
    deep = ap("run", "--workflow", "deep", "--input", "depths=[127]", code=1)
    result = ap("inspect", "read", "--run", deep["runId"])["data"]["nodes"]["read"]["state"]
    assert result["status"] == "failed" and "nesting limit" in result["reason"]


def dynamic_list():
    project_for("dynamic-list")
    calls = home / "dynamic-search-calls"
    fail_second = home / "dynamic-fail-second"
    (project / "autopilot.toml").write_text("""version=2
[execution]
maxParallel=2
[operations."search@1"]
kind="external"
outputs.items={type="array",items={type="string",minLength=1},maxItems=5}
argv=["/usr/bin/perl","-MJSON::PP","-e",'''
local $/; <STDIN>;
open my $log, ">>", "$ENV{HOME}/dynamic-search-calls" or die $!;
print $log "search\\n";
close $log or die;
print encode_json({status=>"completed",message=>"ok",outputs=>{items=>["first","second"]}});
''']
[operations."stage1@1"]
kind="external"
inputs.name={type="string",minLength=1}
outputs.file={type="string",format="artifact"}
argv=["/usr/bin/perl","-MJSON::PP","-e",'''
local $/;
my $req = decode_json(<STDIN>);
my $name = $req->{inputs}{name};
die "second offline" if $name eq "second" && -e "$ENV{HOME}/dynamic-fail-second";
open my $out, ">", "$req->{artifactDir}/result.bin" or die $!;
print $out "payload-$name";
close $out or die;
print encode_json({status=>"completed",message=>"ok",outputs=>{file=>"result.bin"}});
''']
[operations."stage2@1"]
kind="external"
inputs.doc={type="string",format="artifact"}
outputs.out={type="string",format="artifact"}
argv=["/usr/bin/perl","-MJSON::PP","-e",'''
local $/;
my $req = decode_json(<STDIN>);
open my $in, "<", $req->{inputs}{doc} or die $!;
my $body = do { local $/; <$in> };
close $in;
open my $out, ">", "$req->{artifactDir}/result.bin" or die $!;
print $out uc($body);
close $out or die;
print encode_json({status=>"completed",message=>"ok",outputs=>{out=>"result.bin"}});
''']
[operations."combine@1"]
kind="external"
inputs.files={type="array",items={type="string",format="artifact"}}
outputs.summary={type="string"}
argv=["/usr/bin/perl","-MJSON::PP","-e",'''
local $/;
my $req = decode_json(<STDIN>);
my @parts;
for my $path (@{$req->{inputs}{files}}) {
    open my $in, "<", $path or die $!;
    push @parts, do { local $/; <$in> };
    close $in;
}
print encode_json({status=>"completed",message=>"ok",outputs=>{summary=>join(",",@parts)}});
''']
[operations."ping@1"]
kind="external"
outputs.ok={type="string"}
argv=["/usr/bin/perl","-MJSON::PP","-e",'local $/; <STDIN>; print encode_json({status=>"completed",message=>"ok",outputs=>{ok=>"pong"}});']
""")
    (project / "workflows/discover.toml").write_text("""version=1
[[nodes]]
id="search"
uses="search@1"
[[nodes]]
id="stage1"
uses="stage1@1"
foreach={from="search.items",as="name"}
[[nodes]]
id="stage2"
uses="stage2@1"
foreach={from="stage1.file",as="doc"}
[[nodes]]
id="combine"
uses="combine@1"
inputs.files={from="stage2.out"}
[outputs]
files={from="stage2.out"}
summary={from="combine.summary"}
""")
    (project / "workflows/neighbor.toml").write_text("""version=1
[[nodes]]
id="ping"
uses="ping@1"
[outputs]
ok={from="ping.ok"}
""")

    preview = ap("add", "--workflow", "discover", "--dry-run")["data"]["plan"]
    assert "members" not in preview["nodes"]["J1/stage1"]["foreach"]
    assert "members" not in preview["nodes"]["J1/stage2"]["foreach"]
    rid = ap("add", "--workflow", "discover")["runId"]
    fail_second.touch()
    ap("run", code=1)
    assert calls.read_text().splitlines() == ["search"]

    # After CLI exit, SQLite replay preserves the composition while the pinned plan stays unchanged.
    pinned = ap("plan")["data"]
    assert "members" not in pinned["nodes"]["J1/stage1"]["foreach"]
    inspected = ap("inspect", "J1/stage1", "--run", rid)["data"]
    assert inspected["nodes"]["J1/stage1"]["planned"]["foreach"]["members"] == [
        "J1/stage1/0",
        "J1/stage1/1",
    ]
    stage1_0 = ap("inspect", "J1/stage1/0", "--run", rid)["data"]["nodes"]["J1/stage1/0"]
    first_hash = stage1_0["diagnostics"]["artifacts"]["file"]
    assert first_hash == hashlib.sha256(b"payload-first").hexdigest()

    # Add and move a neighbor job without re-running search or losing stage1/0.
    ap("add", "--workflow", "neighbor")
    ap("move", "J2", "--first")
    assert calls.read_text().splitlines() == ["search"]
    assert ap("inspect", "J1/stage1", "--run", rid)["data"]["nodes"]["J1/stage1"]["planned"]["foreach"]["members"] == [
        "J1/stage1/0",
        "J1/stage1/1",
    ]

    # Resume opens retry question for J1/stage1/1 only and executes J2.
    fail_second.unlink()
    ap("resume", "--run", rid, code=3)
    retry, = ap("inbox", "--run", rid)["data"]
    assert retry["nodeId"] == "J1/stage1/1" and retry["retry"]
    ap("answer", retry["requestId"], "--approve", "--run", rid)

    # Corrupting J1/stage1/0's stored artifact stops continuation before stage2 runs.
    stored = state / rid / "artifacts" / first_hash
    stored.write_bytes(b"corrupt")
    assert ap("resume", "--run", rid, code=1)["error"]["code"] == "storage"
    stored.write_bytes(b"payload-first")

    # Resuming now finishes J1/stage1/1, stage2/0..1, and combine without repeating search.
    ap("resume", "--run", rid)
    assert calls.read_text().splitlines() == ["search"]
    j1 = ap("inspect", "J1", "--run", rid)["data"]
    assert j1["nodes"]["J1/search"]["attemptIds"] == ["J1:J1/search:1"]
    assert j1["nodes"]["J1/stage1/0"]["attemptIds"] == ["J1:J1/stage1/0:1"]
    assert j1["nodes"]["J1/stage1/1"]["attemptIds"] == ["J1:J1/stage1/1:1", "J1:J1/stage1/1:2"]
    assert j1["nodes"]["J1/stage2"]["planned"]["foreach"]["members"] == [
        "J1/stage2/0",
        "J1/stage2/1",
    ]
    files = j1["result"]["outputs"]["files"]
    assert files["value"] == ["result.bin", "result.bin"]
    assert j1["result"]["outputs"]["summary"]["value"] == "PAYLOAD-FIRST,PAYLOAD-SECOND"
    expected_bytes = [b"PAYLOAD-FIRST", b"PAYLOAD-SECOND"]
    expected_hashes = [hashlib.sha256(b).hexdigest() for b in expected_bytes]
    assert [m["source"] for m in files["members"]] == ["J1/stage2/0.out", "J1/stage2/1.out"]
    assert [m["artifact"] for m in files["members"]] == expected_hashes
    assert len({m["attemptId"] for m in files["members"]}) == 2
    assert len(j1["artifacts"]) == 2
    for i, row in enumerate(j1["artifacts"]):
        assert row["index"] == i and row["name"] == "files" and row["sha256"] == expected_hashes[i]
        assert row["version"] == files["members"][i]["version"]
        assert Path(row["path"]).read_bytes() == expected_bytes[i]
    assert ap("inspect", "J2", "--run", rid)["data"]["result"]["outputs"]["ok"]["value"] == "pong"
    discard(rid)


def montage(enabled):
    import time
    inbox = project_for(f"montage-{enabled}")
    program = project / "edit"
    program.write_text("""#!/usr/bin/perl
use JSON::PP;
local $/;
my $req = decode_json(<STDIN>);
open my $trace, ">>", "trace" or die $!;
print $trace "$req->{nodeId}\\n";
close $trace or die;
my $inputs = $req->{inputs};
my $files = $inputs->{clips} // [$inputs->{clip}];
open my $out, ">", "$req->{artifactDir}/result" or die $!;
for my $path (@$files) {
    open my $file, "<", $path or die $!;
    print $out uc(<$file>);
}
close $out or die;
print encode_json({status=>"completed",message=>"ok",outputs=>{file=>"result"}});
""")
    program.chmod(0o755)
    policy = "reuse=true" if enabled else ""
    (project / "autopilot.toml").write_text(f"""version=2
[operations."edit@1"]
kind="external"
argv=["./edit"]
{policy}
inputs.clip={{type="string",format="artifact"}}
outputs.file={{type="string",format="artifact"}}
[operations."join@1"]
kind="external"
argv=["./edit"]
{policy}
inputs.clips={{type="array",items={{type="string",format="artifact"}}}}
outputs.file={{type="string",format="artifact"}}
""")
    (project / "workflows/montage.toml").write_text("""version=1
inputs=["clips"]
[[nodes]]
id="edit"
uses="edit@1"
foreach={from="input.clips",as="clip"}
[[nodes]]
id="join"
uses="join@1"
inputs.clips={from="edit.file"}
[outputs]
movie={from="join.file"}
""")
    args = ("--workflow", "montage", "--input", 'clips=["inbox/a","inbox/b"]')
    trace = project / "trace"
    (inbox / "b").write_bytes(b"b" * 65536)
    for i, count in enumerate([3, 0, 2] if enabled else [3, 3, 3]):
        trace.write_text("")
        clip = (b"a" if i < 2 else b"c") * 65536
        (inbox / "a").write_bytes(clip)
        start = time.monotonic()
        report = ap("run", *args)
        rid = report["runId"]
        elapsed = time.monotonic() - start
        calls = trace.read_text().splitlines()
        assert len(calls) == count, calls
        row, = ap("inspect", "1", "--run", rid)["data"]["artifacts"]
        assert Path(row["path"]).read_bytes() == clip.upper() + b"B" * 65536
        size = sum(f.stat().st_size for f in (state / rid / "artifacts").iterdir())
        diagnostics = [r["event"]["diagnostics"] for r in report["data"]["history"]
                       if r["event"]["type"] == "finished"]
        copied = sum((state / rid / "artifacts" / digest).stat().st_size
                     for d in diagnostics if d.get("reuse", {}).get("decision") == "reused"
                     for digest in d["artifacts"].values())
        assert copied == ([0, 262144, 65536] if enabled else [0, 0, 0])[i]
        print("montage", enabled, i, calls, round(elapsed, 3), "stored", size, "transferred", copied)
        details = ap("inspect", "--run", rid, "--attempt", "1:edit/1:1")["data"]
        policy_view = details["diagnostics"].get("reuse")
        if enabled:
            if i:
                assert policy_view == {"reason": "matched", "decision": "reused",
                                       "runId": prior, "attemptId": "1:edit/1:1"}
                assert "stdout" not in diagnostics[1] and "stderr" not in diagnostics[1]
                assert "programStart" not in details and "stdout" not in details["diagnostics"]
                assert details["exitCode"]["status"] == "notApplicable"
            else:
                assert policy_view["decision"] == "executed" and details["programStart"] == "confirmed"
            text = subprocess.run([cli, "inspect", "--run", rid, "--attempt", "1:edit/1:1"],
                                  cwd=project, env=env, check=True, capture_output=True, text=True).stdout
            assert policy_view == diagnostics[1]["reuse"]
            assert all(value in text for value in policy_view.values())
        else:
            assert policy_view is None
        prior = rid

    if not enabled:
        return
    config = project / "autopilot.toml"
    on = config.read_text()
    config.write_text(on.replace("reuse=true", "reuse=false"))
    trace.write_text("")
    ap("run", *args)
    assert len(trace.read_text().splitlines()) == 3
    config.write_text(on)
    # The same name with new bytes is a new computation, even with a hit available.
    program.write_text(program.read_text() + "\n# new program\n")
    trace.write_text("")
    ap("run", *args)
    assert trace.read_text().splitlines() == ["edit/0", "edit/1", "join"]
    rid = ap("add", *args)["runId"]
    pinned = ap("plan")["data"]["definitions"]["edit@1"]["programSha256"]
    program.write_text(program.read_text() + "\n# changed after add\n")
    ap("add", *args)
    assert ap("plan")["data"]["definitions"]["edit@1"]["programSha256"] == pinned
    failed = ap("run", code=1)
    assert "program changed" in str(failed)
    data = ap("inspect", "--run", rid, "--attempt", "J1:J1/edit/0:1")["data"]
    assert data["programStart"] == "notStarted" and "decision" not in data["diagnostics"]["reuse"]
    assert not (state / rid / "work/J1-0/trace").exists()


def binary_documents():
    inbox = project_for("bytes")
    example = examples / "documents"
    config = (example / "autopilot.toml").read_text().replace(
        "print encode_json", "unlink $data->{document} or die $!; print encode_json")
    (project / "autopilot.toml").write_text(config)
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
    assert not list((root / "work/J1-0").iterdir())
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
open my $f, ">", "$req->{artifactDir}/saved" or die $!;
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
    saved, = ap("inspect", "J2", "--run", rid)["data"]["artifacts"]
    assert Path(saved["path"]).read_bytes() == text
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
            'open my $v, ">>", "$request->{artifactDir}/result.bin" or die; print $v "v1"; close $v; print encode_json') +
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


def package_reuse():
    """Distinguish exact reuse, template-only edit, sibling package update and mandatory export."""
    project_for("package-reuse")
    git_env = dict(
        env,
        GIT_AUTHOR_NAME="Test",
        GIT_AUTHOR_EMAIL="test@example.invalid",
        GIT_COMMITTER_NAME="Test",
        GIT_COMMITTER_EMAIL="test@example.invalid",
    )

    def git_in(repo, *args):
        subprocess.run(["/usr/bin/git", *args], cwd=repo, env=git_env, check=True, capture_output=True)

    trace = home / "pkg-reuse-trace"
    alpha = base / "pkg-alpha"
    (alpha / "bin").mkdir(parents=True)
    (alpha / "templates").mkdir()
    (alpha / "templates/prefix.txt").write_text("P1:")
    prep = alpha / "bin/prepare"
    prep.write_text(f"""#!/usr/bin/perl
use JSON::PP;
use Cwd qw(abs_path);
use File::Basename qw(dirname);
local $/;
my $req = decode_json(<STDIN>);
open my $tr, ">>", {str(trace)!r} or die $!;
print $tr "called\\n";
close $tr;
my $root = dirname(dirname(abs_path($0)));
open my $tf, "<", "$root/templates/prefix.txt" or die $!;
my $prefix = <$tf>;
close $tf;
open my $in, "<", $req->{{inputs}}{{document}} or die $!;
my $body = <$in>;
close $in;
open my $out, ">", "$req->{{artifactDir}}/ready.txt" or die $!;
print $out $prefix . $body;
close $out;
print encode_json({{status => "completed", message => "ok", outputs => {{ready => "ready.txt"}}}});
""")
    prep.chmod(0o755)
    (alpha / "autopilot.toml").write_text("""version = 2
[operations."prepare@1"]
kind = "external"
reuse = true
argv = ["./bin/prepare"]
inputs.document = { type = "string", format = "artifact" }
outputs.ready = { type = "string", format = "artifact" }
""")
    git_in(alpha, "init", "-q", "-b", "main")
    git_in(alpha, "add", ".")
    git_in(alpha, "commit", "-qm", "alpha v1")

    beta = base / "pkg-beta"
    beta.mkdir()
    (beta / "autopilot.toml").write_text("""version = 2
[operations."noop@1"]
kind = "command"
argv = ["/bin/echo", "v1"]
""")
    git_in(beta, "init", "-q", "-b", "main")
    git_in(beta, "add", ".")
    git_in(beta, "commit", "-qm", "beta v1")

    (project / "inbox/sample.txt").write_text("hello")
    (project / "autopilot.toml").write_text(f"""version = 2
[packages]
alpha = {{ git = "file://{alpha}" }}
beta = {{ git = "file://{beta}" }}
[operations."export@1"]
kind = "external"
argv = ["/usr/bin/perl", "-MJSON::PP", "-e", '''
local $/;
my $req = decode_json(<STDIN>);
open my $in, "<", $req->{{inputs}}{{ready}} or die $!;
my $data = <$in>;
close $in;
open my $out, ">>", "outbox" or die $!;
print $out $data . "\\n";
close $out;
print encode_json({{status => "completed", message => "exported", outputs => {{}}}});
''']
inputs.ready = {{ type = "string", format = "artifact" }}
""")
    (project / "workflows/send.toml").write_text("""version = 1
inputs = ["document"]
[[nodes]]
id = "prep"
uses = "alpha.prepare@1"
inputs.document = { from = "input.document" }
[[nodes]]
id = "send"
uses = "export@1"
inputs.ready = { from = "prep.ready" }
""")
    ap("sync")
    args = ("run", "--workflow", "send", "--input", "document=inbox/sample.txt")

    # 1) Initial run computes alpha.prepare@1 and exports.
    r1 = ap(*args)["runId"]
    assert trace.read_text().splitlines() == ["called"]
    assert (project / "outbox").read_text().splitlines() == ["P1:hello"]

    # 2) Exact repeat reuses alpha.prepare@1, still runs export@1.
    r2 = ap(*args)["runId"]
    assert trace.read_text().splitlines() == ["called"]
    step2 = ap("inspect", "--run", r2, "--attempt", "1:prep:1")["data"]
    assert step2["diagnostics"]["reuse"]["decision"] == "reused"
    assert step2["diagnostics"]["reuse"]["runId"] == r1
    assert (project / "outbox").read_text().splitlines() == ["P1:hello", "P1:hello"]

    # 3) Updating only unrelated sibling package beta does NOT invalidate alpha.prepare@1 reuse!
    (beta / "autopilot.toml").write_text("""version = 2
[operations."noop@1"]
kind = "command"
argv = ["/bin/echo", "v2"]
""")
    git_in(beta, "add", ".")
    git_in(beta, "commit", "-qm", "beta v2")
    assert ap("sync")["data"]["changed"] is True
    r3 = ap(*args)["runId"]
    assert trace.read_text().splitlines() == ["called"]
    step3 = ap("inspect", "--run", r3, "--attempt", "1:prep:1")["data"]
    assert step3["diagnostics"]["reuse"]["decision"] == "reused"
    assert (project / "outbox").read_text().splitlines() == ["P1:hello", "P1:hello", "P1:hello"]

    # 4) Updating ONLY sibling template in alpha (program unchanged!) invalidates reuse and recomputes!
    (alpha / "templates/prefix.txt").write_text("P2:")
    git_in(alpha, "add", ".")
    git_in(alpha, "commit", "-qm", "alpha template v2")
    assert ap("sync")["data"]["changed"] is True
    r4 = ap(*args)["runId"]
    assert trace.read_text().splitlines() == ["called", "called"]
    step4 = ap("inspect", "--run", r4, "--attempt", "1:prep:1")["data"]
    assert step4["diagnostics"]["reuse"]["decision"] == "executed"
    assert (project / "outbox").read_text().splitlines() == ["P1:hello", "P1:hello", "P1:hello", "P2:hello"]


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
    parallel_documents(False)
    parallel_documents(True)
    for mode in ["unstarted", "inside", "outside"]:
        failed_document(mode)
    montage(False)
    montage(True)
    package_reuse()
    file_list()
    dynamic_list()
    binary_documents()
    standard_directories()
    lost_repair()
    repeated_text()
    print("Document lifecycle OK")
