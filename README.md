![Autopilot — one graph, every step](docs/assets/banner.webp)

# Autopilot

**English** · [Russian](README.ru.md)

Autopilot is a local CLI for automating repeatable workflows. Define a workflow once in TOML, on your own or with an AI agent, then run it for new tasks. Autopilot runs commands, calls agents, checks results and asks for your decision at the steps you choose.

You can automate invoice processing, report preparation and approval, or software development from a bug report to a verified Git commit.

## First run

Use Bash or Zsh on macOS (Apple Silicon), Linux or Windows (WSL 2). The demos use Python 3 and run offline without models or API keys. Only `git` and `conflict` need Git 2.36+.

```sh
(
  installer=$(curl -qfsSL --proto '=https' --proto-redir '=https' --connect-timeout 10 --max-time 60 \
    https://github.com/AlexanderGureev/autopilot/releases/latest/download/install.sh) &&
  printf '%s\n' "$installer" | sh &&
  "$HOME/.local/bin/autopilot" demo
)
```

Press `Enter` on `feature`. Two reviewers check a new `--json` option. One catches a bug in plain text output. Both review the fix before tests run.

![Running feature and inspecting the result in the demo gallery](docs/assets/demo.gif)

Press `p` for the plan or `g` for a hands-on exercise. During a run, `q` returns to the gallery and leaves the work running. Open results with `h` → `Enter`.

Try `invoices` next. Press `c` to save a copy and follow the commands on screen. Correct one invoice and run again to see which steps Autopilot reuses.

To reopen the gallery, run `~/.local/bin/autopilot demo`. You can also [set up the shortcut `ap demo`](docs/guide.md#the-ap-shortcut).

## Panel for Orca

If you work in Orca, install the [Autopilot plugin](https://github.com/AlexanderGureev/orca-autopilot). It shows the queue beside your work. Answer an agent, look at the changes and merge the result right there.

[![The plugin in Orca: the queue at work, a question from an agent and the checked result](docs/assets/orca.webp)](https://github.com/AlexanderGureev/orca-autopilot)

## Your project

- [Build a two-step workflow](docs/guide.md#building-a-graph) or browse the [examples](examples).
- [Connect Codex and Claude](docs/guide.md#connect-codex-and-claude) to a copy of `feature`.
- [Process files](docs/guide.md#sources-and-documents) or [import tasks from a service](docs/guide.md#a-program-as-a-source).
- [Create a checked Git commit](docs/guide.md#local-branch-queue) and [save it before cleanup](docs/guide.md#run-result).

**Public alpha.** Use trusted projects and providers. Programs run with your permissions and may send data to a model.

[Guide](docs/guide.md) · [Architecture](docs/architecture.md) · [Invariants](docs/invariants.md) · [Release](docs/release.md) · [MIT](LICENSE)
