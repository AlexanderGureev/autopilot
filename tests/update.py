"""Native installer/update checks. All downloads come from a private curl."""
from pathlib import Path
import hashlib
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tarfile
import tempfile
import time


REPO = "AlexanderGureev/autopilot"
RELEASES = f"https://github.com/{REPO}/releases"
CHANNELS = {"stable": f"{RELEASES}/latest/download/install.sh",
            "nightly": "https://alexandergureev.github.io/autopilot/nightly.sh"}
ROOT = Path(__file__).resolve().parents[1]


def wait(condition):
    deadline = time.monotonic() + 60
    while not condition():
        assert time.monotonic() < deadline, "fixture did not reach barrier"
        time.sleep(0.01)


def check(process, code=0, data=None):
    out, err = process.communicate(data, timeout=120)
    assert process.returncode in (code if isinstance(code, tuple) else (code,)), (process.args, process.returncode, err, out[:800])
    doc = json.loads(out)
    assert doc["version"] == 2
    return doc, err


class Releases:
    def __init__(self, root, platform):
        self.root = root
        self.archive = f"autopilot-{platform}.tar.gz"
        self.home = root / "home"
        self.home.mkdir()
        self.ap = self.home / ".local/bin/ap"
        self.cli = self.ap.with_name("autopilot")
        self.versions = self.home / ".local/share/autopilot/versions"
        self.state = self.home / ".local/state/autopilot"
        self.database = self.state / "runs.sqlite3"
        self.env = dict(HOME=str(self.home), PATH=f"{root}:{self.ap.parent}:/usr/bin:/bin",
                        TMPDIR=str(root), TEST_SECRET="private", HTTPS_PROXY="http://proxy invalid", GIT_CONFIG_NOSYSTEM="1",
                        GIT_ALLOW_PROTOCOL="file")

        curl = root / "curl"
        curl.write_text(f"""#!/bin/sh
set -eu
cd "$(dirname "$0")"
test "$#" = 14
test -z "${{HOME-}}${{TEST_SECRET-}}${{XDG_STATE_HOME-}}${{XDG_DATA_HOME-}}"
test "$HTTPS_PROXY" = 'http://proxy invalid'
test "$1 $2 $3 $4 $5 $6 $7 $8 $9" = "-qfsSL --proto =https --proto-redir =https --connect-timeout 10 --max-time 120"
if [ -e redirect ]; then echo https://example.org/asset; else printf '%s' "${{14}}"; fi
case "${{14}}" in
    {CHANNELS["stable"]}) source=stable ;;
    {CHANNELS["nightly"]}) source=nightly ;;
    {RELEASES}/download/v*/{self.archive}) source=${{14%/*}}; source=${{source##*/}}/{self.archive} ;;
    *) exit 22 ;;
esac
case "$source" in
    stable|nightly)
        test -z "${{TEST_SECRET-}}${{HOME-}}"
        if [ -e delay ]; then
            mv delay delayed
            cat "$source" > "${{11}}"
            touch captured
            while [ ! -e release ]; do sleep 0.01; done
            exit 0
        fi
        ;;
esac
cat "$source" > "${{11}}"
if [ -e timeout ]; then exit 28; fi
if [ -e interrupt ]; then exit 18; fi
""")
        curl.chmod(0o755)

    def publish(self, binary, version=None, storage=8, status_body=None, status_exit=0):
        if not version:
            version = subprocess.check_output([binary, "--version"], env=self.env).decode().split()[1]
        folder = self.root / f"v{version}"
        folder.mkdir(exist_ok=True)
        if not binary:
            binary = folder / "autopilot"
            if status_body is None:
                status_body = json.dumps(dict(version=2, command="get", data=dict(storageVersion=storage)))
            payload = folder / "status-reply"
            payload.write_text(status_body)
            binary.write_text(f"""#!/bin/sh
case "$*" in
  --version) echo 'autopilot {version}' ;;
  "get status --json") cat '{payload}'; exit {status_exit} ;;
  *) exit 88 ;;
esac
""")
            binary.chmod(0o755)

        archive = folder / self.archive
        with tarfile.open(archive, "w:gz", compresslevel=1) as tar:
            tar.add(binary, arcname="autopilot")
        checksum = hashlib.sha256(archive.read_bytes()).hexdigest()
        script = (ROOT / "tools/install.sh.in").read_text().replace("@REPOSITORY@", REPO)
        script = script.replace("@TAG@", f"v{version}").replace("@SHA256SUMS@", f"{checksum}  {self.archive}")
        (folder / "install.sh").write_text(script)
        self.channel(version)
        return version

    def channel(self, version):
        source = self.root / f"v{version}/install.sh"
        name = "nightly" if "-nightly." in version else "stable"
        shutil.copy(source, self.root / name)
        return name

    def install(self, version):
        script = (self.root / f"v{version}/install.sh").read_bytes()
        subprocess.run(["/bin/sh"], input=script, env=self.env, cwd=self.root, check=True, stdout=subprocess.PIPE)
        assert self.version() == version

    def version(self):
        output = subprocess.check_output([self.ap, "--version"], env=self.env, cwd=self.root)
        assert output.startswith(b"autopilot ") and output.count(b"\n") == 1
        return output.decode().split()[1]

    def update(self, *args, cli=None, env=None):
        return subprocess.Popen([cli or self.ap, "update", *args, "--json"], cwd=self.root,
                                env=env or self.env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)

    def updated(self, process, previous, version, changed):
        doc, err = check(process)
        assert doc == dict(version=2, command="update",
                           data=dict(channel="nightly" if "-nightly." in version else "stable",
                                     previousVersion=previous, version=version, changed=changed)), doc
        assert self.version() == version
        return err


def native(root, binary, platform):
    site = Releases(root, platform)

    # The first install also runs probes outside the caller's directory,
    # keeping downloads and --version isolated while passing HOME and XDG to internal-install.
    probe = root / "probe"
    probe.write_text("""#!/bin/sh
set -eu
test -z "${TEST_SECRET-}"
test -f ./autopilot
if [ "${1-}" = --version ]; then
    test -z "${HOME-}${XDG_STATE_HOME-}${XDG_DATA_HOME-}"
    echo 'autopilot 1.2.3'
else
    test "${1-}" = internal-install && test "${2-}" = v1.2.3
    printf '%s|%s|%s\n' "${HOME-}" "${XDG_STATE_HOME-}" "${XDG_DATA_HOME-}" > "$HOME/probed"
    exit 81
fi
""")
    probe.chmod(0o755)
    site.publish(probe, "1.2.3")
    probe_state = str(root / "probe-xdg-state")
    probe_data = str(root / "probe-xdg-data")
    for executor in [True, False]:
        env = dict(site.env, XDG_STATE_HOME=probe_state, XDG_DATA_HOME=probe_data)
        if executor:
            env["AUTOPILOT_ROLE"] = "executor"
        result = subprocess.run(["/bin/sh"], input=(root / "stable").read_bytes(),
                                env=env, cwd=root, stderr=subprocess.PIPE)
        assert result.returncode == (1 if executor else 81), result
        assert (site.home / "probed").exists() != executor and not site.cli.exists()
    assert (site.home / "probed").read_text().strip() == f"{site.home}|{probe_state}|{probe_data}"
    (site.home / "probed").unlink()

    origin = site.publish(binary)

    # The list of builds is known before anything is downloaded.
    uname = root / "uname"
    uname.write_text("#!/bin/sh\ncase $1 in -s) echo Darwin ;; *) echo x86_64 ;; esac\n")
    uname.chmod(0o755)
    (root / "timeout").touch()
    result = subprocess.run(["/bin/sh"], input=(root / f"v{origin}/install.sh").read_bytes(),
                            env=site.env, cwd=root, capture_output=True)
    if platform != "macos-x86_64":
        assert result.returncode == 1 and b"has no build for Darwin-x86_64" in result.stderr, result
    uname.unlink()
    (root / "timeout").unlink()

    # Incompatible local databases, damaged SQLite headers with user_version=8,
    # and leftover run materials without a database must stop install, update
    # and addressed reads without modifying files, journals or links.
    def make_db(path, user_version, corrupt_signature=False):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.unlink(missing_ok=True)
        with sqlite3.connect(path) as db:
            db.execute("CREATE TABLE t(x INTEGER)")
            db.execute(f"PRAGMA user_version={user_version}")
        if corrupt_signature:
            raw = bytearray(path.read_bytes())
            raw[0:4] = b"BAD!"
            assert int.from_bytes(raw[60:64], "big") == user_version
            path.write_bytes(bytes(raw))

    def snapshot_dir(base):
        if not base.exists():
            return None
        out = {}
        for item in sorted(base.rglob("*")):
            rel = str(item.relative_to(base))
            if item.is_symlink():
                out[rel] = ("link", os.readlink(item))
            elif item.is_file():
                out[rel] = ("file", item.read_bytes())
            else:
                out[rel] = ("dir",)
        return out

    def check_help_and_version(cli_path, env):
        ver = subprocess.check_output([cli_path, "--version"], env=env, cwd=root)
        assert ver == f"autopilot {origin}\n".encode(), ver
        st, _ = check(subprocess.Popen([cli_path, "get", "status", "--json"], env=env, cwd=root,
                                       stdout=subprocess.PIPE, stderr=subprocess.PIPE))
        assert st["data"]["storageVersion"] == 8, st
        assert b"update" in subprocess.check_output([cli_path, "get", "update"], env=env, cwd=root)

    installer = (root / f"v{origin}/install.sh").read_bytes()
    bad_cases = [
        ("format6", lambda d: make_db(d / "runs.sqlite3", 6), ["6", "8"]),
        ("format7", lambda d: make_db(d / "runs.sqlite3", 7), ["7", "8"]),
        ("format9", lambda d: make_db(d / "runs.sqlite3", 9), ["9", "8"]),
        ("bad-sig", lambda d: make_db(d / "runs.sqlite3", 8, corrupt_signature=True), ["damaged SQLite header", "8"]),
        ("leftover", lambda d: (d / "123-456").mkdir(parents=True), ["runs.sqlite3 is missing"]),
        ("state-file", lambda d: (d.parent.mkdir(parents=True, exist_ok=True), d.write_bytes(b"not a dir")), ["expected a directory", "docs/guide.md"]),
    ]
    for label, setup_state, expected_tokens in bad_cases:
        box = root / f"bad-{label}"
        box_home = box / "home"
        box_state = box_home / ".local/state/autopilot"
        box_home.mkdir(parents=True)
        setup_state(box_state)
        journal = box_state / "runs.sqlite3-journal"
        if label not in ("leftover", "state-file"):
            journal.write_bytes(b"foreign-journal-bytes")
        before = snapshot_dir(box_home)
        box_env = dict(site.env, HOME=str(box_home), PATH=f"{root}:{box_home}/.local/bin:/usr/bin:/bin")

        res = subprocess.run(["/bin/sh"], input=installer, env=box_env, cwd=root, capture_output=True)
        assert res.returncode == 1, (label, res)
        err_text = res.stderr.decode()
        assert all(tok in err_text for tok in expected_tokens), (label, err_text)
        assert str(box_state) in err_text
        if label == "bad-sig":
            assert "incompatible SQLite format 8" not in err_text
        assert snapshot_dir(box_home) == before

        read_err, _ = check(subprocess.Popen([binary, "status", "--run", "123-456", "--json"],
                                             env=box_env, cwd=root, stdout=subprocess.PIPE, stderr=subprocess.PIPE), 1)
        assert read_err["error"]["code"] == "storage", (label, read_err)
        assert all(tok in read_err["error"]["message"] for tok in expected_tokens), (label, read_err)
        assert snapshot_dir(box_home) == before
        check_help_and_version(binary, box_env)

    # An earlier database present only in XDG_STATE_HOME must block installation too.
    xdg_old = root / "xdg-old"
    xdg_old_home = xdg_old / "home"
    xdg_old_state = xdg_old / "state"
    xdg_old_home.mkdir(parents=True)
    make_db(xdg_old_state / "autopilot/runs.sqlite3", 7)
    (xdg_old_state / "autopilot/runs.sqlite3-journal").write_bytes(b"xdg-journal")
    before_xdg = snapshot_dir(xdg_old)
    xdg_old_env = dict(site.env, HOME=str(xdg_old_home), XDG_STATE_HOME=str(xdg_old_state),
                       PATH=f"{root}:{xdg_old_home}/.local/bin:/usr/bin:/bin")
    res = subprocess.run(["/bin/sh"], input=installer, env=xdg_old_env, cwd=root, capture_output=True)
    assert res.returncode == 1 and "7" in res.stderr.decode() and "8" in res.stderr.decode(), res
    assert snapshot_dir(xdg_old) == before_xdg
    # Also with a legacy regular file in ~/.local/bin/autopilot.
    legacy_cli = xdg_old_home / ".local/bin/autopilot"
    legacy_cli.parent.mkdir(parents=True)
    legacy_cli.write_bytes(b"old CLI")
    res = subprocess.run(["/bin/sh"], input=installer, env=xdg_old_env, cwd=root, capture_output=True)
    assert res.returncode == 1 and b"autopilot get status" in res.stderr, res
    assert legacy_cli.read_bytes() == b"old CLI"
    assert (xdg_old_state / "autopilot/runs.sqlite3-journal").read_bytes() == b"xdg-journal"

    # Clean install with both XDG_STATE_HOME and XDG_DATA_HOME (through symlinks on
    # the standard dirs), update BEFORE the first run, and CLI path agreement.
    xdg_box = root / "xdg-clean"
    xdg_home = xdg_box / "home"
    real_state = xdg_box / "real-state"
    real_data = xdg_box / "real-data"
    for d in (xdg_home, real_state, real_data):
        d.mkdir(parents=True)
    link_state = xdg_box / "link-state"
    link_data = xdg_box / "link-data"
    link_state.symlink_to(real_state)
    link_data.symlink_to(real_data)
    xdg_env = dict(site.env, HOME=str(xdg_home), XDG_STATE_HOME=str(link_state), XDG_DATA_HOME=str(link_data),
                   PATH=f"{root}:{xdg_home}/.local/bin:/usr/bin:/bin")
    subprocess.run(["/bin/sh"], input=installer, env=xdg_env, cwd=root, check=True, stdout=subprocess.PIPE)
    xdg_ap = xdg_home / ".local/bin/ap"
    xdg_cli = xdg_home / ".local/bin/autopilot"
    assert xdg_cli.resolve().parent.parent == real_data / "autopilot/versions"
    assert (real_data / "autopilot/kit").is_file()
    assert not (xdg_home / ".local/share/autopilot").exists()
    assert not (xdg_home / ".local/state/autopilot").exists()
    assert not (real_state / "autopilot").exists()
    # Advance the stable patch or the nightly run number within the same channel.
    prefix, number = origin.rsplit(".", 1)
    pre_next = f"{prefix}.{int(number) + 1}"
    site.publish(None, pre_next, storage=8)
    upd, _ = check(subprocess.Popen([xdg_ap, "update", "--json"], env=xdg_env, cwd=root,
                                    stdout=subprocess.PIPE, stderr=subprocess.PIPE))
    assert upd["data"] == dict(channel="nightly" if "-nightly." in pre_next else "stable",
                               previousVersion=origin, version=pre_next, changed=True), upd
    assert not (real_state / "autopilot").exists()
    assert len(list((real_data / "autopilot/versions").iterdir())) == 1
    # Reinstall origin in the XDG kit and verify CLI writes to the exact same XDG state path.
    xdg_cli.unlink()
    subprocess.run(["/bin/sh"], input=installer, env=xdg_env, cwd=root, check=True, stdout=subprocess.PIPE)
    shutil.copytree(ROOT / "examples/checks", xdg_box / "checks")
    run_doc, _ = check(subprocess.Popen([xdg_ap, "run", "--workflow", "checks", "--json"],
                                        env=xdg_env, cwd=xdg_box / "checks",
                                        stdout=subprocess.PIPE, stderr=subprocess.PIPE))
    assert (real_state / "autopilot/runs.sqlite3").is_file()
    assert (real_state / "autopilot" / run_doc["runId"]).is_dir()
    assert not (xdg_home / ".local/state/autopilot").exists()
    assert not (xdg_home / ".local/share/autopilot").exists()
    site.channel(origin)

    # Only a real installation can replace the one executable still able
    # to open a legacy database. Preserve both until the user archives it.
    site.cli.parent.mkdir(parents=True)
    site.cli.write_bytes(b"old CLI")
    site.state.mkdir(parents=True)
    site.database.write_bytes(b"saved state")
    result = subprocess.run(["/bin/sh"], input=installer, env=site.env, cwd=root, capture_output=True)
    assert result.returncode == 1 and b"autopilot get status" in result.stderr, result
    assert site.cli.read_bytes() == b"old CLI" and site.database.read_bytes() == b"saved state"
    assert not site.versions.exists()
    site.state.rename(root / "archive")

    # A regular file is not proof that a previous install belongs to us.
    result = subprocess.run(["/bin/sh"], input=installer, env=site.env, cwd=root, capture_output=True)
    assert result.returncode == 1 and str(site.cli).encode() in result.stderr, result
    assert not site.cli.is_symlink() and site.cli.read_bytes() == b"old CLI"
    assert not site.versions.exists()
    site.cli.rename(root / "archive/old-cli")

    site.install(origin)
    held = site.cli.resolve()
    channel = site.channel(origin)
    site.updated(site.update(), origin, origin, False)
    assert site.cli.resolve() == held
    assert b"Autopilot" in subprocess.check_output([site.cli, "update"], env=site.env)

    # Real SQLite bytes and symlinks expose writes on a refused update.
    shutil.copytree(ROOT / "examples/checks", root / "checks")
    subprocess.run([site.ap, "run", "--workflow", "checks", "--json"], check=True,
                   cwd=root / "checks", env=site.env, capture_output=True)
    saved = site.database.read_bytes()
    builds = set(site.versions.iterdir())
    site.publish(None, origin)
    conflict, _ = check(site.update(), 1)
    assert "SHA-256" in conflict["error"]["message"] and site.cli.resolve() == held
    assert set(site.versions.iterdir()) == builds
    site.publish(binary)

    alias = root / "alias"
    alias.symlink_to(site.cli)
    for p in [site.update("unknown"), site.update(cli=alias), site.update(cli=binary),
              site.update(env=dict(site.env, AUTOPILOT_ROLE="executor"))]:
        doc, _ = check(p, 2)
        assert doc["error"]["code"] == "invalid_request" and "runId" not in doc
    for failure in ["timeout", "interrupt", "redirect"]:
        (root / failure).touch()
        doc, _ = check(site.update(), 1)
        assert doc["error"]["code"] == "update"
        (root / failure).unlink()
        assert site.cli.resolve() == held

    # Verify update and addressed reads refuse all 5 incompatible local state cases
    # on a live managed installation without changing files, links or journals.
    saved_state_dir = root / "saved-live-state"
    site.state.rename(saved_state_dir)
    for label, setup_state, expected_tokens in bad_cases:
        if site.state.is_dir() and not site.state.is_symlink():
            shutil.rmtree(site.state)
        else:
            site.state.unlink(missing_ok=True)
        setup_state(site.state)
        journal = site.state / "runs.sqlite3-journal"
        if label not in ("leftover", "state-file"):
            journal.write_bytes(b"live-foreign-journal")
        before_state = snapshot_dir(site.state) if site.state.is_dir() else site.state.read_bytes()
        before_builds = set(site.versions.iterdir())
        err_doc, stderr = check(site.update(), 1)
        assert err_doc["error"]["code"] == "storage" and not stderr, (label, err_doc)
        assert all(tok in err_doc["error"]["message"] for tok in expected_tokens), (label, err_doc)
        assert str(site.state) in err_doc["error"]["message"], (label, err_doc)
        read_err, _ = check(subprocess.Popen([site.ap, "status", "--run", "123-456", "--json"],
                                             env=site.env, cwd=root, stdout=subprocess.PIPE, stderr=subprocess.PIPE), 1)
        assert read_err["error"]["code"] == "storage", (label, read_err)
        assert (snapshot_dir(site.state) if site.state.is_dir() else site.state.read_bytes()) == before_state
        assert set(site.versions.iterdir()) == before_builds and site.cli.resolve() == held
        check_help_and_version(site.ap, site.env)
    if site.state.is_dir() and not site.state.is_symlink():
        shutil.rmtree(site.state)
    else:
        site.state.unlink(missing_ok=True)
    saved_state_dir.rename(site.state)
    assert site.database.read_bytes() == saved

    # Distinguish an incompatible release format from probe failure and invalid replies
    # in both JSON and plain text without changing the current installation.
    for ver, fmt in [("0.0.1", 6), ("0.0.2", 7), ("0.0.3", 9)]:
        site.publish(None, ver, storage=fmt)
        error, stderr = check(site.update("stable"), 1)
        assert error["error"]["code"] == "update" and not stderr
        message = error["error"]["message"]
        assert "stable" in message and ver in message and str(fmt) in message and "8" in message
        assert "Wait for" not in message
        assert site.cli.resolve() == held

        result = subprocess.run([site.ap, "update", "stable"], cwd=root, env=site.env, capture_output=True)
        assert result.returncode == 1 and not result.stdout
        assert result.stderr.decode().strip() == message
        assert site.cli.resolve() == held

    # Probe exit failure must not guess a storage format number.
    site.publish(None, "0.0.4", status_body='{"version":2,"command":"get","data":{"storageVersion":7}}\n', status_exit=42)
    error, stderr = check(site.update("stable"), 1)
    assert error["error"]["code"] == "update" and not stderr
    message = error["error"]["message"]
    assert "stable" in message and "0.0.4" in message and "Compatibility check failed" in message
    assert "storage format" not in message and "Wait for" not in message
    result = subprocess.run([site.ap, "update", "stable"], cwd=root, env=site.env, capture_output=True)
    assert result.returncode == 1 and not result.stdout and result.stderr.decode().strip() == message
    assert site.cli.resolve() == held

    # Invalid JSON / multiple JSON / error field / non-integer storageVersion / wrong envelope.
    invalid_replies = [
        ("0.0.5", "not-json\n"),
        ("0.0.6", '{"version":2,"command":"get","data":{"storageVersion":8}}\n{"version":2,"command":"get","data":{"storageVersion":8}}\n'),
        ("0.0.7", '{"version":2,"command":"get","data":{"storageVersion":8},"error":null}\n'),
        ("0.0.8", '{"version":2,"command":"get","data":{"storageVersion":8.0}}\n'),
        ("0.0.9", '{"version":2,"command":"status","data":{"storageVersion":8}}\n'),
        ("0.0.10", '{"version":1,"command":"get","data":{"storageVersion":8}}\n'),
    ]
    for ver, body in invalid_replies:
        site.publish(None, ver, status_body=body, status_exit=0)
        error, stderr = check(site.update("stable"), 1)
        assert error["error"]["code"] == "update" and not stderr
        message = error["error"]["message"]
        assert "stable" in message and ver in message and "invalid get status --json reply" in message
        assert "storage format" not in message and "Wait for" not in message
        result = subprocess.run([site.ap, "update", "stable"], cwd=root, env=site.env, capture_output=True)
        assert result.returncode == 1 and not result.stdout and result.stderr.decode().strip() == message
        assert site.cli.resolve() == held

    (root / "nightly").unlink(missing_ok=True)
    assert check(site.update("nightly"), 1)[0]["error"]["code"] == "update"

    bad = site.publish(None, "8.1.0-nightly.999991")
    script = (root / "nightly").read_text()
    for value in [script[:len(script)//2], script.replace(REPO, "example/other"),
                  script.replace(bad, "0.0.0-invalid"), script.replace(site.archive, "../other"),
                  script + "unexpected\n"]:
        (root / "nightly").write_text(value)
        assert check(site.update("nightly"), 1)[0]["error"]["code"] == "update"
        assert site.cli.resolve() == held
    site.channel(bad)
    archive = root / f"v{bad}" / site.archive
    original_digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    archive.write_bytes(b"corrupt")
    assert "SHA-256" in check(site.update("nightly"), 1)[0]["error"]["message"]
    assert site.cli.resolve() == held
    corrupt_digest = hashlib.sha256(b"corrupt").hexdigest()
    (root / "nightly").write_text(script.replace(original_digest, corrupt_digest))
    assert check(site.update("nightly"), 1)[0]["error"]["code"] == "update"
    assert site.cli.resolve() == held and held.read_bytes() == binary.read_bytes()
    assert site.database.read_bytes() == saved

    # A command killed in the middle leaves its directory without an owner.
    for name in [".stage-dead", ".retire-dead"]:
        (site.versions / name).mkdir()
        (site.versions / name / "autopilot").write_bytes(b"half")
    (root / "nightly").unlink()
    site.channel(origin)
    assert not check(site.update())[1]
    assert not list(site.versions.glob(".*-dead"))

    # Two independent clients, one delayed after reading the older response.
    if channel == "stable":
        lower, higher, switch = "999.0.9", "999.0.10", "2.0.0-nightly.1"
    else:
        lower, higher, switch = "999.0.1-nightly.99999999", "999.0.1-nightly.100000000", "0.0.2"
    site.publish(None, switch)
    other = site.channel(switch)
    site.updated(site.update(other), origin, switch, True)
    site.cli.unlink()
    site.install(origin)

    site.publish(None, lower)
    (root / "delay").touch()
    old = site.update()
    wait(lambda: (root / "captured").exists())
    site.publish(None, higher)
    site.updated(site.update(), origin, higher, True)
    (root / "release").touch()
    site.updated(old, origin, higher, False)
    assert site.cli.read_bytes() == (root / f"v{higher}/autopilot").read_bytes()
    print("Update OK", platform, origin, higher)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        native(Path(tmp).resolve(), Path(sys.argv[1]).resolve(), sys.argv[2])
