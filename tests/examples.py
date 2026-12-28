"""Only real files expose lost execute bits, shared report paths and Git attribute lookup."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import shlex
import shutil
import stat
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
    if not installed_home and name in {"competitors", "newsroom", "invoices", "recovery", "team"}:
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


def agents():
    global project, env
    unpack("agents")
    original = project
    if installed_home:
        return

    # Put a canary claude on the caller's PATH alongside dummy proxy and API
    # key markers. No gallery run, copy command, retry or failure path may call it.
    canary_log = home / "canary-claude.log"
    canary = home / "bin/claude"
    canary.write_text(
        "#!" + sys.executable + "\n"
        "import json, sys\n"
        f"with open({str(canary_log)!r}, 'a', encoding='utf-8') as f:\n"
        "    f.write(' '.join(sys.argv[1:]) + '\\n')\n"
        "if '--help' in sys.argv[1:]:\n"
        "    print('Options:\\n  -p, --print\\n      --output-format <FMT> (stream-json)\\n      --verbose\\n      --json-schema <JSON>\\n      --resume <ID>')\n"
        "    sys.exit(0)\n"
        "sys.stdin.read()\n"
        "print(json.dumps({'type': 'result', 'subtype': 'success', 'is_error': False, 'session_id': 'real-canary', 'structured_output': {'response': {'status': 'completed', 'message': 'canary', 'outputs': {}}}}))\n"
    )
    canary.chmod(0o755)
    ap_link = home / "bin/ap"
    ap_link.symlink_to(cli)
    (home / "bin/python3").symlink_to(sys.executable)
    env = dict(
        env,
        PATH=f"{home}/bin:/usr/bin:/bin",
        HTTPS_PROXY="http://proxy.invalid:8080",
        HTTP_PROXY="http://proxy.invalid:8080",
        ANTHROPIC_API_KEY="dummy-anthropic-secret-marker",
        CLAUDE_API_KEY="dummy-claude-secret-marker",
    )

    def demo_env_ap(*args, code=0, cwd=None, run_env=None):
        p = subprocess.run(
            ["./bin/demo-env", "ap", *args, "--json"],
            env=run_env or env,
            cwd=cwd or project,
            capture_output=True,
            timeout=120,
        )
        assert p.returncode == code, (args, p.returncode, p.stdout[-1400:], p.stderr[-700:])
        return json.loads(p.stdout)

    # 1. Gallery batch start stops at author's question with no premature review/publish.
    project = base / "agents-demo"
    project.mkdir()
    raw = call(cli, "demo", "agents", "--json", code=3)
    assert b"\x1b" not in raw
    first = json.loads(raw)
    assert first["command"] == "run"
    run_id = first["runId"]
    demo_root = Path(first["data"]["status"]["workspace"])
    assert first["data"]["status"]["state"] == "attention"
    assert first["data"]["state"]["attempts"] == {"J1/author": 1}
    assert not canary_log.exists()

    # Continue from another shell (fresh env still carrying canary PATH, proxy and API key).
    other_shell = dict(env, PWD=str(demo_root))
    project = demo_root
    [item] = demo_env_ap("inbox", "--run", run_id, run_env=other_shell)["data"]
    assert item["kind"] == "question" and item["nodeId"] == "J1/author"
    q = demo_env_ap("show", item["requestId"], "--run", run_id, run_env=other_shell)["data"]
    assert "Saturday in Clay" in q["message"] and "Clay Yard" in q["message"]
    assert not demo_env_ap("inspect", "J1", "--run", run_id, run_env=other_shell)["data"]["artifacts"]

    ans = demo_env_ap(
        "answer", item["requestId"], "--run", run_id, "--text", "Saturday in Clay",
        run_env=other_shell,
    )["data"]
    assert ans["accepted"] is True and ans["needsResume"] is True

    done = demo_env_ap("resume", "--run", run_id, run_env=other_shell)["data"]
    assert done["status"]["state"] == "succeeded"
    assert done["state"]["attempts"] == {"J1/author": 2, "J1/review": 2, "J1/publish": 1}
    assert not canary_log.exists()

    # Verify session continuation, separate reviewer session, HTTP 429 transient retry and single artifact.
    a1 = demo_env_ap("inspect", "--run", run_id, "--attempt", "J1:J1/author:1")["data"]
    a2 = demo_env_ap("inspect", "--run", run_id, "--attempt", "J1:J1/author:2")["data"]
    assert a1["outcome"]["status"] == "blocked"
    sid_author = a1["diagnostics"]["session"]
    assert sid_author and a2["requestedSession"] == sid_author
    assert a2["diagnostics"]["session"] == sid_author
    assert a2["turn"]["requestId"] == item["requestId"]
    assert a2["turn"]["answer"] == "Saturday in Clay"

    r1 = demo_env_ap("inspect", "--run", run_id, "--attempt", "J1:J1/review:1")["data"]
    r2 = demo_env_ap("inspect", "--run", run_id, "--attempt", "J1:J1/review:2")["data"]
    assert r1["outcome"]["status"] == "failed" and r1["diagnostics"]["exitCode"] == 1
    assert "HTTP 429" in r1["outcome"]["message"]
    assert r1["retryCause"] == "transient"
    assert r2["retry"]["kind"] == "automatic"
    assert r2["retry"]["attemptId"] == "J1:J1/review:1"
    assert isinstance(r2["retry"].get("dueAt"), int)
    assert r2["diagnostics"]["session"] and r2["diagnostics"]["session"] != sid_author
    assert r1["inputs"]["brief"]["artifact"] == r2["inputs"]["brief"]["artifact"]
    assert r1["inputs"]["subject"]["artifact"] == r2["inputs"]["subject"]["artifact"]
    assert r1["inputs"]["subject"]["version"] == r2["inputs"]["subject"]["version"]
    assert r2["outcome"]["outputs"]["accepted"] is True

    # History distinguishes the owner answer from the automatic retry.
    events_raw = subprocess.check_output(
        ["./bin/demo-env", "ap", "events", "--run", run_id, "--json"],
        cwd=demo_root,
        env=other_shell,
        timeout=120,
    ).decode()
    events = [json.loads(line)["data"]["event"] for line in events_raw.splitlines() if line.strip()]
    assert any(e["type"] == "answer" and e.get("requestId") == item["requestId"] for e in events)
    assert any(
        a.get("type") == "start"
        and a.get("attemptId") == "J1:J1/review:2"
        and a.get("retry", {}).get("kind") == "automatic"
        and a.get("retry", {}).get("cause") == "transient"
        and isinstance(a.get("retry", {}).get("dueAt"), int)
        for line in events_raw.splitlines()
        if line.strip()
        for a in json.loads(line)["data"]["actions"]
    )

    inspected = demo_env_ap("inspect", "J1", "--run", run_id)["data"]
    [flyer_item] = inspected["artifacts"]
    assert flyer_item["name"] == "flyer"
    flyer_bytes = Path(flyer_item["path"]).read_bytes()
    assert hashlib.sha256(flyer_bytes).hexdigest() == flyer_item["sha256"]
    flyer_text = flyer_bytes.decode("utf-8")
    for fact in ("# Saturday in Clay", "Clay Yard", "Saturday", "11:00", "- Seats: 8", "25 USD"):
        assert fact in flyer_text, flyer_text

    # Re-entering gallery after completion starts a fresh run without touching canary.
    project = base / "agents-demo"
    second = ap("demo", "agents", code=3)
    assert second["runId"] != run_id and second["data"]["status"]["workspace"] == str(demo_root)
    demo_env_ap("cancel", "--run", second["runId"], cwd=demo_root)
    assert not canary_log.exists()

    # 2. Missing, symlinked, non-executable or modified simulator fails clearly even with canary on PATH.
    sim = demo_root / "bin/claude"
    sim_bytes = sim.read_bytes()
    for kind, mutate, needle in [
        ("missing", lambda: sim.unlink(), "missing"),
        ("symlink", lambda: sim.symlink_to(canary), "not a link"),
        ("non-exec", lambda: (sim.unlink(), sim.write_bytes(sim_bytes), sim.chmod(0o644)), "not executable"),
        ("modified", lambda: (sim.write_text("#!/bin/sh\nexit 56\n"), sim.chmod(0o755)), "was changed"),
    ]:
        mutate()
        rejected = ap("demo", "agents", code=2)
        assert rejected["error"]["code"] == "invalid_request", (kind, rejected)
        assert needle in rejected["error"]["message"], (kind, rejected)
        assert not canary_log.exists(), kind
    if sim.is_symlink() or sim.exists():
        sim.unlink()
    sim.write_bytes(sim_bytes)
    sim.chmod(0o755)

    # 3. Editable copy instructions, probe+exec env cleanliness (without recording env contents),
    #    and simulator validation in ./bin/demo-env.
    card_instructions = ap("get", "examples", "agents")["data"]["instructions"]
    for phrase in (
        "./bin/demo-env ap add workshop.txt",
        "./bin/demo-env ap watch --run ID",
        "./bin/demo-env ap answer Q --run ID",
        "./bin/demo-env ap resume --run ID",
        "./bin/demo-env ap retry J1/review --run ID",
    ):
        assert phrase in card_instructions, phrase

    copy_probe = base / "agents-copy-probe"
    shutil.copytree(original, copy_probe)
    env_audit = home / "probe-exec-audit.log"
    probe_sim = copy_probe / "bin/claude"
    marker_code = (
        "def check_clean_environment():\n"
        "    assert 'HTTPS_PROXY' not in os.environ and 'ANTHROPIC_API_KEY' not in os.environ\n"
        f"    with open({str(env_audit)!r}, 'a', encoding='utf-8') as f:\n"
        "        f.write(('probe' if '--help' in sys.argv[1:] else 'exec') + ':clean\\n')\n"
    )
    probe_sim.write_text(
        probe_sim.read_text().replace("def check_clean_environment():\n", marker_code + "def _orig_check():\n")
    )
    probe_sim.chmod(0o755)

    project = copy_probe
    copy_run = demo_env_ap("add", "workshop.txt")["runId"]
    demo_env_ap("plan")
    demo_env_ap("run", code=3)
    [cq] = demo_env_ap("inbox", "--run", copy_run)["data"]
    demo_env_ap("show", cq["requestId"], "--run", copy_run)
    # Non-English / "no" wording and quotes must be kept literally as headline data.
    custom = 'No, "Clay & Tea" Workshop'
    demo_env_ap("answer", cq["requestId"], "--run", copy_run, "--text", custom)
    copy_done = demo_env_ap("resume", "--run", copy_run)["data"]
    assert copy_done["status"]["state"] == "succeeded"
    [copy_art] = demo_env_ap("inspect", "J1", "--run", copy_run)["data"]["artifacts"]
    assert f"# {custom}\n" in Path(copy_art["path"]).read_text(encoding="utf-8")
    audit_lines = env_audit.read_text(encoding="utf-8").splitlines()
    assert "probe:clean" in audit_lines and "exec:clean" in audit_lines
    assert not canary_log.exists()

    # ./bin/demo-env itself refuses missing, symlinked and non-executable bin/claude.
    for mutate in (
        lambda: probe_sim.unlink(),
        lambda: probe_sim.symlink_to(canary),
        lambda: (probe_sim.unlink(), probe_sim.write_bytes(sim_bytes), probe_sim.chmod(0o644)),
    ):
        mutate()
        bad = subprocess.run(
            ["./bin/demo-env", "ap", "run", "--json"],
            cwd=copy_probe,
            env=env,
            capture_output=True,
            timeout=60,
        )
        assert bad.returncode != 0 and b"Local simulator claude" in bad.stderr
        assert not canary_log.exists()

    # XDG_CACHE_HOME aliasing XDG_DATA_HOME through a symlink must not write
    # demo-tools into share/autopilot before Kit::bind().
    xdg_home = base / "agents-xdg-home"
    xdg_home.mkdir()
    xdg_alias = base / "agents-xdg-alias"
    xdg_alias.symlink_to(xdg_home)
    xdg_env = dict(
        env,
        HOME=str(xdg_alias),
        XDG_CACHE_HOME=str(xdg_alias / ".local/share"),
    )
    probe_sim.unlink()
    probe_sim.write_bytes(sim_bytes)
    probe_sim.chmod(0o755)
    assert demo_env_ap("plan", cwd=original, run_env=xdg_env)["command"] == "plan"
    assert not (xdg_home / ".local/share/autopilot/demo-tools").exists()
    # Same symlink-aliased XDG_CACHE_HOME must also keep Rust cache_root() out of share/autopilot.
    xdg_demo = subprocess.run(
        [cli, "demo", "agents", "--json"],
        cwd=base / "agents-demo",
        env=xdg_env,
        capture_output=True,
        timeout=120,
    )
    assert xdg_demo.returncode == 3, (xdg_demo.returncode, xdg_demo.stdout[-600:], xdg_demo.stderr[-600:])
    assert not (xdg_home / ".local/share/autopilot/demo-tools").exists()
    assert (xdg_home / ".cache/autopilot/demo-tools").is_dir()
    assert not canary_log.exists()

    # 4. Distorted price in a user copy is rejected by review with a concrete remark
    #    and stops publish without retrying author.
    copy_bad = base / "agents-bad-price"
    shutil.copytree(original, copy_bad)
    bad_story = copy_bad / "bin/story.py"
    bad_story.write_text(bad_story.read_text().replace("f\"- Price: {brief['price']}\\n\"", '"- Price: 35 USD\\n"'))
    project = copy_bad
    bad_run = demo_env_ap("add", "workshop.txt")["runId"]
    demo_env_ap("run", code=3)
    [bq] = demo_env_ap("inbox", "--run", bad_run)["data"]
    demo_env_ap("answer", bq["requestId"], "--run", bad_run, "--text", "Saturday in Clay")
    rejected_run = demo_env_ap("resume", "--run", bad_run, code=1)["data"]
    assert rejected_run["status"]["state"] == "attention"
    assert rejected_run["state"]["attempts"] == {"J1/author": 2, "J1/review": 2}
    bad_job = demo_env_ap("inspect", "J1", "--run", bad_run)["data"]
    assert not bad_job["artifacts"]
    assert bad_job["nodes"]["J1/publish"]["attemptIds"] == []
    verdict = bad_job["nodes"]["J1/author"]["review"]["verdicts"]["J1/review"]
    assert verdict["accepted"] is False
    r2_bad = demo_env_ap("inspect", "--run", bad_run, "--attempt", "J1:J1/review:2")["data"]
    assert "25 USD" in r2_bad["outcome"]["message"] and "35 USD" in r2_bad["outcome"]["message"]
    assert not canary_log.exists()

    # 4b. Confirmed manual agent retry through ./bin/demo-env also uses the local simulator.
    copy_retry = base / "agents-retry"
    shutil.copytree(original, copy_retry)
    retry_story = copy_retry / "bin/story.py"
    retry_story.write_text(retry_story.read_text().replace("if attempt == 1:", "if attempt <= 2:"))
    project = copy_retry
    retry_run = demo_env_ap("add", "workshop.txt")["runId"]
    demo_env_ap("run", code=3)
    [rq] = demo_env_ap("inbox", "--run", retry_run)["data"]
    demo_env_ap("answer", rq["requestId"], "--run", retry_run, "--text", "Retry Clay")
    demo_env_ap("resume", "--run", retry_run, code=1)
    proposal = demo_env_ap("retry", "J1/review", "--run", retry_run, code=3)["data"]
    assert proposal["nodeId"] == "J1/review" and proposal["attemptId"] == "J1:J1/review:2"
    retried = demo_env_ap(
        "retry", "J1/review", "--run", retry_run, "--confirm", proposal["confirmation"]
    )["data"]
    assert retried["status"]["state"] == "succeeded"
    assert retried["state"]["attempts"] == {"J1/author": 2, "J1/review": 3, "J1/publish": 1}
    r3 = demo_env_ap("inspect", "--run", retry_run, "--attempt", "J1:J1/review:3")["data"]
    assert r3["retry"] == {"kind": "manual", "attemptId": "J1:J1/review:2"}
    assert not canary_log.exists()

    # 5. An ordinary non-demo project keeps the regular PATH client selection.
    ordinary = base / "ordinary-claude"
    (ordinary / "workflows").mkdir(parents=True)
    (ordinary / "autopilot.toml").write_text(
        'version = 2\n[agents.claude]\nexecutor = "claude"\n[operations."check@1"]\nkind = "agent"\nagent = "claude"\ninstruction = "ok"\n'
    )
    (ordinary / "workflows/check.toml").write_text(
        'version = 1\n[[nodes]]\nid = "check"\nuses = "check@1"\n'
    )
    project = ordinary
    assert ap("run", "--workflow", "check")["data"]["status"]["state"] == "succeeded"
    canary_calls = canary_log.read_text(encoding="utf-8").splitlines()
    assert any("--help" in line for line in canary_calls) and any("-p" in line for line in canary_calls)


def conflict_demo():
    global project, env
    unpack("conflict")
    shipped = project
    if installed_home:
        return

    # Canary claude on caller PATH alongside dummy proxy and API key markers.
    canary_log = home / "canary-conflict-claude.log"
    canary = home / "bin/claude"
    canary.write_text(
        "#!" + sys.executable + "\n"
        "import json, sys\n"
        f"with open({str(canary_log)!r}, 'a', encoding='utf-8') as f:\n"
        "    f.write(' '.join(sys.argv[1:]) + '\\n')\n"
        "if '--help' in sys.argv[1:]:\n"
        "    print('Options:\\n  -p, --print\\n      --output-format <FMT> (stream-json)\\n      --verbose\\n      --json-schema <JSON>\\n      --resume <ID>')\n"
        "    sys.exit(0)\n"
        "sys.stdin.read()\n"
        "print(json.dumps({'type': 'result', 'subtype': 'success', 'is_error': False, 'session_id': 'real-canary', 'structured_output': {'response': {'status': 'completed', 'message': 'canary', 'outputs': {}}}}))\n"
    )
    canary.chmod(0o755)
    ap_link = home / "bin/ap"
    ap_link.symlink_to(cli)
    (home / "bin/python3").symlink_to(sys.executable)
    env = dict(
        env,
        PATH=f"{home}/bin:/usr/bin:/bin",
        HTTPS_PROXY="http://proxy.invalid:8080",
        HTTP_PROXY="http://proxy.invalid:8080",
        ANTHROPIC_API_KEY="dummy-conflict-anthropic-secret",
        CLAUDE_API_KEY="dummy-conflict-claude-secret",
    )

    clean_git = {
        "HOME": str(base / "conflict-foreign-home"),
        "TMPDIR": str(base),
        "PATH": f"{Path(sys.executable).parent}:/usr/bin:/bin",
        "GIT_CONFIG_NOSYSTEM": "1",
        "GIT_CONFIG_GLOBAL": "/dev/null",
        "GIT_ALLOW_PROTOCOL": "",
    }
    (base / "conflict-foreign-home").mkdir()

    # Foreign user repository with uncommitted changes must stay untouched.
    foreign = base / "conflict-foreign-repo"
    foreign.mkdir()
    def fgit(*args):
        return subprocess.check_output(["git", *args], cwd=foreign, env=clean_git).decode().strip()

    fgit("init", "-q", "-b", "owner-work")
    fgit("config", "user.name", "Foreign Owner")
    fgit("config", "user.email", "owner@foreign.invalid")
    (foreign / "owner.txt").write_text("original\n")
    fgit("add", "owner.txt")
    fgit("commit", "-qm", "Owner base")
    (foreign / "owner.txt").write_text("dirty\n")
    before_foreign = (
        fgit("branch", "--show-current"),
        fgit("rev-parse", "HEAD"),
        (foreign / ".git/index").read_bytes(),
        {k: v for k, v in contents(foreign).items() if not k.startswith(".git/")},
    )

    def demo_env_ap(*args, code=0, cwd=None, run_env=None):
        p = subprocess.run(
            ["./bin/demo-env", "ap", *args, "--json"],
            env=run_env or env,
            cwd=cwd or project,
            capture_output=True,
            timeout=120,
        )
        assert p.returncode == code, (args, p.returncode, p.stdout[-1400:], p.stderr[-700:])
        return json.loads(p.stdout)

    # Criterion 1: Real Git conflict, agent resolution and verification of final SHA
    # without calling the canary system client.
    project = foreign
    raw = call(cli, "demo", "conflict", "--json")
    assert b"\x1b" not in raw
    first = json.loads(raw)
    assert first["command"] == "run"
    assert not canary_log.exists()
    assert (
        fgit("branch", "--show-current"),
        fgit("rev-parse", "HEAD"),
        (foreign / ".git/index").read_bytes(),
        {k: v for k, v in contents(foreign).items() if not k.startswith(".git/")},
    ) == before_foreign

    data = first["data"]
    status = data["status"]
    assert status["state"] == "succeeded"
    series = status["gitResult"]
    assert series["complete"] is True and series["partial"] is False
    a = series["baseSha"]
    result_sha = series["resultSha"]
    assert series["observedHead"] == a

    demo_root = Path(status["workspace"])
    assert demo_root.is_relative_to(home / ".local/share/autopilot/demos/conflict")
    assert not demo_root.is_relative_to(home / ".local/share/autopilot/demos/git")
    demo_git_env = dict(env, GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_NOSYSTEM="1")
    def dgit(*args):
        return subprocess.check_output(["git", *args], cwd=demo_root, env=demo_git_env).decode().strip()

    order = status["order"]
    assert len(order) == 2 and set(order) == {"J1", "J2"}, order
    first_job, second_job = order

    project = demo_root
    insp1 = demo_env_ap("inspect", first_job, "--run", first["runId"])["data"]
    insp2 = demo_env_ap("inspect", second_job, "--run", first["runId"])["data"]
    j_first = insp1["delivery"]
    j_second = insp2["delivery"]
    assert j_first["baseSha"] == a
    assert j_first["resolution"] == "none" and j_first["conflictPaths"] == []
    assert j_first["checks"][f"{first_job}/ship/verify"] == "succeeded"

    first_sha = j_first["candidateSha"]
    assert j_second["baseSha"] == first_sha
    assert j_second["candidateSha"] == result_sha and result_sha != first_sha
    assert j_second["resolution"] == "agent"
    assert j_second["conflictedFiles"] == 1 and j_second["conflictPaths"] == ["channels.json"]
    assert j_second["checks"][f"{second_job}/ship/verify"] == "succeeded"
    assert j_second["checks"][f"{second_job}/ship/candidate"] == "succeeded"

    # Inspect attempts of second_job/ship/candidate: real MergeConflict, agent Resolve, Seal and Recheck of final SHA.
    cand_attempts = insp2["nodes"][f"{second_job}/ship/candidate"]["attemptIds"]
    views = [
        demo_env_ap("inspect", "--run", first["runId"], "--attempt", aid)["data"]
        for aid in cand_attempts
    ]
    integrate = [v for v in views if v["work"]["phase"] == "integrate"][0]
    assert integrate["outcome"]["fact"]["mergeConflict"]["paths"] == ["channels.json"]

    verify_commit = demo_env_ap(
        "inspect", "--run", first["runId"], "--attempt",
        insp2["nodes"][f"{second_job}/ship/verify"]["attemptIds"][0],
    )["data"]
    second_author_sha = verify_commit["outcome"]["fact"]["candidate"]["commit"]
    [resolve_attempt] = [v for v in views if v["work"]["phase"] == "resolve"]
    assert resolve_attempt["executor"]["executor"] == "claude"
    assert resolve_attempt["inputs"]["source"]["value"] == second_author_sha
    assert resolve_attempt["work"]["target"] == first_sha
    assert resolve_attempt["work"]["source"] == second_author_sha
    assert resolve_attempt["outcome"]["status"] == "completed"
    cv = resolve_attempt["diagnostics"]["conflictVersions"]["Ok"]
    assert cv[0] != cv[1]

    [recheck_attempt] = [v for v in views if v["work"]["phase"] == "recheck"]
    assert recheck_attempt["work"]["candidate"] == result_sha
    assert recheck_attempt["outcome"]["status"] == "completed"
    assert recheck_attempt["diagnostics"]["exitCode"] == 0
    assert result_sha in recheck_attempt["diagnostics"]["stdout"]
    assert "Ran 3 tests" in recheck_attempt["diagnostics"]["stdout"]

    # Verify both bases, author edits, merge parents and final channels.json via git show.
    assert dgit("show", f"{a}:channels.json") == '["email"]'
    author_lines = {
        dgit("show", f"{first_sha}:channels.json"),
        dgit("show", f"{second_author_sha}:channels.json"),
    }
    assert author_lines == {'["email","push"]', '["email","sms"]'}, author_lines
    for author_sha in (first_sha, second_author_sha):
        author_files = set(dgit("ls-tree", "-r", "--name-only", author_sha).splitlines())
        has_sms = "tests/test_sms.py" in author_files
        has_push = "tests/test_push.py" in author_files
        assert has_sms != has_push, (author_sha, author_files)

    parents = dgit("rev-list", "--parents", "--max-count=1", result_sha).split()
    assert parents == [result_sha, first_sha, second_author_sha], parents
    assert dgit("show", f"{result_sha}:channels.json") == '["email","sms","push"]'
    final_files = set(dgit("ls-tree", "-r", "--name-only", result_sha).splitlines())
    assert {"tests/test_channels.py", "tests/test_sms.py", "tests/test_push.py"} <= final_files
    assert '["email","sms","push"]' in insp2["result"]["outputs"]["channels"]["value"]
    assert result_sha[:8] in insp2["result"]["outputs"]["channels"]["value"]

    # Demo main branch stayed cleanly on A with no leftover worktrees.
    assert dgit("branch", "--show-current") == "main"
    assert dgit("rev-parse", "HEAD") == a
    assert dgit("status", "--porcelain", "--untracked-files=all") == ""
    assert dgit("worktree", "list").count("\n") == 0

    # Repeat creates a new queue and reproduces the conflict without deleting the first result.
    project = foreign
    second = ap("demo", "conflict")
    assert second["runId"] != first["runId"]
    assert second["data"]["status"]["state"] == "succeeded"
    assert second["data"]["status"]["gitResult"]["baseSha"] == a
    second_order = second["data"]["status"]["order"]
    assert len(second_order) == 2 and set(second_order) == {"J1", "J2"}
    assert demo_env_ap("inspect", second_order[1], "--run", second["runId"], cwd=demo_root)["data"]["delivery"]["resolution"] == "agent"
    assert dgit("cat-file", "-t", result_sha) == "commit"
    assert demo_env_ap("inspect", second_job, "--run", first["runId"], cwd=demo_root)["data"]["delivery"]["candidateSha"] == result_sha
    assert not canary_log.exists()

    # Missing, symlinked, non-executable or tampered bin/claude fails clearly without calling canary.
    sim = demo_root / "bin/claude"
    sim_bytes = sim.read_bytes()
    for kind, mutate, needle in [
        ("missing", lambda: sim.unlink(), "missing"),
        ("symlink", lambda: sim.symlink_to(canary), "not a link"),
        ("non-exec", lambda: (sim.unlink(), sim.write_bytes(sim_bytes), sim.chmod(0o644)), "not executable"),
        ("modified", lambda: (sim.write_text("#!/bin/sh\nexit 56\n"), sim.chmod(0o755)), "was changed"),
    ]:
        mutate()
        rejected = ap("demo", "conflict", code=2)
        assert rejected["error"]["code"] == "invalid_request", (kind, rejected)
        assert needle in rejected["error"]["message"], (kind, rejected)
        assert not canary_log.exists(), kind
    if sim.is_symlink() or sim.exists():
        sim.unlink()
    sim.write_bytes(sim_bytes)
    sim.chmod(0o755)

    # Missing Git fails before creating state or project.
    saved_env = env
    nogit_home = base / "conflict-nogit"
    (nogit_home / "bin").mkdir(parents=True)
    (nogit_home / "bin/python3").symlink_to(sys.executable)
    env = dict(HOME=str(nogit_home), TMPDIR=str(nogit_home), PATH=str(nogit_home / "bin"))
    missing = ap("demo", "conflict", code=1)
    assert missing["error"]["code"] == "missing_tool"
    assert not (nogit_home / ".local/state/autopilot").exists()
    assert not (nogit_home / ".local/share/autopilot/demos/conflict").exists()
    env = saved_env

    # Criterion 3 (copy): Follow get examples conflict instructions without external model,
    # check probe+exec env cleanliness, and verify ./bin/demo-env rejects missing/bad simulator.
    card_instructions = ap("get", "examples", "conflict")["data"]["instructions"]
    for phrase in (
        "git init -b main",
        "./bin/demo-env ap available",
        "./bin/demo-env ap add --all --dry-run",
        "./bin/demo-env ap add --all",
        "./bin/demo-env ap plan",
        "./bin/demo-env ap run",
    ):
        assert phrase in card_instructions, phrase

    copy_dir = base / "conflict-copy-instructions"
    shutil.copytree(shipped, copy_dir)
    env_audit = home / "conflict-probe-exec.log"
    copy_sim = copy_dir / "bin/claude"
    marker_code = (
        "def check_clean_environment():\n"
        "    assert 'HTTPS_PROXY' not in os.environ and 'ANTHROPIC_API_KEY' not in os.environ\n"
        f"    with open({str(env_audit)!r}, 'a', encoding='utf-8') as f:\n"
        "        f.write(('probe' if '--help' in sys.argv[1:] else 'exec') + ':clean\\n')\n"
    )
    copy_sim.write_text(
        copy_sim.read_text().replace("def check_clean_environment():\n", marker_code + "def _orig_check():\n")
    )
    copy_sim.chmod(0o755)
    project = copy_dir
    for line in card_instructions.splitlines():
        s = line.strip()
        if s.startswith(("git init ", "git config ", "git add ", "git commit ")):
            subprocess.run(shlex.split(s), cwd=project, env=clean_git, check=True)
        elif s.startswith("./bin/demo-env ap "):
            args = shlex.split(s)[2:]
            if any(token in args for token in ("ID", "STEP")):
                continue
            demo_env_ap(*args)
    copy_status = demo_env_ap("status")["data"]
    assert copy_status["state"] == "succeeded" and copy_status["gitResult"]["complete"] is True
    audit_lines = env_audit.read_text(encoding="utf-8").splitlines()
    assert "probe:clean" in audit_lines and "exec:clean" in audit_lines
    assert not canary_log.exists()

    # Missing, symlinked or non-executable bin/claude in copy never falls back to system client.
    for mutate in (
        lambda: copy_sim.unlink(),
        lambda: copy_sim.symlink_to(canary),
        lambda: (copy_sim.unlink(), copy_sim.write_bytes(sim_bytes), copy_sim.chmod(0o644)),
    ):
        mutate()
        bad = subprocess.run(
            ["./bin/demo-env", "ap", "run", "--json"],
            cwd=copy_dir,
            env=env,
            capture_output=True,
            timeout=60,
        )
        assert bad.returncode != 0 and b"Local simulator claude" in bad.stderr
        assert not canary_log.exists()

    # Criterion 2: Green agent response leaving only one addition in valid JSON must NOT
    # be accepted; preserve first contribution, exhaust maxRepairs=1, no infinite calls.
    copy_drop = base / "conflict-drop-channel"
    shutil.copytree(shipped, copy_drop)
    drop_story = copy_drop / "bin/story.py"
    drop_story.write_text(
        drop_story.read_text().replace(
            'merged_line = json.dumps(merged, separators=(",", ":"))',
            "merged_line = target_line",
        )
    )
    project = copy_drop
    subprocess.run(["git", "init", "-q", "-b", "main"], cwd=project, env=clean_git, check=True)
    subprocess.run(["git", "config", "user.name", "Autopilot Demo"], cwd=project, env=clean_git, check=True)
    subprocess.run(["git", "config", "user.email", "demo@example.invalid"], cwd=project, env=clean_git, check=True)
    subprocess.run(["git", "add", "-A"], cwd=project, env=clean_git, check=True)
    subprocess.run(["git", "commit", "-qm", "Initial"], cwd=project, env=clean_git, check=True)
    drop_run_id = demo_env_ap("add", "--all")["runId"]
    drop_run = demo_env_ap("run", code=1)["data"]
    drop_status = drop_run["status"]
    assert drop_status["state"] == "attention"
    assert drop_status["gitResult"]["complete"] is False
    assert drop_status["gitResult"]["partial"] is True
    assert len(drop_status["order"]) == 1
    kept_job = drop_status["order"][0]
    failed_job = "J2" if kept_job == "J1" else "J1"
    kept_sha = drop_status["gitResult"]["resultSha"]
    assert subprocess.check_output(
        ["git", "cat-file", "-t", kept_sha], cwd=project, env=clean_git, text=True
    ).strip() == "commit"
    failed_entry = [j for j in drop_status["jobs"] if j["jobId"] == failed_job][0]
    assert failed_entry.get("accepted") is None

    failed_insp = demo_env_ap("inspect", failed_job, "--run", drop_run_id)["data"]
    assert failed_insp["nodes"][f"{failed_job}/ship/deliver"]["attemptIds"] == []
    cand_node = failed_insp["nodes"][f"{failed_job}/ship/candidate"]
    assert cand_node["state"]["status"] == "failed"
    assert "maxRepairs=1 exhausted" in cand_node["state"]["reason"]
    drop_views = [
        demo_env_ap("inspect", "--run", drop_run_id, "--attempt", aid)["data"]
        for aid in cand_node["attemptIds"]
    ]
    resolve_runs = [v for v in drop_views if v["work"]["phase"] == "resolve"]
    recheck_runs = [v for v in drop_views if v["work"]["phase"] == "recheck"]
    assert len(resolve_runs) == 1 and resolve_runs[0]["outcome"]["status"] == "completed"
    assert len(recheck_runs) == 1 and recheck_runs[0]["diagnostics"]["exitCode"] == 1
    assert not canary_log.exists()

    # Requirement 4: Unknown content in channels.json is rejected by the local simulator with explanation.
    copy_unknown = base / "conflict-unknown-channel"
    shutil.copytree(shipped, copy_unknown)
    unknown_ch = copy_unknown / "bin/channels"
    unknown_ch.write_text(
        unknown_ch.read_text().replace(
            'updated = ["email", channel]',
            'updated = ["email", "fax"] if channel == "sms" else ["email", channel]',
        )
    )
    unknown_ch.chmod(0o755)
    unknown_test = copy_unknown / "tests/test_channels.py"
    unknown_test.write_text(
        unknown_test.read_text()
        .replace('ALLOWED_ORDER = ("email", "sms", "push")', 'ALLOWED_ORDER = ("email", "fax", "sms", "push")')
        .replace('self.assertEqual(channels, ["email", "sms"])', 'self.assertEqual(channels, ["email", "fax"])')
    )
    unknown_ch.write_text(
        unknown_ch.read_text().replace('self.assertIn("sms", channels)', 'self.assertIn("fax", channels)')
    )
    unknown_ch.chmod(0o755)
    project = copy_unknown
    subprocess.run(["git", "init", "-q", "-b", "main"], cwd=project, env=clean_git, check=True)
    subprocess.run(["git", "config", "user.name", "Autopilot Demo"], cwd=project, env=clean_git, check=True)
    subprocess.run(["git", "config", "user.email", "demo@example.invalid"], cwd=project, env=clean_git, check=True)
    subprocess.run(["git", "add", "-A"], cwd=project, env=clean_git, check=True)
    subprocess.run(["git", "commit", "-qm", "Initial"], cwd=project, env=clean_git, check=True)
    unk_run_id = demo_env_ap("add", "--all")["runId"]
    unk_run = demo_env_ap("run", code=1)["data"]
    unk_status = unk_run["status"]
    assert unk_status["state"] == "attention" and unk_status["gitResult"]["complete"] is False
    assert len(unk_status["order"]) == 1
    unk_failed = "J2" if unk_status["order"][0] == "J1" else "J1"
    unk_insp = demo_env_ap("inspect", unk_failed, "--run", unk_run_id)["data"]
    unk_views = [
        demo_env_ap("inspect", "--run", unk_run_id, "--attempt", aid)["data"]
        for aid in unk_insp["nodes"][f"{unk_failed}/ship/candidate"]["attemptIds"]
    ]
    [unk_resolve] = [v for v in unk_views if v["work"]["phase"] == "resolve"]
    assert unk_resolve["outcome"]["status"] == "failed"
    assert "unknown channels: fax" in unk_resolve["outcome"]["message"]
    assert not canary_log.exists()

    # Regression check for review finding: resolver must refuse symlinked or non-UTF-8
    # channels.json with structured failed response without reading/modifying symlink target.
    for kind, setup, needle in [
        (
            "symlink",
            lambda ws, secret: (ws / "channels.json").symlink_to(secret),
            "symlink",
        ),
        (
            "non-utf8",
            lambda ws, _secret: (ws / "channels.json").write_bytes(b"\xff\xfe"),
            "UTF-8",
        ),
    ]:
        probe_ws = base / f"conflict-bad-{kind}"
        probe_ws.mkdir()
        secret = base / f"secret-{kind}.txt"
        secret.write_text('["email"]\n', encoding="utf-8")
        setup(probe_ws, secret)
        packet = json.dumps({
            "request": {
                "runId": "r1",
                "jobId": "J2",
                "attemptId": "J2:J2/ship/candidate:2",
                "workspace": str(probe_ws),
            },
            "work": {"target": "0" * 40, "source": "1" * 40, "diagnostic": "channels.json"},
            "outputs": {},
        })
        proc = subprocess.run(
            [str(shipped / "bin/claude"), "-p", "--output-format", "stream-json", "--verbose"],
            input=packet,
            text=True,
            capture_output=True,
            env={"PATH": env["PATH"], "HOME": str(home)},
            timeout=30,
        )
        assert proc.returncode == 0, (kind, proc.returncode, proc.stdout, proc.stderr)
        events = [json.loads(line) for line in proc.stdout.splitlines() if line.strip()]
        result_ev = [e for e in events if e.get("type") == "result"][-1]
        resp = result_ev["structured_output"]["response"]
        assert resp["status"] == "failed" and needle in resp["message"], (kind, resp)
        assert secret.read_text(encoding="utf-8") == '["email"]\n'
        assert not any(e.get("type") == "user" for e in events), (kind, events)
    assert not canary_log.exists()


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


def git_demo():
    global project, home, env
    unpack("git")
    shipped = project
    if installed_home:
        return

    # Criterion 1: Run from a foreign repository with uncommitted changes,
    # empty HOME (no personal git config), and then hostile redirecting env
    # vars and personal git config.
    foreign = base / "foreign-repo"
    foreign.mkdir()
    clean_git = {
        "HOME": str(base / "foreign-home"),
        "TMPDIR": str(base),
        "PATH": f"{Path(sys.executable).parent}:/usr/bin:/bin",
        "GIT_CONFIG_NOSYSTEM": "1",
        "GIT_CONFIG_GLOBAL": "/dev/null",
        "GIT_ALLOW_PROTOCOL": "",
    }
    (base / "foreign-home").mkdir()
    def fgit(*args):
        return subprocess.check_output(["git", *args], cwd=foreign, env=clean_git).decode().strip()

    fgit("init", "-q", "-b", "owner-work")
    fgit("config", "user.name", "Foreign Owner")
    fgit("config", "user.email", "owner@foreign.invalid")
    (foreign / "owner.txt").write_text("original\n")
    fgit("add", "owner.txt")
    fgit("commit", "-qm", "Owner base")
    (foreign / "staged.txt").write_text("staged\n")
    fgit("add", "staged.txt")
    (foreign / "owner.txt").write_text("dirty edit\n")
    (foreign / "scratch.txt").write_text("untracked\n")

    def foreign_snapshot():
        return (
            fgit("branch", "--show-current"),
            fgit("rev-parse", "HEAD"),
            (foreign / ".git/index").read_bytes(),
            (foreign / ".git/config").read_bytes(),
            {k: v for k, v in contents(foreign).items() if not k.startswith(".git/")},
        )

    before_foreign = foreign_snapshot()

    # Start with no personal git config in HOME.
    project = foreign
    first = ap("demo", "git")
    assert first["command"] == "run"
    assert foreign_snapshot() == before_foreign

    data = first["data"]
    status = data["status"]
    assert status["state"] == "succeeded"
    series = status["gitResult"]
    assert series["complete"] is True and series["partial"] is False
    a = series["baseSha"]
    result_sha = series["resultSha"]
    assert series["observedHead"] == a

    demo_root = Path(status["workspace"])
    assert demo_root.is_relative_to(home / ".local/share/autopilot/demos/git")
    demo_env = dict(env, GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_NOSYSTEM="1")
    def dgit(*args):
        return subprocess.check_output(["git", *args], cwd=demo_root, env=demo_env).decode().strip()

    # Criterion 2: Inspect both series jobs, verification history, recheck,
    # archived spec pairs, audit of exact bounds, and untouched main at A.
    order = status["order"]
    assert len(order) == 2 and set(order) == {"J1", "J2"}, order
    first_job, second_job = order
    j_first = ap("inspect", first_job, "--run", first["runId"])["data"]["delivery"]
    j_second = ap("inspect", second_job, "--run", first["runId"])["data"]["delivery"]
    assert j_first["baseSha"] == a
    assert j_second["baseSha"] == j_first["candidateSha"]
    assert j_second["candidateSha"] == result_sha
    assert j_first["checks"][f"{first_job}/ship/verify"] == "succeeded"
    assert j_second["checks"][f"{second_job}/ship/verify"] == "succeeded"
    assert j_second["checks"][f"{second_job}/ship/candidate"] == "succeeded"

    phases = [
        (act.get("nodeId"), act["work"]["phase"], act["work"].get("base"), act["work"].get("candidate"))
        for ev in data["history"]
        for act in ev["actions"]
        if act.get("type") == "start" and act.get("work")
    ]
    assert any(n == f"{first_job}/ship/verify" and p == "verify" for n, p, _, _ in phases)
    assert any(n == f"{second_job}/ship/verify" and p == "verify" for n, p, _, _ in phases)
    assert any(
        n == f"{second_job}/ship/candidate" and p == "recheck" and c == result_sha
        for n, p, _, c in phases
    ), phases

    # Both archived spec pairs match original bytes, and both fixes work in resultSha.
    for spec_name in ("010-r4t3s-free-shipping.md", "011-r4t3s-out-of-stock.md"):
        orig_bytes = (shipped / "spec/actual" / spec_name).read_bytes()
        archived = subprocess.check_output(
            ["git", "cat-file", "blob", f"{result_sha}:spec/archive/{spec_name}"],
            cwd=demo_root,
            env=demo_env,
        )
        assert archived == orig_bytes
        log_text = dgit("show", f"{result_sha}:spec/archive/{spec_name[:-3]}-log.md")
        assert 'state = "completed"' in log_text
    assert ">= FREE_SHIPPING_CENTS" in dgit("show", f"{result_sha}:store/shipping.py")
    assert "return stock > 0" in dgit("show", f"{result_sha}:store/stock.py")
    assert "help-old@example.invalid" in dgit("show", f"{result_sha}:help.txt")
    assert "help@example.invalid" not in dgit("show", f"{result_sha}:help.txt")

    # Audit covers exact group range A..resultSha without creating a third commit.
    assert len(status["audits"]) == 1
    audit = status["audits"][0]
    assert audit["jobId"] == "M1-1" and sorted(audit["group"]) == ["J1", "J2"]
    assert audit["base"]["outputs"]["base"]["value"] == a
    assert audit["base"]["outputs"]["head"]["value"] == result_sha
    audit_inspect = ap("inspect", "M1-1", "--run", first["runId"])["data"]
    assert audit_inspect["result"]["status"] == "succeeded"
    audit_msg = audit_inspect["nodes"]["M1-1/audit"]["message"]
    assert a in audit_msg and result_sha in audit_msg and "Audit passed" in audit_msg

    # Demo main branch stayed cleanly on A with no leftover linked worktrees.
    assert dgit("branch", "--show-current") == "main"
    assert dgit("rev-parse", "HEAD") == a
    assert dgit("status", "--porcelain", "--untracked-files=all") == ""
    assert dgit("worktree", "list").count("\n") == 0
    assert dgit("config", "--local", "--get", "user.email").endswith(".invalid")

    # Criterion 4: Independent commit and support.patch stay isolated from series.
    j3 = [j for j in status["jobs"] if j["jobId"] == "J3"][0]
    ind = j3["accepted"]
    assert ind["independent"] is True and ind["baseSha"] == a
    ind_sha = ind["candidateSha"]
    assert ind_sha != result_sha
    assert dgit("rev-list", "--parents", "--max-count=1", ind_sha) == f"{ind_sha} {a}"
    assert set(dgit("diff", "--no-renames", "--name-only", a, ind_sha).splitlines()) == {"help.txt"}
    series_files = set(dgit("diff", "--no-renames", "--name-only", a, result_sha).splitlines())
    assert "help.txt" not in series_files
    assert series_files == {
        "store/shipping.py",
        "store/stock.py",
        "tests/test_shipping.py",
        "tests/test_stock.py",
        "spec/actual/010-r4t3s-free-shipping.md",
        "spec/actual/011-r4t3s-out-of-stock.md",
        "spec/archive/010-r4t3s-free-shipping.md",
        "spec/archive/010-r4t3s-free-shipping-log.md",
        "spec/archive/011-r4t3s-out-of-stock.md",
        "spec/archive/011-r4t3s-out-of-stock-log.md",
    }, series_files
    assert "help@example.invalid" in dgit("show", f"{ind_sha}:help.txt")
    assert "help-old@example.invalid" not in dgit("show", f"{ind_sha}:help.txt")
    for unchanged in (
        "store/shipping.py",
        "store/stock.py",
        "spec/actual/010-r4t3s-free-shipping.md",
        "spec/actual/011-r4t3s-out-of-stock.md",
    ):
        assert dgit("show", f"{ind_sha}:{unchanged}") == dgit("show", f"{a}:{unchanged}")

    patch_bytes = artifact("J3", first["runId"])
    assert patch_bytes.startswith(b"From " + ind_sha.encode()) and b"help@example.invalid" in patch_bytes
    patch_check = base / "patch-apply"
    patch_check.mkdir()
    subprocess.run(["git", "init", "-q", "-b", "main"], cwd=patch_check, env=clean_git, check=True)
    for rel in dgit("ls-tree", "-r", "--name-only", a).splitlines():
        target = patch_check / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        blob = subprocess.check_output(["git", "cat-file", "blob", f"{a}:{rel}"], cwd=demo_root, env=demo_env)
        target.write_bytes(blob)
        mode = dgit("ls-tree", a, "--", rel).split()[0]
        target.chmod(0o755 if mode == "100755" else 0o644)
    subprocess.run(["git", "add", "-A"], cwd=patch_check, env=clean_git, check=True)
    subprocess.run(
        ["git", "-c", "user.name=Check", "-c", "user.email=c@example.invalid", "commit", "-qm", "base"],
        cwd=patch_check,
        env=clean_git,
        check=True,
    )
    subprocess.run(["git", "apply", "--index"], input=patch_bytes, cwd=patch_check, env=clean_git, check=True)
    applied_tree = subprocess.check_output(["git", "write-tree"], cwd=patch_check, env=clean_git, text=True).strip()
    assert applied_tree == dgit("rev-parse", f"{ind_sha}^{{tree}}")

    # Repeat run starts cleanly from A and preserves first run results.
    second = ap("demo", "git")
    assert second["runId"] != first["runId"]
    assert second["data"]["status"]["gitResult"]["baseSha"] == a
    assert dgit("cat-file", "-t", result_sha) == "commit"
    assert dgit("cat-file", "-t", ind_sha) == "commit"
    assert ap("inspect", "J3", "--run", first["runId"])["data"]["delivery"]["candidateSha"] == ind_sha

    # Criterion 1: Hostile redirecting env vars and personal git config on a
    # fresh HOME (covers both init_repository and execution).
    hostile_home = base / "home-git-hostile"
    hostile_home.mkdir()
    evil_dir = base / "evil-git"
    evil_dir.mkdir()
    (evil_dir / "ignore").write_text("*.py\n*.md\nhelp.txt\n")
    (evil_dir / "hooks").mkdir()
    (evil_dir / "hooks/pre-commit").write_text("#!/bin/sh\nexit 99\n")
    (evil_dir / "hooks/pre-commit").chmod(0o755)
    (evil_dir / "templates").mkdir()
    (evil_dir / "templates/injected").write_text("bad\n")
    evil_cfg = hostile_home / ".gitconfig"
    evil_cfg.write_text(
        "[user]\n\tname = Personal User\n\temail = personal@corp.invalid\n"
        "[commit]\n\tgpgsign = true\n"
        "[gpg]\n\tprogram = /nonexistent-gpg\n"
        f"[init]\n\tdefaultBranch = trunk\n\ttemplateDir = {evil_dir / 'templates'}\n"
        f"[core]\n\thooksPath = {evil_dir / 'hooks'}\n\tautocrlf = true\n\texcludesfile = {evil_dir / 'ignore'}\n"
        "[diff]\n\texternal = /nonexistent-diff\n"
    )
    saved_env = env
    env = dict(
        HOME=str(hostile_home),
        TMPDIR=str(hostile_home),
        PATH=saved_env["PATH"],
        GIT_DIR=str(foreign / ".git"),
        GIT_WORK_TREE=str(foreign),
        GIT_INDEX_FILE=str(foreign / ".git/index"),
        GIT_CONFIG_GLOBAL=str(evil_cfg),
        GIT_AUTHOR_NAME="Env Hijack",
        GIT_AUTHOR_EMAIL="hijack@corp.invalid",
        GIT_COMMITTER_NAME="Env Hijack",
        GIT_COMMITTER_EMAIL="hijack@corp.invalid",
        EMAIL="hijack@corp.invalid",
        GIT_TEMPLATE_DIR=str(evil_dir / "templates"),
        GIT_CONFIG_PARAMETERS="'commit.gpgsign=true'",
    )
    hostile = ap("demo", "git")
    assert hostile["data"]["status"]["state"] == "succeeded"
    hostile_root = Path(hostile["data"]["status"]["workspace"])
    assert not (hostile_root / ".git/injected").exists()
    hostile_author = subprocess.check_output(
        ["git", "log", "-1", "--format=%an <%ae>"],
        cwd=hostile_root,
        env=clean_git,
        text=True,
    ).strip()
    assert hostile_author == "Autopilot Demo <demo@example.invalid>", hostile_author
    assert foreign_snapshot() == before_foreign
    env = saved_env

    # Criterion 1: Missing Git and unsupported old Git fail before writing queue,
    # while non-Git cards still succeed without Git.
    nogit_home = base / "home-nogit"
    (nogit_home / "bin").mkdir(parents=True)
    (nogit_home / "bin/python3").symlink_to(sys.executable)
    env = dict(HOME=str(nogit_home), TMPDIR=str(nogit_home), PATH=str(nogit_home / "bin"))
    missing = ap("demo", "git", code=1)
    assert missing["error"]["code"] == "missing_tool"
    assert not (nogit_home / ".local/state/autopilot").exists()
    assert not (nogit_home / ".local/share/autopilot/demos/git").exists()
    old_git = nogit_home / "bin/git"
    old_git.write_text("#!/bin/sh\necho 'git version 2.30.0'\n")
    old_git.chmod(0o755)
    unsupported = ap("demo", "git", code=1)
    assert unsupported["error"]["code"] == "missing_tool" and "2.36" in unsupported["error"]["message"]
    assert not (nogit_home / ".local/state/autopilot").exists()
    old_git.unlink()
    assert ap("demo", "competitors")["data"]["status"]["state"] == "succeeded"
    env = saved_env

    # Criterion 1: Tampered demo base stops with explanation without reset or re-init.
    help_file = demo_root / "help.txt"
    orig_help = help_file.read_bytes()
    help_file.write_text("tampered\n")
    assert ap("demo", "git", code=2)["error"]["code"] == "invalid_request"
    assert help_file.read_text() == "tampered\n"
    help_file.write_bytes(orig_help)

    # Extra commit on main is rejected and preserved.
    dgit("commit", "--allow-empty", "-m", "owner extra")
    extra_sha = dgit("rev-parse", "HEAD")
    assert extra_sha != a
    assert ap("demo", "git", code=2)["error"]["code"] == "invalid_request"
    assert dgit("rev-parse", "HEAD") == extra_sha
    dgit("reset", "--hard", a)

    # Detached HEAD is rejected and preserved.
    dgit("checkout", "--detach", "-q", a)
    assert ap("demo", "git", code=2)["error"]["code"] == "invalid_request"
    assert dgit("branch", "--show-current") == ""
    dgit("switch", "-q", "main")

    # Staged index edit is rejected and preserved.
    dgit("rm", "--cached", "-q", "help.txt")
    assert ap("demo", "git", code=2)["error"]["code"] == "invalid_request"
    assert "help.txt" in dgit("diff", "--cached", "--name-only")
    dgit("reset", "-q", "HEAD", "--", "help.txt")

    # Criterion 1: Repeat from editable copy following get examples git instructions.
    copy_dir = base / "git-copy-instructions"
    shutil.copytree(shipped, copy_dir)
    project = copy_dir
    card_instructions = ap("get", "examples", "git")["data"]["instructions"]
    for line in card_instructions.splitlines():
        s = line.strip()
        if s.startswith(("git init ", "git config ", "git add ", "git commit ")):
            subprocess.run(shlex.split(s), cwd=project, env=clean_git, check=True)
        elif s.startswith(("ap available", "ap add ", "ap plan", "ap run")):
            ap(*shlex.split(s)[1:])
    assert ap("status")["data"]["state"] == "succeeded"

    # Criterion 2: Defective fix in a copy is rejected by verify and not accepted.
    bad_fix = base / "git-copy-bad-fix"
    shutil.copytree(shipped, bad_fix)
    store_script = bad_fix / "bin/store"
    store_script.write_text(
        store_script.read_text().replace(
            '"if subtotal_cents >= FREE_SHIPPING_CENTS:"',
            '"if subtotal_cents > FREE_SHIPPING_CENTS:"',
        )
    )
    project = bad_fix
    prepare()
    ap("add", "--all")
    bad_run = ap("run", code=3)
    bad_status = bad_run["data"]["status"]
    assert bad_status["state"] != "succeeded"
    assert "J1" not in bad_status["order"]
    j1_bad = [j for j in bad_status["jobs"] if j["jobId"] == "J1"][0]
    assert j1_bad.get("accepted") is None

    # Criterion 2: Seam bug where free shipping (0) is treated as unavailable.
    # Both module tests and deliveries succeed, then milestone audit catches it.
    seam = base / "git-copy-seam"
    shutil.copytree(shipped, seam)
    order_py = seam / "store/order.py"
    order_py.write_text(
        order_py.read_text().replace(
            "shipping = shipping_cost(subtotal_cents) if available else None",
            "shipping = shipping_cost(subtotal_cents) if available else None\n    available = bool(shipping)",
        )
    )
    project = seam
    prepare()
    ap("add", "--all")
    seam_run = ap("run", code=1)
    seam_status = seam_run["data"]["status"]
    assert seam_status["state"] == "attention"
    assert seam_status["gitResult"]["complete"] is False
    assert seam_status["gitResult"]["partial"] is True
    assert set(seam_status["order"]) == {"J1", "J2"}
    assert seam_status["gitResult"]["resultSha"]
    seam_audit = ap("inspect", "M1-1", "--run", seam_run["runId"])["data"]
    assert seam_audit["result"]["status"] == "failed"
    assert "Audit failed" in seam_audit["nodes"]["M1-1/audit"]["state"]["reason"]
    assert seam_status["gitResult"]["baseSha"] in seam_audit["nodes"]["M1-1/audit"]["state"]["reason"]
    assert seam_status["gitResult"]["resultSha"] in seam_audit["nodes"]["M1-1/audit"]["state"]["reason"]


def team():
    global project
    unpack("team")
    shipped = project
    if installed_home:
        return

    def timeline_spans(run_id):
        raw = call(cli, "events", "--run", run_id, "--timeline", "--json").decode()
        records = [json.loads(line)["data"] for line in raw.splitlines() if line.strip()]
        starts, ends = {}, {}
        for rec in records:
            cursor = rec.get("cursor")
            if cursor is None:
                continue
            for act in rec.get("actions", []):
                if act.get("type") == "start":
                    starts[act["nodeId"]] = cursor
            ev = rec.get("event", {})
            if ev.get("type") == "finished":
                node = ev["attemptId"].split(":")[1]
                ends[node] = cursor
        return starts, ends

    # Card instructions must reproduce the exact 3 initial add commands.
    instructions = ap("get", "examples", "team")["data"]["instructions"]
    commands = [
        shlex.split(line)[1:]
        for line in instructions.splitlines()
        if line.strip().startswith("ap add ")
    ]
    assert commands[:3] == [
        ["add", "start.txt", "--workflow", "start"],
        ["add", "login.txt", "cart.txt", "--after", "J1"],
        ["add", "manual.txt", "--workflow", "manual", "--after", "J1"],
    ], commands
    assert "ap resume --run ID" in instructions and "ap events --run ID --timeline" in instructions

    # Criterion 3: Non-interactive batch `ap demo team --json` stops at J1 approval
    # with code 3 and no live driver; duplicate batch start is refused; returning via
    # CLI commands without a live driver completes the 4-job run with J2 first on phone.
    project = base / "team-batch"
    project.mkdir()
    raw = call(cli, "demo", "team", "--json", code=3)
    assert b"\x1b" not in raw
    batch = json.loads(raw)
    assert batch["command"] == "run"
    batch_id = batch["runId"]
    demo_root = Path(batch["data"]["status"]["workspace"])
    assert batch["data"]["status"]["state"] == "attention"
    assert batch["data"]["status"]["live"] is False
    assert batch["data"]["state"]["attempts"] == {"J1/request": 1}

    dup = ap("demo", "team", code=2)
    assert dup["command"] == "demo" and dup["error"]["code"] == "invalid_request"
    assert dup["runId"] == batch_id

    project = demo_root
    q = question(batch_id)
    assert "Mobile Store build 42" in q["inputs"]["subject"]["value"]
    ans = ap("answer", q["requestId"], "--run", batch_id, "--approve")["data"]
    assert ans["accepted"] is True and ans["needsResume"] is True
    done = ap("resume", "--run", batch_id)["data"]
    assert done["status"]["state"] == "succeeded"
    assert [j["source"]["key"] for j in done["plan"]["queue"]["jobs"]] == [
        "start.txt",
        "login.txt",
        "cart.txt",
        "manual.txt",
    ]
    starts, ends = timeline_spans(batch_id)
    assert set(starts) == {"J1/request", "J2/check", "J3/check", "J4/check"}
    assert starts["J2/check"] < ends["J2/check"] <= starts["J3/check"] < ends["J3/check"]
    assert starts["J4/check"] < ends["J2/check"] and starts["J2/check"] < ends["J4/check"]
    for job_id, expected_text in [
        ("J2", "demo-buyer@shop.invalid"),
        ("J3", "count = 2"),
        ("J4", "Build 42 verified"),
    ]:
        report = artifact(job_id, batch_id).decode()
        assert expected_text in report and "Verdict: Passed" in report

    # Criterion 3: In an editable copy, approving start without priority changes runs
    # the 4 queued jobs with J2 first on phone and no urgent check.
    plain_copy = base / "team-plain"
    shutil.copytree(shipped, plain_copy)
    project = plain_copy
    for args in commands[:3]:
        ap(*args)
    manual_plan = ap("plan")["data"]
    gallery_plan = batch["data"]["plan"]
    manual_plan["workspace"] = gallery_plan["workspace"]
    assert manual_plan == gallery_plan
    plain_run = ap("run", code=3)["runId"]
    plain_done = approve(plain_run, question(plain_run))
    assert plain_done["status"]["state"] == "succeeded"
    assert [j["source"]["key"] for j in plain_done["plan"]["queue"]["jobs"]] == [
        "start.txt",
        "login.txt",
        "cart.txt",
        "manual.txt",
    ]
    p_starts, p_ends = timeline_spans(plain_run)
    assert "J5/check" not in p_starts
    assert p_starts["J2/check"] < p_ends["J2/check"] <= p_starts["J3/check"]

    # Req 5: Adding urgent.txt without moving it preserves real priority order (J2 -> J3 -> J5).
    unmoved_copy = base / "team-unmoved"
    shutil.copytree(shipped, unmoved_copy)
    project = unmoved_copy
    for args in commands[:3]:
        ap(*args)
    ap("add", "urgent.txt", "--after", "J1")
    unmoved_run = ap("run", code=3)["runId"]
    unmoved_done = approve(unmoved_run, question(unmoved_run))
    assert unmoved_done["status"]["state"] == "succeeded"
    u_starts, u_ends = timeline_spans(unmoved_run)
    assert (
        u_starts["J2/check"]
        < u_ends["J2/check"]
        <= u_starts["J3/check"]
        < u_ends["J3/check"]
        <= u_starts["J5/check"]
        < u_ends["J5/check"]
    ), (u_starts, u_ends)
    urgent_report = artifact("J5", unmoved_run).decode()
    assert "2 payment taps for order-42 created 1 order" in urgent_report

    # Criterion 3 / Req 5: Rejecting J1 start approval holds all dependent jobs.
    reject_copy = base / "team-reject"
    shutil.copytree(shipped, reject_copy)
    project = reject_copy
    for args in commands[:3]:
        ap(*args)
    rej_run = ap("run", code=3)["runId"]
    q1 = question(rej_run)
    ap("answer", q1["requestId"], "--run", rej_run, "--reject")
    status_after_reject = ap("status", "--run", rej_run)["data"]
    assert status_after_reject["state"] == "attention"
    assert status_after_reject["counts"]["attempts"] == 1
    assert not status_after_reject["artifacts"]
    for job_id in ("J2", "J3", "J4"):
        assert not ap("inspect", job_id, "--run", rej_run)["data"]["nodes"][f"{job_id}/check"]["attemptIds"]
    ap("resume", "--run", rej_run, code=3)
    q2 = question(rej_run)
    assert q2["requestId"] != q1["requestId"]
    assert ap("status", "--run", rej_run)["data"]["counts"]["attempts"] == 1
    ap("cancel", "--run", rej_run)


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


def gallery_delivery():
    """Verify all ten gallery demos from the installed binary without the source repo."""
    expected_order = [
        "feature",
        "agents",
        "issues",
        "team",
        "competitors",
        "newsroom",
        "invoices",
        "recovery",
        "git",
        "conflict",
    ]
    expected_codes = {
        "feature": 0,
        "agents": 3,
        "issues": 0,
        "team": 3,
        "competitors": 0,
        "newsroom": 3,
        "invoices": 0,
        "recovery": 1,
        "git": 0,
        "conflict": 0,
    }
    git_demos = {"git", "conflict"}
    model_clients = ("claude", "codex", "agy", "opencode2")

    delivery_root = base / "delivery"
    unrelated_cwd = delivery_root / "unrelated-cwd"
    unrelated_cwd.mkdir(parents=True)
    probe_home = delivery_root / "probe-home"
    probe_home.mkdir()
    probe_env = {
        "HOME": str(probe_home),
        "TMPDIR": str(probe_home),
        "PATH": "",
    }
    demo_help_json = json.loads(
        subprocess.check_output([cli, "get", "demo", "--json"], cwd=unrelated_cwd, env=probe_env, timeout=60)
    )["data"]
    assert set(demo_help_json["demos"]) == set(expected_order), demo_help_json["demos"].keys()
    assert ", ".join(expected_order) in demo_help_json["help"], demo_help_json["help"]
    help_text = subprocess.check_output(
        [cli, "demo", "feature", "--help"], cwd=unrelated_cwd, env=probe_env, text=True, timeout=60
    ).strip()
    assert help_text == demo_help_json["help"]
    assert not (probe_home / ".local").exists()

    all_examples = json.loads(
        subprocess.check_output([cli, "get", "examples", "--json"], cwd=unrelated_cwd, env=probe_env, timeout=60)
    )["data"]
    assert [name for name in all_examples if name in expected_codes] == expected_order

    git_bin = shutil.which("git")
    assert git_bin, "git is required for git and conflict demos"

    def tree_snapshot(root_dir):
        snap = {}
        for path in sorted(root_dir.rglob("*")):
            rel = path.relative_to(root_dir).as_posix()
            if rel == ".git" or rel.startswith(".git/") or "__pycache__" in path.parts:
                continue
            st = path.lstat()
            assert not stat.S_ISLNK(st.st_mode), path
            if stat.S_ISREG(st.st_mode):
                snap[rel] = (stat.S_IMODE(st.st_mode), path.read_bytes())
        return snap

    def normalize_plan(plan, sha_map=None):
        copy = json.loads(json.dumps(plan))
        copy["workspace"] = "<workspace>"
        target = copy.get("queue", {}).get("target")
        if isinstance(target, dict):
            assert target["branch"] == "refs/heads/main"
            target["repository"] = "<repository>"
            target["repositoryId"] = "<repositoryId>"
        if sha_map:
            text = json.dumps(copy, sort_keys=True)
            for old, new in sha_map.items():
                text = text.replace(old, new)
            copy = json.loads(text)
        return copy

    def verify_one(name):
        card = json.loads(
            subprocess.check_output(
                [cli, "get", "examples", name, "--json"], cwd=unrelated_cwd, env=probe_env, timeout=60
            )
        )["data"]
        # Catch any file present in examples/<name> that was omitted from catalog registration.
        repo_dir = repo / card["directory"]
        repo_files = tree_snapshot(repo_dir)
        assert set(card["files"]) == set(repo_files), (name, set(card["files"]) ^ set(repo_files))

        demo_box = delivery_root / name
        copy_dir = demo_box / "copy"
        copy_dir.mkdir(parents=True)
        for rel, body in card["files"].items():
            dst = copy_dir / rel
            dst.parent.mkdir(parents=True, exist_ok=True)
            dst.write_bytes(body.encode())
            dst.chmod(0o644)
        for line in card["instructions"].splitlines():
            if line.strip().startswith("chmod +x "):
                for key in shlex.split(line)[2:]:
                    (copy_dir / key).chmod(0o755)
        copy_snap = tree_snapshot(copy_dir)
        assert copy_snap == repo_files, name

        tool_bin = demo_box / "tools"
        tool_bin.mkdir()
        (tool_bin / "python3").symlink_to(sys.executable)
        (tool_bin / "ap").symlink_to(cli)
        if name in git_demos:
            (tool_bin / "git").symlink_to(git_bin)
        else:
            assert shutil.which("git", path=str(tool_bin)) is None
        for client in model_clients:
            assert shutil.which(client, path=str(tool_bin)) is None

        copy_home = demo_box / "copy-home"
        copy_home.mkdir()
        copy_env = {
            "HOME": str(copy_home),
            "TMPDIR": str(copy_home),
            "PATH": str(tool_bin),
            "GIT_CONFIG_GLOBAL": "/dev/null",
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_ALLOW_PROTOCOL": "",
        }
        # Follow the card's own commands in the standalone copy to obtain its initial plan.
        plan_cmd = None
        for raw_line in card["instructions"].splitlines():
            line = raw_line.strip()
            if not line.startswith(("git ", "ap ", "./bin/demo-env ap ")):
                continue
            tokens = shlex.split(line)
            if tokens[:2] in (["git", "init"], ["git", "config"], ["git", "add"], ["git", "commit"]):
                subprocess.run(tokens, cwd=copy_dir, env=copy_env, check=True, capture_output=True, timeout=60)
            elif tokens[:2] == ["ap", "add"] or tokens[:3] == ["./bin/demo-env", "ap", "add"]:
                if "--dry-run" not in tokens and "urgent.txt" not in tokens:
                    subprocess.run([*tokens, "--json"], cwd=copy_dir, env=copy_env, check=True, capture_output=True, timeout=60)
            elif (tokens[:2] == ["ap", "plan"] or tokens[:3] == ["./bin/demo-env", "ap", "plan"]) and "--graph" not in tokens:
                if plan_cmd is None:
                    plan_cmd = tokens
        assert plan_cmd is not None, (name, card["instructions"])
        copy_plan = json.loads(
            subprocess.check_output([*plan_cmd, "--json"], cwd=copy_dir, env=copy_env, timeout=60)
        )["data"]

        # Launch the demo from an unrelated directory via the installed binary with the same restricted PATH.
        demo_home = demo_box / "demo-home"
        demo_home.mkdir()
        demo_env = dict(copy_env, HOME=str(demo_home), TMPDIR=str(demo_home))
        proc = subprocess.run(
            [cli, "demo", name, "--json"],
            cwd=unrelated_cwd,
            env=demo_env,
            capture_output=True,
            timeout=120,
        )
        assert proc.returncode == expected_codes[name], (
            name, proc.returncode, proc.stdout[-1200:], proc.stderr[-600:]
        )
        assert b"\x1b" not in proc.stdout
        launched = json.loads(proc.stdout)
        assert launched["command"] == "run", (name, launched)
        demo_ws = Path(launched["data"]["status"]["workspace"])
        assert tree_snapshot(demo_ws) == copy_snap, name

        sha_map = None
        if name in git_demos:
            copy_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=copy_dir, env=copy_env, text=True).strip()
            demo_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=demo_ws, env=demo_env, text=True).strip()
            sha_map = {demo_sha: copy_sha}

        if name == "competitors":
            # Direct dynamic foreach expands members during run; compare initial plans directly.
            demo_initial = json.loads(
                subprocess.check_output([*plan_cmd, "--json"], cwd=demo_ws, env=demo_env, timeout=60)
            )["data"]
            assert normalize_plan(demo_initial) == normalize_plan(copy_plan), name
        else:
            assert normalize_plan(launched["data"]["plan"], sha_map) == normalize_plan(copy_plan), name

    with ThreadPoolExecutor(max_workers=4) as pool:
        list(pool.map(verify_one, expected_order))


with tempfile.TemporaryDirectory() as tmp:
    base = Path(tmp).resolve()
    archive = tarfile.open(sys.argv[2]) if len(sys.argv) > 2 else None
    files = set()
    unpack("empty")
    for name in ap("get", "examples")["data"]:
        if name not in {"feature", "issues", "developer", "research", "drawings", "generate", "competitors", "newsroom", "invoices", "recovery", "git", "agents", "team", "conflict", "analyze", "packages"}:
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
    git_demo()
    agents()
    team()
    conflict_demo()
    research()
    drawings()
    developer()
    packages_example()
    gallery_delivery()
    if installed_home:
        unpack("generate")
        unpack("analyze")
        assert not list(base.glob("home-*/.local"))
        print("Installed routes OK (Git result, accept-criteria, approved report, SVG and PDF artifacts, all 10 gallery demos)")
    else:
        compare()
        analyze()
    if archive:
        shipped = sorted(m.name for m in archive if not m.isdir() and m.name.startswith("examples/"))
        assert shipped == sorted(name for name in files if name.startswith("examples/")), shipped
    print("Examples OK")
