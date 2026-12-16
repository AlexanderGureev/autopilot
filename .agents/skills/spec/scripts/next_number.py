"""Print the next free spec number(s) from the project root. Never reserve or write."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import sys

FOLDERS = ("spec/actual", "spec/archive")


def git(*args):
    return subprocess.check_output(["git", *args]).split(b"\0")


def filenames():
    root = Path.cwd()
    # Include untracked and ignored files, even in detached worktrees.
    trees = {root}
    if any((p / ".git").exists() for p in (root, *root.parents)):
        top = subprocess.check_output(["git", "rev-parse", "--show-toplevel"])
        if Path(os.fsdecode(top.rstrip(b"\n"))).resolve() != root:
            sys.exit("Запустите скрипт из корня проекта Git.")
        for entry in git("worktree", "list", "--porcelain", "-z"):
            if entry.startswith(b"worktree "):
                trees.add(Path(os.fsdecode(entry[9:])))

        # Local branches without a checkout also own their numbers.
        tips = subprocess.check_output(
            ["git", "for-each-ref", "--format=%(objectname)", "refs/heads"]
        ).splitlines()
        for tip in set(tips):
            for raw in git("ls-tree", "-r", "-z", "--name-only", tip.decode(), "--", *FOLDERS):
                path = Path(os.fsdecode(raw))
                if path.parent.as_posix() in FOLDERS:
                    yield path.name

    for tree in trees:
        for folder in FOLDERS:
            try:
                for path in (tree / folder).iterdir():
                    if path.is_file():
                        yield path.name
            except FileNotFoundError:
                continue


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("count", nargs="?", type=int, default=1, help="number of specs")
    args = parser.parse_args()
    if args.count < 1:
        parser.error("Количество спек должно быть положительным.")
    highest = 0
    for name in filenames():
        match = re.fullmatch(r"([0-9]+)-.+\.md", name)
        if match:
            highest = max(highest, int(match[1]))
    if highest + args.count > 999:
        sys.exit("Для серии не хватает трёхзначных номеров. Согласуйте формат с владельцем.")
    print(*(f"{n:03d}" for n in range(highest + 1, highest + args.count + 1)))


if __name__ == "__main__":
    try:
        main()
    except (OSError, subprocess.CalledProcessError) as error:
        sys.exit(f"Не удалось проверить номера спек. {error}")
