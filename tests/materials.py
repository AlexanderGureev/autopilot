"""Private run material cleanup and environment boundaries."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

cli = Path(sys.argv[1]).resolve()


def ap(*args, code=0):
    proc = subprocess.run([cli, *args, "--json"], cwd=project, env=env, capture_output=True, timeout=120)
    assert proc.returncode == code, (args, proc.returncode, proc.stdout[:800], proc.stderr[-400:])
    return json.loads(proc.stdout)


def private_materials():
    """A program may do anything in its own directories. The run must stay removable."""
    global project
    project = base / "private"
    (project / "workflows").mkdir(parents=True)
    inbox = project / "inbox"
    inbox.mkdir()
    outside = home / "outside"
    outside.write_text("preserve")
    program = project / "process"
    program.write_text(f"""#!/bin/sh
set -eu
cat >/dev/null
chmod -R u+rwx .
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
    private_materials()
    print("Private materials OK")
