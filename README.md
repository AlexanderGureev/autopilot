![Autopilot — one graph, every step](docs/assets/banner.webp)

# Autopilot

**English** · [Russian](README.ru.md)

Autopilot runs commands and AI agents on your machine. In TOML you say which steps go one after another, which can run in parallel and where your consent is needed.

![A recording of ap demo showing the live gallery, feature development, an agents plan preview and the store queue](docs/assets/demo.gif)

In `feature`, the author adds a `--json` flag. Two reviewers check the file in parallel. One spots broken plain text output. The author fixes it and both reviewers check the new version before tests run. In the recording we start `feature` with `Enter`, leave it in the background with `q`, preview the checked plan of `agents` with `p`, start `issues` and return to the finished `tasks.py` script through history. Playback is at 1.5× speed.

**Public alpha.** Programs work with your rights and may send data to a model. Use only trusted projects and providers. Before an update check that the [storage is compatible](docs/guide.md#moving-to-format-8).

## First run

You need macOS, Linux or Windows (WSL 2), Bash or Zsh, and Python 3 (Git 2.36+ is only needed for `git` and `conflict`). Demos run offline with local simulators and no models or API keys, saving real training files under `~/.local/share/autopilot/demos` and `~/.local/state/autopilot`. Available demos depend on the installed version (`ap get demo`), and the block checks gallery support before opening it. Before updating from an older storage format, check [moving to format 8](docs/guide.md#moving-to-format-8).

```sh
(
  set -eu
  url=https://github.com/AlexanderGureev/autopilot/releases/latest/download/install.sh
  installer=$(curl -qfsSL --proto '=https' --proto-redir '=https' \
    --connect-timeout 10 --max-time 60 "$url")
  printf '%s\n' "$installer" | sh
  cli="$HOME/.local/bin/autopilot"
  if ! "$cli" demo feature --help >/dev/null 2>&1; then
    printf '%s\n' \
      'The installed release does not include the demo gallery yet.' \
      'Check the version with: "$HOME/.local/bin/autopilot" --version' >&2
    exit 1
  fi
  "$cli" demo
)
```

Already installed? Run `ap demo` and press `Enter`. To reopen the gallery later without editing your profile, run `"$HOME/.local/bin/autopilot" demo`, or add `~/.local/bin` to `PATH` and run `ap demo` (`autopilot demo` if `ap` is taken).

`ap demo` opens the gallery from any directory and selects `feature` first, followed by `agents`, `issues`, `team` and the rest of the catalog (`ap get demo` shows every demo in your version). Press `Enter` to start a demo, or `p` to inspect its checked plan first (creating the training project, and queueing local tasks for queue demos). During a run, `q` returns to the list while work continues in the background. Reopen a demo from the list or directly with `ap demo NAME` (for example `ap demo agents`), repeat it after completion with `Enter`, or open history and results with `h` (`f` views verified files, `i` shows paths, `w` opens the graph and sessions). Press `c` to save an editable copy, or use `ap get examples NAME` and `ap plan` to inspect any example.

In `agents` and `conflict`, local simulators stand in for `claude`. Return through `ap demo agents` / `ap demo conflict`, or run commands in their directories and saved copies through `./bin/demo-env` (including continuing after exit with `./bin/demo-env ap watch --run ID`, `./bin/demo-env ap answer Q --run ID --text "..."`, `./bin/demo-env ap resume --run ID` and `./bin/demo-env ap retry STEP --run ID`) so an installed `claude` client is not invoked. [Requirements and standalone installation](docs/guide.md#installation-and-first-run).

## Connect Codex and Claude

Connect real models only in a copy you explicitly choose to edit. Select `feature` in the gallery, press `c` and confirm the copy to `autopilot-feature`. Make the changes below only in that copy.

Install [Codex CLI](https://github.com/openai/codex) and [Claude Code](https://github.com/anthropics/claude-code) and sign in to both. In `autopilot-feature/autopilot.toml` replace the blocks `implement@1` and `review@1`. Now Codex writes the code and Claude reviews it.

```toml
[operations."implement@1"]
kind = "agent"
executor = "codex"
args = ["--sandbox", "workspace-write"]
instruction = """
Write tasks.py under request.artifactDir for inputs.task. On repair read previousOutputs.script.value
relative to workspace and save the corrected script under the new request.artifactDir.
Run it to check both modes. Return outputs.script = "tasks.py".
"""
inputs.task = { type = "string", minLength = 1 }
outputs.script = { type = "string", format = "artifact" }

[operations."review@1"]
kind = "agent"
executor = "claude"
instruction = """
Review the script inputs.subject without editing it. inputs.mode names the output to check, json or text.
Return outputs.accepted. If it is false, list the issues in message.
"""
inputs.subject = { type = "string", format = "artifact" }
inputs.mode = { type = "string", enum = ["json", "text"] }
outputs.accepted = { type = "boolean" }
```

The [graph](examples/feature/workflows/feature.toml) and the tests stay the same. The flag `--sandbox workspace-write` lets Codex create files in the working directory of the task. It is separate from your project.

```sh
cd autopilot-feature
ap add 010-json.txt
ap plan
ap run
```

The run uses your model subscriptions and incurs model usage costs. Without repairs it makes three model calls, which took 79 seconds for us.

## Get a commit

In a Git repository the same kind of workflow ends with a commit.

```text
                                 ┌─→ Codex review ──┐
Task → Prompt → Implementation ──┤                  ├─→ Static checks → Commit
                                 └─→ Claude review ─┘
```

In the [example with parallel reviews](examples/development/workflows/implement-heavy.toml) Codex checks the architecture and Claude checks performance. The author gets all the issues together. Once both models approve the code, Autopilot runs the project checks and creates a commit.

Your working branch stays as it was. [Save the commit before `clean`](docs/guide.md#run-result) and decide whether to apply it. To set this up in your own project, begin with [development by spec](docs/guide.md#accepting-a-result).

## What next

| Task | Where to begin |
| --- | --- |
| Build your own workflow | [Links, conditions and checks](docs/guide.md#building-a-graph) |
| Process a directory of files | [Queue and results](docs/guide.md#sources-and-documents) |
| Take assignments from Jira or another service | [A program as a source](docs/guide.md#a-program-as-a-source) |
| Get a checked commit | [An example without a model](examples/generate) or [development by spec](docs/guide.md#accepting-a-result) |
| Answer a question or continue after a failure | [Controlling a run](docs/guide.md#watching-and-continuing) |

`autopilot get` opens the help of the installed version. `autopilot get examples` shows ready projects with their files and commands. `AUTOPILOT_LANG=ru` switches the interface to Russian.

[Guide](docs/guide.md) · [Architecture](docs/architecture.md) · [Invariants](docs/invariants.md) · [Release](docs/release.md) · [MIT](LICENSE)
