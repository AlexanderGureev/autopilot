#!/usr/bin/env python3
"""Integration scenario for the release CLI. All remote state lives in the sandbox."""

from copy import deepcopy
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys


repo = "fixture/autopilot"
tag = "v0.1.0"
source = "a" * 40
state = Path("release.json")


def gh(args):
    release = json.loads(state.read_text()) if state.exists() else None
    mode = os.environ["MODE"]

    if args[:3] == ["release", "upload", tag]:
        assert release["draft"] and "--clobber" not in args
        for filename in args[3:args.index("--repo")]:
            path = Path(filename)
            assert not any(item["name"] == path.name for item in release["assets"])
            data = path.read_bytes()
            release["assets"].append({
                "name": path.name, "state": "uploaded", "size": len(data),
                "digest": "sha256:" + hashlib.sha256(data).hexdigest(),
            })
            state.write_text(json.dumps(release))
            if mode == "disconnect":
                sys.exit(1)
        return

    assert args[0] == "api"
    endpoint = args[1]
    if endpoint == f"repos/{repo}/git/ref/tags/{tag}":
        return {"object": {"type": "tag", "sha": "b" * 40}}
    if endpoint == f"repos/{repo}/git/tags/" + "b" * 40:
        return {"object": {"type": "commit", "sha": "c" * 40 if mode == "moved" else source}}

    if endpoint == f"repos/{repo}/releases":
        if "POST" not in args:
            return [[], [release] if release else []]

        assert release is None and "draft=true" in args and f"tag_name={tag}" in args
        assert f"target_commitish={source}" in args
        release = {"id": 17, "tag_name": tag, "target_commitish": source,
                   "prerelease": False, "draft": True, "assets": []}
        state.write_text(json.dumps(release))
        return release

    assert endpoint == f"repos/{repo}/releases/17"
    if "PATCH" in args:
        assert release["draft"] and "draft=false" in args and len(release["assets"]) == 6
        release["draft"] = False
        state.write_text(json.dumps(release))
    elif mode == "bad-digest":
        release["assets"][-1]["digest"] = None
    return release


def scenario():
    Path("gh").symlink_to(Path(__file__).resolve())
    Path("tools").symlink_to(Path(__file__).resolve().parents[1] / "tools")
    Path("dist").mkdir()

    def run(action, mode="", succeeds=True, platform=None):
        env = dict(os.environ, PATH=f"{Path.cwd()}:/usr/bin:/bin", GITHUB_REPOSITORY=repo,
                   GITHUB_REF_NAME=tag, GITHUB_SHA=source, MODE=mode)
        command = ["tools/release-assets", action]
        if platform:
            command.append(platform)

        result = subprocess.run(command, env=env, capture_output=True)
        assert (result.returncode == 0) == succeeds, (action, mode, result)

    # A native install test must never be accepted by the publisher as a release.
    archive = Path("dist/autopilot-macos-arm64.tar.gz")
    archive.write_text(archive.name)
    run("prepare", succeeds=False)
    run("prepare", platform="macos-arm64")
    run("publish", succeeds=False)
    assert not state.exists()

    installer = Path("dist/install.sh")
    sums = Path("dist/SHA256SUMS")
    native_installer = installer.read_bytes()
    native_sum = sums.read_bytes()
    installer.unlink()
    sums.unlink()

    for platform in ("macos-x86_64", "linux-arm64", "linux-x86_64"):
        archive = Path("dist", f"autopilot-{platform}.tar.gz")
        archive.write_text(archive.name)

    run("prepare")
    assert native_sum in sums.read_bytes()
    assert installer.read_bytes().replace(sums.read_bytes(), native_sum) == native_installer

    run("publish", "moved", False)
    assert not state.exists()

    run("publish", "disconnect", False)
    partial = json.loads(state.read_text())
    assert partial["draft"] and len(partial["assets"]) == 1

    for field, value in (("size", 0), ("digest", "sha256:wrong"), ("state", "starter"), ("name", "foreign")):
        conflict = deepcopy(partial)
        conflict["assets"][0][field] = value
        state.write_text(json.dumps(conflict))
        run("publish", field, False)
        assert json.loads(state.read_text()) == conflict

    state.write_text(json.dumps(partial))
    run("publish", "bad-digest", False)
    complete = json.loads(state.read_text())
    assert complete["draft"] and len(complete["assets"]) == 6

    run("publish")
    complete["draft"] = False
    assert json.loads(state.read_text()) == complete
    run("publish")
    assert json.loads(state.read_text()) == complete


if Path(sys.argv[0]).name == "gh":
    print(json.dumps(gh(sys.argv[1:])))
else:
    scenario()
