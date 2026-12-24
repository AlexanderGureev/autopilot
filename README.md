![Autopilot — one graph, every step](docs/assets/banner.webp)

# Autopilot

**English** · [Russian](README.ru.md)

Autopilot runs commands and AI agents on your machine. In TOML you say which steps go one after another, which can run in parallel and where your consent is needed.

For example, a script needs a list of tasks as JSON. You write the prompt "Add a `--json` flag to the `list` command. Without the flag keep the output as it is".

```text
                                 ┌─→ Codex review ──┐
Task → Prompt → Implementation ──┤                  ├─→ Static checks → Commit
                                 └─→ Claude review ─┘
```

In the [example with parallel reviews](examples/development/workflows/implement-heavy.toml) Codex checks the architecture and Claude checks performance. If there are issues, the author gets them together. After the repair both models check the code again.

Autopilot starts the project checks only after both models approve. If the checks pass, you get a commit. Your working branch stays as it was. [Save the commit before `clean`](docs/guide.md#run-result) and decide whether to apply it.

**Public alpha.** Programs work with your rights and may send data to a model. Use only trusted projects and providers. Before an update check that the [storage is compatible](docs/guide.md#moving-to-format-6).

## First run

Install the latest stable version on macOS or Linux (including WSL 2). Run the whole block in Bash or Zsh.

```sh
url=https://github.com/AlexanderGureev/autopilot/releases/latest/download/install.sh
installer=$(curl -qfsSL --proto '=https' --proto-redir '=https' \
  --connect-timeout 10 --max-time 60 "$url") &&
printf '%s\n' "$installer" | sh &&
export PATH="$HOME/.local/bin:$PATH" &&
autopilot --version
```

Download the examples and run [developer](examples/developer). You need Git and Python 3, but no model.

```sh
git clone --depth 1 https://github.com/AlexanderGureev/autopilot.git
cd autopilot/examples/developer
autopilot run --workflow developer --input prompt=Hello
```

A screen with the progress opens. The `describe` step works for about five seconds, then the screen closes and `title = "Hello"` stays in the terminal.

Now run two commands in order. Go to [examples/checks](examples/checks) with `cd ../checks`. If you only have the CLI, [create the two files in an empty directory](docs/guide.md#first-run).

```sh
autopilot plan --workflow checks
autopilot run --workflow checks
autopilot status --workflow checks
```

`plan` shows `format → test`. Both commands just print their names. **✓ Completed** means that both passed. To use your own checks, replace `argv` in [autopilot.toml](examples/checks/autopilot.toml). The order is set by `after` in [workflows/checks.toml](examples/checks/workflows/checks.toml).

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
