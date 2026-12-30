# Autopilot guide

**English** · [Russian](guide.ru.md)

[Install](#installation-and-first-run) · [Graph](#building-a-graph) · [Agents](#agents-and-required-checks) · [Queue](#local-queue-and-inputs) · [Git](#local-branch-queue) · [Run controls](#watching-and-continuing) · [Simulation](#simulation-and-checks)

## Installation and first run

Use the [README quick start](../README.md#first-run) for the offline gallery. To install just the CLI, run this in Bash or Zsh.

```sh
url=https://github.com/AlexanderGureev/autopilot/releases/latest/download/install.sh
installer=$(curl -qfsSL --proto '=https' --proto-redir '=https' \
  --connect-timeout 10 --max-time 60 "$url") &&
printf '%s\n' "$installer" | sh
```

Release binaries support Apple Silicon and Linux, including WSL 2 (glibc 2.34+ on x86-64 or 2.39+ on ARM64).

**Public alpha.** Run only trusted projects. Programs have your permissions and can send data to providers. Keep credentials, answers and run history private.

### The ap shortcut

The installer puts the program in `~/.local/bin`. You can always open the guide with `~/.local/bin/autopilot get`.

To use the short commands in this guide, run the following in your terminal.

```sh
export PATH="$HOME/.local/bin:$PATH"
```

Your shell will now look for commands in the installation directory too. Try `ap get` or `ap demo`. If the installer reported that `ap` was taken, use `autopilot` in its place.

For Russian, run `export AUTOPILOT_LANG=ru`. To keep these settings in new terminals, add the desired `export` lines to your shell startup file (usually `~/.zshrc` for Zsh or `~/.bashrc` for Bash).

### Demo gallery

`ap demo` opens the gallery. Press `Enter` to start, `p` to preview, `h` for history and `c` for an editable copy. Demos require Python 3, plus Git 2.36+ for `git` and `conflict`. A preview creates a training project and can populate its local queue.

In the gallery, press `g` for an exercise. The copy screen shows the commands for your installation. For `invoices`, run the copy, change 95.00 to 90.00 in `inbox/INV-102.txt` and repeat from the add command. Only that invoice needs preparing again.

In a preview, `g` switches to the full plan and `j` to JSON. During execution, `q` returns to the gallery. Use `h` → `Enter` to follow a running job or read a finished result. There, `f` opens verified files, `w` shows the graph and attempts, and `i` shows paths and the Git commands to compare and save commits before cleanup.

In `agents` and `conflict`, use `ap demo NAME` to return. In their directories and copies, prefix commands with `./bin/demo-env`, including `./bin/demo-env ap resume --run ID`. This selects the simulator even if you have Claude installed.

## Building a graph

In an empty directory create [two files](../examples/checks). `autopilot.toml` defines operations. `workflows/checks.toml` connects them.

```sh
mkdir workflows
cat > autopilot.toml <<'TOML'
version = 2

[operations."project.format@1"]
kind = "command"
argv = ["/bin/echo", "format"]

[operations."project.test@1"]
kind = "command"
argv = ["/bin/echo", "test"]
TOML

cat > workflows/checks.toml <<'TOML'
version = 1

[[nodes]]
id = "format"
uses = "project.format@1"

[[nodes]]
id = "test"
uses = "project.test@1"
after = ["format"]
TOML
```

```sh
autopilot plan --workflow checks
autopilot run --workflow checks
autopilot status --workflow checks
```

`plan` checks types and links without running programs. `run` calls `/bin/echo` twice, in order. Expect two completed steps. This example needs only the CLI and a shell.

Give each node a unique `id` and set `uses` to an operation. Set `maxParallel` in `[execution]` to allow independent steps to run together. The default is 1.

| Goal | TOML |
| --- | --- |
| Wait for a step | `after = ["format"]` |
| Wait for a value and read it | `inputs.left = { from = "A.text" }` |
| Pass a constant | `inputs.topic = { value = "History" }` |
| Read a workflow input | `inputs = ["topic"]` at the root, then `inputs.topic = { from = "input.topic" }` |
| Run conditionally | `when = { from = "gate.text", eq = "yes" }` |
| Export a result | `report = { from = "combine.report" }` in `[outputs]` |
| Call a nested graph | `kind = "workflow"` and `workflow = "submission"` in an operation |

A skipped step has no outputs. Give its readers the same condition. `after` alone only sets the order.

Use `ap get examples NAME` for files and setup commands. In [research](../examples/research), try `ap plan --workflow research --input 'text=One two' --graph`. Strings after `=` are literal. Use JSON for other types.

To fix a broken link, check `ap get workflows research` and `ap get operations words@1`. The JSON diagnostic from `plan --json` names the file, node, field and available references.

### External program

Use `command` for a fixed `argv` and an exit code. With `external`, read one JSON request from stdin, send diagnostics to stderr and return one JSON reply on stdout with exit code 0. The [word counter](../examples/research/bin/analyse) reads `inputs.text`.

```toml
[operations."words@1"]
kind = "external"
argv = ["./bin/analyse", "words"]
inputs.text = { type = "string", minLength = 1 }
outputs.count = { type = "integer" }
```

```json
{"status":"completed","message":"Counting is done","outputs":{"count":6}}
```

Only `completed` returns outputs. Use `blocked` to ask a question and `failed` to report failure. See `ap get run --json` for the protocol.

- For a file, declare `{ type = "string", format = "artifact" }` on both ports. Read `inputs` and `previousOutputs` relative to `workspace`.
- When the request includes `artifactDir`, write `artifactDir/report.txt` and return `"report.txt"`. Other Git steps use worktree paths. Use regular files without symlinks or `..`.
- Set `timeout = "10m"` on a node to limit each attempt. List extra environment variable names in `env` under `[execution]`. They apply to all steps. Keep values out of TOML.

### Reusing a file

Set `reuse = true` only on deterministic `external` operations in a `local` queue. Use an executable project path such as `./bin/prepare`. In [documents](../examples/documents/autopilot.toml) preparation can reuse matching outputs. Delivery must run every time. Check `diagnostics.reuse` in `inspect --attempt`.

### Git packages

Declare trusted projects in `[packages]` and run `ap sync`. To see new versions first, run `ap sync --dry-run`. An open queue keeps the versions it was created with. Share `autopilot.lock` and `autopilot.vendor/` with the project for offline use. Only operations and workflows are imported. See `ap get examples packages`.

## Agents and required checks

Declare an agent in `[agents.NAME]` in `autopilot.toml`. Its `executor` selects the adapter and program (`codex`, `claude`, `agy` or `opencode2`). Configure the provider CLI and check its permissions. In a `kind = "agent"` operation, set `agent` to the name and supply an `instruction` or `skill`. Set `agent` in `[implementation]` for the built-in authors.

Use `ap get agents` for the list or `ap get agents NAME --json` for one definition. Both read only the root `autopilot.toml`. Package operations select agents within their own package. Their names carry the package prefix in the plan.

1. Give each reviewer `check = true`, the same `inputs.subject` and a boolean output `accepted`.
2. Set `maxRepairs = 1` on the author to allow one correction. Reviewers check the new version again. [Recheck](../examples/article/workflows/report-recheck.toml) passes earlier refusals to a separate check through `rejections`.
3. Put an `approval` step after the checks. Export its `subject` so only the approved version reaches the exporter.

### Connect Codex and Claude

In `ap demo` select `feature`, press `c` and save `autopilot-feature`. Sign in to [Codex CLI](https://github.com/openai/codex) and [Claude Code](https://github.com/anthropics/claude-code). In the copy's `autopilot.toml` declare the agents and replace `implement@1` and `review@1`. Keep the [graph](../examples/feature/workflows/feature.toml) and tests.

```toml
[agents.codex]
executor = "codex"
args = ["--sandbox", "workspace-write"]

[agents.claude]
executor = "claude"

[operations."implement@1"]
kind = "agent"
agent = "codex"
instruction = """
Write tasks.py under request.artifactDir for inputs.task. On repair read previousOutputs.script.value
relative to workspace and save the corrected script under the new request.artifactDir.
Run it to check both modes. Return outputs.script = "tasks.py".
"""
inputs.task = { type = "string", minLength = 1 }
outputs.script = { type = "string", format = "artifact" }

[operations."review@1"]
kind = "agent"
agent = "claude"
instruction = """
Review the script inputs.subject without editing it. inputs.mode names the output to check, json or text.
Return outputs.accepted. If it is false, list the issues in message.
"""
inputs.subject = { type = "string", format = "artifact" }
inputs.mode = { type = "string", enum = ["json", "text"] }
outputs.accepted = { type = "boolean" }
```

```sh
cd autopilot-feature
ap add 010-json.txt
ap plan
ap run
```

`workspace-write` lets Codex write in the job directory. `ap run` uses real model calls and can incur charges.

### Provider settings

Each entry in the agent’s `args` is one literal argument. Arguments can grant permissions and appear in the plan and process list. Keep secrets out. Check that the provider supports your `model` and `effort`. Autopilot selects each field independently, starting with the node, then the operation or `[implementation]`, then the agent. An omitted field uses the provider default.

**Moving an existing project.** Keep `version = 2`. Move `executor`, `args` and shared model settings from the operation or `[implementation]` to `[agents.NAME]`. Put `agent = "NAME"` in their place. Reuse one declaration for identical settings. Editing it affects every operation that refers to it, subject to individual overrides. To switch a subset of operations, change the reference in each one. If a node used to override `args`, give it a separate agent and operation as shown below. All `git.candidate@1` nodes share the operation selected by `integration.resolve`. A candidate has no separate arguments. Its `model` and `effort` apply only in the `Resolve` phase. Open runs keep their pinned definitions and build.

#### Model and reasoning effort

<details>
<summary>Codex with two effort levels · <code>ap plan --workflow reviews</code></summary>

```toml
# autopilot.toml
version = 2

[agents.codex]
executor = "codex"
model = "gpt-5.4"

[operations."review@1"]
kind = "agent"
agent = "codex"
effort = "medium"
instruction = "Review inputs.topic without editing and list the issues in message."
inputs.topic = { type = "string" }
```

```toml
# workflows/reviews.toml
version = 1

[[nodes]]
id = "docs"
uses = "review@1"
inputs.topic = { value = "Examples in the documentation" }

[[nodes]]
id = "logic"
uses = "review@1"
effort = "high"
inputs.topic = { value = "State transitions" }
```

</details>

#### Extra agent arguments

<details>
<summary>Antigravity with settings for just one step · <code>ap plan --workflow review</code></summary>

```toml
# autopilot.toml
version = 2

[agents.report]
executor = "agy"
args = ["--settings", '{"permissions":{"allow":["read_file(/tmp/report data)"]}}']

[agents.plain]
executor = "agy"
args = []

[operations."review@1"]
kind = "agent"
agent = "report"
instruction = "Review the document and report the issues."

[operations."plain@1"]
kind = "agent"
agent = "plain"
instruction = "Review the document and report the issues."
```

```toml
# workflows/review.toml
version = 1

[[nodes]]
id = "withAccess"
uses = "review@1"

[[nodes]]
id = "plain"
uses = "plain@1"
```

</details>

#### OpenCode 2

When using `effort`, also set `model`. Keep the two values separate. Keep the session and its directory for answers and repairs.

<details>
<summary>OpenCode with a placeholder model · <code>ap plan --workflow opencode-review</code></summary>

```toml
# autopilot.toml
version = 2

[agents.opencode2]
executor = "opencode2"
model = "acme/review"

[operations."review@1"]
kind = "agent"
agent = "opencode2"
effort = "medium"
instruction = "Review request.inputs.topic without editing and write the conclusion to outputs.text."
inputs.topic = { type = "string" }
outputs.text = { type = "string" }
```

```toml
# workflows/opencode-review.toml
version = 1

[[nodes]]
id = "docs"
uses = "review@1"
inputs.topic = { value = "Examples in the documentation" }

[[nodes]]
id = "logic"
uses = "review@1"
effort = "high"
inputs.topic = { value = "State transitions" }
```

</details>

## Local queue and inputs

A direct `ap run --workflow checks` runs in the project root. In a queue each local job has its own directory. In the [checks project](../examples/checks) start with an empty queue.

```sh
ap add --workflow checks --dry-run
ap add --workflow checks
ap add --workflow checks --after J1
ap queue
ap plan
ap run
ap inspect J2
```

`--after J1` makes the second job wait for the first to succeed. Without it, priority only decides which ready job goes first. Use `ap move J2 --first` to raise priority or `ap remove J2` to remove a waiting job with no dependents.

The first `add` pins the definitions and CLI. A running queue can start new jobs immediately. If a reply is lost, check `ap queue` before repeating a manual `add`.

### One report for a list

Use `foreach = { from = "search.competitors", as = "company" }` on an `agent` or `external` step to process a typed array. Results keep input order. A list known at planning time can also repeat a `workflow`. See [competitors](../examples/competitors/workflows/competitors.toml).

## Sources and documents

In [documents](../examples/documents) a `files` source reads `inbox/`. For each regular file use `file` for an artifact, `text` for UTF-8 up to 128 KiB or `path` for the name. The copy script uses Perl, JSON::PP and File::Copy.

```sh
ap available --source documents
ap add --source documents --all --dry-run
ap add --source documents --all
ap plan
ap run
ap inspect J1 --json
```

Use a source key for `add` and a job ID for `--after`, `move` or `remove`. `--all` skips unavailable records. `add` reads the inputs again and saves them with the job.

### A program as a source

In [issues](../examples/issues) a script lists tasks in tracker order. **Even `available` and `add --dry-run` execute the source** and may use the network. Keep the program read-only. `run` uses the saved records.

```toml
[sources.jira]
adapter = "external"
argv = ["./bin/read-issues", "ready"]
workflow = "fix"
inputs.issue = { from = "key" }
inputs.prompt = { from = "text" }
```

<details>
<summary>Source reply and available tasks</summary>

Exit with code 0 and print one JSON document.

```json
{"version":1,"items":[{"key":"Z-101","text":"Check a 10% coupon on a 100 order."},{"key":"QA-7","text":"Check the same order without a coupon."},{"key":"A-20","text":"Find the same product with spaces and mixed case."},{"key":"UI-4","text":"Check the hint and checkout button for an empty cart."},{"key":"DOC-3","text":"Compare the refund example with the 14-day policy."}]}
```

```text
$ ap available
Source jira · local · records 5
Available 5 · assigned 0 · obstacles or changes 0

Key    State
Z-101  Available
QA-7   Available
A-20   Available
UI-4   Available
DOC-3  Available
```

</details>

### Snapshot and replacement

Preview a corrected input with `ap add KEY --replace --dry-run`. After dispatch only a failed `local` file can be replaced. Stop the run and verify the effects first. If `replace-assignment` asks for approval, repeat `ap add KEY --replace` **after approval and before `resume`**. The job keeps its ID and dependencies. See `ap get examples drawings`.

## Local branch queue

Use Git 2.36+ on a local branch. Set `queueWorkspace = "git"` in `[execution]` and `verify` in `[git]`. Commit the project files and script permissions. For a model-free trial, follow `ap get examples generate` to prepare a separate repository.

```sh
ap add --workflow generate --dry-run
ap add --workflow generate
ap plan --graph
ap run
ap status --json
```

The first `add` pins the base commit. Authors work in separate worktrees. Autopilot checks each commit on a clean copy, integrates one ready job at a time and checks any new merge commit. Use `--after` for a required order.

- On a conflict, correct the named integration worktree without committing. Review `recheck-integration` before approving.
- Set `[[milestones]]` with `every` and `workflow` to run an audit before the next group of jobs.
- In Git a dynamic `foreach` group shares a temporary worktree from the job base. Use it before `git.snapshot` or in a job without delivery. Only declared outputs cross back into the job.

### Worktrees and exported files

Autopilot can remove worktrees and ignored files as soon as a job or audit succeeds. To keep a file, declare an `artifact` output and expose it in the graph's `[outputs]`. Copy it from the path in `ap inspect J1` before cleanup.

### Accepting a result

Use [implement](../examples/implement/autopilot.toml) with Codex or [publish](../examples/specs) without a model. A `specs` source passes `path` to the required author. Start `spec/actual/010-label.md` with a TOML header.

```markdown
+++
format = 1
depends = []
ownerCriteria = [2]
+++

# 010. Product name

1. label.txt holds the line Autopilot.
2. The owner confirms the spelling of the name.
```

Use full task IDs in `depends` and numbered criteria in `ownerCriteria`. Keep empty lists explicit. Commit the spec, then run `ap available` and `ap add 010 --with-deps --dry-run`. Check the dependencies before `ap add 010 --with-deps`, `ap plan` and `ap run`.

For external delivery, move only this spec to `spec/archive/`, preserving its name, bytes and mode. Add `010-label-log.md` there with a `+++` header containing `format = 1` and `state = "completed"`. Record evidence for each item and the overall check.

For `accept-criteria` open `ap show Q`. Compare both documents, the item numbers and both commit hashes. The owner decides on that candidate.

### Independent commits

In [independent](../examples/generate/workflows/independent.toml) `deliver` takes `verify.commit` directly. Each job starts from the queue base and produces its own commit outside the series. See `data.jobs[].accepted` in `ap status --json`.

### Run result

**Your working branch stays unchanged.** In `ap status --run ID --json` check `data.gitResult` for the series, including `complete`, `resultSha` and `diff`. A failure after acceptance can leave a partial result. For one job see `data.delivery` in `ap inspect J1 --run ID --json`.

Run `ap clean --run ID --dry-run` to list all commits. Before cleanup, save each wanted SHA under a separate branch name.

```sh
git branch NAME FINAL_SHA
```

To apply the series, check the target branch, HEAD and `git status --short`. On a clean branch run `git merge --ff-only FINAL_SHA`.

## Watching and continuing

Find `ID` with `ap history` in the project. Read by ID from any directory. Control the run from the original workspace.

| Goal | Command |
| --- | --- |
| See progress and waits | `ap status --run ID` or `ap watch --run ID` |
| Inspect a step | `ap inspect J1/words --run ID` |
| See an attempt's inputs, outcome and decision | `ap inspect --run ID --attempt A --json` |
| Follow its log | `ap logs --run ID --attempt A --follow` |
| See event order | `ap events --run ID --timeline` |
| Wait for attention | `ap wait --run ID` |
| Pause new steps | `ap pause --run ID` |
| Interrupt active steps | `ap stop --run ID` |
| Reconcile and continue | `ap resume --run ID` |
| End permanently and keep history | `ap cancel --run ID` |

Use the `attemptId` from `inspect` for `A`. In `run`, `q` leaves work in the background. In `watch` it closes the view.

<details>
<summary>All terminal keys</summary>

| Mode | Keys | Action |
| --- | --- | --- |
| View | `↑↓` | Select a job or a step, scroll the text |
| View | `Enter` | Open the graph of a job, then the session of a step. On a group, collapse or expand it. Also → |
| View | `Esc` | Go one level up, cancel the input or the reading of a source. Also ← |
| View | `g` | Go to the active step and follow it |
| View | `?` | Open the question, again for the next one |
| View | `Enter` | In an agent session show or hide single calls |
| View | `[ ]` | In a session choose a neighbouring attempt |
| View | `G` | In a session return to the end of the last attempt |
| View | `h` | Open the help |
| Control from the project | `Enter` | Type and send an answer, or confirm one retry with resume when offered |
| Control from the project | `a` | Select approval, including resume if shown. Enter confirms |
| Control from the project | `r` | Reject the version shown. Enter confirms |
| Control from the project | `p` | Suspend or continue the dispatch of new steps |
| Control from the project | `s` | Review a stop. Enter interrupts current steps, Esc goes back |
| Control from the project | `c` | Choose permanent cancellation with or without cleanup |
| Control from the project | `R` | Open the step’s question or retry proposal. Choose a session with 1 or 2, then press Enter to confirm |
| Control from the project | `:` | Enter switch, a queue command or a file answer |
| Commands | `:add 010` | Preview an addition, jobs may be dispatched at once |
| Commands | `y` | Confirm the previewed addition or switch |
| Commands | `:move J2 --first` | Raise the priority |
| Commands | `:remove J2` | Remove a job without consumers |
| Commands | `:answer ID --file PATH` | Answer an open question from a file |
| Driver | `Ctrl+C` | Stop with a chance to resume |
| Driver | `q` | Continue in the background and free the terminal. Return to the view with ap watch |
| Observer | `q` | Close the view. For an observer Ctrl+C also leaves the work active |

</details>

### The owner's answer

1. Run `ap inbox --run ID`, then `ap show Q --run ID` with the request ID. Check the subject and version.
2. Send text with `ap answer Q --run ID --file -` and finish with Ctrl+D. For approval use `ap answer Q --run ID --approve` or `--reject` only on the owner's decision. The executor sees the answer.
3. Resolve `remainingRequests` and [replacements](#snapshot-and-replacement) first. If `needsResume` is true, run `ap resume --run ID`. On `stale_request` reopen the inbox.

### After a failure

Check `attention` and `nextRead` in `ap status --run ID --json`. If the outcome is unknown, verify files and external services before retrying. **A retry can repeat a charge or publication.**

For an external program use `resume` and check the inbox. For an agent press `R` on the step or run `ap retry STEP --run ID` with its full path. An open question takes precedence. Otherwise review the cause and the next agent. The first option is selected. Choose with `1` or `2`, then press Enter to confirm or Esc to cancel. Outside the terminal each choice has its own command. After a pause or stop, other work can resume too.

**Continue session** asks the provider for the same conversation. It can be offered even after a failed first turn. Preview reads saved evidence only. If the provider reports that the session is lost, the step fails and a new session needs another decision. **New session** keeps the working files, current task, inputs, feedback and active answers. It starts without the previous conversation ID or private provider logs. The agent may review the work again. A new session is the only option without a confirmed address for the next provider.

For example, set `run` and `step` to the run ID and full path. This example uses `jq`. Exit 3 can also mean a question. In that case use `answer`.

```sh
offer=$(ap retry "$step" --run "$run" --json) || test "$?" -eq 3
printf '%s\n' "$offer" | jq '.data | {reason, nextAgent, resolution, nextRead, sessionChoices}'
```

When both tokens are present, the following sends only the owner's choice of a **new** session. To continue instead, select `continue` in the filter. On `version_conflict` read the proposal again and obtain a new decision.

```sh
token=$(printf '%s\n' "$offer" | jq -er '.data.sessionChoices[] | select(.mode == "new") | .confirmation') &&
  ap retry "$step" --run "$run" --confirm "$token"
```

**Orca clients** should show Continue session and New session in `data.sessionChoices` order, using the selected entry's `confirmation`. Diagnostics opens `nextRead` without submitting work. Handle a question as a question. If a pinned build returns only `data.confirmation`, show only Retry. On current builds that field is the first option's token. Never infer options from provider names or errors. In `events`, `sessionMode` records the choice and `resume` refers to the run. Compare `requestedSession` with the confirmed `session` in `inspect --attempt`.

#### Switching agents

Switching providers before admission withdraws an approved continuation. Check `steps[].continuationRevoked` and run the proposed `nextStep` to review the original failure. Closed reservations stay in the history.

If an agent runs out of quota, preview a replacement. Check the arguments and permissions, then record the change. Review the new retry proposal and use its token only with the owner's consent. Reset while the run is still open to return all matching steps to their planned agents.

```sh
ap get agents
ap switch codex --from agy --run ID --dry-run
ap switch codex --from agy --run ID
ap switch --step J1/impl --model MODEL --effort high --run ID
ap retry J1/impl --run ID --json
ap retry J1/impl --run ID --confirm TOKEN
ap switch --reset --from codex --run ID
```

`--from` matches the name of the next agent. Narrow it with `--operation review@1` or `--step J1`. Either selector works on its own. A group such as `J1/read` covers later lists too. A specific dynamic member such as `J1/read/0` keeps its choice only until the list changes. A settings-only change requires one agent name. Naming an agent loads its current project declaration. For the original name, operation and node overrides still apply. Command options take precedence. Arguments always come from the declaration.

The rule covers later jobs in this run. Completed work stays accepted and admitted attempts keep their agent. A new provider receives the same workspace, inputs, unfinished turn, feedback and relevant history with active answers. Provider sessions and raw diagnostics stay private to the provider. Changing settings alone preserves a confirmed session. Switching starts no work. Follow `nextStep` if the driver is absent. In `watch`, use `:switch codex --from agy` and confirm with `y`.

Both switch previews and writes require the selected programs. Planning, previewing additions and adding before the start work without them. Starting and adding work to a started queue check the effective programs. Model availability is unchecked. See `nextAgent` in `inspect --json` and `nextRetry` for a changed retry policy.

#### Automatic retries

Off by default. In `[execution]` use `retry = { limit = 2, delay = "30s", on = ["unstarted"] }` for temporary failures before start. A node replaces the whole rule. See `ap get plan --json` for supported causes.

### Notifications

In `[notifications]` set `channels = ["terminal", "desktop"]` and optionally `longRunningAfter = "45m"`. The threshold only sends a notification. Background runs lose the terminal channel. Linux desktop alerts need `notify-send`.

### Operator commands

`ap get commands` lists commands. `ap get COMMAND --json` includes schemas. `ap run --json` writes the plan to stderr and a report to stdout. For `status --json` look for `data.state = "succeeded"` and `active = false`. Exit code 0 for `status` confirms only that the read succeeded.

| Exit | Meaning |
| --- | --- |
| 0 | Command succeeded |
| 1 | Execution or environment error, timeout or scenario mismatch |
| 2 | Invalid request or project, stale decision or version conflict |
| 3 | Decision, continuation or simulation input required |
| 4 | Run cancelled or cleanup declined |

### History and cleanup

**Cleanup is permanent.** Save [commits](#run-result) and files, close observers, then run `ap clean --run ID --dry-run`. Check `preserve` and `artifacts` before `ap clean --run ID`. For interrupted cleanup, preview again and follow `nextCommand`. Keep worktrees intact until ownership and changes are clear.

## Installation and storage

`autopilot update` updates a managed installation on its selected channel. `ap get update` describes `stable` and `nightly`. To build locally, run `cargo fetch --locked` then `cargo build --release --locked --offline`. The binary is `target/release/autopilot`.

Keep state (`~/.local/state/autopilot`) and builds (`~/.local/share/autopilot`) together. If using XDG paths, check both `XDG_STATE_HOME` and `XDG_DATA_HOME`. On a storage error, preserve the database, builds and worktrees. Check the paths before making changes.

### Restoring a build

Each saved run uses its pinned binary. Restore the exact executable named in the error from a backup or a platform archive verified against `SHA256SUMS`. Check the binary's SHA-256. Restore `versions/<version>-<sha256>/` including its `owner` file under the data directory. Leave the current link intact and check `data.build` in `ap status --run ID --json`.

## Simulation and checks

In [checks](../examples/checks) run `ap simulate --workflow checks`. No programs start. Exit 3 means a reply is missing. See `data.waitingFor` in JSON. To simulate success, save `checks.json` and run the command below.

```json
{"format":1,"nodes":{"format":[{"exit":0}],"test":[{"exit":0}]}}
```

```sh
ap simulate --workflow checks --answers checks.json --json
```

For a built-in scenario run `ap simulate --scenario parallel-review --seed 42 --json`. `ap get simulate` lists scenarios and sample answers.

[Architecture](../docs/architecture.md) · [Invariants](../docs/invariants.md) · [Release](../docs/release.md)
