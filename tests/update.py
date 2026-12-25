"""Native installer/update checks. All downloads come from a private curl."""
from pathlib import Path
import hashlib
import json
import os
import shutil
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
test -z "${{HOME-}}${{TEST_SECRET-}}"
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

    def publish(self, binary, version=None, storage=7):
        if not version:
            version = subprocess.check_output([binary, "--version"], env=self.env).decode().split()[1]
        folder = self.root / f"v{version}"
        folder.mkdir(exist_ok=True)
        if not binary:
            binary = folder / "autopilot"
            binary.write_text(f"""#!/bin/sh
case "$*" in
  --version) echo 'autopilot {version}' ;;
  "get status --json") echo '{{"version":2,"command":"get","data":{{"storageVersion":{storage}}}}}' ;;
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
    # and only the publication step needs HOME.
    probe = root / "probe"
    probe.write_text("""#!/bin/sh
set -eu
test -z "${TEST_SECRET-}"
test -f ./autopilot
if [ "${1-}" = --version ]; then
    test -z "${HOME-}"
    echo 'autopilot 1.2.3'
else
    test "${1-}" = internal-install && test "${2-}" = v1.2.3
    touch "$HOME/probed"
    exit 81
fi
""")
    probe.chmod(0o755)
    site.publish(probe, "1.2.3")
    for executor in [True, False]:
        env = dict(site.env, AUTOPILOT_ROLE="executor") if executor else site.env
        result = subprocess.run(["/bin/sh"], input=(root / "stable").read_bytes(),
                                env=env, cwd=root, stderr=subprocess.PIPE)
        assert result.returncode == (1 if executor else 81), result
        assert (site.home / "probed").exists() != executor and not site.cli.exists()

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

    # Only a real installation can replace the one executable still able
    # to open a format-5 database. Preserve both until the user archives it.
    site.cli.parent.mkdir(parents=True)
    site.cli.write_bytes(b"old CLI")
    site.state.mkdir(parents=True)
    site.database.write_bytes(b"saved state")
    installer = (root / f"v{origin}/install.sh").read_bytes()
    result = subprocess.run(["/bin/sh"], input=installer, env=site.env, cwd=root, capture_output=True)
    assert result.returncode == 1 and b"autopilot get status" in result.stderr, result
    assert site.cli.read_bytes() == b"old CLI" and site.database.read_bytes() == b"saved state"
    assert not site.versions.exists()
    site.state.rename(root / "archive")

    # A regular file is not proof that a previous install belongs to us.
    result = subprocess.run(["/bin/sh"], input=installer, env=site.env, cwd=root, capture_output=True)
    assert result.returncode == 1 and str(site.cli).encode() in result.stderr, result
    assert not site.cli.is_symlink() and site.cli.read_bytes() == b"old CLI"
    assert not list(site.versions.glob("*"))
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

    site.publish(None, "0.0.1", 6)
    error, stderr = check(site.update("stable"), 1)
    assert error["error"]["code"] == "update" and not stderr
    message = error["error"]["message"]
    assert "stable" in message and "7" in message
    assert site.cli.resolve() == held

    result = subprocess.run([site.ap, "update", "stable"], cwd=root, env=site.env, capture_output=True)
    assert result.returncode == 1 and not result.stdout
    assert result.stderr.decode().strip() == message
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
