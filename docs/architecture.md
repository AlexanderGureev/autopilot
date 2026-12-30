# How Autopilot executes a graph

The compiler checks the graph, the scheduler proposes work, and the engine owns state transitions. The application persists each decision before execution. It can reconstruct a run by replaying the plan and journal.

[Code map](#code-map) · [Attempts](#the-contract-of-an-attempt) · [Recovery](#effects-and-recovery) · [Git](#from-a-tree-to-the-run-result) · [Extensions](#where-to-make-changes) · [Checks](#checking-the-execution-model)

## The path of a command

In [checks](../examples/checks), `format` must succeed before `test` can start.

1. **Plan.** The compiler validates types and links, then expands nested graphs. `plan` stops here. `run` uses the same compiler.
2. **Dispatch.** The scheduler proposes `format`. The engine reserves a slot and assigns a unique `attemptId`. Dispatch alone does not prove the program started.
3. **Admission.** The application checks the workspace and program. Only a persisted `admit` authorizes execution. A pause holds a reservation. A stop withdraws it.
4. **Result.** The executor reports `finished`. The engine validates the reply and decides whether `test` can run. `inspect --attempt` separates the executor's `outcome` from the engine's `decision`.

Core is synchronous. Time, IDs, model replies and completion order arrive as explicit inputs. Execution, recovery and Simulation use the same transitions. On a storage version conflict, the application discards the stale decision and processes the new records.

## Code map

The arrows show the direction of imports. `src/main.rs` chooses the concrete implementations.

```text
CLI/TUI, Simulation → app → core → contract
external adapters   → app
development         → core, contract
any layer           → message
CLI/TUI             → locale → message
```

| Owner | Responsibility | Where to read in `src/` |
| --- | --- | --- |
| Interfaces | Arguments, keys, confirmations, output | `cli.rs`, `cli/commands.rs`, `cli/watch.rs` |
| Messages and language | Text for people in English, its wording in another language | `message.rs`, `locale.rs`, `cli/manual.rs`, `../locales/` |
| Application | The address of a run, the driver process, commands, packages, reading | `app/control.rs`, `app/runs.rs`, `app/packages.rs`, `app/reading.rs` |
| Examples and demos | Embedded catalogue, preparation, copies, selection of saved runs | `app/demo.rs`, `app/demo/` and the screen in `cli/examples/` |
| Sources | Files, headers of specs, replies of programs, bindings and the batch of changes | `project/files.rs`, `project/external.rs`, `app/specs.rs`, `app/sources.rs`, `app/queue.rs` |
| Compiler | Expansion, ports, cycles, the full plan of the queue | `core/compiler.rs`, `core/ports.rs`, `core/queue.rs` |
| Scheduler | Ready steps and reasons for waiting | `core/scheduler.rs` |
| Engine | All transitions, reservations, attempts and questions | `core/engine.rs`, `core/engine/` |
| Development process | The catalogue, the delivery chain and the proposal of the next action | `development.rs`, `development/`, `contract.rs` |
| Runtime | Actions, processes, worktrees, package fetch, materials and receipts | `app/work.rs`, `process.rs`, `git.rs`, `git/packages.rs`, `app/materials.rs`, `app/reuse.rs`, `app/receipt.rs` |
| Storage | Atomic writes, versions and integrity | `storage.rs`, `storage/` |
| Views | The summary, attempts, deliveries, reply schemas | `app/view.rs`, `app/inspection.rs`, `app/delivery.rs`, `app/schema.rs` |

`tools/architecture.rs` checks import directions and module visibility. The application owns the example catalogue used by the gallery, help and release archive. Demo preparation uses the same queue and run operations as the CLI.

Rules return `Message` values with named arguments. The interface renders them in the selected locale. JSON and the journal stay in English. External messages keep their original text. `tools/locales.rs` checks templates, arguments and the commands in both guides.

## Jobs and addresses

| Mode | Key of an open run | Working directory |
| --- | --- | --- |
| Direct | The canonical root and the workflow | The project root |
| `local` | The canonical root | The directory of the job generation |
| `git` | The common Git directory and the full name of the local branch | A worktree with a detached HEAD |

Source adapters read records outside the transaction. The application checks that the queue, source and base still match before importing the snapshot. The first `add` pins the definitions. The job order gives priority. Accepted journal entries determine delivery order.

**Lists.** The compiler expands a known `foreach` list into ordered paths. For a list returned by a step, it saves a template. The engine validates the whole array and records its members before dispatch. Outputs become available in input order only after every member succeeds. Revocation invalidates the group, including its outstanding reservations.

### Owners and lifetimes of facts

| What changes | What stays |
| --- | --- |
| An event moves the journal cursor | `queue.revision` changes only when the plan of the queue is edited |
| [Replacing an assignment](guide.md#snapshot-and-replacement) changes the generation, the directory, the context and the budgets | The job ID, the history and the numbering of attempts |
| A repair creates a new version | The original instruction of the author. The checks and approvals that depend on the version are repeated |
| An answer, a withdrawal or a cancellation closes a request | The ID and the reason for closing stay in the history. Repeating the same answer creates no record |
| An attempt ends | It keeps its slot and resources until the release is confirmed |

An approval covers a specific material and its required checks. On a repair the engine invalidates dependent verdicts, approvals and reservations together. The journal retains the answer. A repeated check needs a fresh request ID even if the material has the same revision.

Use `from` to bind the input version and `after` to enforce order. An action admitted before a later refusal can still take effect. Its receipt belongs to its original inputs.

## The contract of an attempt

The compiler resolves agent names within their declaring project or package. Only the agent supplies the executor and its arguments. Operations and nodes can override model and effort independently. The assignment records the agent name, executor, settings, instruction, input versions, outputs and session. `admit.site` fixes the workspace and program. The runtime tracks start evidence, outcome and process termination separately.

A [switch](guide.md#switching-agents) records a scope, a declaration snapshot and any explicit overrides, a named tuning, or a reset. It advances the journal cursor independently of queue edits. The compiler preserves the origin of model, effort and retry choices. Engine applies the rules in journal order to the pinned plan, including later jobs and dynamic templates. The same projection supplies dispatch, preflight and inspection. An individual dynamic member binds to one job generation and list expansion.

An agent reservation whose assignment changes before admission closes as unstarted. A compatible reservation keeps the original retry charge and session choice. Switching providers before admission revokes a pending continuation and restores the failure behind any closed reservations. The switch still applies. An admitted attempt finishes under its own executor and retry capabilities. A new session uses the handover transcript, including active replies, inputs and feedback, excluding private diagnostics.

The adapter checks a whole provider turn independently of accepting the agent's work. A live ID is provisional. A terminal Codex failure after a thread and turn start, a root Claude error result with its own ID, or an agy error result after init can establish a session. OpenCode 2 requires a previous verified turn and checks the exported address, directory, reply and successful idle before sending the task. Engine checks the provider, requested ID and assignment ownership, including IDs spent by withdrawn actions. A start without proof clears the binding. A refusal before start preserves it. Only a reported agent failure supplies an author's failure message.

- **Processes.** `process/group.rs` owns pipes, limits and shutdown. If a provider needs a private server, the runtime tracks both the client and the guarded server group. Release requires both to stop. A pause leaves admitted work and timeouts running.
- **Artifacts.** For direct runs, local jobs and dynamic Git groups, each attempt with file outputs gets a fresh `artifactDir`. Storage verifies SHA-256 before accepting copies. Each reader receives its own copy.
- **Reuse.** A [reusable operation](guide.md#reusing-a-file) can receive all verified outputs from a matching completed run before admission. A competing pause, withdrawal or admission prevents that transfer. The accepted result survives cleanup of the source.
- **Packages.** Only `sync` fetches packages. The application verifies the lock and vendor files locally. Storage pins used packages for direct runs and the entire catalogue for queues. The runtime resolves package executables against that copy.

### Effects and recovery

The application locates a run in the shared SQLite index and checks the pinned executable's SHA-256. That build replays the private records without external actions. Storage checks the version atomically. No database transaction spans a process wait or a human decision.

1. The driver holds the execution lease. `q` detaches the terminal while the driver continues. Observers read the same persisted state.
2. `resume` reconciles receipts, processes, directories and artifacts. If an exporter may already have published, [verify the external effect](guide.md#after-a-failure) before authorizing a retry. Consent alone cannot release resources.
3. Engine offers [session choices](guide.md#after-a-failure) from the current failure and next assignment. The application binds each token to the run, generation, attempt, cursor, run mode, next assignment, choice and any continuation address. It rechecks the cursor after driver handoff. The journal records the choice in `retry.sessionMode` and run continuation in `resume`. Replay uses receipts and recorded decisions. A lost reply calls for reading the journal before another write. Explicit continuation ends at a confirmed loss. Other turns retain automatic session restoration. An automatic `unstarted` retry keeps the choice and uses the normal deadline and budget.
4. [Automatic retries](guide.md#automatic-retries) use confirmed causes, due time and remaining dispatches for this turn. The scheduler uses the same deadline to choose work and explain waits. Notifications follow a successful write and never decide the graph result.

### Cleanup

After a successful job or audit, the Git adapter verifies ownership, registration, HEAD, index and contents before releasing worktrees. Ignored files can disappear at release. Unexpected edits in an author or verification tree preserve it for inspection.

A nonempty dynamic Git group shares one temporary worktree from the job base. It runs preparation once. After processes stop and outputs are secured, the adapter discards undeclared changes and releases the tree. Uncertain ownership or registration blocks removal.

[Run cleanup](guide.md#history-and-cleanup) checks shared summaries and Git references. Storage commits a removal receipt with all accepted commits before deleting materials. An interrupted cleanup can finish from this receipt. `clean` and `update` release unused builds across projects.

## From a tree to the run result

[generate](../examples/generate/workflows/generate.toml) calls `git-delivery`. In `ap plan --graph` expand `J1/ship`. In [review](../examples/generate/workflows/review.toml) the same steps are written explicitly.

| Step | What it confirms |
| --- | --- |
| `snapshot` | A snapshot after the last edit. Within the spec directories, only the assigned spec and its log may move |
| `verify` | The required reviews passed on this snapshot. The author's commit is created, and the project command passed on a clean copy of it |
| `candidate` | The changes join the last accepted result. A new merge commit gets a fresh check |
| `deliver` | Required audits, approvals and owner criteria hold for the current candidate |

Authors can work in parallel. One job or audit holds integration from candidate dispatch until acceptance or removal, including during conflicts and recovery. The first ready job by priority takes the next turn. The engine records the accepted base and result together. A later export failure leaves that pair intact.

**Milestones.** Only integrated jobs count. Audits on a shared boundary start from the same accepted commit. The next group waits for every audit, including its exports.

**Independent delivery.** A direct link from `verify.commit` to `deliver.inputs.candidate` bypasses integration. The commit has the queue base as its only parent and changes neither the series nor audit groups.

Git retains accepted commits under `refs/autopilot/` until cleanup. The owner [saves and applies the result](guide.md#run-result).

## Where to make changes

| Task | Begin here | Check |
| --- | --- | --- |
| A process, a check or an audit | TOML and, if needed, [`external`](guide.md#external-program) | `plan --graph` or `add --dry-run` |
| A source | `src/project/` and `Adapter::ALL` in `main.rs` | `available`, the bindings and the reasons for refusal |
| A model provider | `src/process/provider/` and `providers` in `main.rs` | The program and the session in `inspect --attempt` |
| A notification channel | `src/notify.rs` and `channels` in `main.rs` | The receipt in `status` and the release of resources on a cancellation |
| A view | `src/cli/` on the ready data of the application | That the facts match `--json` |
| Wording | The template in the code and its line in `locales/ru/messages.toml` | `cargo run --example locales` |
| The choice of work | `candidates` and `waits` in `src/core/scheduler.rs` | Availability and waiting while a resource or the integration is taken |

For a new external resource define its owner, the proof of its release and the reconciliation by the attempt ID. Check a break before the effect, after the effect, and after the receipt but before the write.

## Checking the execution model

Begin with the [registry of invariants](invariants.md). **Simulation** checks a concrete history. **Model Checking** inside Simulation goes through the orders of events. **Integration** checks the real boundaries: Git, SQLite on disk, process groups and the terminal.

```sh
autopilot simulate --scenario model-check-admission --seed 42 --json
```

During a breadth-first search `src/simulation/model_checking.rs` restores every prefix of the journal. Every request and its replay get separate copies of the session. Only a write gives a continuation. Equal states with different histories are checked separately.

For a new guarantee define the start, the set of requests, the depth and a reachable branch. Check the observable facts through the shared `explore`. Link `SCENARIOS` in `src/simulation/scenarios.rs` with the registry and `tests/simulation.rs`.

From the root of the sources, after `cargo fetch --locked`, run `./tools/check`. It includes the static checks, the import boundaries, the translations and both sets of tests. For the tests alone use `cargo test --locked --offline`.
