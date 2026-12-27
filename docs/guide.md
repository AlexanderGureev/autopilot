# Autopilot guide

**English** · [Russian](guide.ru.md)

`plan` checks a graph. `run` starts it. `status` shows the result or the reason it stopped.

| I want to | Go to |
| --- | --- |
| Try it without Git or models | [Installation](#installation-and-first-run) · [First run](#first-run) · [Examples](#three-working-examples) |
| Build my own workflow | [Graph](#building-a-graph) · [Program](#external-program) · [Agents and checks](#agents-and-required-checks) |
| Process several jobs | [Queue](#local-queue-and-inputs) · [Files](#sources-and-documents) · [Tracker](#a-program-as-a-source) · [Replacement](#snapshot-and-replacement) |
| Keep changes in Git | [Setup](#local-branch-queue) · [Specs](#accepting-a-result) · [Saving the commit](#run-result) |
| Find out what a run is doing | [State and answers](#watching-and-continuing) · [Failure](#after-a-failure) · [Cleanup](#history-and-cleanup) |
| Update the CLI | [Moving to format 8](#moving-to-format-8) · [Restoring a build](#restoring-a-build) |
| Automate checks | [JSON and exit codes](#operator-commands) · [Simulation](#simulation-and-checks) |

**Public alpha.** There is no shared server and no sandbox. Programs work with your rights and may send data to a model. Share only checked TOML, scripts and permitted inputs. Do not share the history, answers or keys.

## Installation and first run

macOS, Linux or [WSL 2](https://learn.microsoft.com/en-us/windows/wsl/install). Linux needs glibc 2.39 or later on ARM64 and 2.34 or later on x86-64. Version 2.35 may print warnings. `getconf GNU_LIBC_VERSION` shows your version. New releases have no build for Intel Macs, 1.4.0 is the last one with it. A Git queue needs Git 2.36 or later.

The command goes to `~/.local/bin`, the builds to `~/.local/share/autopilot` and the runs to `~/.local/state/autopilot`. These standard directories may be links, while links inside Autopilot's own directories are forbidden. Both the installer and the CLI choose an absolute `XDG_DATA_HOME` or `XDG_STATE_HOME` when it already contains `autopilot` or when the corresponding `~/.local` directory does not yet exist; otherwise the standard path stays in use. State and builds form one kit and cannot be mixed across different roots. Below the usual paths are given.

To install the latest stable version for the first time, run this block in Bash or Zsh. **If you already have runs, [check the storage format](#moving-to-format-8).**

```sh
url=https://github.com/AlexanderGureev/autopilot/releases/latest/download/install.sh
installer=$(curl -qfsSL --proto '=https' --proto-redir '=https' \
  --connect-timeout 10 --max-time 60 "$url") &&
printf '%s\n' "$installer" | sh &&
export PATH="$HOME/.local/bin:$PATH" &&
autopilot --version
```

`ap` is the short name of `autopilot`. If it is taken, use the full one. For new windows add `~/.local/bin` to PATH as the installer suggests.

### Interface language

The terminal speaks English by default. `AUTOPILOT_LANG=ru` switches help, messages and the `watch` screen to Russian. Add the line to your shell profile to keep the choice.

```sh
export AUTOPILOT_LANG=ru
```

JSON, the plan and the run journal are the same in every language, so scripts and colleagues read the same facts. The words of programs, agents and the system stay as they were written. The short reason of a failure comes from the journal and may be in English.

### First run

For a one-paste install and live launch in Bash or Zsh (without downloading a source archive or editing your shell profile), use the [quick start in the README](../README.md#first-run). It checks `"$HOME/.local/bin/autopilot" demo feature --help` before opening the gallery so an older release stops cleanly with an explanation instead of calling legacy `demo`.

When the CLI is already installed, run `ap demo` and press `Enter` (`autopilot demo` if `ap` is taken, `"$HOME/.local/bin/autopilot" demo` if `~/.local/bin` is not in `PATH`, and prefix with `AUTOPILOT_LANG=ru` for Russian without changing your profile). Demos need Python 3 (Git 2.36+ only for `git` and `conflict`), run offline with local simulators and no models or API keys, and save real training files under `demos/NAME/VERSION-SHA256` in the Autopilot data directory and `~/.local/state/autopilot`.

`ap get demo` shows the demos available in the installed version. In this release the gallery starts on `feature` and continues with `agents`, `issues`, `team`, `competitors`, `newsroom`, `invoices`, `recovery`, `git` and `conflict`. `ap demo NAME` opens a demo directly (`ap get examples NAME` shows its files, copy commands and `ap plan`). Without a terminal or with `--json`, the default is `feature`. An open run prevents a duplicate and the error gives its ID.

In `ap get demo --json`, `data.demos` lists the names, required programs, local clients, approval or answer requirements and direct inputs or expected jobs. Press `p` to create a training project and inspect its checked plan before starting (a direct preview leaves history untouched; a queue preview reads local sources and adds jobs). Inside the plan, use `g` for the full plan, `j` for JSON or `Esc` to return without starting. During a run, `q` returns to the gallery while work continues in the background; reopen `ap demo` from any directory. After completion, `Enter` repeats the demo and `h` keeps history and results until targeted cleanup (`f` opens verified files, `i` shows paths and the run ID, `w` opens the graph, attempts and sessions). Press `c` to save an independent copy for editing.

In `agents` and `conflict`, local simulators stand in for `claude`. Return with `ap demo agents` / `ap demo conflict`, or run commands in their directories and saved copies through `./bin/demo-env` (including continuing after exit with `./bin/demo-env ap watch --run ID`, `./bin/demo-env ap answer Q --run ID --text "..."`, `./bin/demo-env ap resume --run ID` and `./bin/demo-env ap retry STEP --run ID`) so an installed `claude` CLI is never invoked. Connect real models only in an explicitly saved copy (real model calls use your subscription or API budget): [replacing the script with Codex and Claude](../README.md#connect-codex-and-claude).

To build a graph yourself, go to [examples/checks](../examples/checks), or save both TOML files from `autopilot get examples checks` in an empty directory without the marker lines.

<details>
<summary>Create both files with one paste in an empty directory</summary>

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

</details>

```sh
autopilot plan --workflow checks
autopilot run --workflow checks
autopilot status --workflow checks
```

`plan` shows `format → test` without starting anything. `run` calls `/bin/echo` twice. In `status` expect **✓ Completed** and **2 of 2**. After a success the next `run` does everything again.

### Three working examples

Start each example in a directory of its own. Its card has the files and the `chmod` commands. With `--json` the texts are listed by path in `data.files`.

| Task | Card | What to check |
| --- | --- | --- |
| Development | [`ap get examples developer`](../examples/developer) | One graph takes its assignment from a `prompt` and from a file. Compare `title` in `inspect` |
| Research | [`ap get examples research`](../examples/research) | Expect 6 words and 2 lines for `monday.txt`. The export waits for your consent |
| Drawings | [`ap get examples drawings`](../examples/drawings) | An SVG and a PDF give two separate `report.json` files. In J3 a damaged PDF has to be replaced |

`ap get examples` lists all examples and `ap get commands` all commands. `ap get add` and `ap add --help` are the same.

In the commands below replace `ID` with a `runId` from `ap history`, `J1` with a job ID from `ap queue` and `Q` with a `requestId` from `ap inbox`.

## Building a graph

A [project](../examples/checks/autopilot.toml), version 2, declares operations and limits. A [workflow](../examples/checks/workflows/checks.toml), version 1, declares the `[[nodes]]` steps. Every step needs a unique `id` and a `uses` reference to a version of an operation. The name `input` is reserved.

| What you need | How to write it |
| --- | --- |
| Set the order | `after = ["format"]` |
| Wait for a result and read it | `inputs.left = { from = "A.text" }` |
| Accept an input of the graph | `inputs = ["topic"]` at the root, `inputs.topic = { from = "input.topic" }` in a node |
| Pass a constant | `inputs.topic = { value = "History" }` |
| Run on a condition | `when = { from = "gate.text", eq = "yes" }` |
| Return a result of the graph | `report = { from = "combine.report" }` in `[outputs]` |
| Nest another graph | An operation with `kind = "workflow"` and `workflow = "submission"`. Its outputs are available after the whole call succeeds |

A false `when` skips the node. The next step with `after` may continue, but a required `from` that reads a skipped output is an error. [Give the source and its reader the same condition](../scenarios/workflows/conditions.toml).

### How to find an operation and fix a reference

In an empty directory open `ap get examples research --json`. Save [autopilot.toml](../examples/research/autopilot.toml) and [workflows/research.toml](../examples/research/workflows/research.toml) from `data.files` under the given paths. These two files are enough for a check and a simulation. The schemas of the project, the graph and the plan are in `ap get plan --json`, the program protocol is in `ap get run --json`.

```sh
ap get workflows
ap get workflows research --json
ap get operations words@1 --json
ap plan --workflow research --input text=Notes
```

In the graph card `data.nodes.words` gives `words@1`. In the operation card `data.outputs.count` has an integer type. `ap get operations` lists all operations. A nested call takes one line in `data.nodes`, and the operation card names the nested graph in `data.workflow`. The `data.uses` field of a graph card lists the operations that call this graph.

In your copy change `words.count` to `words.coutn` and run `ap plan --workflow research --input text=Notes --json`. The command exits with code 2 and `error.code = "invalid_project"`. `error.diagnostic` holds what you need to fix it.

```json
{
  "kind": "unknown_output",
  "file": "workflows/research.toml",
  "node": "combine",
  "field": "inputs.words",
  "received": "words.coutn",
  "available": ["words.count"]
}
```

Find the node with that `id` in `file` and check `received` in its `inputs.words.from`. Choose a suitable reference from `available`, save `words.count` and repeat the plan. List indexes in `field` start from zero. The options show the names in the context of the error. The next `plan` checks that the types match. If the list is empty for `unknown_operation`, check `[operations]` in `autopilot.toml` or the list of built-in operations you got earlier. The catalogue needs every TOML on disk to be valid. An active queue may use pinned definitions.

In a plan `lines ∥ words → combine` means that the join waits for both branches. The branches may run in parallel within the resources and `maxParallel`. The order of neighbouring lines is not a dependency. `◇` marks an owner decision and `↩` a return with a limit. Nested steps are shown with full paths. Add `--graph` for collapsible Markdown. In the full plan from `--json` look up a definition by the key `data.nodes.ID.uses` in `data.definitions`. The final settings of a call are in the step itself. A step without a parent or a condition has no `parent` or `when` field.

`plan` checks links, types and the inputs you passed. Whether programs are in PATH and what they return is checked during execution. Without answers `ap simulate --workflow research --input text=Notes --json` stops before the first program result with code 3. The step is in `data.waitingFor.action.nodeId`. For details see `ap get simulate`. A plan and a simulation start no programs and leave no run in the history. For a Git job check the queue proposal with `ap add --workflow developer --input prompt=Manual --dry-run` in a prepared [developer project](../examples/developer).

### External program

For a fixed `argv` and a check by exit code use `command`. To exchange JSON over stdin and stdout choose `external`. [An example in Python](../examples/research/bin/analyse) counts words.

<details>
<summary>Declaring the operation and the reply format</summary>

```toml
[operations."words@1"]
kind = "external"
argv = ["./bin/analyse", "words"]
inputs.text = { type = "string", minLength = 1 }
outputs.count = { type = "integer" }
```

The program reads one UTF-8 JSON document from stdin. It has `version = 1`, `runId`, `jobId`, `nodeId`, `attemptId`, `workspace` and `inputs`. Return one reply on stdout and write diagnostics to stderr.

```json
{"status":"completed","message":"Counting is done","outputs":{"count":6}}
```

Code 0, a non-empty `message` and an exact match with the ports are required. Only `completed` returns results. `blocked` asks a question and `failed` reports a refusal. The exchange schemas are in `ap get run --json`.

</details>

<details>
<summary>A repeated turn and files</summary>

- After a question the same inputs come with `requestId` and `answer`. On a repair they come instead with `previousOutputs`, which holds revisions and values, and with `repair`, which holds the author's `attemptId`, the `output`, the reviewer's `nodeId` and the `message`. A new turn has its own ID.
- For a file declare `{ type = "string", format = "artifact" }` on both ports. Each reader gets a separate copy. Read paths in `inputs` and `previousOutputs` relative to `workspace`. A plain string is passed literally.
- In a direct run, a `local` queue, or a Git dynamic `foreach` group, an `external` or `agent` request with a file output includes `artifactDir`. It points from `workspace` to an empty directory for this attempt. Use the new path on every retry, answer and repair. Other Git steps resolve output paths relative to the worktree root.
- Return a path to a regular file without `..` or symlinks. For `<artifactDir>/preview/result.txt` return `preview/result.txt`. If one file cannot be read, the whole response fails. Autopilot removes the temporary directory after saving the files. Copy the result from the path in `ap inspect` before `clean`.
- In an existing local script replace `Path("result.txt").write_text(text)` with a write under `artifactDir`. Keep the short name in the response. A file in the workspace root will fail capture.

```python
import json
import sys
from pathlib import Path

request = json.load(sys.stdin)
text = request["inputs"]["text"]
(Path(request["artifactDir"]) / "result.txt").write_text(text, encoding="utf-8")
print(json.dumps({"status": "completed", "message": "Saved", "outputs": {"file": "result.txt"}}))
```

- The process gets `AUTOPILOT_OUTPUT_DIR` for logs and receipts and [a part of your environment](#environment-of-programs). Stay in the process group so that it can be stopped properly. `AUTOPILOT_ROLE=executor` blocks accidental control commands. A program with an external effect has to recognise a repeat itself.

</details>

### Reusing a file

In [documents](../examples/documents/autopilot.toml), `prepare@1` normalizes line endings and `send@1` appends the file to a local outbox. From a fresh copy of `ap get examples documents`, try the [send workflow](../examples/documents/workflows/send.toml).

```sh
chmod +x bin/prepare
ap plan --workflow send --input document=inbox/sample.txt
ap run --workflow send --input document=inbox/sample.txt
ap run --workflow send --input document=inbox/sample.txt
ap inspect --run RUN_ID --attempt 1:prepare:1 --json
cat outbox
```

Replace `RUN_ID` with the second run ID. Only the preparation declares `reuse = true`. **Marking a side effect can skip a required delivery.** You promise identical outputs for identical declared data and permission to skip the call entirely. Pass meaningful file names, configuration, interpreter, tool and library versions as inputs. Avoid dependencies on time, the network, secrets, temporary paths, run IDs and implicit state. Autopilot does not analyze your code. An `after` edge only sets the order.

Use an `external` operation with inputs, outputs and an executable project path such as `./bin/prepare` in `argv[0]`. Links, PATH lookup, parent paths and absolute interpreters are excluded. Use it in direct workflows or local queues, including individual nested calls and each member of a `foreach`. Checks, approvals, Git work, agents, answers, repairs, retries and reconciliation always follow their own rules. Keep required exports and side effects in separate unmarked steps.

The plan shows `programSha256`. A new run with changed code computes again. An open run keeps its original hash from creation or the first addition of this operation. Restore that file to continue. To force computation set `reuse = false` or remove the field and start a new run.

The newest successful run of the same build in this project supplies the last matching accepted response. The versioned name, argument vector, program hash, schemas and all named inputs must match. JSON types, exact values and array order matter. Object key order does not. Files match by SHA-256, including every occurrence in an ordered list. Each consumer compares its actual inputs again. A cleaned source is unavailable. Damaged materials stop the lookup. A transfer owns independent copies and a fresh version.

In `events` and `inspect --attempt`, `diagnostics.reuse.reason` explains the outcome. A confirmed start gives `decision = executed`. A transfer gives `decision = reused` and the immediate source's `runId` and `attemptId`. A reservation, an uncertain start or an interrupted copy has no decision. A preview predicts no hits and simulation answers do not consult history.

### Git packages

Any ordinary Autopilot project can be connected as a trusted package from a Git repository (`https://` or `file://`, without embedded credentials, query parameters or fragments). Declare sources in `[packages]` of `autopilot.toml` and run `ap sync`.

```toml
[packages]
research = { git = "https://git.example.org/team/research.git" }
format = { git = "file:///srv/git/format", rev = "v1.0.0" }
```

- Without `rev`, every explicit `ap sync` resolves the source `HEAD`. Between syncs the project uses the pinned commit from `autopilot.lock`.
- With `rev`, pass a full lowercase commit SHA, a tag (`v1.0.0` or `refs/tags/v1.0.0`), or a branch (`refs/heads/main`). A short name always means a tag pointing to a commit. Explicit branches track their current tip on every `ap sync`; unchanged commits and tags reuse an intact local copy offline.
- `ap sync` materializes verified files into `autopilot.vendor/<name>/` and writes `autopilot.lock` (format 1) with `sourceSha256`, `commit`, package `sha256` and optional `rev`. Symlinks, submodules, `.git` entries, local edits, unmanaged directories and nested `[packages]` are refused before publication. `vendor/` is untouched.
- Only operations and workflows are imported (`research.scan@1`, `research.scan`). Package settings (`execution`, `sources`, `resources`, `git`, `notifications`, `milestones`) are not activated; required consumer resources and built-in workflows (such as `git-delivery`) must be configured in the consumer project.
- Relative `argv[0]` values with a path separator (such as `./bin/scan`) resolve from the pinned copy of the package, while working directory, inputs and `artifactDir` belong to the consumer job. PATH commands and absolute paths remain outside the package hash.
- Direct runs pin used packages and open queues pin the whole catalogue into run materials on first write. Updating or removing `autopilot.vendor/`, `autopilot.lock` or the upstream repo does not alter an already opened run.
- For `reuse = true` on a package `external` operation, both `programSha256` and the whole package `sha256` must match; editing a sibling template invalidates reuse even when `scan@1` and `argv[0]` are unchanged.
- To hand off a project offline, share `autopilot.toml`, local `workflows/`, needed local programs, `autopilot.lock` and the managed subdirectories of `autopilot.vendor/`. See `ap get examples packages` for a full reproducible example on two local repositories.

### Agents and required checks

In [report](../examples/article/workflows/report.toml) two agents pass notes to a [nested author](../examples/article/workflows/submission.toml). Two reviewers check the same version. Then the owner permits the export.

1. Give an `agent` an `executor` (`codex`, `claude`, `agy` or `opencode2`) and either `instruction` or `skill`. Set up the matching CLI. Skills are optional. If Codex has to change files and its settings do not allow it, add `args = ["--sandbox", "workspace-write"]`.
2. Give every reviewer `check = true`, the same `inputs.subject` and a boolean output `accepted`. Without `check` it is an ordinary output.
3. For the author `maxRepairs = 1` permits one shared return with all the issues. After the fix every reviewer checks the new version again. By default there are no automatic repairs.
4. Put an `approve` step with an `approval` operation after all checks. Pass the question in `inputs.question` and the version in `inputs.subject`. For the export read `approve.subject`. A changed version needs a new consent.

Without models run `ap simulate --scenario parallel-review --seed 42 --json`. To start it for real open `ap get examples report`.

If a reviewer ends with an error, check `outcome` and `decision` with `ap inspect --run ID --attempt A --json`. Until there is a valid verdict, `accepted` stays `pending`. For Codex look for `turn.failed` and the stop reason, if it is known. `agy` needs `result.structured_output` even with code 0. If it is missing, the adapter also reports refusals from `denied_actions`. To repeat one call open a [proposal](#after-a-failure) with `retry`. Once the cause is gone, `ap resume --run ID` may open a separate question about repeating each failed check.

#### Independent check of the fixes

In `examples/article` compare the plans `ap plan --workflow report` and `ap plan --workflow report-recheck --graph`. In the [copy of report](../examples/article/workflows/report-recheck.toml) a check is added before the approval. The [operation project.recheck@1](../examples/article/autopilot.toml) declares an extra input `issues` of type `array`, the input `subject` for the file and a boolean output `accepted`.

```toml
[[nodes]]
id = "recheck"
uses = "project.recheck@1"
check = true
inputs.subject = { from = "article.draft" }
inputs.issues = { rejections = ["review", "facts"] }
when = { nonEmpty = "issues" }
```

In the `approve` node replace the old `after` with `after = ["recheck"]`. The `rejections` reference already waits for the reviewers. If they refuse in the current round, the version goes back to the author before the recheck. After the fix all checks start again. A refusal by the recheck itself spends the same repair budget.

- Give one or several different check IDs from the same graph call. All of them have to check one source output, including the path of the producer and the port. An `agent` or `external` step may have several such inputs with different names and lists.
- `request.inputs.issues` holds all earlier refusals of the chosen checks for this generation of the job, in the order of the returns and by full path inside a round. Repeats are kept. Each record has the path of the check `nodeId`, the author's attempt `attemptId`, the port `output` and the full `message`. For a Git snapshot the full address of the tree output is given, and for a manual fix without an author, the snapshot attempt. A new reviewer session limits the context that is passed. A trusted program can still read the files it has access to.
- Without a condition the check also gets an empty array. With `when.nonEmpty` an empty list gives `skipped` before the program starts and before the input schema is checked. `inspect` shows the reason for the skip and `accepted = "skipped"` in `review.verdicts`. There are no outputs. For a dispatched attempt `inspect --attempt` shows the inputs and the condition that was met. The `maxItems` limit applies to the whole array, and exceeding it stops the check.
- In Git put a recheck of the snapshot before `git.verify` and add it to the dependencies of that step. Required consumers of `candidate.commit` before `deliver` have to stay unconditional. In a graph without an integration the same holds for consumers of `verify.commit`.

#### Model and reasoning effort

In `autopilot.toml` set `model` and `effort` next to `executor`. For example, two calls of one operation can check different sides of a project.

```toml
# autopilot.toml
version = 2

[operations."review@1"]
kind = "agent"
executor = "codex"
model = "gpt-5.4"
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

`autopilot get operations review@1` shows the settings of the operation. Run `autopilot plan --workflow reviews`, or add `--graph` to look at the links. Both calls have the model `gpt-5.4`, `docs` has the effort `medium` and `logic` has `high`. In `--json` the original values are in `data.definitions` and the final ones in `data.nodes`. The preview works without the provider CLI and without credentials.

Each field of a node replaces only the field of the same name in the operation. If you leave a field out on both levels, the choice stays with the CLI. Give non-empty strings without whitespace or control characters and without a leading `-`. The names in the example are placeholders. The installed CLI checks during execution whether it supports the model and the effort. In `inspect` the `executor` field shows what Autopilot asked for. The provider may actually choose something else.

In a project with a [Git queue](#local-branch-queue) set up both built-in authors in `autopilot.toml` without copying the graphs.

```toml
[implementation]
executor = "codex"
model = "gpt-5.4"
effort = "medium"
```

`spec.author@1` in `implement` and `prompt.author@1` in `develop` get these values, also when your own graphs call these operations. On a [candidate](../examples/development/workflows/implement-heavy.toml) with `uses = "git.candidate@1"` you can override the settings of the `integration.resolve` agent. They apply only while an integration is being fixed (`Resolve`). A clean merge with successful checks does without this call.

#### Extra agent arguments

An agent whose `executor` is `codex`, `claude`, `agy` or `opencode2` accepts `args`. In this example only the first call passes read settings to Antigravity.

```toml
# autopilot.toml
version = 2

[operations."review@1"]
kind = "agent"
executor = "agy"
instruction = "Review the document and report the issues."
args = ["--settings", '{"permissions":{"allow":["read_file(/tmp/report data)"]}}']
```

```toml
# workflows/review.toml
version = 1

[[nodes]]
id = "withAccess"
uses = "review@1"

[[nodes]]
id = "plain"
uses = "review@1"
args = []
```

Compare `ap get operations review@1` and `ap plan --workflow review`. Without the field in a node the list of the operation applies. A list in the node replaces it as a whole, and `args = []` removes all extra arguments. The model and the effort are kept independently. The rule also works inside a nested graph. The field is forbidden on the graph call itself and on other steps without an agent. In `[implementation]` it sets the list for both built-in authors. On `git.candidate@1` it replaces the list of the `integration.resolve` agent for `Resolve` only.

Each string is one argument, including empty strings, spaces and repeats. Nothing is substituted from inputs, the environment or the shell. The pinned plan applies to answers, repairs and retries. The list of a particular dispatch is in `data.executor.args` of `ap inspect --run ID --attempt ATTEMPT_ID --json`. For Codex `exec` gets the arguments before `resume`, for OpenCode 2 only `run` gets them.

The plan checks every declaration, even an overridden one. NUL, a separate `-` or `--`, the help and version keys and direct conflicts with the control of the model, protocol, session and working directory are forbidden. For example, you cannot pass `--model`, `-mVALUE`, `--config`, `--trust` or the separate word `resume` to Codex. The check looks at each item, even if the string was meant as the value of another key. Autopilot does not parse the contents of files or settings. The CLI decides at the start whether it supports the other parameters and combinations.

Use only trusted arguments. They may widen the agent's permissions and change where it works, including remote execution. Do not put secrets in `args`. They are visible in the TOML, the plan, the history and the process list. For `agy`, `args = ["--dangerously-skip-permissions"]` approves every tool automatically, including file writes and commands. Autopilot passes this flag and `--settings` only when they are configured explicitly.

#### Antigravity CLI

To give a step to Antigravity set `executor = "agy"`. Before a run add the `agy` program to PATH, sign in and configure the permissions in the CLI itself. By default Autopilot does not turn on automatic approval of actions. The model in the example is a placeholder.

```toml
# autopilot.toml
version = 2

[operations."summary@1"]
kind = "agent"
executor = "agy"
model = "gemini-3-pro"
effort = "high"
instruction = "Write the purpose of the project in one sentence to outputs.summary."
outputs.summary = { type = "string" }
```

```toml
# workflows/overview.toml
version = 1

[[nodes]]
id = "describe"
uses = "summary@1"
```

Check the plan with `autopilot plan --workflow overview --json`. `autopilot simulate --workflow overview --json` stops and waits for a result with code 3. Both commands work without `agy` installed.

Each attempt makes one turn in the [streaming mode of Antigravity](https://antigravity.google/docs/cli/headless/) with its built-in server. For an answer to a question or a repair Autopilot passes the ID of the assigned conversation with `--conversation`. If the conversation is not available or the CLI returns another ID, the attempt fails. Autopilot does not send the assignment again to a new conversation. Compare `requestedSession` and `session` in `autopilot inspect --run RUN_ID --attempt ATTEMPT_ID --json`.

#### OpenCode 2

Add the `opencode2` command to PATH and check it with `opencode2 --version`. Set up access to the model and the permissions for actions in OpenCode beforehand. For each attempt Autopilot starts a separate server on a free local port at `127.0.0.1`. Automatic approval of actions is off by default.

```toml
# autopilot.toml
version = 2

[operations."review@1"]
kind = "agent"
executor = "opencode2"
model = "acme/review"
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

See the choice for each node with `autopilot plan --workflow opencode-review --json`. Without the program and credentials you can also run `autopilot simulate --workflow opencode-review --json`. It stops and waits for a result with code 3.

Both nodes inherit the placeholder model `acme/review`. Set the variant only in `effort`. It needs a model in the operation or the node. In TOML the `#` character is forbidden in both fields. The adapter adds the separator itself in the argument `--model acme/review#high` for `logic`. If both fields are left out, OpenCode chooses the model.

The reply schema is passed in the assignment. After generation Autopilot checks the whole text of the last step as one JSON object with the field `response`. A reply with the status `completed` has to have `outputs`, even if it is an empty object. If there is an error, no automatic request to correct it follows.

Keep the session and its working directory until the work ends. When Autopilot continues after an owner's answer or for a repair, it compares the export with the session ID, the directory and the last confirmed turn of the node. If there is no match, the attempt stops before the assignment is sent. The reason and the ID are in `autopilot inspect --run RUN_ID --attempt ATTEMPT_ID --json`. The export and the assignment are two CLI calls. A session can still be deleted or replaced from outside between them.

### Program timeout

| Parameter | Effect |
| --- | --- |
| `timeout = "10m"` in a node | Limits every start of a program from its admission, including the CLI check and a dispatch pause. The phases are in `timedPhases` |
| `wait --timeout 10m` | Limits how long one observer waits |
| `longRunningAfter = "45m"` | Only [notifies](#notifications) |

A time is a positive integer without leading zeros and with the suffix `s`, `m` or `h`. By default there is no timeout. On `attempt_timeout` Autopilot stops the group of the attempt. A late success stays in the history. A retry needs the owner's decision.

## Local queue and inputs

With `--workflow` the commands `plan`, `simulate` and `run` are about a direct run. Without it they are about the queue. For `add` this flag chooses the graph of a job.

| Mode | Where it works | How to start |
| --- | --- | --- |
| Direct | The project root | `ap run --workflow checks` |
| A `local` queue, the default | Its own directory for each generation of a job, even inside Git | `ap add --workflow checks`, then `ap run` |
| A `git` queue | Separate worktrees from the pinned base of the branch | [Set up Git](#local-branch-queue), then `add` and `run` |

Create two jobs in [checks](../examples/checks). The second one waits for the first to succeed. To let them work independently, leave out `--after J1`.

```sh
ap add --workflow checks --dry-run
ap add --workflow checks
ap add --workflow checks --after J1
ap queue
ap plan
ap run
ap inspect J2
```

**Check the proposal first.** Give a key from `ap available` or describe a manual job. For a key with spaces and a leading hyphen use `ap add --dry-run -- '-my file.txt'`. For the full plan in the same call put `--json` before `--`. The plan may contain inputs and the text of documents.

A separate `add` checks the queue, the contents and the record revisions again. They may change between the calls. The CLI has no preview token. In `watch` a confirmation belongs to the proposal on the screen, including the records that `--all` left out. The first `add` that writes pins the definitions and the build until the run is closed.

**Check the result in one reply.** The first line shows whether it was a write or a preview, the scope and the number of jobs. Then come the revisions and the affected jobs. In JSON compare `data.change.before` with the contents named in the table. Match jobs by `jobId`. The priority is the position in `jobs` counted from one. `order` lists job and audit IDs as their commits enter the series and starts as `[]`. For required dependencies see `ap queue`.

| Command | Contents in JSON | What to check |
| --- | --- | --- |
| `add --dry-run` | `data.plan.queue` | The proposed revision, the inputs of the plan and `data.plan.execution.queueWorkspace`. Nothing is written |
| `add` | `data.queue` | New IDs, and on a replacement a new `generation` of the same job. `change.reused` lists the earlier assignments in the order you chose them, including those confirmed by the archive. Automatic dependencies are not listed there |
| `add --replace` with `data.request` | `data.queue` | The generation and the revision stay the same. `data.requestCreated` is `true` when the question is written and `false` when it is shown again. Compare `request.replacement` with `change.replacement` |
| `move` | `data.queue` | Find `data.change.jobId` in both lists. The positions may be equal. `order` stays the same, an edit accepts nothing |
| `remove` | `data.queue` | Find the removed `data.change.jobId` in the earlier list. The history and external effects remain |

Equal `revision` values mean that the contents did not change. To check again use `ap queue` and `ap plan`, and allow for a new version. On `version_conflict` check the queue and the proposal once more. If the reply to a manual `add` was lost, look for the job in the queue first. A repeat creates one more job.

**Before the start** `data.started` is `false`. A queue that is not empty needs `ap run`. After the start the field is `true` even without a driver. If dispatch is permitted, a working driver may begin right after the write. During a pause and after a stop dispatch waits for `resume` or for an explicit continuation when an agent is retried.

**Inputs.** In [research](../examples/research) try `ap plan --workflow research --input 'text=One two'`. Give each input once. The string after the first `=` is passed literally, other types are passed as one JSON document without duplicate keys. The value has to match the schemas of all its readers.

<details>
<summary>Limits, the working directory and parallel work</summary>

- **Size.** Up to 128 KiB per value, 8 MiB per plan and 127 nested arrays or objects per port. UTF-8 bytes of the string or of compact JSON are counted. For large data use an `artifact` port.
- **Working directory.** In `local` the project is not copied as a whole. In `argv` a program path such as `./bin/analyse` is taken from the project root, the other arguments are passed literally. The steps of one job share a directory.
- **Parallel work.** `execution.maxParallel` is 1 by default. For side effects on a shared file set `resources.report = 1` in the project and `resources = ["report"]` on every node that works with it. The limits are shared only inside one run.

</details>

<a name="environment-of-programs"></a>

<details>
<summary>Environment variables of programs and agents</summary>

A stray secret of your shell does not reach a program. It gets only what it needs to work as it does by hand.

- **Always.** `PATH`, `HOME`, `USER`, `LOGNAME`, `SHELL`, `TMPDIR`, `TZ`, the language (`LANG`, `LC_*`), the `XDG_*` directories, the proxy (`HTTPS_PROXY`, `NO_PROXY` and the like) and the certificates (`SSL_CERT_FILE`, `NODE_EXTRA_CA_CERTS` and the like).
- **By name.** Everything else, API keys included, is listed in `autopilot.toml`. The values stay in the environment and never enter the plan, the history or a reply.

```toml
[execution]
env = ["ANTHROPIC_API_KEY", "CARGO_HOME"]
```

The list applies to every step of the project. The values come from the shell that started the driver, so `resume` from another shell may pass others. A variable that is not set is skipped. `ap plan` shows the names.

</details>

**Order.** Repeat `--after` for several dependencies.

| Action | Command |
| --- | --- |
| Raise the priority | `ap move J2 --first` |
| Remove a waiting job without consumers | `ap remove J2` |
| Remove a dispatched job after a stop and a check | `ap remove J2 --abandon` |

An accepted delivery and a job with consumers cannot be removed. The key of a job removed after its dispatch stays taken until the run is closed.

**An empty queue stays open.** Fill it with `add`. Before the first start it needs `run`, after the start without a driver it needs `resume --run ID`. To cancel for good use `cancel --run ID`.

### One report for a list

In a fresh copy of [documents](../examples/documents), use [summary.toml](../examples/documents/workflows/summary.toml) for both sizes. The Perl program measures bytes. The commands below generate sample documents with Python 3.

```toml
[[nodes]]
id = "read"
uses = "read@1"
foreach = { from = "input.documents", as = "document" }
inputs.label = { value = "bytes" }

[[nodes]]
id = "report"
uses = "summary@1"
inputs.records = { from = "read.record" }
```

```sh
python3 -c 'from pathlib import Path
for i in range(1, 21): Path(f"{i}.txt").write_text(f"{i}\n")'
ap run --workflow summary --input 'documents=["1.txt","10.txt","1.txt"]'
docs=$(python3 -c 'import json; print(json.dumps([f"{i}.txt" for i in range(1,21)]))')
ap plan --workflow summary --input "documents=$docs" --graph
touch offline
ap run --workflow summary --input "documents=$docs"
ap inspect read/6
mv offline ready
ap resume
ap inbox
```

The example's `offline` marker makes the seventh read fail. The first `resume` asks permission to repeat that external effect. Check `ap show REQUEST` with the requestId for `read/6`. If it is safe to repeat, use `ap answer REQUEST --approve`, then `ap resume` and `ap inspect read --json`. The other 19 results survive. Addressed `retry` is only for eligible agent failures. For a rehearsal with three files save `data.examples.summary` from `ap get simulate --json` as `answers.json`. Use the first command with `simulate` in place of `run` and append `--answers answers.json`. Answers name the executable paths, such as `read/0`.

- For a plan-time list declare `documents` in the workflow inputs (including through ordinary calls) and apply `foreach` to an `external`, `agent` or `workflow` node. Each element is checked before the run. Bind the other ports once.
- For a list produced during the run point `foreach.from` at a predecessor's array output with a known item type on an `external` or `agent` node (including through ordinary workflow calls). It works in direct runs, `local` queues, ordinary Git jobs without delivery, and before the sole `git.snapshot` of a Git delivery job; other Git positions (such as milestone audits or steps after `snapshot`) are rejected before execution. Repeated subgraphs (`workflow`) stay for plan-time lists.
- In [competitors](../examples/competitors) one [workflow](../examples/competitors/workflows/competitors.toml) finds items, analyses each in parallel and combines one summary without network or models:

```toml
[[nodes]]
id = "search"
uses = "search@1"
inputs.topic = { from = "input.topic" }

[[nodes]]
id = "research"
uses = "research@1"
foreach = { from = "search.competitors", as = "company" }
inputs.topic = { from = "input.topic" }

[[nodes]]
id = "combine"
uses = "combine@1"
inputs.reports = { from = "research.report" }
```

```sh
ap plan --workflow competitors --input topic=cli --graph
ap run --workflow competitors --input topic=cli
```

- Before `search` succeeds, `plan`, `--graph`, `--json` and `add --dry-run` show the template `research × N` without `members` (a known empty list keeps `members = []`). `maxItems = 20` on `search@1`'s `outputs.competitors` schema caps how many items `search` may return, while `maxParallel = 2` in `[execution]` caps how many `research/i` steps run at once.
- Once `search` succeeds, the engine checks the whole array against the 128 KiB input list limit and every item against `as` before admitting any position. An invalid response from `search` stays an error of `search` (with its own retries, including `invalidResponse`); an element mismatch fails the group without restarting `search`. In `run --json`, `simulate --json` and `inspect --json`, the resolved `members` and member nodes appear while the original preview plan stays unchanged. Save `data.examples.competitors` from `ap get simulate --json` as `answers.json` to simulate with `--answers answers.json`; omitting an answer stops with code 3 before the first missing step, including `search`.
- Use one level per call path. Keep Git service operations outside. Put checks and repairs inside a statically repeated workflow or check the report. A group has no single author to repair, even through an approval.
- `when` and `after` gate the whole group. `after = ["read"]` waits for all members. A skipped group has no outputs; a required read of a skipped output fails, including a skipped list source. Every actual program uses the usual slots, resources, timeouts, retry and `reuse` rules. Separate jobs linked by `--after` only specify order.
- `nodes.read.foreach.members` gives the paths in list order. Each output collects one value per member, including duplicates and nested arrays. An empty list runs no readers and gives `[]` if the consumer permits it. Only the complete result is released. Its version has `attemptId = null`. Approval preserves the ordered `members` with their sources, versions and attempt IDs.
- For an `artifact` element, a static list pins each input file and a dynamic source must provide verified file versions (such as a preceding `foreach` group, including through an approval). Ordinary JSON strings and JSON file paths are never expanded into files. To receive a group of file outputs declare `{ type = "array", items = { type = "string", format = "artifact" } }`. Each reader gets its own copies. Export the group port in `[outputs]`. In `artifacts`, match the output name and zero-based `index` to the version and SHA-256.
- In a Git queue ([analyze](../examples/analyze)), a dynamic `foreach` group lets one job inspect many modules in parallel (`discover → analyze × N → write → ship`, or `discover → analyze × N` exporting `[outputs]` without a commit) without creating one worktree or dependency install per module:

```sh
chmod +x bin/analyze bin/prepare bin/verify
git init -b main && git add . && git commit -m Example
ap add --workflow analyze --input scope=security --dry-run
ap add --workflow analyze --input scope=security
ap plan
ap run
```

  - For a nonempty group, Autopilot opens one run-owned temporary worktree from the same pinned base commit that the job started from (never uncommitted edits of the owner or author) and runs `git.prepare` once before the first member. An empty, skipped or invalid-input group opens no worktree. Author worktree, commit verification (`verify`) and integration (`candidate`) keep their own separate preparation.
  - All trusted members of that group version share this temporary `workspace`, while every start with a file output gets its own empty `artifactDir` (so all attempts may return `report.md`). Only fully accepted outputs and saved artifacts cross the group boundary: ordered steps in the separate author worktree (such as `write`) receive verified copies from storage before `git.snapshot`. A dynamic group is not a delivery writer and never replaces a mandatory spec author.
  - **Trust boundary and cleanup.** Trusted programs share the temporary group worktree; undeclared edits from a member (including a failed one) may be visible to sibling members until cleanup and are deleted together with ignored files when the group finishes, cancels, revokes or leaves via `remove --abandon`. Secrets and external effects outside the worktree are not rolled back. If ownership, registration, HEAD, index or lock cannot be confirmed, Autopilot preserves the doubtful worktree and reports the reason and path for inspection; protection of author and copy worktrees and `clean` rules remain strict.
  - **Difference from separate queue jobs.** Separate queue jobs each get their own worktree, priority, dependencies and optional delivery chain; a dynamic `foreach` group fans out analysis inside one job on one temporary worktree and feeds accepted results back into that job.

## Sources and documents

In [documents](../examples/documents) a program copies a file from `inbox`. It needs Perl, JSON::PP and File::Copy.

```sh
ap available --source documents
ap add --source documents --all --dry-run
ap add --source documents --all
ap plan
ap run
ap inspect J1 --json
```

<details>
<summary>Set up a source in autopilot.toml and sort out skipped records</summary>

```toml
[sources.documents]
adapter = "files"
directory = "inbox"
workflow = "copy"
inputs.document = { from = "file" }
inputs.label = { from = "path" }
```

| Field | What the step gets |
| --- | --- |
| `text` | The full UTF-8 text with its original line endings |
| `file` | A copy of the file through an `artifact` port |
| `path` | For `files` the file name with its extension, for `specs` the path from the project root |

`files` reads only regular files directly in a directory under the root, without links or `..`. Even a preview reads the bytes for SHA-256. A write reads the files again, including uncommitted ones. After that the run uses the saved version.

A `text` over 128 KiB makes only its own record unavailable. For such files use `file` with an `artifact` port.

With several sources give `--source`. `add` needs a key of the source, while `move`, `remove` and `--after` need a job ID from `queue`. Source inputs and manual `--input` cannot be combined. See `problem` in `available --json`. `--all` skips unavailable records and explains why in `data.change.excluded`. Choosing an unavailable key explicitly rejects the whole batch.

</details>

### A program as a source

A program can list assignments from Jira or any other service. It chooses the records and their order. Autopilot keeps the text and works without the service from then on. In [issues](../examples/issues) a script stands in for the tracker, no network is needed.

```toml
[sources.jira]
adapter = "external"
argv = ["./bin/read-issues", "ready"]
workflow = "fix"
inputs.issue = { from = "key" }
inputs.prompt = { from = "text" }
```

The program prints one JSON document and exits with 0.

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

In a fresh copy run `ap add Z-101`, `ap add QA-7 --after J1`, `ap add --all` and `ap plan`. Use the ID from the first reply after `--after`. The last add takes the three free records. A single `ap add --all` would preserve the order of all five without making QA-7 depend on Z-101. With explicit keys your order is kept. Jobs that are already in the queue never move when the program changes the order later. A changed text shows as `changed`, a record that is gone withdraws nothing. After dispatch a record cannot be replaced.

**When it starts.** Every `available` and `add` starts the program of the chosen source once. So do a preview and the confirmation of `:add` in `watch`. `plan`, `run`, `resume` and other commands never do. A preview may therefore use the network. The program must only read.

**How it starts.** From the project root, without a shell and with literal arguments. Its stdin is empty. It gets the [usual variables](#environment-of-programs), but not the ones from `execution.env`. The queue pins the command, but the script itself may change. Keep secrets out of the TOML, the arguments and the records. The program sets the timeouts of its own requests. Its helpers have to stay in its process group, all of them are stopped with it. `Esc` in `watch` and Ctrl+C in a separate command stop it, and nothing is written.

<details>
<summary>The reply and its errors</summary>

- **Fields.** Exactly `version` with the number 1 and `items`, in each record exactly `key` and `text`. The list may be empty. A key is a string that is not empty, compared as a whole and with its case. The text is saved as it is.
- **Bounds.** Up to 8 MiB of UTF-8 for the whole reply. A text over 128 KiB makes only its own record unavailable, `--all` adds the others.
- **An invalid reply is refused as a whole.** A repeated field or key, extra data, another type or another exit code add nothing. An error is never read as an empty list.

| `error.code` | Reason |
| --- | --- |
| `invalid_project` | The settings in the TOML or the bindings of the source |
| `invalid_request` | The choice of a source, a key or `--workflow` |
| `missing_tool` | There is no such program or no permission to run it |
| `runtime` | The program failed or its reply is invalid. The message gives the exit code or the place in the reply |
| `io` | The exchange with the program broke |
| `version_conflict` | The queue, the source or its base changed while the program worked. Repeat the preview |

Autopilot does not show stderr of the program, it may contain secrets. Run the program by hand from the project root.

</details>

### Snapshot and replacement

Before a job is first dispatched, update its input from the source with `add KEY --replace`. After dispatch a replacement is available only for a file whose processing failed in `local`. The job ID, the graph and the dependencies stay the same.

<details>
<summary>Replace the damaged PDF in the drawings example</summary>

1. In [drawings](../examples/drawings) run `ap stop --run ID`. Check `ap inspect J3 --run ID`, that the program has stopped and what it left behind. If the outcome is unknown, an effect is irreversible or a permission to retry is in force, a replacement is not available.
2. Fix `inbox/section.pdf`. Check `ap add section.pdf --replace --dry-run`, then run `ap add section.pdf --replace`.
3. If the program certainly did not start, the replacement happens at once. If you get a `replace-assignment` question, check the old version with `ap show Q --run ID`. The owner's consent permits only the withdrawal of this generation. After the consent **run `ap add section.pdf --replace` once more**. The replacement checks the new inputs again. An early `resume` cancels the withdrawal.
4. Check the generation in the queue and run `ap resume --run ID`. The new generation has its own directory. The old history is available by attempt ID.

</details>

## Local branch queue

In the root of a Git project on a local branch set `queueWorkspace = "git"` in `[execution]` and the full check command `verify` in `[git]`. Commit the project files and the execute permissions of the scripts. The first `add` that writes pins the source commit. Switching the branch selects another queue.

To try it without models, create a separate repository as described in [`ap get examples generate`](../examples/generate). Make the scripts in `tools/` executable before the commit.

```sh
ap add --workflow generate --dry-run
ap add --workflow generate
ap plan --graph
ap run
ap status --json
```

The accepted commit has a `result.txt`. The [review variant](../examples/generate/workflows/review.toml) asks for your consent before acceptance. In the [independent variant](../examples/generate/workflows/independent.toml) every job gives [a commit of its own](#independent-commits).

### Run result

**The working branch stays as it was.** Service references hold the commits until `clean`. In a terminal the end of `ap run` and `ap status` show the size of the finished series and the command that merges it. If the branch had moved by the last check, they suggest saving the commit instead. For a careful check run the suggested `diff` in `repository` and compare both versions.

| What to compare | Command | Field |
| --- | --- | --- |
| The contribution of a job or its independent commit | `ap inspect J1 --run ID --json` | `data.delivery` |
| The whole series from its base | `ap status --run ID --json` | `data.gitResult` |

Until the first acceptance `resultSha` is empty. After a failure or a cancellation the accepted changes remain. Check `complete` and `partial`. **Before a cleanup save the `resultSha` you need as a branch of your own.** `gitResult` tells only about the series. A queue without a series has no such field. Save every independent commit separately, `ap clean --run ID --dry-run` names them all.

```sh
git branch NAME FINAL_SHA
```

To apply it, check `git branch --show-current`, `git rev-parse HEAD` and `git status --short`. On the chosen clean branch run `git merge --ff-only FINAL_SHA`. If the histories have diverged, check separately how it combines with the new base.

If an export failed after the acceptance, save the SHA, check the consequences with `inspect` and ask to repeat the exporter through `resume` and `inbox`. The accepted commit remains.

### Worktrees and exported files

**After a job or audit succeeds, Autopilot removes its worktrees, including ignored files.** This applies even without delivery. The ignore rules in the worktree at cleanup time count, including changes to `.gitignore`. Caches, nested repositories in ignored directories and private drafts can disappear before the queue finishes. Cleanup removes links without following them.

To keep a file, declare an `artifact` output on its step and export it in the job or audit graph's `[outputs]`. Only these exports from successful graphs appear in `status`, `inspect` and the cleanup preview. A new non-ignored file in the author's snapshot also goes into the commit, even when declared as an output.

<details>
<summary>Export an audit report and copy it before clean</summary>

In `autopilot.toml`, declare the output of a script named `report`. The script reads the request on stdin, writes `report.md` and returns `{"status":"completed","message":"ok","outputs":{"file":"report.md"}}` on stdout.

```toml
[operations."report@1"]
kind = "external"
argv = ["/bin/sh", "report"]
inputs.base = { type = "string" }
inputs.head = { type = "string" }
outputs.file = { type = "string", format = "artifact" }
```

In `workflows/audit.toml`, export the file under the name `report`.

```toml
version = 1
inputs = ["base", "head"]

[[nodes]]
id = "write"
uses = "report@1"
inputs.base = { from = "input.base" }
inputs.head = { from = "input.head" }

[outputs]
report = { from = "write.file" }
```

For the first audit, find `name = "report"` in `data.artifacts`. Replace `PATH_FROM_INSPECT` with its `path`. Copy it to a new file outside the worktree before running `clean`. For a job, use its ID, for example `J1`, in place of `M1-1`.

```sh
ap inspect M1-1 --run ID --json
cp "PATH_FROM_INSPECT" ./report.md
ap clean --run ID --dry-run
```

</details>

### Connecting to a graph

After the last edit call `git-delivery` or write its [four steps explicitly](../examples/generate/workflows/review.toml). The commit joins the common series of the queue. Give an order to the steps that change the same tree. Finish the checks that return work to the author before the next edit of the tree.

```text
snapshot → snapshot checks → verify → candidate → approvals → deliver
```

<details>
<summary>Project checks, repair limits, conflicts and audits</summary>

- The author changes files and leaves HEAD and the index alone. In `git.prepare` create only ignored results.
- The snapshot takes every change of the files which the project already keeps, removals included. It returns to the author a **new** file that looks like a secret (`.env`, a private key), a build product (`.o`, `.sqlite3`) or a cache (`node_modules`, a directory with `CACHEDIR.TAG`), a link out of the project and a changed submodule. Add a stray file to `.gitignore`. If the project needs such files, commit the first one of its kind in that directory yourself.
- Filters such as Git LFS work. A checked copy is compared with what a checkout writes, so the filter has to give the same bytes every time.
- `git.verify` is required. It commits the snapshot, then prepares and checks a clean copy of this commit. A file that Git ignores in the author's worktree is not there. On a refusal the commit goes back to the author, and the integration has not started yet. `git.candidate` repeats the check only for a new commit, made by a merge or a fix.
- [page](../examples/page/workflows/page.toml) checks the language of the HTML on a copy of `snapshot.tree`. [implement-heavy](../examples/development/workflows/implement-heavy.toml) has two reviews of the snapshot and an audit of the candidate. First replace the preparation and check commands with your own.
- For automatic repairs set `maxRepairs` on the last unconditional `agent` or `external` author before the snapshot. A repair by the author spends its own limit and the shared `git.maxRepairs`, resolving a conflict spends only the shared one. The shared limit is zero by default.
- If there is a conflict and no `integration.resolve`, fix the files in the given integration tree without a commit. Then consider `recheck-integration`. A new pair of commits needs new checks and approvals.
- One job or audit is integrated at a time, from the first dispatch of `candidate` to the acceptance. When the integration is free, the first ready job by priority takes it. A job that is still being prepared, or has failed or asked a question before its integration, holds nobody back. Set a required order with `depends` or `--after`.
- A started integration keeps its place through a conflict, a failed check, a question about the version, a pause and a stop. While it moves, the next ready job is `waiting`. When it waits for the owner or has failed, that job is `held` and can be removed without a stop. A rejected candidate is fixed in the integration tree and does not go back to its author.
- `[[milestones]]` with `every = 4` and `workflow = "audit"` holds the next group until the audit succeeds. Only jobs of the series count, an independent one does not. A group takes the accepted jobs first, then the dispatched ones, then the rest by priority. After the start `move` works for a job that is not dispatched yet. It can bring that job into the current group in place of another one, see `plan` and `status`. A dispatched Git job cannot be replaced.

</details>

### Audit reports in the series

For two reports after every two accepted jobs, replace the `[[milestones]]` section of [the development project](../examples/development/autopilot.toml) with the following tables. Keep the other settings. Each direction gets a separate worktree and the same `every`, so the authors can work in parallel.

```toml
[[milestones]]
every = 2
workflow = "security"

[[milestones]]
every = 2
workflow = "architecture"

[operations."reports.security@1"]
kind = "agent"
executor = "codex"
inputs.base = { type = "string" }
inputs.head = { type = "string" }
instruction = "Review security changes in request.inputs.base..request.inputs.head. Write findings to a new reports/security-<head SHA>.md. Never overwrite a report. Leave the index and HEAD unchanged."

[operations."reports.architecture@1"]
kind = "agent"
executor = "codex"
instruction = "Review module boundaries in this checkout. Write findings to a new reports/architecture-<full HEAD SHA>.md. Never overwrite a report. Leave the index and HEAD unchanged."

[operations."reports.ship@1"]
kind = "workflow"
workflow = "git-delivery"
```

`workflows/security.toml`

```toml
version = 1
inputs = ["base", "head"]

[[nodes]]
id = "write"
uses = "reports.security@1"
inputs.base = { from = "input.base" }
inputs.head = { from = "input.head" }

[[nodes]]
id = "ship"
uses = "reports.ship@1"
after = ["write"]
```

`workflows/architecture.toml`

```toml
version = 1

[[nodes]]
id = "write"
uses = "reports.architecture@1"

[[nodes]]
id = "ship"
uses = "reports.ship@1"
after = ["write"]
```

Keep reports outside the `actual`, `archive` and `draft` directories of the specs source. Audit IDs start again at `M1-1` in a new queue. Include the direction and full SHA in each filename. If the same version can be reviewed twice, append a unique timestamp and always create a new file.

Commit the configuration and workflows with four ready specs. Check the preview before adding them.

```sh
ap add --all --dry-run
ap add --all
ap plan
ap get workflows security
```

The first addition checks every audit graph. The count starts at zero in each queue and includes only jobs accepted into the series. A partial group has no audit. The two audits start at the same `head`. Each report goes through the usual checks and joins the series in turn. The next group starts at the last accepted commit once **both graphs succeed**, including any exports. One [fast-forward merge](#run-result) brings in the code and all four reports.

Declare only the inputs you use. `base` is the commit that the first accepted job in the group continued. `head` is the commit of the last accepted job. With periods 2 and 4, the four-job range includes the audit commit after job two and excludes both audits after job four. For a whole-tree audit you can omit both inputs. An audit can also finish without delivery. If it delivers, use `git-delivery` or include `git.candidate@1` in the chain.

### Independent commits

One queue can hold a long series and separate fixes for publishing. Leave `git.candidate@1` out of the graph and pass `verify.commit` to the acceptance. While the owner resolves a conflict in the series, such a job can finish and hand its commit to the next step.

```toml
[[nodes]]
id = "deliver"
uses = "git.deliver@1"
inputs.candidate = { from = "verify.commit" }

[[nodes]]
id = "export"
uses = "project.export@1"
inputs.commit = { from = "deliver.commit" }
```

The [complete example](../examples/generate/workflows/independent.toml) turns the accepted SHA into a patch without a model or a network.

- The links of the graph choose the way. The same assignment can go to either graph with `--workflow`. After the start a replacement cannot change the way of delivery.
- The only parent of the commit is the source commit of the queue. It contains no changes of the series, and the series does not get this commit by itself.
- The job waits neither for the integration nor for an audit of `[[milestones]]` and needs no `integration.resolve`. The limits of executors, a pause, a stop and `--after` still apply.
- Every step that reads `verify.commit`, in a nested graph too, has to be unconditional and finish before `deliver`. Only a check of the snapshot can return work to the author. The steps after the acceptance read `deliver.commit`.
- `--after` waits for the whole job, including its export, but brings none of its code. If `depends` of a spec needs the result of a job in this queue, both jobs need a graph with an integration. A finished pair from the source commit counts as before.

**The base does not move.** A fix added late to a long queue starts from the old code. To get a new base, finish this queue and create a new one, or open a queue from another local branch.

### Accepting a result

The [minimal implement project](../examples/implement/autopilot.toml) uses Codex and a built-in graph. The [publish example](../examples/specs) works without a model. In both of them the `specs` source passes `path` to a required preparation step. For plain reading in `local` use `text` or `file`.

A spec is an assignment in Markdown with a TOML header. This is an example for `spec/actual/010-label.md`, in UTF-8 without a BOM, starting from the first line.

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

The header has exactly these three required fields. Other keys are forbidden. List unique full IDs in `depends` and unique positive item numbers in `ownerCriteria`. Write empty lists explicitly. The file number does not set an order.

```sh
ap available
ap add 010 --with-deps --dry-run
ap add 010 --with-deps
ap plan
ap run
```

`--with-deps` includes the missing predecessors. A delivery needs their jobs to succeed with commits accepted into the series. If there is no assignment, a finished pair from the pinned base counts. Check `available` before the write.

**For an external handover** move only the assigned spec to `spec/archive/`. Keep its name, bytes and mode. In the archive create `010-label-log.md` with `format = 1`, `state = "completed"`, evidence for each item and the result of the overall check.

<details>
<summary>An example log for 010-label.md</summary>

```markdown
+++
format = 1
state = "completed"
+++

1. grep -Fxq Autopilot label.txt passed.
2. The owner checks the spelling on the candidate.

The overall project check passed.
```

</details>

`completed` in a candidate means that the author is done. If `ownerCriteria` is not empty, a separate `accept-criteria` question appears after the checks of the graph. With `ap show Q` open both documents of exactly this commit and compare the numbers and both SHAs. A person judges the Markdown.

<details>
<summary>Names, manual work and continuing a move</summary>

- Only the directory itself and the neighbouring `archive` are scanned, without subdirectories. An exact ID wins over a prefix. A prefix, a name or a path has to be unambiguous.
- In `054-k7m2x-storage.md` the full ID is `054-k7m2x`. After three digits and a hyphen, a segment matching `[a-z][a-z0-9]{3}[a-z]` with at least one digit is part of the ID. Check older filenames that match this pattern before upgrading. In `053-audit-delivery.md` the ID is still `053`. IDs of three digits with an optional lowercase Latin letter and eight-character IDs of lowercase Latin letters and digits with at least one letter remain valid.
- For manual work leave the pair in `actual` with the state `working` or `awaiting-owner`. After acceptance move it to `archive` with `completed`. Archived `deferred` and `rejected` do not satisfy a dependency.
- On a continuation `inputs.spec` keeps the original path. Find the only original in `actual` or `archive`. Finish the move without duplicates and without editing neighbouring documents or drafts. Leave the conversation in the run.
- In Git the commit, the index, the bytes and the mode are compared. If they differ, check the checkout conversions. An assignment corrected after dispatch needs a new queue from a new commit. Old documents are not migrated automatically.

</details>

## Watching and continuing

Find the run with `ap history` in its original directory. The driver process dispatches work. `run`, `resume` or a client that confirmed a `retry` can become the driver. You can read by ID from any directory with the same storage. Control the run from its `workspace`.

| What to find out | Command |
| --- | --- |
| What is working and why something waits | `ap status --run ID` or `ap watch --run ID` |
| Which jobs and dependencies the project has | `ap queue` |
| What a job produced | `ap inspect J1 --run ID` |
| What a step did | `ap inspect J1/words --run ID`, then `ap logs J1/words --run ID --tail 20` |
| What happened to one attempt | `ap inspect --run ID --attempt A --json` |
| What is happening now | `ap logs --run ID --attempt A --follow` |
| In which order events came | `ap events --run ID --timeline` |
| When you are needed | `ap wait --run ID` |
| Whether the run closes within 10 minutes | `ap wait --run ID --for completed --timeout 10m` |

For `A` take an `attemptId` from `executors` or `attemptIds` in the step details. For a direct `checks` use the job ID `1` or the step name `format`. `wait` itself does not continue the work. Without a timeout `--for completed` may also wait after a pause or a failure.

Begin with `ap status --run ID --json`. Code 0 means that the reading succeeded. The result of the run is in `data.state`. For each problem in `data.attention` open the request with `show` or the step with `inspect`. If there are several requests, begin with `inbox`. `nextRead` holds the arguments for reading. Before you act on `nextStep`, read `resolution` and get the owner's instruction.

In `inspect` the `result` field belongs to the chosen job or step. `nodes` shows revisions, checks and the list of `attemptIds` in the order of dispatch. If a step is called `1`, then in a direct graph `inspect 1` shows the outcome of the run, and the full result of the step is in `nodes["1"].state`. For the inputs, the saved streams and the engine decision use `--attempt`. The stderr of an agent is hidden.

Compare `attention[].kind`, the executor's `outcome` and the process `exitCode`. Code 0 is possible with a rejected result. The limit `repairLimit.limit` applies to the author (`scope=author`) or to the whole Git job (`scope=git`). The repair has not been dispatched yet. See the issues in `inspect` of the step, and use `rejectedAttemptId` for the earlier version.

For example, you can pick the same fields from a saved full report `ap run --json > run.json` with jq.

```sh
jq '.data.status | {runId, state, steps: .counts.steps, attention, nextRead, resolution, nextStep}' run.json
```

### The owner's answer

1. Open `ap inbox --run ID`, then `ap show Q --run ID` for the `requestId` you need. Check the question, the subject and the version.
2. For a `question` pass the exact answer with `ap answer Q --run ID --file -` up to Ctrl+D. For an `approval` pass the owner's explicit decision with `ap answer Q --run ID --approve` or `--reject`. The executor sees the answer. Do not pass secrets.
3. `accepted` confirms the write. First deal with `remainingRequests`, even if `needsResume=true`. Write the approved [replacements](#snapshot-and-replacement). Check the obstacles in `status`, then run `ap resume --run ID` if needed.

**Early approval.** In the [example with two authors](../scenarios/approval/workflows/early.toml) C compares article A with table Z. After C the question P opens, and at the same time the check D of the table starts. If D returns Z, the result of C is dropped. An open question closes at once without an answer, and a consent already given loses its force. After a successful recheck a new `requestId` is needed even if the `revision` is the same. A new attempt of the author changes the version even if the text is identical.

If you want to look only once after the table is checked, set `after = ["D"]` for P. With an early approval the publication E may be admitted before D refuses. A withdrawal releases the reservation before admission. A publication that has already been admitted may finish, and its receipt belongs to the original article. The withdrawal itself does not start the publication again. Check the external result before you decide how to publish the changes.

In `watch` a closed card stays on the screen. Finish reading the earlier version. When the ID of a new question of this step appears, press `?`, check the version and make a separate decision. For a closed ID `show` returns `stale_request` with code 2. The history of the step is available with Enter on the graph, the whole timeline with `ap events --run ID --timeline`. An answer stays in the history even after it has lost its force.

If a program returned `blocked`, the question appears again once the same inputs are restored. If the dialogue inputs have changed, the dialogue stops. Check both versions in `inspect`, check the consequences and, if needed, run `ap cancel --run ID` and begin a new run. `resume` does not carry an answer over to another version.

| Control | Effect |
| --- | --- |
| `ap pause --run ID` | New actions wait, admitted ones may finish |
| `ap stop --run ID` | Stops the executors and keeps the chance to continue |
| `ap resume --run ID` | Reconciles outcomes, ends the pause, may start work and open a new question after a failure |
| `ap cancel [--run ID] [--clean]` | Closes questions, interrupts executors and waits for release. External effects remain. The command returns 0 on success. The cancelled run returns 4 |

**Changing workflows.** A pause blocks new dispatches and admissions. Admitted steps can finish and their timeouts keep running. The header counts those steps, while `counts.active` also includes reservations. With no driver check unfinished attempts before continuing. A stopped run still uses the pinned build and definitions. To start again with the new definitions and keep the history, use `ap cancel && ap add --all && ap run`. A direct workflow can start again with `ap run --workflow NAME`. Cleanup is optional.

To clean as well, run `ap cancel --clean && ap add --all && ap run`. Without an ID, cancellation requires exactly one open run in scope. If a run already succeeded, cancellation returns 2 and keeps it intact. For a previously cancelled ID repeat `ap cancel --run ID` or use `ap clean --run ID` to remove it. Use these controls with builds that support them. Check `data.status` and, with `--clean`, `data.cleanup` in JSON.

When `ap run`, `ap resume` or `ap retry` becomes the driver in an interactive terminal, a screen opens. Press **`q` to work in the background**. The command gives the terminal back with code 0 and suggests `ap watch --run ID`. You can close the window. This code only confirms the move to the background. For the result of the run see `ap status --run ID` or `ap wait --run ID --for completed`.

In the background the same driver goes on, and it also waits for an answer or for the end of a pause. From the project root open `ap watch --run ID` to answer with `?` or to continue after a pause with `p`. To stop it run `ap stop --run ID`. If a driver is already working, a repeated `resume` returns a summary. Outside a TTY and with `--json` the commands work without a screen and return the result as usual.

**Ctrl+C on the driver's screen performs stop**, and so do SIGHUP and SIGTERM. For an observer and in `wait`, Ctrl+C closes the view. The bottom of the screen shows who controls the run: the driver has `Ctrl+C Stop` and `q Detach`, an observer has `q Quit`. After you confirm a retry in `watch`, the hints change, because you now control the run.

On the queue or graph, **`s` asks before stopping the whole run**, including on pause. Steps can finish while you decide. `Enter` interrupts current steps and a retry may need approval. `Esc` returns to the view. On this screen `q` leaves the driver working in the background or closes the observer. Both keys preserve a pause.

After a stop, open `ap watch --run ID` in the project. Press `?` or select the step and press `R`. Check the step, attempt, subject, version and what the executor changed. If the driver has exited, the only question concerns an unknown outcome caused by that stop, and no assignment withdrawal is pending or approved, the card offers **one retry and resume**. The external action may repeat. Other permitted work may start too.

- Press `Enter` to confirm both actions, or select `a` and confirm with `Enter`. The driver checks the outcome and release again before a retry. You can detach with `q` or stop with `Ctrl+C`.
- Press `Esc` to leave without answering, or `r` then `Enter` to reject without continuing.
- With several questions, answer each separately and press `?` for the next. If the action changes, choose again with `a` or `r`. A separate answer, including `ap answer`, leaves a stopped run stopped.
- If continuation fails, reopen `watch`. Check the saved answer and current obstacles. Finish any approved replacement with `add --replace` first. Use `ap resume --run ID` when the screen calls for it.

**The screen shows progress, the details stay in the CLI.** It has three levels: the queue, the graph of a job and the session of a step. `Enter` or `→` opens the next level, `Esc` or `←` goes back. A direct run starts with the graph.

- **Queue.** On the left are the state of a job and the ID of its spec, then the finished steps, the time since the work began and the current step or the reason for waiting. Below the list are the last message of the executor, the issues of a check or the question of the selected job, and the remaining path. Until you choose a line yourself, the cursor points to a question, an error or the active job.
- **Graph.** The steps of one job, the executors and the time. Below the graph are the description of the selected step and its latest news.
- **Question.** `?` opens it from any level. Read the material and the version, then press `Enter` to answer, `a` to approve or `r` to reject.

The thick line on the scale is what is done and current, the thin one is what remains. For commands, inputs and conditions see `ap plan`, for commits, directories and attempts see `ap status --json` and `ap inspect`. `ap status` in a terminal shows only the outcome, the obstacles and the next command.

On the graph press `Enter` on a step to open its session. If an active executor writes nothing for more than a minute, "silent for" and the time appear next to its name. Between the messages of an agent you see a summary of its actions and the number of errors. A call and its result with the same ID count as one. If the feed has gaps, the counters cover the visible part. File reads are counted by calls, even if the agent opened one file several times.

Press `Enter` in the session of an agent to see single calls, their IDs, the results and the full text of the messages within the feed. Press it again to return to the summary. The short view hides the shell and simple assignments at the start. For example, `/bin/zsh -lc 'export MODE=test; ./tools/check'` is shown as `$ ./tools/check`. `ap logs` does not shorten anything.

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
| Control from the project | `R` | On the graph open the step’s question or a failed agent’s retry proposal |
| Control from the project | `:` | Enter a queue command or an answer from a file |
| Commands | `:add 010` | Preview an addition, jobs may be dispatched at once |
| Commands | `y` | Write the addition after the preview |
| Commands | `:move J2 --first` | Raise the priority |
| Commands | `:remove J2` | Remove a job without consumers |
| Commands | `:answer ID --file PATH` | Answer an open question from a file |
| Driver | `Ctrl+C` | Stop with a chance to resume |
| Driver | `q` | Continue in the background and free the terminal. Return to the view with ap watch |
| Observer | `q` | Close the view. For an observer Ctrl+C also leaves the work active |

The session feed keeps up to 1024 records and 128 KiB of text. Gaps are possible. `??:??` means that the time is unknown. To investigate open `logs` or `inspect`. Outside a TTY and with `TERM=dumb` text is used, and `NO_COLOR=1` turns colour off.

</details>

### After a failure

**Retry one agent.** Suppose `J1/architecture` and `J1/performance` failed on the same snapshot. In the project root open `ap watch --run ID`, choose the job and then `J1/architecture` with the arrows. Press `R`. Check the path, the attempt, the version of the input and the consequences. `Esc` cancels the proposal, `Enter` permits one retry. If a question is open, `R` shows it. To see the history press `Enter` on the graph and `[ ]` in the session.

You can reproduce the same choice in the CLI with two local stand-ins. You need an empty directory, a POSIX shell and `ap` in PATH. The stand-in fails on the first attempt and then succeeds.

```sh
mkdir workflows bin
cat >autopilot.toml <<'TOML'
version=2
[execution]
maxParallel=2
[operations."review@1"]
kind="agent"
executor="codex"
instruction="review"
TOML
cat >workflows/two.toml <<'TOML'
version=1
[[nodes]]
id="left"
uses="review@1"
[[nodes]]
id="right"
uses="review@1"
TOML
cat >bin/codex <<'SH'
#!/bin/sh
case "$*" in
  *--help*) printf 'Commands:\n  resume  Continue\nOptions:\n      --json\n      --output-schema <FILE>\n' && exit 0 ;;
esac
case "$(cat)" in
  *:1\"*) echo '{"type":"turn.failed"}' ;;
  *) printf '%s\n' "{\"type\":\"thread.started\",\"thread_id\":\"session-$$\"}" \
       '{"type":"item.completed","item":{"type":"agent_message","text":"{\"status\":\"completed\",\"message\":\"ok\",\"outputs\":{}}"}}' \
       '{"type":"turn.completed"}' ;;
esac
SH
chmod +x bin/codex
export PATH="$PWD/bin:$PATH"
ap run --workflow two --json
ap status --json
```

The expected code of `run` is 1. Put the `runId` in place of `ID`. On the graph choose `left` and press `R`, then `Esc` and `q`, to check the same choice in the shell.

```sh
ap inspect left --run ID
ap retry left --run ID --json
ap inspect --run ID --attempt 1:left:1 --json
```

Code 3 from `retry` means a proposal or an open question. For a question check `ap show Q --run ID` and pass the decision with `answer`. For a proposal put the string from `data.confirmation` in place of `TOKEN`, and only after the owner has agreed.

```sh
ap retry left --run ID --confirm TOKEN --json
ap status --run ID
ap events --run ID --json
```

`left` gets a second attempt, `right` stays failed, and the final code of the driver is 1. If the driver is alive, the command answers with a summary. In the journal `event.type=retry` holds the confirmed `cursor`. For the new dispatch and in `inspect --attempt` the `retry` field has `kind=manual` and the previous `attemptId`. If a name starts with a hyphen, put the keys before the path, for example `ap retry --run ID --json -- -left`.

**What the consent permits.** The earlier settings and working copy are used, and no files are rolled back. Costs and external effects may repeat. TOML changes need a new assignment. During a pause and after `stop` the proposal includes continuing the whole run and may lead to the dispatch of other permitted work. A plain `resume` also reconsiders other obstacles, including the cancellation of withdrawals. Finish an approved replacement before you continue. On `version_conflict` check the state and get a new proposal. If the reply was lost, check the journal before the next decision.

| Sign | Action |
| --- | --- |
| The driver is gone (`live=false`), the run is open and has started | Check `status` and `inbox`. Call `resume` to reconcile and continue |
| The effect is unknown (`unknown`) | Check the files, Git and the external system. After the check and once the group has stopped, one consent permits one retry. The external effect may repeat |
| The program exited with code 0 and the step was not accepted | Compare `outcome` and `decision` in `inspect --attempt`. Check the output schema, `accepted`, the issues in `turn.repair` and `maxRepairs` |
| An error in the pinned plan | Check `resolution` and the other jobs before you cancel. Correct the TOML for a new run |
| No space or a write error | Stop adding, free space outside the storage, check `history` and `status` before a retry. Keep SQLite, its journal, the materials, the builds and the worktrees together |

#### Automatic retries

By default retries are off. In a copy of the [development project](../examples/development/autopilot.toml) replace the execution table.

```toml
[execution]
queueWorkspace = "git"
maxParallel = 2
retry = { limit = 2, delay = "30s", on = ["unstarted", "transient"] }
```

In [implement-heavy](../examples/development/workflows/implement-heavy.toml) add these lines to the existing `[[nodes]]` blocks.

```toml
# impl
retry = { limit = 0 }
```

```toml
# performance
retry = { limit = 3, delay = "10s", on = ["transient", "invalidResponse"] }
```

The author has no automatic retries. `architecture` on Codex has two retries before the start, 30 s apart. `performance` on Claude Code has three retries, 10 s apart, for both causes together. The setting of a step replaces the project rule as a whole, also in a nested graph. Write zero without the other fields. With a positive limit list the causes without repeats. For the delay use a positive integer with `s`, `m` or `h`. Only `on = ["unstarted"]` lets you leave the delay out and retry at once.

| Cause | Grounds |
| --- | --- |
| `unstarted` | A temporary refusal before the program started is confirmed. The only option for command, external and the service programs of Git, including Resolve |
| `transient` | The only root result of Claude Code has is_error=true and a numeric api_error_status of 429, 502, 503 or 504 |
| `invalidResponse` | The start, the end of the turn, the session and code 0 are confirmed. The reply is missing, or its JSON, ports or schemas are wrong. The final message of Codex, structured_output of Claude Code or agy and the last finished step of OpenCode 2 are checked |

The plan keeps only the causes of the project that a step supports. A cause that does not apply on a step is an error. A workflow call, an approval and a built-in Git operation cannot even turn retries off. For service programs see `serviceRetry.phases` and `serviceRetry.retry`. Preparing and accepting a copy is separate from the reviewer.

**After the start external effects and costs may repeat.** The lack of a proven effect does not make a retry safe. The text of an error, including turn.failed of Codex, permits nothing. A damaged stream, an ambiguous result, a denied access or authorization, a non-empty denied_actions, an unknown outcome, a timeout and a confirmed irreversible effect rule out an automatic retry. A valid verdict with a forbidden action is kept. An error in a file or in accepting a copy does not count as an error of the reply. Valid failed and blocked replies and the issues of a reviewer are handled separately.

Once the failure is confirmed and the group has stopped, the step releases its resources. In `status` and `inspect` look for `waits` with `kind=retryDelay`, the number, the limit, the cause and `dueAt` in Unix ms. While the driver is alive and nothing else is in the way, use `ap wait --run ID --for attention,completed --json`. A pause and a stop keep the due time. If the driver was lost, run `resume`. The waiting time does not count towards the timeout.

The limit is spent when each extra dispatch is written. With a limit of 2 the sequence unstarted → transient → transient ends with a failure on the third attempt. A manual retry and a restored session keep what was spent. An answer to a question, a change of phase, a repair and a new version begin a new turn. `counts.retries` shows what was spent in the current turn. In `inspect --attempt` see `retryCause` on the original attempt and `retryBlock` if a retry was forbidden. On the new one see `retry.kind=automatic` and `retry.attemptId` of the previous attempt. After the final failure check the proposal `ap retry STEP --run ID`.

**Migration.** Remove `maxRetries = 0` from `[execution]`. Replace an earlier `maxRetries = N` with a positive N by `retry = { limit = N, on = ["unstarted"] }` with your number.

### Notifications

<details>
<summary>Turn on a signal in the terminal or on the desktop</summary>

For new runs add the channels you need to `autopilot.toml`. Notifications are off by default.

```toml
[notifications]
channels = ["terminal"]
longRunningAfter = "45m"
```

A notification names the event, the job and the project, for example "An answer is needed · 012 import-clients · shop". It is in the language selected when the driver started. The question itself, the answers and the results are never in it. Open `ap watch` in the project directory and press `?`.

`terminal` rings the bell and writes to stderr. Once the driver moves to the background, this channel is off. A delivery to a disconnected terminal is marked `failed`, and the result of the step is kept. `desktop` shows a notification on macOS and, through `notify-send`, on Linux. Without `notify-send` or a desktop session the delivery is marked `failed`. The threshold fires once, by the total active time of a job. Check `notifications` in `status --json`. `delivered` means that the adapter accepted it, `failed` is an error and `unknown` means that there was no confirmation. There is no automatic retry.

</details>

### Operator commands

With `--json` stdout gets a document of version 2 with `command`, `runId` when a run is selected and one of the fields `data` or `error`. For `run` the plan goes to stderr. In machine mode `events`, `watch` and `logs --follow` print JSONL.

<details>
<summary>Status fields, reading events and JSON schemas</summary>

- **Success.** In `status` look for `data.state = "succeeded"` and `active = false`. In the full report of `run` the summary is in `data.status` and the engine result in `data.state.result.status`. `mode` is the dispatch mode, `live` shows whether there is a driver.
- **Progress.** In `counts.steps` `succeeded + skipped` out of `total` are done. Each step of a nested workflow is counted once, the call itself is not. Even with all steps done a required output may be an error. `counts.nodes` and `counts.succeeded` count the calls as well.
- **Waiting.** For every path in `waitOrder` see all the reasons in `waits`, including a pause and a missing driver. With `kind = "barrier"` look at `nodeId`: the acceptance step of a job or audit means that its integration is taken, the ID of an audit means the border of a group. `counts.waiting` is the number of these paths. `counts.active` counts the current dispatches. `counts.attempts` counts all dispatches, including service ones. The actual start is in `diagnostics.programStart`.
- **Journal.** To continue reading pass the last `data.cursor` to `ap events --run ID --since N --json`. `watch` may skip intermediate states. `--timeline` gives a one-time view from the beginning. Before you publish it, check the commands, answers, inputs and diagnostics for secrets.
- **Schemas.** `ap get COMMAND --json` shows `data.resultSchema` for the commands that support it. `ap get plan --json` has the schemas of the project, the workflow and the plan.

</details>

| Code | Meaning |
| --- | --- |
| 0 | The command succeeded. A successful `status` returns 0 in any state |
| 1 | A step failed, `missing_tool`, `wait_timeout`, `scenario_mismatch` or an error of the environment. Check `error.code` and `status` |
| 2 | `invalid_request` or `invalid_project`. On `stale_request` open the question again, on `version_conflict` read the state again |
| 3 | A decision, a continuation or an answer for a simulation is needed |
| 4 | The run was cancelled or cleanup was declined. Successful `cancel` returns 0 |

### History and cleanup

**A deletion cannot be undone.** Copy the files from `inspect`, [save the commits](#run-result) and close the readers, including `watch`. Preview it in the original directory.

```sh
ap history
ap clean --dry-run
ap clean --run ID --dry-run
```

- `ap clean --run ID` removes the history, materials and Git service refs of a free closed run. A clean owned worktree can be removed without a question. Changes, accepted commits, exports or unknown effects require a choice. Check `preserve`, `artifacts`, `unknown` and `worktrees`. Keep everything by default. To save changes, type `save` and give a free path outside storage and other checkouts for each changed tree. Git moves the whole worktree, including the index. Save other commits and exports separately first. To discard changes, type `delete`. Confirm the final plan with `yes`.
- `ap clean` asks for `yes` for safe runs only. Preview with `--dry-run`. Check `runs`, `pending` and `skipped`. With `--json` or without a terminal, pending decisions return 3. Run each `nextCommand` with `ap` in a terminal. Refusal returns 4. Close readers before retrying.
- The contents of a `local` job directory and of `AUTOPILOT_OUTPUT_DIR` do not matter, whatever the programs have left there. Links are removed, their targets stay.

<details>
<summary>If a cleanup was interrupted or a Git worktree is left</summary>

- After an error repeat the preview. If a record is still there, open `status --run ID`. For leftovers with `recovery=true` repeat the cleanup of that run. Do not delete the directories by hand.
- If a worktree is left, check `git worktree list` and, in the worktree itself, `git status --porcelain --ignored --untracked-files=all`.
- A changed tracked file, a new non-ignored file without a saved output, an output changed after capture outside the checked version, or an initialized submodule keeps the worktree. So can a lock, a registration, HEAD or index mismatch, or a deletion error. The accepted result stands. Unconfirmed ownership or a missing or damaged saved copy keeps the run open.

</details>

## Updating and restoring

### Moving to format 8

Run `autopilot get status --json` with the earlier build. If `data.storageVersion = 8`, go to the [ordinary update](#updating-within-the-format).

**Shared format 8 is incompatible with formats 6 and 7.** There is no automatic migration. After a single clean start on format 8, later stable and nightly builds keep the same shared format when their private run formats change, and every saved run continues to be served by its own pinned build.

1. With the earlier CLI check `history` in every project and `status --run ID`. Save the results you need, finish open runs or call `stop`. Wait until all drivers, observers and child processes have exited.
2. In the same `HOME`, move the previous installation links, all builds and the entire state directory off the active paths on the **same filesystems** so that inodes are preserved and rollback is a rename. Account for every standard and XDG path that could become active after moving. The moved `*.pre8` paths stay outside automatic cleanup.

```sh
(
  set -eu
  suffix=pre8
  move_aside() {
    if [ -e "$1" ] || [ -L "$1" ]; then
      test ! -e "$1.$suffix" && test ! -L "$1.$suffix" && mv "$1" "$1.$suffix"
    fi
  }
  move_aside "$HOME/.local/bin/autopilot"
  move_aside "$HOME/.local/bin/ap"
  move_aside "$HOME/.local/share/autopilot"
  move_aside "$HOME/.local/state/autopilot"
  case "${XDG_DATA_HOME-}" in /*) move_aside "$XDG_DATA_HOME/autopilot" ;; esac
  case "${XDG_STATE_HOME-}" in /*) move_aside "$XDG_STATE_HOME/autopilot" ;; esac
)
```

3. Keep each Git repository, its service references, its live worktrees and their registrations (`git worktree list --porcelain`). While previous worktrees are unreachable at their original paths, **do not run `git worktree prune` or `git gc`** in the repository.
4. Install a format-8 release with the official installer in the same `HOME` (with the same `XDG_STATE_HOME` and `XDG_DATA_HOME` settings if you use them). Verify `autopilot --version`, `autopilot get status --json` (`data.storageVersion = 8`) and an empty `autopilot history`. Check `plan` and `add --dry-run` before running workflows.
5. **Rollback.** Stop all processes of the format-8 environment, move its kit aside, return the `*.pre8` kit to the exact original paths by rename, and verify `git worktree list --porcelain`, `autopilot --version` and `autopilot status --run ID --json` (including `data.build`).

```sh
(
  set -eu
  swap_back() {
    if [ -e "$1" ] || [ -L "$1" ]; then
      test ! -e "$1.fmt8" && test ! -L "$1.fmt8" && mv "$1" "$1.fmt8"
    fi
    if [ -e "$1.pre8" ] || [ -L "$1.pre8" ]; then
      test ! -e "$1" && test ! -L "$1" && mv "$1.pre8" "$1"
    fi
  }
  swap_back "$HOME/.local/bin/autopilot"
  swap_back "$HOME/.local/bin/ap"
  swap_back "$HOME/.local/share/autopilot"
  swap_back "$HOME/.local/state/autopilot"
  case "${XDG_DATA_HOME-}" in
    /*) if [ "$XDG_DATA_HOME" != "$HOME/.local/share" ] && [ ! "$XDG_DATA_HOME" -ef "$HOME/.local/share" ]; then
          swap_back "$XDG_DATA_HOME/autopilot"
        fi ;;
  esac
  case "${XDG_STATE_HOME-}" in
    /*) if [ "$XDG_STATE_HOME" != "$HOME/.local/state" ] && [ ! "$XDG_STATE_HOME" -ef "$HOME/.local/state" ]; then
          swap_back "$XDG_STATE_HOME/autopilot"
        fi ;;
  esac
)
```

### Updating within the format

`autopilot update` keeps the channel. `autopilot update nightly` chooses the experimental build and `autopilot update stable` the Latest release. Updating requires a standard managed installation, a compatible kit and the network. If the requested channel still serves an earlier storage format (for example format 7 while you are on format 8), `update` reports the channel, release and both format numbers and keeps the current installation untouched.

The first saving `run` or `add` pins the exact CLI binary (including a local build and an unstarted queue). Every saved run stays pinned to its binary, even after closing and across channel switches, until the last run referencing it across all projects in the kit is removed by `clean`. A committed cleanup receipt no longer retains a build. The binary's own SHA-256 is verified before use or transfer. Idle builds without references are freed automatically during `clean` and `update`; a busy build is checked again on the next `clean` or `update`, even when the project's history is empty or the installed version is unchanged. Check `data.build.version`, `data.build.sha256` and `data.storageVersion` in `status --run ID --json`.

`autopilot --version` shows the installed version.

### Restoring a build

Take the original local binary, or the archive of your platform and `SHA256SUMS` from the same tag. Check the **archive**, then the version and the SHA-256 of **the binary itself** against the data in the error of the run.

<details>
<summary>Check and unpack the archive for Apple Silicon</summary>

On Linux use `sha256sum` and the archive of your platform.

```sh
awk '$2 == "autopilot-macos-arm64.tar.gz"' SHA256SUMS | shasum -a 256 -c - &&
mkdir autopilot-release &&
tar -xzf autopilot-macos-arm64.tar.gz -C autopilot-release &&
cd autopilot-release &&
./autopilot --version &&
shasum -a 256 ./autopilot
```

</details>

Stop the processes of the build. Keep any damaged files separately. Under the kit's builds directory (`~/.local/share/autopilot/versions/<version>-<sha256>/`, or `$XDG_DATA_HOME/autopilot/versions/<version>-<sha256>/` when XDG is active) both `autopilot` and `owner` are required.

- If the `owner` file is intact, put the checked `autopilot` back with permissions `555`.
- If the whole directory is gone, restore it together with `owner` as described below.

<details>
<summary>Recreate the directory of a pinned build from a checked archive</summary>

In the root of the unpacked archive give the version without `v` and the full checksum of the binary from the error. The temporary `HOME` also clears both XDG roots so the probe does not touch your working kit. Move the build directory only to a free place.

```sh
version=VERSION
sha=SHA256
store="$HOME/.local/share/autopilot/versions"
case "${XDG_DATA_HOME-}" in
  /*) if [ -e "$XDG_DATA_HOME/autopilot" ] || [ ! -e "$HOME/.local/share/autopilot" ]; then
        store="$XDG_DATA_HOME/autopilot/versions"
      fi ;;
esac
binary="$PWD/autopilot"
test "$(shasum -a 256 < "$binary" | awk '{print $1}')" = "$sha" &&
test "$("$binary" --version)" = "autopilot $version" &&
recovery=$(mktemp -d) &&
(cd examples/checks && env -u XDG_STATE_HOME -u XDG_DATA_HOME HOME="$recovery" "$binary" run --workflow checks) &&
mkdir -p "$store" &&
test ! -e "$store/$version-$sha" && test ! -L "$store/$version-$sha" &&
mv "$recovery/.local/share/autopilot/versions/$version-$sha" "$store/" &&
rm -rf "$recovery"
```

</details>

Leave the current link where it is. Check `data.build` in `ap status --run ID --json`.

### Manual installation and building from source

In an unpacked archive use `./autopilot get`. A build needs Unix, stable Rust and Cargo. Run `cargo fetch --locked`, then `cargo build --release --locked --offline`. The binary appears in `target/release/`. To install through Cargo there is `cargo install --path . --locked --offline`. Update such copies the same way.

If you need it, copy the [Autopilot skill](../skills/autopilot/SKILL.md) for Codex to a free path `~/.agents/skills/autopilot/SKILL.md`.

## Simulation and checks

### A direct graph with your own answers

Save the TOML from `ap get examples checks` in an empty directory. `ap simulate --workflow checks` stops before the result of `format` with code 3. To get through both steps, save `checks.json` next to it in UTF-8 and run the command below.

```json
{"format":1,"nodes":{"format":[{"exit":0}],"test":[{"exit":0}]}}
```

```sh
ap simulate --workflow checks --answers checks.json --json
```

Remove the key `test` from `nodes` and repeat the command. On code 3 see `data.waitingFor.action.nodeId`. Add a record from `expected` to the array of this step, fill in the outputs by `waitingFor.outputs` and start again. If `waitingFor: null`, check `data.state.requests`. Questions are handled by the full paths of the nodes after the programs have finished.

For the article save the TOML from `ap get examples report` in another directory. Copy `article.json` from `ap get simulate` or extract it with jq. Model executors and the export script are not needed.

```sh
ap get simulate --json | jq '.data.examples["report-recheck"]' > article.json
ap simulate --workflow report-recheck --answers article.json --json
```

In `data.history` the reviewer `review` asks to add a date. The step `article/write` gets the earlier version and the issue. Then `facts` and `review` check the new material, and `recheck` gets the refusal from the first check. Remove the record `{"answer":"approve"}` from the file and leave an empty array. Compare `inputs.subject` in the open question with the second version. With `{"answer":"reject"}` there is no export. Put the approval back and check this material in `approve.subject` and at the input of `export`.

In `nodes` every full path from the plan has an array in the order of the calls. A skip does not use a record. For a `command` give an integer `exit` and, if needed, a string `stdout`. For `external` and `agent` pass a `response` by the schema from `ap get run --json`. After `blocked` add `{"answer":{"text":"Option B"}}` and the next result. Extra records after a success give code 2. The schema of the file is in `data.schemas.answers` of `ap get simulate --json`.

You can add `delayMs` in whole milliseconds to `exit` or `response`. The default is 0. With a timeout of 1 s a delay of 1001 ms leaves a service question about a retry open. For another try reduce it to 1000 ms and repeat the command. Virtual time is limited to 60,000 ms. An overflow and exceeding the limit give code 1.

Every call begins with an empty history. Like `plan`, the command reads the input files given with `--input`. The `preview` report shows inputs and answers. No programs are started. Output files get synthetic revisions by attempt and port. A simulation does not check that a result exists, its bytes or its quality, does not save a run and does not confirm the owner's consent.

### Built-in scenarios

Built-in scenarios need no project. Code 0 means that the result matched what the scenario expects.

```sh
ap simulate --scenario parallel-join --seed 42 --json
ap simulate --scenario parallel-join --seed 43 --json
```

First A finishes before B, then the other way round. `ap get simulate` lists the scenarios. For `model-check-*` code 0 confirms the whole bounded search, and `data.history` shows one branch. The seed does not shorten the search.

[Architecture](../docs/architecture.md) · [Invariants and repeat commands](../docs/invariants.md) · [Measurements](../docs/measurements/README.md) · [Preparing and publishing a release](../docs/release.md)
