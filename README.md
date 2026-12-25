![Autopilot — one graph, every step](docs/assets/banner.webp)

# Autopilot

**English** · [Russian](README.ru.md)

Autopilot runs commands and AI agents on your machine. In TOML you say which steps go one after another, which can run in parallel and where your consent is needed.

![A recording of ap demo: a reviewer returns the work with an issue, the developer fixes it, the checks pass](docs/assets/demo.gif)

The recording adds a `--json` flag to a script. Two reviewers check it in parallel, and one of them notices that the plain output is broken. The developer fixes the bug, both reviewers check the new version, and only then do the tests run. The recording plays at 1.5× speed.

**Public alpha.** Programs work with your rights and may send data to a model. Use only trusted projects and providers. Before an update check that the [storage is compatible](docs/guide.md#moving-to-format-7).

## First run

You need macOS or Linux (including WSL 2) and Python 3. Run this in Bash or Zsh.

```sh
curl -fsSL https://github.com/AlexanderGureev/autopilot/releases/latest/download/install.sh | sh
export PATH="$HOME/.local/bin:$PATH"
ap demo
```

`ap demo` creates the directory `autopilot-demo` and runs the example from the recording in it. It takes about 25 seconds. A [script](examples/feature/bin/agent) plays the developer and the reviewers, so no model or API key is needed.

`Enter` opens the messages of a step, `q` leaves the work in the background. To return, run `ap watch` in `autopilot-demo`. When it is done, `ap inspect J1` shows all the attempts and the path to the checked script.

If the name `ap` is taken, write `autopilot`. [Requirements and a stricter installation](docs/guide.md#installation-and-first-run).

## Connect Codex and Claude

Install [Codex CLI](https://github.com/openai/codex) and [Claude Code](https://github.com/anthropics/claude-code) and sign in to both. In `autopilot-demo/autopilot.toml` replace the blocks `implement@1` and `review@1`. Now Codex writes the code and Claude reviews it.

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
cd autopilot-demo
ap add 010-json.txt
ap run
```

The run uses the limits of your subscriptions. Without repairs it makes three model calls, which took 79 seconds for us.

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
