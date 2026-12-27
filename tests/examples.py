"""Only real files expose lost execute bits, shared report paths and Git attribute lookup."""
import hashlib
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tarfile
import tempfile

cli = Path(sys.argv[1]).absolute()
repo = Path(__file__).resolve().parents[1]
# Only the installer fixture supplies a managed HOME. A standalone archive
# comparison must never fall back to the caller's installation.
installed_home = Path(sys.argv[3]) if len(sys.argv) > 3 else None


def call(*args, code=0):
    p = subprocess.run(args, env=env, cwd=project, capture_output=True, timeout=120)
    assert p.returncode == code, (args, p.returncode, p.stdout[-1400:], p.stderr[-700:])
    return p.stdout


def ap(*args, code=0):
    return json.loads(call(cli, *args, "--json", code=code))


def git(*args):
    return call("git", *args).decode().strip()


def prepare():
    git("init", "-q", "-b", "main")
    git("config", "user.name", "Example")
    git("config", "user.email", "test@example.invalid")
    git("add", ".")
    git("commit", "-qm", "Example")
    return git("rev-parse", "HEAD")


def unpack(name):
    global project, home, env
    project = base / name
    project.mkdir()
    home = base / ("home-" + name)
    (home / "bin").mkdir(parents=True)
    env = dict(HOME=str(installed_home or home), TMPDIR=str(home), GIT_CONFIG_NOSYSTEM="1", GIT_ALLOW_PROTOCOL="",
               PATH=f"{home}/bin:{Path(sys.executable).parent}:/usr/bin:/bin")
    if name == "empty":
        return
    if not installed_home and name in {"competitors", "newsroom", "invoices", "recovery"}:
        (home / "bin/python3").symlink_to(sys.executable)
        env["PATH"] = str(home / "bin")
    card = ap("get", "examples", name)["data"]
    for key, value in card["files"].items():
        path = project / key
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(value.encode())
        path.chmod(0o644)
    for line in card["instructions"].splitlines():
        if line.strip().startswith("chmod +x "):
            for key in shlex.split(line)[2:]:
                (project / key).chmod(0o755)
    for key in card["files"]:
        path = project / key
        relative = Path(card["directory"]) / key
        source = repo / relative
        assert path.read_bytes() == source.read_bytes(), relative
        assert path.stat().st_mode == source.stat().st_mode, relative
        if archive:
            files.add(relative.as_posix())
            info = archive.getmember(relative.as_posix())
            assert info.mode == path.stat().st_mode & 0o777, relative
            assert archive.extractfile(info).read() == path.read_bytes(), relative
    assert not (project / ".git").exists()
    assert not (home / ".local").exists()


def question(run):
    [item] = ap("inbox", "--run", run)["data"]
    return ap("show", item["requestId"], "--run", run)["data"]


def approve(run, q):
    ap("answer", q["requestId"], "--run", run, "--approve")
    return ap("resume", "--run", run)["data"]


def artifact(job, run):
    [item] = ap("inspect", job, "--run", run)["data"]["artifacts"]
    saved = home / (run + "-" + job)
    shutil.copyfile(item["path"], saved)
    data = saved.read_bytes()
    assert hashlib.sha256(data).hexdigest() == item["sha256"]
    assert len(data) == item["sizeBytes"]
    return data


def competitors():
    unpack("competitors")
    args = ("--workflow", "competitors", "--input", "topic=cli")
    preview = ap("plan", *args)["data"]
    assert "members" not in preview["nodes"]["research"]["foreach"]
    assert "research/0" not in preview["nodes"]
    assert "research × N" in call(cli, "plan", *args).decode()

    actual = (ap("run", *args) if installed_home else ap("demo", "competitors"))["data"]
    assert "queue" not in actual["plan"] and actual["plan"]["inputs"] == {"topic": "cli"}
    assert actual["plan"]["nodes"]["research"]["foreach"]["members"] == [
        "research/0",
        "research/1",
        "research/2",
    ]
    assert actual["status"]["counts"]["steps"] == {"total": 5, "succeeded": 5, "skipped": 0}
    assert actual["status"]["counts"]["attempts"] == 5
    assert actual["state"]["nodes"]["search"]["outputs"]["competitors"]["value"] == [
        "cli-alpha", "cli-beta", "cli-gamma"
    ]

    # Simulation with the example answers from get simulate matches actual paths, counts and output.
    answers = ap("get", "simulate")["data"]["examples"]["competitors"]
    (project / "answers.json").write_text(json.dumps(answers))
    sim = ap("simulate", *args, "--answers", "answers.json")["data"]
    assert sim["plan"]["nodes"]["research"]["foreach"]["members"] == (
        actual["plan"]["nodes"]["research"]["foreach"]["members"]
    )
    assert set(sim["plan"]["nodes"]) == set(actual["plan"]["nodes"])
    assert sim["state"]["attempts"] == actual["state"]["attempts"]
    assert sim["state"]["result"]["outputs"]["summary"]["value"] == (
        actual["state"]["result"]["outputs"]["summary"]["value"]
    )

    # Omitting answers stops before the first missing step (search without file, research/1 if removed).
    assert ap("simulate", *args, code=3)["data"]["waitingFor"]["action"]["nodeId"] == "search"
    partial = json.loads(json.dumps(answers))
    del partial["nodes"]["research/1"]
    (project / "partial.json").write_text(json.dumps(partial))
    assert ap("simulate", *args, "--answers", "partial.json", code=3)["data"]["waitingFor"]["action"]["nodeId"] == "research/1"

    if not installed_home:
        offers = project / "offers.csv"
        offers.write_text(offers.read_text().replace("cli-alpha,0,12", "cli-alpha,0,8"))
        changed = ap("run", *args)["data"]["state"]["result"]["outputs"]["summary"]["value"]
        assert "cli-alpha | 40 USD/month" in changed and "Best price: cli-alpha. Save 14 USD" in changed
        offers.write_text(offers.read_text().replace("cli,", "other,"))
        empty = ap("run", *args)["data"]
        assert empty["plan"]["nodes"]["research"]["foreach"]["members"] == []
        assert empty["state"]["result"]["outputs"]["summary"]["value"] == "No matching offers."


def newsroom():
    global project
    unpack("newsroom")
    original = project
    if installed_home:
        return
    for reviewer, edition in [("editor", 'draft.split("\\n\\n", 1)[1]'),
                              ("facts", 'draft.replace("40 seats", "41 seats")')]:
        project = base / reviewer
        shutil.copytree(original, project)
        script = project / "bin/newsroom"
        script.write_text(script.read_text().replace('{"draft": draft}', '{"draft": ' + edition + '}'))
        failed = ap("run", "--workflow", "newsroom", code=1)
        job = ap("inspect", "1", "--run", failed["runId"])["data"]
        verdicts = job["nodes"]["author/write"]["review"]["verdicts"]
        for check in ("editor", "facts"):
            assert verdicts[check]["accepted"] is (check != reviewer), verdicts
        assert not failed["data"]["state"]["requests"]
        assert not job["artifacts"] and not job["nodes"]["export"]["attemptIds"]


def invoices():
    unpack("invoices")
    if installed_home:
        return

    def verify(reply, previous=None, corrected=False):
        run = reply["runId"]
        assert reply["data"]["status"]["state"] == "succeeded"
        jobs = reply["data"]["plan"]["queue"]["jobs"]
        assert len(jobs) == 3
        totals = [("24.00", "24.00"), ("90.00" if corrected else "95.00", "90.00"), ("10.00", "10.00")]
        prepared = {}
        for number, (job, (declared, calculated)) in enumerate(zip(jobs, totals), 101):
            key = f"INV-{number}.txt"
            assert job["source"]["key"] == key
            job_id = job["jobId"]
            details = ap("inspect", job_id, "--run", run)["data"]
            report = artifact(job_id, run).decode()
            assert key in report and f"Supplier {declared} USD" in report
            assert f"= {calculated} USD" in report
            mismatch = declared != calculated
            assert ("Review difference of 5.00 USD" if mismatch else "Match") in report
            nodes = details["nodes"]
            flag = nodes[job_id + "/flag"]
            assert flag["state"]["status"] == ("succeeded" if mismatch else "skipped")
            assert bool(flag["attemptIds"]) == mismatch
            for step in ("reconcile", "export"):
                assert nodes[job_id + "/" + step]["diagnostics"]["programStart"] == "confirmed"

            [attempt] = nodes[job_id + "/prepare"]["attemptIds"]
            prepared[key] = (run, attempt)
            step = ap("inspect", "--run", run, "--attempt", attempt)["data"]
            reuse = step["diagnostics"]["reuse"]
            if previous and not (corrected and number == 102):
                assert reuse["decision"] == "reused", (key, reuse)
                assert (reuse["runId"], reuse["attemptId"]) == previous[key]
                assert "programStart" not in step
            else:
                assert reuse["decision"] == "executed" and step["programStart"] == "confirmed"
        return prepared

    first = ap("demo", "invoices")
    prepared = verify(first)
    repeat = ap("demo", "invoices")
    assert first["data"]["status"]["workspace"] == repeat["data"]["status"]["workspace"]
    verify(repeat, prepared)

    # The editable copy has its own history. A single correction invalidates
    # only the matching preparation, even if the other two files are unchanged.
    ap("add", "--all")
    original = verify(ap("run"))
    cartridge = project / "inbox/INV-102.txt"
    cartridge.write_text(cartridge.read_text().replace("95.00", "90.00"))
    ap("add", "--all")
    verify(ap("run"), original, corrected=True)


def recovery():
    global project
    unpack("recovery")
    original = project
    if installed_home:
        return

    # Batch execution returns run exit code 1 on the confirmed HTTP 503 failure
    # with no receipt exported; resume opens the one-time retry approval.
    project = base / "recovery-demo"
    project.mkdir()
    raw = call(cli, "demo", "recovery", "--json", code=1)
    assert b"\x1b" not in raw
    first = json.loads(raw)
    assert first["command"] == "run"
    run_id = first["runId"]
    demo_root = Path(first["data"]["status"]["workspace"])
    assert first["data"]["status"]["state"] == "attention"
    assert first["data"]["status"]["mode"] == "normal"
    assert first["data"]["state"]["attempts"] == {
        "J1/build": 1,
        "J1/check": 1,
        "J1/publish": 1,
    }

    project = demo_root
    step = ap("inspect", "J1/publish", "--run", run_id)["data"]
    pub = step["nodes"]["J1/publish"]
    assert pub["attemptIds"] == ["J1:J1/publish:1"]
    assert pub["state"]["status"] == "failed"
    assert pub["diagnostics"]["exitCode"] == 0
    assert "HTTP 503" in pub["state"]["reason"]
    assert not step["artifacts"]
    assert not ap("inspect", "J1", "--run", run_id)["data"]["artifacts"]

    attempt1 = ap("inspect", "--run", run_id, "--attempt", "J1:J1/publish:1")["data"]
    assert attempt1["outcome"]["status"] == "failed"
    assert "HTTP 503" in attempt1["outcome"]["message"]
    assert attempt1["inputs"]["version"]["value"] == "2.4"
    release_sha1 = attempt1["inputs"]["release"]["artifact"]
    release_ver1 = attempt1["inputs"]["release"]["version"]

    # Targeted agent retry is unavailable for an external step.
    assert ap("retry", "J1/publish", "--run", run_id, code=2)["error"]["code"] == "invalid_request"

    resumed = ap("resume", "--run", run_id, code=3)
    assert resumed["data"]["state"]["attempts"] == {
        "J1/build": 1,
        "J1/check": 1,
        "J1/publish": 1,
    }
    [item] = ap("inbox", "--run", run_id)["data"]
    assert item["kind"] == "approval" and item["retry"] is True
    assert item["nodeId"] == "J1/publish" and item["attemptId"] == "J1:J1/publish:1"
    q = ap("show", item["requestId"], "--run", run_id)["data"]
    assert q["subject"] == "J1/publish publish@1"
    assert q["revision"].startswith("J1:J1/publish:1:")
    assert "repeat" in q["message"]

    # Explicit approval retries the same checked release.md, writes receipt.json,
    # verifies it and excludes the draft entry.
    ans = ap("answer", item["requestId"], "--run", run_id, "--approve")["data"]
    assert ans["accepted"] is True and ans["needsResume"] is True
    done = ap("resume", "--run", run_id)["data"]
    assert done["status"]["state"] == "succeeded"
    assert done["state"]["attempts"] == {
        "J1/build": 1,
        "J1/check": 1,
        "J1/publish": 2,
        "J1/verify": 1,
    }
    attempt2 = ap("inspect", "--run", run_id, "--attempt", "J1:J1/publish:2")["data"]
    assert attempt2["inputs"]["release"]["artifact"] == release_sha1
    assert attempt2["inputs"]["release"]["version"] == release_ver1

    inspected = ap("inspect", "J1", "--run", run_id)["data"]
    exported = {a["name"]: a for a in inspected["artifacts"]}
    assert set(exported) == {"release", "receipt"}
    release_bytes = Path(exported["release"]["path"]).read_bytes()
    assert hashlib.sha256(release_bytes).hexdigest() == exported["release"]["sha256"] == release_sha1
    release_text = release_bytes.decode()
    assert "# Notes 2.4" in release_text
    assert "Tag search across local notes" in release_text
    assert "Markdown export for any notebook" in release_text
    assert "Shared notebooks" not in release_text

    receipt_bytes = Path(exported["receipt"]["path"]).read_bytes()
    assert hashlib.sha256(receipt_bytes).hexdigest() == exported["receipt"]["sha256"]
    receipt = json.loads(receipt_bytes)
    assert receipt["version"] == "2.4" and receipt["file"] == "release.md"
    assert receipt["sha256"] == release_sha1
    summary = inspected["result"]["outputs"]["summary"]["value"]
    assert "# Notes 2.4" in summary and release_sha1 in summary

    # Repeating after completion starts a new ID and reproduces the initial HTTP 503.
    project = base / "recovery-demo"
    again = ap("demo", "recovery", code=1)
    assert again["runId"] != run_id
    assert again["data"]["status"]["workspace"] == str(demo_root)
    assert again["data"]["state"]["attempts"] == {
        "J1/build": 1,
        "J1/check": 1,
        "J1/publish": 1,
    }

    # In a separate copy, a receipt with the same name and version but a wrong
    # SHA-256 must be rejected by verify with no exported artifacts.
    project = base / "recovery-tampered"
    shutil.copytree(original, project)
    script = project / "bin/recovery"
    script.write_text(script.read_text().replace("sha256=digest,", 'sha256="0" * 64,'))
    bad_run = ap("add", "2.4.txt")["runId"]
    ap("run", code=1)
    ap("resume", "--run", bad_run, code=3)
    [bad_q] = ap("inbox", "--run", bad_run)["data"]
    ap("answer", bad_q["requestId"], "--run", bad_run, "--approve")
    tampered = ap("resume", "--run", bad_run, code=1)["data"]
    assert tampered["status"]["state"] == "attention"
    verify_node = ap("inspect", "J1/verify", "--run", bad_run)["data"]["nodes"]["J1/verify"]
    assert verify_node["state"]["status"] == "failed"
    assert "Receipt verification failed" in verify_node["state"]["reason"]
    assert not ap("inspect", "J1", "--run", bad_run)["data"]["artifacts"]

    # Follow the manual copy instructions end-to-end with python3 only.
    project = original
    card_instructions = ap("get", "examples", "recovery")["data"]["instructions"]
    assert "ap add 2.4.txt" in card_instructions and "ap resume --run ID" in card_instructions
    manual_run = ap("add", "2.4.txt")["runId"]
    ap("plan")
    ap("run", code=1)
    ap("status", "--run", manual_run)
    ap("inspect", "J1/publish", "--run", manual_run)
    ap("inspect", "--run", manual_run, "--attempt", "J1:J1/publish:1")
    ap("resume", "--run", manual_run, code=3)
    [mq] = ap("inbox", "--run", manual_run)["data"]
    ap("show", mq["requestId"], "--run", manual_run)
    ap("answer", mq["requestId"], "--run", manual_run, "--approve")
    ap("resume", "--run", manual_run)
    manual_exported = {
        a["name"]: a for a in ap("inspect", "J1", "--run", manual_run)["data"]["artifacts"]
    }
    assert Path(manual_exported["release"]["path"]).read_bytes() == release_bytes
    assert json.loads(Path(manual_exported["receipt"]["path"]).read_bytes())["sha256"] == release_sha1


def research():
    unpack("research")
    reports = [("monday", 6, 2)]
    if not installed_home:
        (project / "inbox/empty.txt").touch()
        ap("add", "empty.txt", "--dry-run", code=2)
        reports.append(("tuesday", 3, 1))
    for key, words, lines in reports:
        run = ap("add", key + ".txt")["runId"]
        plan = ap("plan")["data"]
        assert set(plan["nodes"]["J1/combine"]["needs"]) == {"J1/words", "J1/lines"}
        ap("run", code=3)
        q = question(run)
        report = f"Words: {words}\nLines: {lines}\n"
        assert q["inputs"]["subject"]["value"] == report
        assert not ap("status")["data"]["artifacts"]
        approve(run, q)
        assert artifact("J1", run) == report.encode()
    assert not (project / ".git").exists()


def drawings():
    unpack("drawings")
    run = ap("add", "plan.svg")["runId"]
    ap("add", "plan.pdf")
    names = [("J1", "plan.svg"), ("J2", "plan.pdf")]
    if installed_home:
        ap("run")
    else:
        repair_drawing(run)
        names.append(("J3", "section.pdf"))
    for job, name in names:
        data = (project / "inbox" / name).read_bytes()
        assert json.loads(artifact(job, run)) == dict(name=name, kind=name[-3:].upper(),
            bytes=len(data), sha256=hashlib.sha256(data).hexdigest())
    assert not (project / ".git").exists()


def repair_drawing(run):
    ap("add", "section.pdf", "--after", "J1")
    ap("run", code=1)
    a = ap("inspect", "J3/inventory")["data"]["nodes"]["J3/inventory"]
    assert a["diagnostics"]["exitCode"] == 0 and a["state"]["status"] == "failed"
    ap("stop", "--run", run)
    assert not ap("status")["data"]["executors"]
    shutil.copyfile(project / "repair/section.pdf", project / "inbox/section.pdf")
    change = ("add", "section.pdf", "--replace")
    preview = ap(*change, "--dry-run")["data"]
    assert preview["change"]["replacement"]["jobId"] == "J3"
    ap(*change)
    q = question(run)
    assert q["subject"] == "replace-assignment" and not q["retry"]
    ap("answer", q["requestId"], "--run", run, "--approve")
    ap(*change)
    job = ap("queue")["data"]["jobs"][2]
    assert job["generation"] == 1 and job["dependencies"] == ["J1"] and job["workflow"] == "drawings"
    ap("resume", "--run", run)


def contents(root):
    return {str(p.relative_to(root)): p.read_bytes() for p in root.rglob("*") if p.is_file()}


def feature():
    global project
    unpack("feature")
    if installed_home:
        return
    # Only a real run exercises the shipped script, its execute bit and file handoff.
    shipped, project = project, base / "demo"
    project.mkdir()
    legacy = project / "autopilot-demo"
    legacy.mkdir()
    (legacy / "keep").write_text("owner")
    first = ap("demo")
    assert first["command"] == "run"
    assert first["data"]["state"]["attempts"] == {
        "J1/implement": 2, "J1/review-json": 2, "J1/review-text": 2, "J1/test": 1,
    }
    raw = call(cli, "demo", "--json")
    second = json.loads(raw)
    assert b"\x1b" not in raw and second["command"] == "run"
    assert first["runId"] != second["runId"]
    assert contents(project) == {"autopilot-demo/keep": b"owner"}

    root = Path(first["data"]["status"]["workspace"])
    assert root == Path(second["data"]["status"]["workspace"])
    assert root.is_relative_to(home / ".local/share/autopilot/demos")
    assert contents(root) == contents(shipped)
    script = root / "bin/agent"
    assert script.stat().st_mode == (shipped / "bin/agent").stat().st_mode
    checked = artifact("J1", first["runId"])
    program = home / "tasks.py"
    program.write_bytes(checked)
    tasks = b"Fix login\nWrite docs\n"
    for flags, expected in (([], tasks), (["--json"], b'["Fix login", "Write docs"]\n')):
        actual = subprocess.check_output([sys.executable, program, "list", *flags], input=tasks, env=env)
        assert actual == expected
    output = ap("inspect", "J1", "--run", first["runId"])["data"]["result"]["outputs"]
    assert '["Fix login", "Write docs"]' in output["modes"]["value"]

    script.write_text("#!/bin/sh\nexit 56\n")
    assert ap("demo", "feature", code=2)["error"]["code"] == "invalid_request"
    assert "exit 56" in script.read_text()
    script.unlink()
    script.symlink_to(shipped / "bin/agent")
    assert ap("demo", code=2)["error"]["code"] == "invalid_request"
    assert script.is_symlink()
    assert len(ap("history")["data"]["runs"]) == 0


def issues():
    global project
    unpack("issues")
    if installed_home:
        return
    # The printable instructions must produce the same queue as the gallery.
    instructions = ap("get", "examples", "issues")["data"]["instructions"]
    commands = [shlex.split(line)[1:] for line in instructions.splitlines()
                if line.strip().startswith("ap add ")]
    assert commands == [["add", "Z-101"], ["add", "QA-7", "--after", "J1"], ["add", "--all"]]
    for args in commands:
        ap(*args)
    manual = ap("plan")["data"]
    project = base
    # Separate terminals contend for the same name. Only one can prepare the queue.
    args = [cli, "demo", "issues", "--json"]
    children = [subprocess.Popen(args, cwd=project, env=env, stdout=subprocess.PIPE,
                                 stderr=subprocess.PIPE) for _ in range(2)]
    replies = {}
    for child in children:
        out, err = child.communicate(timeout=120)
        assert child.returncode in (0, 2), (out[-500:], err[-500:])
        replies[child.returncode] = json.loads(out)
    reply = replies[0]
    assert replies[2]["command"] == "demo" and replies[2]["error"]["code"] == "invalid_request"
    assert replies[2]["runId"] == reply["runId"]
    assert reply["command"] == "run"
    data = reply["data"]
    plan = data["plan"]
    manual["workspace"] = plan["workspace"]
    assert plan == manual
    jobs = plan["queue"]["jobs"]
    keys = ["Z-101", "QA-7", "A-20", "UI-4", "DOC-3"]
    assert [j["source"]["key"] for j in jobs] == keys
    assert [j["after"] for j in jobs] == [[], ["J1"], [], [], []]
    assert plan["execution"]["maxParallel"] == 2
    issued = [a["nodeId"] for event in data["history"] for a in event["actions"] if a["type"] == "start"]
    assert issued[:2] == ["J1/note", "J3/note"] and len(issued) == 5
    paths = set()
    for job, key, observed in zip(jobs, keys, ["costs 90", "costs 100", "Lamp 42", "enabled = False", "14 days"]):
        job_id = job["jobId"]
        note = artifact(job_id, reply["runId"]).decode()
        assert plan["inputs"][job_id + "/prompt"] in note and key in note
        assert observed in note and "Check passed" in note
        [item] = ap("inspect", job_id, "--run", reply["runId"])["data"]["artifacts"]
        paths.add(item["path"])
    assert len(paths) == 5


def manual_inputs():
    ap("add", "--workflow", "developer", "--input", "prompt=", code=2)
    run = ap("add", "--workflow", "developer", "--input", "prompt=Manual")["runId"]
    ap("add", "--source", "prompts", "label.txt")
    assert "gitResult" not in ap("run")["data"]
    for job, title in [("J1", "Manual"), ("J2", "Prepare a label")]:
        assert ap("inspect", job, "--run", run)["data"]["result"]["outputs"]["title"]["value"] == title


def developer():
    unpack("developer")
    head = prepare()
    index = (project / ".git/index").read_bytes()
    if not installed_home:
        manual_inputs()

    provider = home / "bin/codex"
    provider.write_text("#!" + sys.executable + "\n" + r'''
import json, sys
from pathlib import Path
if "--help" in sys.argv:
    print("Usage: codex exec resume [SESSION_ID]" if sys.argv[2] == "resume" else "Commands:\n  resume\nOptions:\n  --json\n  --output-schema <FILE>")
    sys.exit()
r = json.load(sys.stdin)["request"]
if "spec" in r["inputs"]:
    task = Path(r["inputs"]["spec"])
    archive = Path("spec/archive")
    archive.mkdir()
    task.rename(archive/task.name)
    (archive/"010-label-log.md").write_text("+++\nformat=1\nstate='completed'\n+++\nChecked label.txt")
draft = r["inputs"].get("prompt") == "Draft" and not r.get("repair")
Path("label.txt").write_text("Draft\n" if draft else "Ready\n")
print(json.dumps(dict(type="thread.started",thread_id="author-session")))
print(json.dumps(dict(type="item.completed",item=dict(type="agent_message",text='{"status":"completed","message":"ok","outputs":{}}'))))
print(json.dumps(dict(type="turn.completed")))
''')
    provider.chmod(0o755)
    prompts = [("develop", "Ready")]
    if not installed_home:
        prompts.append(("reviewed", "Draft"))
    for workflow, prompt in prompts:
        ap("add", "--workflow", workflow, "--input", "prompt=" + prompt)
        result = ap("run")["data"]
        assert git("show", result["gitResult"]["resultSha"] + ":label.txt") == "Ready"
        assert result["gitResult"]["complete"]
        assert git("rev-parse", "HEAD") == head and git("branch", "--show-current") == "main"
        assert (project / ".git/index").read_bytes() == index
        assert not git("--no-optional-locks", "status", "--porcelain", "--untracked-files=all")
        if workflow == "reviewed":
            assert result["state"]["attempts"]["J1/impl"] == 2

    run = ap("add", "--source", "tasks", "010")["runId"]
    ap("run", code=3)
    q = question(run)
    assert q["subject"] == "accept-criteria" and "[1]" in q["message"]
    done = approve(run, q)
    assert done["gitResult"]["resultSha"] == q["delivery"]["candidateSha"]
    assert git("show", done["gitResult"]["resultSha"] + ":spec/archive/010-label.md") == (
        project / "spec/actual/010-label.md").read_text().strip()


def independent():
    # Only the shipped tools show that the external step gets the accepted
    # commit, while a neighbour from the same queue makes the series.
    a = prepare()
    run = ap("add", "--workflow", "independent")["runId"]
    ap("add", "--workflow", "generate")
    preview = ap("add", "--workflow", "independent", "--dry-run")["data"]["plan"]
    chains = preview["queue"]["chains"]
    assert [chains[j].get("candidate") for j in ("J1", "J2", "J3")] == [None, "J2/ship/candidate", None]
    text = call(cli, "plan").decode()
    assert "Independent acceptance" in text and "Acceptance into the run result" in text
    done = ap("run")["data"]
    status = done["status"]
    pair = ap("inspect", "J1", "--run", run)["data"]["delivery"]
    sha = pair["candidateSha"]
    assert status["order"] == ["J2"] and status["jobs"][0]["accepted"] == pair
    assert status["gitResult"]["resultSha"] == status["jobs"][1]["accepted"]["candidateSha"] != sha
    assert git("rev-list", "--parents", "--max-count=1", sha) == sha + " " + a
    patch = artifact("J1", run)
    assert patch.startswith(b"From " + sha.encode()) and b"+Generated by the project" in patch
    phases = [x["work"]["phase"] for r in done["history"] for x in r["actions"]
              if x.get("nodeId") in ("J1/verify", "J2/ship/verify", "J2/ship/candidate")]
    assert phases.count("verify") == 2 and "recheck" not in phases
    for command in (["status"], ["inspect", "J1"], ["clean", "--run", run, "--dry-run"]):
        assert "git branch NAME " + sha in call(cli, *command).decode(), command
    assert "Accepted independently  J1" in call(cli, "queue").decode()

    # Without a series there is no common result to show or to lose.
    run = ap("add", "--workflow", "independent")["runId"]
    status = ap("run")["data"]["status"]
    assert status["order"] == [] and "gitResult" not in status
    assert "Series" not in call(cli, "status").decode()
    assert ap("history")["data"]["runs"][0]["state"] == "succeeded"
    assert git("rev-parse", "HEAD") == a and git("worktree", "list").count("\n") == 0


def analyze():
    unpack("analyze")
    a = prepare()
    preview = ap("add", "--workflow", "analyze", "--input", "scope=security", "--dry-run")["data"]["plan"]
    assert "members" not in preview["nodes"]["J1/analyze"]["foreach"]
    assert preview["queue"]["routes"]["J1/analyze"] == [
        "groupCheckout",
        "prepareGroup",
        "groupExecute",
        "groupRelease",
    ]
    run_id = ap("add", "--workflow", "analyze", "--input", "scope=security")["runId"]
    for args in (["plan"], ["plan", "--graph"]):
        text = call(cli, *args).decode()
        assert "J1/analyze × N" in text, text
        assert "Shared temporary worktree" in text and a in text, text
        assert "undeclared changes will be deleted" in text, text
        assert "visible to sibling members" in text, text
        assert "Prepare the shared group worktree once" in text, text
        assert "Author worktree, commit verification and integration keep their own preparation" in text, text

    done = ap("run")["data"]
    sha = done["status"]["gitResult"]["resultSha"]
    assert git("rev-parse", "HEAD") == a
    assert git("worktree", "list").count("\n") == 0
    for name in ("auth", "billing", "search"):
        content = git("show", f"{sha}:reports/{name}.md")
        assert content.startswith(f"# {name} (security)"), content
    summary = git("show", f"{sha}:reports/summary.md")
    assert all(f"- {name}:" in summary for name in ("auth", "billing", "search")), summary

    # Non-delivery workflow exports per-module reports without a commit.
    run_reports = ap("add", "--workflow", "reports", "--input", "scope=audit")["runId"]
    done_reports = ap("run")["data"]
    assert "gitResult" not in done_reports["status"]
    assert git("worktree", "list").count("\n") == 0
    exported = ap("inspect", "J1", "--run", run_reports)["data"]["artifacts"]
    assert len(exported) == 3, exported
    for idx, name in enumerate(("auth", "billing", "search")):
        assert exported[idx]["name"] == "reports" and exported[idx]["index"] == idx
        raw = Path(exported[idx]["path"]).read_bytes()
        assert hashlib.sha256(raw).hexdigest() == exported[idx]["sha256"]
        assert raw.decode().startswith(f"# {name} (audit)")


def compare():
    unpack("generate")
    independent()
    (project / "old name").write_text("same\n")
    (project / "note").write_text("base\n")
    (project / "tools/generate").write_text("""#!/bin/sh
set -eu
/bin/mv 'old name' 'new name'
printf 'changed\\n' >note
printf 'binary\\000text' >binary
printf 'extra\\n' >'odd
name'
printf 'Generated by the project\\n' >result.txt
""")
    a = prepare()
    (project / "draft").write_text("unrelated")
    for flow in ["generate", "review"]:
        run = ap("add", "--workflow", flow)["runId"]
        plan = ap("plan")["data"]
        assert plan["nodes"]["J1/@base"]["internalTo"] == "J1"
        graph = call(cli, "plan", "--graph")
        assert b"<summary>J1/@base " not in graph and b"J1/@base" in graph
        done = ap("run", code=3 if flow == "review" else 0)["data"]
        if flow == "review":
            q = question(run)
            assert q["delivery"] == ap("inspect", "J1")["data"]["delivery"]
            assert done["gitResult"]["resultSha"] is None
            done = approve(run, q)
        pair = ap("inspect", "J1", "--run", run)["data"]["delivery"]
        series = done["gitResult"]
        b = series["resultSha"]
        assert pair["candidateSha"] == b and git("rev-parse", "HEAD") == a
        assert pair["baseSha"] == series["baseSha"] == a
        assert git("worktree", "list").count("\n") == 0
        assert (project / "draft").read_text() == "unrelated"
        if series.get("unavailable"):
            assert pair["filesChanged"] is None and pair["diff"] is None
            continue
        args = ["--no-replace-objects", "--attr-source=" + b, "diff", "--no-renames",
                "--no-ext-diff", "--no-textconv", a, b, "--"]
        assert shlex.split(pair["diff"]) == ["git", *args] == shlex.split(series["diff"])
        assert "diff --git" in git(*args)
        assert "diff --git" not in str(series) + str(pair) + call(cli, "inspect", "J1").decode()
        def numstat():
            return call("git", *args[:3], "--numstat", "-z", *args[3:])
        baseline = numstat()
        table = [r.split(b"\t", 2) for r in baseline.split(b"\0") if r]
        assert len(table) == 6 and b"odd\nname" in baseline
        for result in [pair, series]:
            assert result["filesChanged"] == len(table)
            assert result["binaryFiles"] == sum(p == b"-" for p, _, _ in table) == 1
            assert result["additions"] == sum(int(p) for p, _, _ in table if p != b"-")
            assert result["deletions"] == sum(int(m) for _, m, _ in table if m != b"-")
        if flow == "generate":
            git("branch", "saved", b)
            git("switch", "-qc", "attributes")
            (project / ".gitattributes").write_text("note -diff\n")
            git("add", ".gitattributes")
            git("commit", "-qm", "attributes")
            assert "-\t-\tnote" in git("diff", "--numstat", a, b, "--")
            git("replace", b, a)
            assert numstat() == baseline
            assert ap("inspect", "J1", "--run", run)["data"]["delivery"] == pair
            git("replace", "-d", b)
            call("git", "merge", "--ff-only", b, code=128)
            git("switch", "-q", "main")
        else:
            (project / "draft").unlink()
            git("merge", "--ff-only", b)
            assert git("rev-parse", "HEAD") == b


def packages_example():
    global project
    unpack("packages")
    root = project
    for repo_name in ("research", "format"):
        project = root / "repos" / repo_name
        prepare()
        if repo_name == "format":
            git("tag", "v1.0.0")
    consumer = root / "consumer"
    with (consumer / "autopilot.toml").open("a", encoding="utf-8") as f:
        f.write(
            f'\n[packages]\nresearch = {{ git = "file://{root}/repos/research" }}\n'
            f'format = {{ git = "file://{root}/repos/format", rev = "v1.0.0" }}\n'
        )
    project = consumer
    first = ap("sync")["data"]
    assert first["changed"] is True
    assert "rev" not in first["packages"]["research"]
    assert first["packages"]["format"]["rev"] == "v1.0.0"
    assert ap("sync")["data"]["changed"] is False

    # Verify cards and sync help in both English and Russian.
    en_sync = call(cli, "get", "sync").decode()
    ru_env = dict(env, AUTOPILOT_LANG="ru")
    ru_sync = subprocess.run([cli, "get", "sync"], cwd=project, env=ru_env, capture_output=True, text=True, check=True).stdout
    assert en_sync != ru_sync and "autopilot.lock" in ru_sync
    ru_card = subprocess.run([cli, "get", "operations", "research.scan@1"], cwd=project, env=ru_env, capture_output=True, text=True, check=True).stdout
    assert first["packages"]["research"]["commit"] in ru_card
    assert ap("get", "workflows", "research.scan")["data"]["package"]["name"] == "research"

    # Update research template and resync: research updates, format stays on v1.0.0.
    project = root / "repos/research"
    (project / "templates/header.txt").write_text("Updated Research\n")
    git("add", "templates/header.txt")
    git("commit", "-qm", "v2")
    project = consumer
    updated = ap("sync")["data"]
    assert updated["changed"] is True
    assert updated["packages"]["research"]["commit"] != first["packages"]["research"]["commit"]
    assert updated["packages"]["format"] == first["packages"]["format"]

    # Relocate into a clean directory at a different absolute path with repos removed!
    relocated = base / "relocated-different-path" / "handoff"
    (relocated / "autopilot.vendor").mkdir(parents=True)
    shutil.copy2(consumer / "autopilot.toml", relocated / "autopilot.toml")
    shutil.copy2(consumer / "autopilot.lock", relocated / "autopilot.lock")
    shutil.copytree(consumer / "workflows", relocated / "workflows")
    shutil.copytree(consumer / "bin", relocated / "bin")
    shutil.copytree(consumer / "autopilot.vendor/research", relocated / "autopilot.vendor/research")
    shutil.copytree(consumer / "autopilot.vendor/format", relocated / "autopilot.vendor/format")
    shutil.rmtree(root / "repos")

    project = relocated
    r_ready = ap("run", "--workflow", "research.scan", "--input", "text=One two")
    assert r_ready["data"]["state"]["result"]["outputs"]["summary"]["value"] == "Updated Research (2 words): One two"
    r_brief = ap("run", "--workflow", "brief", "--input", "text=One two")
    assert r_brief["data"]["state"]["result"]["outputs"]["report"]["value"] == "[Report]\nUpdated Research (2 words): One two\n"
    assert artifact("1", r_brief["runId"]) == b"[Report]\nUpdated Research (2 words): One two\n"


with tempfile.TemporaryDirectory() as tmp:
    base = Path(tmp).resolve()
    archive = tarfile.open(sys.argv[2]) if len(sys.argv) > 2 else None
    files = set()
    unpack("empty")
    for name in ap("get", "examples")["data"]:
        if name not in {"feature", "issues", "developer", "research", "drawings", "generate", "competitors", "newsroom", "invoices", "recovery", "analyze", "packages"}:
            unpack(name)
            if name == "documents" and not installed_home:
                # A skipped preparation still requires each real delivery.
                args = ("run", "--workflow", "send", "--input", "document=inbox/sample.txt")
                first = ap(*args)["runId"]
                second = ap(*args)["runId"]
                step = ap("inspect", "--run", second, "--attempt", "1:prepare:1")["data"]
                assert step["diagnostics"]["reuse"]["runId"] == first
                assert (project / "outbox").read_bytes() == 2 * (project / "inbox/sample.txt").read_bytes()
    feature()
    issues()
    competitors()
    newsroom()
    invoices()
    recovery()
    research()
    drawings()
    developer()
    packages_example()
    if installed_home:
        unpack("generate")
        unpack("analyze")
        assert not list(base.glob("home-*/.local"))
        print("Installed routes OK (Git result, accept-criteria, approved report, SVG and PDF artifacts)")
    else:
        compare()
        analyze()
    if archive:
        shipped = sorted(m.name for m in archive if not m.isdir() and m.name.startswith("examples/"))
        assert shipped == sorted(name for name in files if name.startswith("examples/")), shipped
    print("Examples OK")
