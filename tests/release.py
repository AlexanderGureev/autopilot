#!/usr/bin/env python3
"""Exercise the real release CLI across pushes, lost responses and Pages rebuilds."""

from copy import deepcopy
import hashlib
import html
import json
import os
from pathlib import Path
import pty
import re
import select
import shutil
import subprocess
import sys
import tempfile
import time


repo = "fixture/autopilot"
state = Path("github.json")
root = Path(__file__).resolve().parents[1]
dist = Path("dist")
platforms = ["macos-arm64", "linux-arm64", "linux-x86_64"]


def read():
    return json.loads(state.read_text())


def save(data):
    state.write_text(json.dumps(data))


def upload(release, path):
    assert not any(item["name"] == path.name for item in release["assets"])
    asset_id = release["id"] * 10 + len(release["assets"])
    content = path.read_bytes()
    Path("files", str(asset_id)).write_bytes(content)
    release["assets"].append({
        "id": asset_id, "name": path.name, "state": "uploaded", "size": len(content),
        "digest": "sha256:" + hashlib.sha256(content).hexdigest(),
    })


def gh(args):
    data = read()
    tags = data["tags"]
    releases = data["releases"]
    mode = os.environ["MODE"]

    if args[:2] == ["release", "upload"]:
        release = releases[args[2]]
        assert release["draft"] and "--clobber" not in args
        assert args[-2:] == ["--repo", repo]
        for filename in args[3:-2]:
            upload(release, Path(filename))
            save(data)
            if mode == "disconnect":
                sys.exit(1)
        return

    prefix = f"repos/{repo}/"
    assert args[0] == "api" and args[1].startswith(prefix)
    endpoint = args[1][len(prefix):]
    key = endpoint.split("/")[-1]
    fields = dict(arg.split("=", 1) for arg in args[2:] if "=" in arg)

    if endpoint.startswith("git/matching-refs/tags/"):
        return [{"ref": f"refs/tags/{tag}"} for tag in tags if tag.startswith(key)]
    if endpoint == "git/refs":
        tag = fields["ref"].split("/")[-1]
        assert "POST" in args and tag not in tags and "-nightly." in tag
        tags[tag] = {"type": "commit", "sha": fields["sha"]}
        save(data)
        return {"object": tags[tag]}
    if endpoint.startswith("git/ref/tags/"):
        target = tags[key]
        if mode == "moved" and key in releases and len(releases[key]["assets"]) == 5:
            target = {"type": "commit", "sha": "0" * 40}
        return {"object": target}
    if endpoint.startswith("git/tags/"):
        return {"object": data["objects"][key]}

    if endpoint.startswith("actions/"):
        attempts = data["attempts"]
        if "POST" in args:
            data["posts"].append(endpoint)
            if key == "rerun-failed-jobs":
                attempts.pop(0)
            save(data)
            return {}
        conclusion, jobs = attempts[0]
        if endpoint == "actions/runs/7":
            return {"status": "completed", "conclusion": conclusion, "run_attempt": data["total"] - len(attempts) + 1}
        assert endpoint == "actions/runs/7/jobs?filter=latest&per_page=100"
        return {"jobs": [{"name": "build", "conclusion": result, "runner_name": runner} for result, runner in jobs]}

    if endpoint == "releases":
        if "POST" not in args:
            assert "--paginate" in args and "--slurp" in args
            items = list(releases.values())
            return [items[:1], items[1:]]

        tag = fields["tag_name"]
        assert tag not in releases and tag in tags and fields["draft"] == "true"
        assert fields["make_latest"] == "false"
        nightly = "-nightly." in tag
        assert fields["prerelease"] == str(nightly).lower()
        source = fields["target_commitish"]
        if nightly:
            assert tag.split(".")[-1] in fields["body"] and source in fields["body"]

        number = len(releases) + 1
        releases[tag] = {
            "id": number, "url": f"https://api.github.com/{prefix}releases/{number}",
            "tag_name": tag, "target_commitish": source, "prerelease": nightly,
            "draft": True, "assets": [], "body": fields["body"],
        }
        save(data)
        return releases[tag]

    if endpoint == "releases/latest":
        return releases[data["latest"]]
    if endpoint.startswith("releases/tags/"):
        assert not releases[key]["draft"]
        return releases[key]
    if endpoint.startswith("releases/assets/"):
        assert "Accept: application/octet-stream" in args
        sys.stdout.buffer.write(Path("files", key).read_bytes())
        sys.exit(0)

    assert endpoint == f"releases/{key}"
    release = next(item for item in releases.values() if str(item["id"]) == key)
    if "PATCH" in args:
        assert release["draft"] and fields["draft"] == "false" and len(release["assets"]) == 5
        release["draft"] = False
        if fields["make_latest"] == "true":
            assert not release["prerelease"]
            data["latest"] = release["tag_name"]
        else:
            assert fields["make_latest"] == "false"
        save(data)
        if mode == "lost":
            sys.exit(1)
    elif mode == "bad-digest":
        release["assets"][-1]["digest"] = None
    return release


def run(*args, mode="", fails=False, **variables):
    env = dict(os.environ, PATH=f"{Path.cwd()}:/usr/bin:/bin", GITHUB_REPOSITORY=repo,
               SITE_URL="https://site.invalid/autopilot", MODE=mode, **variables)
    result = subprocess.run([sys.executable, "tools/release-assets", *args], env=env, capture_output=True, text=True)
    assert (result.returncode != 0) == fails, (args, mode, result)
    if fails:
        assert "AssertionError" not in result.stderr and "KeyError" not in result.stderr, result.stderr
    return result.stdout


def git(*args):
    return subprocess.check_output(["git", "-c", "user.name=test", "-c", "user.email=test@invalid",
                                    *args], text=True).strip()


def commit(version):
    for file, section in (("Cargo.toml", "[package]"), ("Cargo.lock", "[[package]]")):
        Path(file).write_text(f'{section}\nname = "autopilot"\nversion = "{version}"\n')
    git("add", "Cargo.toml", "Cargo.lock")
    git("commit", "-qm", version)
    return git("rev-parse", "HEAD")


def identity(ref, source, number, fails=False):
    result = run("identify", GITHUB_REF=ref, GITHUB_SHA=source, GITHUB_RUN_NUMBER=str(number), fails=fails)
    if not fails:
        outputs = dict(line.split("=") for line in result.splitlines())
        assert outputs["sha"] == source
        return outputs["tag"]


def prepare(tag, source, native=False):
    if dist.exists():
        shutil.rmtree(dist)
    dist.mkdir()
    checks = Path("verified")
    if checks.exists():
        shutil.rmtree(checks)
    checks.mkdir()

    def checked(path):
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        (checks / (path.name + ".sha256")).write_text(f"{source} {tag}\n{digest}  {path.name}\n")

    installer = dist / "install.sh"
    sums = dist / "SHA256SUMS"
    for platform in platforms:
        archive = dist / f"autopilot-{platform}.tar.gz"
        archive.write_text(f"{tag} {platform}")
        if native and platform == platforms[0]:
            run("prepare", RELEASE_TAG=tag, fails=True)
            run("prepare", platform, RELEASE_TAG=tag)
            publish(tag, "0" * 40, fails=True)
            native_installer = installer.read_bytes()
            native_sum = sums.read_bytes()
            installer.unlink()
            sums.unlink()

        checked(archive)

    if native:
        # A failed route leaves no proof. A rebuild with the same version
        # cannot reuse an earlier proof, even with newly generated sums.
        before = read()
        (checks / (archive.name + ".sha256")).unlink()
        run("prepare", RELEASE_TAG=tag, RELEASE_SHA=source, fails=True)
        checked(archive)
        original = archive.read_bytes()
        archive.write_bytes(original + b"changed")
        run("prepare", RELEASE_TAG=tag, RELEASE_SHA=source, fails=True)
        archive.write_bytes(original)
        run("prepare", RELEASE_TAG=tag, RELEASE_SHA="0" * 40, fails=True)
        run("prepare", RELEASE_TAG="v1.2.3", RELEASE_SHA=source, fails=True)
        assert not installer.exists() and not sums.exists() and read() == before

    run("prepare", RELEASE_TAG=tag, RELEASE_SHA=source)
    if native:
        publish(tag, source, fails=True)
        assert read() == before
        assert native_sum in sums.read_bytes()
        assert installer.read_bytes().replace(sums.read_bytes(), native_sum) == native_installer
    checked(installer)
    if native:
        original = installer.read_bytes()
        installer.write_bytes(original + b"changed")
        publish(tag, source, fails=True)
        assert read() == before
        installer.write_bytes(original)
    return installer.read_bytes()


def publish(tag, source, mode="", fails=False):
    run("publish", RELEASE_TAG=tag, RELEASE_SHA=source, mode=mode, fails=fails)


def annotate(tag, source):
    data = read()
    assert tag not in data["tags"]
    sha = hashlib.sha1(tag.encode()).hexdigest()
    data["tags"][tag] = {"type": "tag", "sha": sha}
    data["objects"][sha] = {"type": "commit", "sha": source}
    save(data)


def conflicts(tag, source):
    original = read()
    annotate(tag, "0" * 40)
    conflict = read()
    publish(tag, source, fails=True)
    assert read() == conflict
    save(original)

    publish(tag, source, "disconnect", True)
    partial = read()
    release = partial["releases"][tag]
    assert release["draft"] and len(release["assets"]) == 1

    conflict = deepcopy(partial)
    conflict["releases"][tag]["assets"] = []
    conflict["releases"][tag]["body"] = "different candidate"
    save(conflict)
    publish(tag, source, fails=True)
    assert read() == conflict

    for field, value in (("size", 0), ("digest", "sha256:" + "0" * 64), ("state", "starter"), ("name", "foreign")):
        conflict = deepcopy(partial)
        conflict["releases"][tag]["assets"][0][field] = value
        save(conflict)
        publish(tag, source, fails=True)
        assert read() == conflict

    save(partial)
    publish(tag, source, "bad-digest", True)
    complete = read()
    release = complete["releases"][tag]
    assert release["draft"] and len(release["assets"]) == 5
    publish(tag, source, "moved", True)
    assert read() == complete

    publish(tag, source)
    release["draft"] = False
    assert read() == complete
    publish(tag, source)
    assert read() == complete

    extra = deepcopy(complete)
    extra["releases"][tag]["assets"].append({"name": "unexpected"})
    save(extra)
    publish(tag, source, fails=True)
    assert read() == extra
    save(complete)


def retries():
    original = read()
    done = ("success", "GitHub Actions 1")
    lost = ("failure", [done, ("cancelled", None), ("skipped", None)])
    broken = ("failure", [("cancelled", None), ("failure", "GitHub Actions 2")])
    stopped = ("cancelled", [("cancelled", None)])
    success = ("success", [done])
    rerun = "actions/runs/7/rerun-failed-jobs"
    pages = "actions/workflows/pages.yml/dispatches"

    for attempts, posts, fails in (
        ([lost, lost, success], [rerun, rerun, pages], False),
        ([lost, broken], [rerun], False),
        ([stopped], [], False),
        ([lost] * 11, [rerun] * 9, True),
    ):
        save(dict(original, attempts=attempts, total=len(attempts), posts=[]))
        run("retry", RELEASE_RUN="7", fails=fails)
        assert read()["posts"] == posts, (attempts, read()["posts"])
    save(original)


def existing_stable(tag, source):
    annotate(tag, source)
    # The old installer embeds the URL and checksums, without a version
    # assertion or a fingerprint in the release description. It also has a
    # build for Intel Macs that new releases don't publish.
    dist.mkdir()
    sums = ""
    for platform in ["macos-arm64", "macos-x86_64", "linux-arm64", "linux-x86_64"]:
        archive = dist / f"autopilot-{platform}.tar.gz"
        archive.write_text(platform)
        sums += f"{hashlib.sha256(archive.read_bytes()).hexdigest()}  {archive.name}\n"
    (dist / "SHA256SUMS").write_text(sums)
    (dist / "install.sh").write_text(
        f'url="https://github.com/{repo}/releases/download/{tag}/$archive"\n'
        f"curl -qfsSL --proto '=https' \"$url\"\ncat <<'SUMS'\n{sums}SUMS\n"
    )

    data = read()
    release = {
        "id": 1, "url": f"https://api.github.com/repos/{repo}/releases/1",
        "tag_name": tag, "target_commitish": source, "prerelease": False,
        "draft": False, "assets": [],
    }
    for file in dist.iterdir():
        upload(release, file)
    data["releases"][tag] = release
    data["latest"] = tag
    save(data)


def pages(tag, nightly=None):
    shutil.rmtree(dist)
    run("pages")
    script = dist / "nightly.sh"
    if nightly:
        assert script.read_bytes() == nightly
    else:
        assert not script.exists()

    for language, page in (("en", "index.html"), ("ru", "ru/index.html")):
        quickstart(language, (dist / page).read_text(), tag)


def run_pty(shell, commands, *, cwd, env, prompt=None, reply=None, timeout=30):
    master, slave = pty.openpty()
    proc = subprocess.Popen(
        [shell, "-c", commands],
        cwd=cwd,
        env=env,
        stdin=slave,
        stdout=slave,
        stderr=slave,
        close_fds=True,
    )
    os.close(slave)
    buf = bytearray()
    sent = False
    deadline = time.monotonic() + timeout
    try:
        while time.monotonic() < deadline:
            ready, _, _ = select.select([master], [], [], 0.05)
            if ready:
                try:
                    chunk = os.read(master, 65536)
                except OSError:
                    break
                if not chunk:
                    break
                buf.extend(chunk)
                if prompt and not sent and prompt.encode() in buf:
                    os.write(master, reply.encode())
                    sent = True
            elif proc.poll() is not None:
                break
        code = proc.wait(timeout=max(1.0, deadline - time.monotonic()))
        while True:
            ready, _, _ = select.select([master], [], [], 0.05)
            if not ready:
                break
            try:
                chunk = os.read(master, 65536)
            except OSError:
                break
            if not chunk:
                break
            buf.extend(chunk)
    finally:
        os.close(master)
    return code, buf.decode("utf-8", "replace")


def quickstart(language, page_html, tag):
    assert f'<html lang="{language}">' in page_html
    assert f"\nautopilot {tag[1:]}\n" in page_html and f"<span>Autopilot {tag[1:]}</span>" in page_html
    # A search engine and a preview need whole addresses.
    site = "https://site.invalid/autopilot/"
    assert f'hreflang="ru" href="{site}ru/"' in page_html and f'content="{site}assets/og-{language}.jpg"' in page_html

    commands = html.unescape(page_html.split('<kbd id="quickstart">')[1].split("</kbd>")[0])
    readme_name = "README.ru.md" if language == "ru" else "README.md"
    readme_text = Path(readme_name).read_text(encoding="utf-8")
    readme_match = re.search(r"```sh\n(.*?)\n```", readme_text, re.DOTALL)
    assert readme_match and readme_match[1].strip() == commands.strip(), readme_name
    for legacy in ("archive/refs/tags", "examples/checks", "run.json"):
        assert legacy not in commands, (language, legacy)
    assert "demo feature --help" in commands

    expected_url = "https://github.com/AlexanderGureev/autopilot/releases/latest/download/install.sh"
    shells = [shutil.which("bash") or "/bin/bash"]
    zsh = shutil.which("zsh")
    if zsh:
        shells.append(zsh)

    for shell in shells:
        with tempfile.TemporaryDirectory() as box_str:
            box = Path(box_str)
            tools_bin = box / "bin"
            tools_bin.mkdir()
            urls_log = box / "urls"
            foreign_log = box / "foreign"
            lang_log = box / "lang"

            # Foreign autopilot and taken ap on PATH must never be called.
            for taken in ("autopilot", "ap"):
                stub = tools_bin / taken
                stub.write_text(f"#!/bin/sh\necho {taken} >> {foreign_log!s}\nexit 99\n")
                stub.chmod(0o755)

            mock_curl = tools_bin / "curl"
            mock_curl.write_text(
                "#!/bin/sh\n"
                "set -eu\n"
                f'if [ "$*" != "-qfsSL --proto =https --proto-redir =https --connect-timeout 10 --max-time 60 {expected_url}" ]; then\n'
                '  echo "unexpected curl args: $*" >&2\n'
                "  exit 88\n"
                "fi\n"
                f'printf "%s\\n" "{expected_url}" >> {urls_log!s}\n'
                'case "${MOCK_MODE:-ok}" in\n'
                '  curl_fail) echo "curl: simulated download error" >&2; exit 22 ;;\n'
                "  install_fail) printf '%s\\n' 'echo \"SHA-256 check failed\" >&2; exit 1' ;;\n"
                '  *) cat "$MOCK_INSTALLER" ;;\n'
                "esac\n"
            )
            mock_curl.chmod(0o755)

            def write_installer(name, cli_body):
                script = box / f"installer-{name}.sh"
                script.write_text(
                    "#!/bin/sh\n"
                    "set -eu\n"
                    'mkdir -p "$HOME/.local/bin"\n'
                    'cat > "$HOME/.local/bin/autopilot" <<\'CLI\'\n'
                    f"{cli_body}"
                    "CLI\n"
                    'chmod 755 "$HOME/.local/bin/autopilot"\n'
                    'echo "autopilot 9.8.7"\n'
                    'echo "Installed at $HOME/.local/bin/autopilot"\n'
                )
                return script

            # 1. Happy path in a read-only cwd with clean PATH, taken ap, foreign autopilot and real PTY input.
            home = box / "home-ok"
            home.mkdir()
            ro_cwd = box / "ro-cwd"
            ro_cwd.mkdir()
            ro_cwd.chmod(0o555)
            installer_ok = write_installer(
                "ok",
                "#!/bin/sh\n"
                'if [ "$*" = "demo feature --help" ]; then exit 0; fi\n'
                'if [ "$*" = "--version" ]; then echo "autopilot 9.8.7"; exit 0; fi\n'
                'test "$*" = "demo"\n'
                "test -t 0\n"
                f'printf "%s" "${{AUTOPILOT_LANG:-}}" > {lang_log!s}\n'
                'echo "GALLERY_READY"\n'
                "IFS= read -r key\n"
                'echo "GOT_KEY:$key"\n',
            )
            base_env = {
                "HOME": str(home),
                "PATH": f"{tools_bin}:/usr/bin:/bin",
                "TERM": "xterm-256color",
                "MOCK_INSTALLER": str(installer_ok),
            }
            try:
                code, out = run_pty(shell, commands, cwd=ro_cwd, env=base_env, prompt="GALLERY_READY", reply="k\n")
            finally:
                ro_cwd.chmod(0o755)
            assert code == 0, (shell, language, code, out)
            assert "GOT_KEY:k" in out, (shell, language, out)
            assert urls_log.read_text().splitlines() == [expected_url]
            assert not foreign_log.exists()
            assert lang_log.read_text() == ("ru" if language == "ru" else "")
            for rc in (".bashrc", ".bash_profile", ".zshrc", ".profile"):
                assert not (home / rc).exists(), rc

            # 2. Download error and installer failure stop before invoking any existing or foreign CLI.
            for fail_mode, needle in (("curl_fail", "simulated download error"), ("install_fail", "SHA-256 check failed")):
                fail_home = box / f"home-{fail_mode}"
                (fail_home / ".local/bin").mkdir(parents=True)
                existing = fail_home / ".local/bin/autopilot"
                existing.write_text(f"#!/bin/sh\necho existing >> {foreign_log!s}\nexit 0\n")
                existing.chmod(0o755)
                fail_env = dict(base_env, HOME=str(fail_home), MOCK_MODE=fail_mode)
                res = subprocess.run([shell, "-c", commands], cwd=ro_cwd, env=fail_env, capture_output=True, text=True)
                assert res.returncode != 0, (shell, fail_mode, res)
                assert needle in res.stderr, (shell, fail_mode, res.stderr)
                assert not foreign_log.exists(), (shell, fail_mode)

            # 3. Old Latest (pre-063) fails demo feature --help, does NOT invoke legacy demo or create ./autopilot-demo.
            old_home = box / "home-old"
            old_home.mkdir()
            old_cwd = box / "old-cwd"
            old_cwd.mkdir()
            (old_cwd / "keep.txt").write_text("unchanged\n")
            installer_old = write_installer(
                "old",
                "#!/bin/sh\n"
                'if [ "$*" = "demo feature --help" ]; then echo "unexpected argument feature" >&2; exit 2; fi\n'
                'if [ "$*" = "--version" ]; then echo "autopilot 1.6.0"; exit 0; fi\n'
                'if [ "$*" = "demo" ]; then mkdir -p ./autopilot-demo && : > ./autopilot-demo/created; exit 0; fi\n'
                "exit 1\n",
            )
            old_env = dict(base_env, HOME=str(old_home), MOCK_INSTALLER=str(installer_old))
            res = subprocess.run([shell, "-c", commands], cwd=old_cwd, env=old_env, capture_output=True, text=True)
            assert res.returncode != 0, (shell, language, res)
            assert not (old_cwd / "autopilot-demo").exists()
            assert [p.name for p in old_cwd.iterdir()] == ["keep.txt"]
            assert "--version" in res.stderr, (shell, language, res.stderr)
            if language == "ru":
                site_ru = Path("locales/ru/site.toml").read_text(encoding="utf-8")
                expected_msg = json.loads(
                    next(
                        line.split(" = ", 1)[1]
                        for line in site_ru.splitlines()
                        if line.startswith('"The installed release does not include the demo gallery yet." = ')
                    )
                )
                assert expected_msg in res.stderr, (shell, res.stderr)
            else:
                assert "demo gallery" in res.stderr, (shell, res.stderr)
            assert not foreign_log.exists()

            # 4. Latest with gallery support but a smaller demo subset opens that release's gallery.
            sub_home = box / "home-subset"
            sub_home.mkdir()
            installer_sub = write_installer(
                "subset",
                "#!/bin/sh\n"
                'if [ "$*" = "demo feature --help" ]; then echo "Available demos — feature, issues"; exit 0; fi\n'
                'test "$*" = "demo"\n'
                'echo "SUBSET_GALLERY:feature,issues"\n'
                "IFS= read -r key\n"
                'echo "SUBSET_EXIT:$key"\n',
            )
            sub_env = dict(base_env, HOME=str(sub_home), MOCK_INSTALLER=str(installer_sub))
            code, out = run_pty(shell, commands, cwd=old_cwd, env=sub_env, prompt="SUBSET_GALLERY:feature,issues", reply="q\n")
            assert code == 0 and "SUBSET_EXIT:q" in out, (shell, language, code, out)
            assert not foreign_log.exists()


def scenario():
    Path("gh").symlink_to(Path(__file__).resolve())
    Path("tools").symlink_to(root / "tools")
    Path("files").mkdir()
    shutil.copytree(root / "locales/ru", "locales/ru")
    shutil.copytree(root / "docs", "docs", ignore=shutil.ignore_patterns("*.md", "measurements"))
    for file in ("README.md", "README.ru.md"):
        shutil.copy2(root / file, file)
    for file in ("guide.md", "guide.ru.md"):
        Path("docs", file).write_text("Guide")
    save({"tags": {}, "objects": {}, "releases": {}, "latest": None})
    retries()
    git("init", "-q", "-b", "main")
    legacy = "v0.1.2"
    existing_stable(legacy, commit(legacy[1:]))
    commit("0.1.8")
    earlier = commit("0.1.9")
    pages(legacy)
    main = "refs/heads/main"
    tag = identity(main, earlier, 99)
    assert tag == "v0.1.9-nightly.99" == identity(main, earlier, 99)
    identity("refs/heads/feature", earlier, 99, True)
    identity(f"refs/tags/{tag}", earlier, 99, True)
    identity("refs/tags/v0.1.8", earlier, 99, True)
    identity(main, earlier, 0, True)

    run("stamp", RELEASE_TAG=tag)
    for file in ("Cargo.toml", "Cargo.lock"):
        assert f'version = "{tag[1:]}"' in Path(file).read_text()
        git("restore", file)
        identity(main, earlier, 99, fails=file == "Cargo.toml")

    first = prepare(tag, earlier, native=True)
    conflicts(tag, earlier)
    pages(legacy, first)

    later = commit("0.1.10")
    higher = identity(main, later, 100)
    assert higher == "v0.1.10-nightly.100"
    Path("docs/guide.md").write_text("New guide")
    git("add", "docs/guide.md")
    git("commit", "-qm", "docs")
    tip = git("rev-parse", "HEAD")
    last = identity(main, tip, 101)
    assert last == "v0.1.10-nightly.101"
    identity(main, later, 100, True)

    stable = "v0.1.10"
    annotate(stable, later)
    prepare(stable, later)
    before = read()
    publish(stable, later, fails=True)
    assert read() == before

    second = prepare(higher, later)
    publish(higher, later, "lost", True)
    after = read()
    assert not after["releases"][higher]["draft"] and after["latest"] == legacy
    prepare(last, tip)
    publish(last, tip, "disconnect", True)
    assert read()["releases"][last]["draft"]
    pages(legacy, second)
    assert (dist / "guide.md").read_text() == "New guide"

    asset = next(a for a in after["releases"][higher]["assets"] if a["name"] == "install.sh")
    file = Path("files", str(asset["id"]))
    file.write_bytes(second[::-1])
    shutil.rmtree(dist)
    run("pages", fails=True)
    assert not dist.exists()

    # Replacing an asset changes GitHub's digest too. The original release
    # description still identifies the candidate approved by the build.
    snapshot = read()
    replacement = second.replace(b"tag=v0.1.10-nightly.100", b"tag=v9.9.99-nightly.999")
    assert replacement != second
    file.write_bytes(replacement)
    conflict = deepcopy(snapshot)
    asset = next(a for a in conflict["releases"][higher]["assets"] if a["name"] == "install.sh")
    asset.update(size=len(replacement), digest="sha256:" + hashlib.sha256(replacement).hexdigest())
    save(conflict)
    run("pages", fails=True)
    assert not dist.exists()
    prepare(stable, later)
    publish(stable, later, fails=True)
    assert read() == conflict
    file.write_bytes(second)

    for field, value in (("draft", True), ("url", "https://api.github.com/repos/other/repo/releases/2"),
                         ("target_commitish", tip), ("prerelease", False), ("assets", [])):
        conflict = deepcopy(snapshot)
        conflict["releases"][higher][field] = value
        save(conflict)
        publish(stable, later, fails=True)
        assert read() == conflict
    save(snapshot)
    publish(stable, later, "moved", True)
    assert read() == snapshot

    for version, source in ((stable, later), ("v0.1.9", earlier)):
        git("switch", "--detach", "-q", source)
        assert identity(f"refs/tags/{version}", source, 102) == version
        run("stamp", RELEASE_TAG=version)
        assert not git("diff")
        if version != stable:
            annotate(version, source)
        prepare(version, source)
        publish(version, source)
        assert read()["latest"] == stable

    public = read()
    for version, source in ((stable, later), ("v0.1.9", earlier), (higher, later), (tag, earlier)):
        prepare(version, source)
        publish(version, source)
        assert read() == public
    git("switch", "-q", "main")
    commit("0.2.0")
    pages(stable, second)


if Path(sys.argv[0]).name == "gh":
    print(json.dumps(gh(sys.argv[1:])))
else:
    with tempfile.TemporaryDirectory() as sandbox:
        os.chdir(sandbox)
        os.environ.update(HOME=sandbox, TMPDIR=sandbox, GIT_CONFIG_NOSYSTEM="1")
        scenario()
