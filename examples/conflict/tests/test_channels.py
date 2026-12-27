import json
import os
from pathlib import Path
import stat
import subprocess
import unittest

ROOT = Path(__file__).resolve().parent.parent
CHANNELS_FILE = ROOT / "channels.json"
ALLOWED_ORDER = ("email", "sms", "push")
CONFLICT_MARKERS = ("<<<<<<<", "=======", ">>>>>>>")


def is_regular_file(path):
    try:
        return stat.S_ISREG(os.lstat(path).st_mode)
    except OSError:
        return False


def load_channels():
    if not is_regular_file(CHANNELS_FILE):
        raise AssertionError("channels.json must be a regular file, not a symlink")
    raw = CHANNELS_FILE.read_bytes().decode("utf-8")
    for marker in CONFLICT_MARKERS:
        if marker in raw:
            raise AssertionError(f"conflict marker {marker!r} found in channels.json")
    lines = raw.splitlines()
    if len(lines) != 1:
        raise AssertionError(f"expected single-line channels.json, got {len(lines)} lines")
    data = json.loads(lines[0])
    if not isinstance(data, list) or not all(isinstance(x, str) for x in data):
        raise AssertionError(f"channels.json must be a JSON list of strings, got {data!r}")
    return lines[0], data


def is_merge_commit():
    env = {k: v for k, v in os.environ.items() if k in {"PATH", "TMPDIR"}}
    env.update(
        LC_ALL="C",
        GIT_CONFIG_GLOBAL="/dev/null",
        GIT_CONFIG_NOSYSTEM="1",
        GIT_ALLOW_PROTOCOL="",
        GIT_TERMINAL_PROMPT="0",
    )
    proc = subprocess.run(
        ["git", "rev-parse", "--verify", "-q", "HEAD^2"],
        cwd=ROOT,
        env=env,
        capture_output=True,
    )
    return proc.returncode == 0


class ChannelsTest(unittest.TestCase):
    def test_channels_policy(self):
        line, channels = load_channels()

        self.assertEqual(len(channels), len(set(channels)), f"duplicate channels: {channels}")
        unknown = [c for c in channels if c not in ALLOWED_ORDER]
        self.assertEqual(unknown, [], f"unexpected channels: {unknown}")
        self.assertIn("email", channels, "original channel 'email' must be preserved")
        ordered = [c for c in ALLOWED_ORDER if c in channels]
        self.assertEqual(channels, ordered, f"expected order {ordered}, got {channels}")
        self.assertEqual(line, json.dumps(ordered, separators=(",", ":")))

        has_sms_test = is_regular_file(ROOT / "tests/test_sms.py")
        has_push_test = is_regular_file(ROOT / "tests/test_push.py")
        merged = is_merge_commit()

        if merged or (has_sms_test and has_push_test):
            self.assertTrue(has_sms_test, "combined commit is missing tests/test_sms.py")
            self.assertTrue(has_push_test, "combined commit is missing tests/test_push.py")
            self.assertEqual(channels, ["email", "sms", "push"])
        elif has_sms_test:
            self.assertEqual(channels, ["email", "sms"])
        elif has_push_test:
            self.assertEqual(channels, ["email", "push"])
        else:
            self.assertEqual(channels, ["email"])
