"""Merge-conflict resolver role for the notification channels Git demo."""
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import time

ALLOWED_ORDER = ("email", "sms", "push")
CONFLICT_FILE = "channels.json"


def check_regular_file(path, label):
    try:
        st = os.lstat(path)
    except FileNotFoundError:
        raise ValueError(f"{label} is missing") from None
    except OSError as error:
        raise ValueError(f"{label} is unavailable: {error}") from None
    if not stat.S_ISREG(st.st_mode):
        raise ValueError(f"{label} must be a regular file, not a symlink")


def read_regular_utf8(path, label):
    check_regular_file(path, label)
    try:
        return path.read_bytes().decode("utf-8")
    except UnicodeDecodeError:
        raise ValueError(f"{label} is not valid UTF-8") from None
    except OSError as error:
        raise ValueError(f"cannot read {label}: {error}") from None


def git_read(workspace, *args):
    env = {k: v for k, v in os.environ.items() if k in {"PATH", "TMPDIR"}}
    env.update(
        LC_ALL="C",
        GIT_CONFIG_GLOBAL="/dev/null",
        GIT_CONFIG_NOSYSTEM="1",
        GIT_OPTIONAL_LOCKS="0",
        GIT_NO_REPLACE_OBJECTS="1",
        GIT_ALLOW_PROTOCOL="",
        GIT_TERMINAL_PROMPT="0",
    )
    proc = subprocess.run(
        ["git", *args],
        cwd=workspace,
        env=env,
        capture_output=True,
    )
    if proc.returncode != 0:
        detail = proc.stderr.decode("utf-8", errors="replace").strip() or f"exit {proc.returncode}"
        raise ValueError(f"git {' '.join(args)} failed: {detail}")
    try:
        return proc.stdout.decode("utf-8")
    except UnicodeDecodeError:
        raise ValueError(f"git {' '.join(args)} returned non-UTF-8 content") from None


def parse_channels(label, raw):
    lines = raw.splitlines()
    if len(lines) != 1:
        raise ValueError(f"{label} must be a single line, got {len(lines)} lines")
    try:
        data = json.loads(lines[0])
    except json.JSONDecodeError as error:
        raise ValueError(f"{label} is not valid JSON: {error}") from None
    if not isinstance(data, list) or not all(isinstance(item, str) for item in data):
        raise ValueError(f"{label} must be a JSON list of strings")
    if len(data) != len(set(data)):
        raise ValueError(f"{label} contains duplicate channels: {data!r}")
    unknown = [item for item in data if item not in ALLOWED_ORDER]
    if unknown:
        raise ValueError(f"{label} contains unknown channels: {', '.join(unknown)}")
    if "email" not in data:
        raise ValueError(f"{label} is missing the initial 'email' channel")
    return lines[0], data


def check_worktree_conflict(text, target_line, source_line):
    lines = text.splitlines()
    has_marker = any(
        line.startswith(("<<<<<<<", "=======", ">>>>>>>")) for line in lines
    )
    if not has_marker:
        parse_channels("worktree channels.json", text)
        return

    if (
        len(lines) != 5
        or not lines[0].startswith("<<<<<<<")
        or lines[2] != "======="
        or not lines[4].startswith(">>>>>>>")
    ):
        raise ValueError("worktree channels.json has unexpected conflict structure")
    sides = {lines[1], lines[3]}
    expected = {target_line, source_line}
    if sides != expected:
        raise ValueError(
            f"worktree channels.json sides {sorted(sides)!r} do not match "
            f"committed versions {sorted(expected)!r}"
        )


def run(packet, resume_session, protocol):
    request = packet["request"]
    work = packet.get("work")
    if not isinstance(work, dict) or not work.get("target") or not work.get("source"):
        sys.exit("Expected Git resolution context with target and source commits")

    target = work["target"]
    source = work["source"]
    diagnostic = work.get("diagnostic", "")
    workspace = Path(request["workspace"])
    sid = resume_session or f"demo-conflict-{request['runId']}-{request['jobId']}"

    session = protocol.Session(sid)
    session.init()
    session.text(
        f"Local Claude simulator (offline): conflict in {CONFLICT_FILE} between "
        f"{target[:8]} and {source[:8]}. Reading the conflicted file and both committed versions."
    )
    time.sleep(0.5)

    channels_path = workspace / CONFLICT_FILE
    try:
        worktree_text = read_regular_utf8(channels_path, CONFLICT_FILE)
    except ValueError as error:
        session.failed(f"Refused to resolve {CONFLICT_FILE}: {error}.")
        return
    session.tool("call-read-conflict", "Read", {"file_path": CONFLICT_FILE}, worktree_text)

    try:
        unmerged = [
            path
            for path in git_read(workspace, "diff", "--name-only", "--diff-filter=U").splitlines()
            if path
        ]
        if unmerged and unmerged != [CONFLICT_FILE]:
            raise ValueError(
                f"unexpected conflicted files {unmerged!r}; only {CONFLICT_FILE} is supported"
            )
        if not unmerged and CONFLICT_FILE not in diagnostic:
            raise ValueError(f"diagnostic does not reference {CONFLICT_FILE}")

        base = git_read(workspace, "merge-base", target, source).strip()
        for rev_label, rev in (("base", base), ("target", target), ("source", source)):
            mode = git_read(workspace, "ls-tree", rev, "--", CONFLICT_FILE).split(" ", 1)[0]
            if mode not in ("100644", "100755"):
                raise ValueError(
                    f"{rev_label} {rev[:8]}:{CONFLICT_FILE} must be a regular file, got mode {mode!r}"
                )
        base_raw = git_read(workspace, "show", f"{base}:{CONFLICT_FILE}")
        target_raw = git_read(workspace, "show", f"{target}:{CONFLICT_FILE}")
        source_raw = git_read(workspace, "show", f"{source}:{CONFLICT_FILE}")
    except ValueError as error:
        session.failed(f"Refused to resolve {CONFLICT_FILE}: {error}.")
        return

    versions_report = (
        f"base   {base[:8]}: {base_raw.strip()}\n"
        f"target {target[:8]}: {target_raw.strip()}\n"
        f"source {source[:8]}: {source_raw.strip()}\n"
    )
    session.tool(
        "call-read-versions",
        "Read",
        {"file_path": f"{CONFLICT_FILE} (base, target, source)"},
        versions_report,
    )
    time.sleep(0.5)

    try:
        _, base_channels = parse_channels(f"base {base[:8]}", base_raw)
        if base_channels != ["email"]:
            raise ValueError(f"expected base {CONFLICT_FILE} to be ['email'], got {base_channels!r}")
        target_line, target_channels = parse_channels(f"target {target[:8]}", target_raw)
        source_line, source_channels = parse_channels(f"source {source[:8]}", source_raw)
        check_worktree_conflict(worktree_text, target_line, source_line)
    except ValueError as error:
        session.failed(f"Refused to resolve {CONFLICT_FILE}: {error}.")
        return

    combined_set = set(base_channels) | set(target_channels) | set(source_channels)
    merged = [channel for channel in ALLOWED_ORDER if channel in combined_set]
    merged_line = json.dumps(merged, separators=(",", ":"))
    merged_text = merged_line + "\n"

    try:
        check_regular_file(channels_path, CONFLICT_FILE)
        channels_path.write_text(merged_text, encoding="utf-8")
    except (ValueError, OSError) as error:
        session.failed(f"Refused to write {CONFLICT_FILE}: {error}.")
        return
    session.tool("call-write-channels", "Write", {"file_path": CONFLICT_FILE}, merged_text)
    time.sleep(0.5)

    session.completed(
        f"Resolved conflict in {CONFLICT_FILE}: combined {target[:8]} ({target_line}) "
        f"and {source[:8]} ({source_line}) into {merged_line}."
    )
