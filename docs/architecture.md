# How Autopilot executes a graph

**The plan defines the links. The scheduler proposes work. The engine makes the decisions.** The application saves every decision before an action goes to an executor. This is why a run can be restored from its journal.

[Path of a command](#the-path-of-a-command) · [Code map](#code-map) · [Recovery](#effects-and-recovery) · [Git](#from-a-tree-to-the-run-result) · [Extending](#where-to-make-changes) · [Checks](#checking-the-execution-model)

## Two documents

In [research](../examples/research) the source `notes` reads two files. Each becomes a **job**, a graph with concrete inputs. Both jobs belong to one **run** of the queue. The run has one plan and a shared limit of two slots.

```text
J1  monday.txt  → words ∥ lines → combine → approve → export
J2  tuesday.txt → words ∥ lines → combine → approve → export
```

`words` and `lines` read one text. `combine` waits for both numbers. While the owner reads the first report, the free slot can go to the second job. Both exports write `report.txt` to different directories.

| Question | Where the answer is |
| --- | --- |
| Which document came in? | The source, the key, the revision and the bindings of the inputs are saved by `add` |
| Who reads the result? | `from` links ports. `after` only sets the order |
| Who starts first? | Among the ready jobs the priority, `maxParallel` and the capacity of the resources decide |
| Which version may be exported? | The [graph](../examples/research/workflows/research.toml) passes `approve.subject`. A changed material withdraws the decisions that depend on it |

Check it in the directory of the example with `ap add --source notes --all --dry-run`. In the direct variant `ap plan --workflow research --input 'text=One two'` the same graph gets its text from the command.

## The path of a command

```text
TOML + inputs → compiler → plan
                             ↓
          event → Engine ← scheduler
            ↑        ↓
            │     the decision is written with a version check
            │        ↓
            └── execution fact ← permitted action
```

1. **Check.** In [checks](../examples/checks) the commands `plan --workflow checks` and `run --workflow checks` go through one compiler. It checks references and schemas and expands nested graphs. A static `foreach` becomes a call with an ordered list of ordinary child paths; a dynamic `foreach` over a predecessor's typed array output stays a single checked template (`node × N`, without `members`) in the pinned plan until the engine validates the accepted list and fixes its ordered composition in one decision before any member starts. In a Git queue a dynamic `foreach` is allowed in an ordinary job without delivery and before the sole `git.snapshot` of a delivery job; a nonempty group opens one temporary worktree from the job's pinned base commit, prepares it once with `git.prepare`, runs members with per-attempt `artifactDir`, and releases the temporary worktree (with undeclared edits and ignored files) on completion, cancellation, revocation or `remove --abandon`. Composition, group worktree lifecycle and member states are restored deterministically from the pinned plan and journal, and revoking the ground withdraws old reservations, releases the previous group worktree once idle and clears the composition without carrying over prior outputs by index. The engine closes the call with one version per output only when all members succeed (and the temporary worktree is released in Git). The journal revision, generation and port address identify the ordered composition, including an empty one. A preview ends here.
2. **Dispatch.** Only `format` is ready. The engine reserves a slot and dispatches the action `start`. It gets a unique `attemptId`. This is an **attempt**, even if the program is never started.
3. **Admission.** The application checks the working directory and the program. Only a saved `admit` permits the start. If another client has already written a pause, the reservation waits. On `stop` it is withdrawn.
4. **Result.** The executor returns `finished`. The engine checks the reply and decides whether `test` is available. In `inspect --attempt` the physical outcome is in `outcome` and the decision is in `decision`.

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

**Built-in projects.** Only the assembly root and `cli::examples` use the public surface of `app::demo`. Its catalogue supplies `get examples`, release archives, demo help and the gallery. Mark a project for offline playback in its catalogue entry and keep the work itself in the example's TOML and programs. The CLI owns the display and input. The application chooses the project by name and exact build, checks its files and serializes preparation per name. When a catalogue entry declares a local Git repository, the demo module checks Git before writing a queue, initializes a fresh isolated repository with its declared branch and training identity via the Git adapter wired at assembly, verifies the base repository on subsequent runs without resetting changes, and isolates demo CLI calls from personal Git config. The same catalogue inputs drive a direct workflow preview, start and copy instructions. Only queue previews add jobs. Direct starts keep the name lock until the run ID appears in history or the client exits. For an open direct run the saved destination restricts the owner to reporting the exact ID after comparing its pinned plan. Ordinary run creation, version checks, the driver lease and history own execution. The gallery releases the terminal to the ordinary client and reads results through status and inspect. Only clean removes a saved result.

The [architecture check](../tools/architecture.rs) enforces import directions, private submodules and the absence of direct dependencies from demos to the engine, adapters and journal. Review the registration and command flow for special cases based on names. The import graph cannot detect those decisions.

The core is synchronous. The time, IDs and facts come in as inputs. A process rule returns a `Next` proposal. Only the Engine changes the state. Execution, replay and Simulation use the same transitions.

### Language of messages

A rule or an adapter returns a `Message`: an English template with named arguments. The interface renders it in the selected `Locale` at the moment it prints. `locales/ru/messages.toml` maps the English template to Russian, and `locales/<language>/` holds the guide, the command notes and the example cards.

- **English is canonical.** JSON, comparisons and the journal use the English text. On opening, the application replays the journal and gets the templates back, so any language can read any run.
- **Facts from outside stay as they are.** Words of programs, agents, the owner and the system, and technical diagnostics are plain strings in every language.
- **One switch.** `main.rs` reads `AUTOPILOT_LANG` once and passes the `Locale` on. `tools/locales.rs` checks that every template has a translation with the same arguments, that nothing is left over and that both editions of the guide have the same commands.

## Jobs and addresses

| Mode | Key of an open run | Working directory |
| --- | --- | --- |
| Direct | The canonical root and the workflow | The project root |
| `local` | The canonical root | The directory of the job generation |
| `git` | The common Git directory and the full name of the local branch | A worktree with a detached HEAD |

An addition goes in three steps, the same for every source, the CLI and the screen. The operator checks the choice and notes the queue, the source and the base. The adapter reads the records while nothing of the queue is open. The import takes the finished snapshot and refuses it if the queue, the source or the base has changed since. A driver polls a slow program between its other work.

The first `add` that writes pins the definitions. A preview and a write use one proposal of the change. Before it is applied the Engine checks the facts again. The position of a job is its priority, for the preparation and for the choice of the next integration. The order of acceptance is not stored. It follows from the journal versions of the accepted outputs.

### Owners and lifetimes of facts

| What changes | What stays |
| --- | --- |
| An event moves the journal cursor | `queue.revision` changes only when the plan of the queue is edited |
| [Replacing an assignment](guide.md#snapshot-and-replacement) changes the generation, the directory, the context and the budgets | The job ID, the history and the numbering of attempts |
| A repair creates a new version | The original instruction of the author. The checks and approvals that depend on the version are repeated |
| An answer, a withdrawal or a cancellation closes a request | The ID and the reason for closing stay in the history. Repeating the same answer creates no record |
| An attempt ends | It keeps its slot and resources until the release is confirmed |

An approval in a graph is in force as long as the original material, the approvals that passed it on and the required results of the producer's checks remain, including a permitted skip. The compiler follows the expanded inputs and outputs. An `after` link by itself only sets the order. On a return the engine drops the checks, the dependent approvals and the right of admission of the old reservation in one transition. The fact of the answer stays in the journal. A repeated check of the same version needs another `requestId`.

The boundary of an external action is the `admit` record. An early approval in parallel with D allows a publication before the table is returned. An explicit wait for D rules this race out. After the admission the outcome is saved with the original inputs. The output of a program has grounds of its own. A `blocked` dialogue is tied to the attempt and its inputs. If they change, the result has to be reconciled. [An example and the owner's actions](guide.md#the-owners-answer).

## The contract of an attempt

`actions` holds the executor, the version of the inputs, the instruction, the outputs and the session. `admit.site` fixes the place of execution and the chosen program. The runtime owns the process groups and the pipes. The evidence that the main program started, the outcome and the stop of the groups are written separately.

A fresh local external reservation with [reuse enabled](guide.md#reusing-a-file) can instead receive a verified `finished` fact before admission. The existing preparation worker keeps the driver free to poll programs and their deadlines. Storage takes shared access to a closed source in creation order (newest first), replays its records and releases SQLite before copying. The application compares the contract and the actual inputs, checks the final accepted versions and verifies the copies. The engine accepts all ports at the current revision in one decision. Concurrent withdrawal, pause or admission prevents this write. A crash leaves either a reservation without a program start or a committed result that replays without the source.

For direct runs, local jobs and Git dynamic `foreach` group attempts the runtime reserves a fresh `artifactDir` under the workspace for each attempt with file outputs. The request names the directory. The journal keeps the returned relative names and the hashes of the saved files. After the group stops and the receipt is published, the runtime removes the directory without following links. If removal fails, recovery finishes it before handing the receipt to the engine. Ordinary Git worktree steps keep their own output and release rules.

If an executor needs a private server, the adapter gives the command, checks the address and prepares the connection. The help, the server and the check of the session count towards the preparation time. When the adapter asks, the application passes the address of the last confirmed turn of the current job generation. The journal stays with the application.

`process/group.rs` alone starts, limits and stops a process group. An attempt adds its directory, marks and receipt. A program of a source needs none of them, `process/capture.rs` only collects its reply, and the guard leads its group.

Before the server is allowed to start, the runtime assigns to the attempt the group of the client and a separate group of the guard with the server. When the attempt ends or the driver dies, the guard closes the stdin of the server and waits for it to exit. After 10 seconds it sends SIGTERM, after 5 more SIGKILL, and the attempt that relied on such a server fails. The helpers of the server share its group and are stopped with it. To release the reservation both groups have to be confirmed as stopped. During a recovery their absence is checked without sending signals or starting the CLI. If the driver died before the groups were recorded, no server has started, and the marks of the start decide as for any other executor. This check alone does not confirm the outcome of the main program.

A pause forbids dispatch and admission. The clock of a program that has already been admitted keeps running. Withdrawing the attempt itself, on a stop or a timeout, ends its execution. A late result of a withdrawn attempt stays in the receipt and is not passed on.

### Effects and recovery

An exporter may have written the file and lost the connection before the receipt was sent. **A second start may duplicate the result.** Check the file itself and the journal of the external system.

1. The application checks the shared format 8 environment (SQLite header without triggering foreign journal recovery, leftover materials, and the `kit` files binding `state/autopilot` and `share/autopilot`) before writes in the installer, `update` and state commands. It finds the run by the shared SQLite index and verifies the pinned CLI binary's own SHA-256 before handling or transferring work. Reading by ID is possible without the project. Control needs the original root. The right to drive is separate from the right to read.
2. Only the pinned build parses, verifies and appends private run data (plan body, event records, delivery and executor receipt payloads, Git receipt payload, and `local` reuse). On opening, the application replays the plan and the journal without external actions. After someone else's write the storage reads and replays the new records since the last verified sequence number. Receipts may arrive without a change of the cursor.
3. `resume` reconciles the old attempt, its directory, materials and receipts. With an unknown outcome [the owner's decision and a new reconciliation](guide.md#after-a-failure) are needed. A consent alone does not release a resource.
4. On a version conflict a stale decision is not executed. The saved receipt stays for the recovery.

**Automatic retry.** The adapter reports the available causes when the catalogue is assembled, and the checked facts of the protocol in the receipt. The compiler pins the rules of the project, of each call and of the service phases. The engine compares the facts with the start, the outcome, the session, the outputs and the release of the group. The due time is counted from the time of the last confirmation written. The scheduler and the explanation of waiting check the same due time. The driver limits its waiting to the nearest one and returns Wake even when there are no processes. Reading the time for the screen writes nothing.

An automatic dispatch has a link to the previous attempt and the grounds in the journal. The spending is derived from the dispatches of the current turn. A retry goes the same way of assignment and admission as after a consent. Restoring a reservation before its admission does not spend the limit again. The rules and an example are in the [guide](guide.md#automatic-retries).

**Retrying an agent.** The engine checks the failure of the last dispatch itself in the current assignment and turn, the release of the resource, the outcome, the inputs and that nothing was withdrawn. The application ties the proposal to the run, the generation, the mode, the cursor and the action. A view checks the Git base without writing. The consent `Retry` permits one attempt atomically and, with `resume=true`, continues the run. The scheduler chooses the work after it wakes up. Other failures and questions are kept. If the reply is lost, the client checks the record by the cursor. If the driver left before it woke up, the client takes over and reconciles the dispatches. If the version changes before the write, a new decision is needed.

The adapter checks that the turn has ended and that the session belongs to it before it parses the final reply. Even with an error in the reply the confirmed address of the dispatch is kept. Before it continues, OpenCode 2 compares it with the last request of the export, the session ID, the directory, the reply of the assistant and a successful idle without an error.

**Interactive start.** For `run`, `resume` and `retry` in a terminal the starting process waits for its child to exit and passes the stop signals to it. A `watch` observer holds the access to the run itself. After confirmation it restores the terminal and starts the pinned driver. A targeted retry carries the selected step and token.

For a stopped run, the application offers a combined decision only for the last unanswered retry of an attempt interrupted by that stop, with unknown effects, no driver and no pending or approved assignment withdrawal. The observer holds the election lock while checking that no driver is active, verifying the displayed question and cursor, and submitting an ordinary `Answer` at that exact version. It releases the lock before the handoff and closes its reader so the driver can clean up after cancellation. Only a successful writer hands the new cursor to the foreground `resume` process. If the write result is unknown, the application reads the journal without resubmitting or taking over. The new driver must acquire its own lease. It checks the cursor after synchronization and reconciliation and writes `Resume` only at that version. A conflict leaves the newer decision intact. Normal reconciliation, input checks and admission still apply.

When the child takes over, it opens the driver's screen and creates a separate OS session before the executors start. On `q` it restores the terminal, disconnects the standard streams and passes the ID to the starting process through a private pipe. The shell gets control back. The driver keeps its right to drive and handles answers from other clients without starting steps again.

**Storage** checks the SHA-256 hashes of required graph artifacts before it locks SQLite. The whole shared database is checked only for a decision about all runs: a new run, a control command, a removal and the collection of builds. The application waits for a program or a person outside the transaction.

**Packages.** `project.rs` and `app/packages.rs` verify declared `[packages]` locally against `autopilot.lock` and `autopilot.vendor/` without Git or network access and strip raw `git` URLs from `Sources` before planning or saving a queue. Only explicit `ap sync` invokes `git/packages.rs` through a guarded process group (`process/capture.rs`) with a 120-second per-package limit, checks the whole unified catalog, and publishes atomically under `.sync.lock` and `.sync.journal`. On first write Storage copies verified packages into `<run>/packages/` (used packages for direct runs, the whole catalog for queues); the runtime checks package integrity before admission, before spawn, on completion, on reconciliation and during reuse transfers, and resolves package-relative `argv[0]` inside that pinned copy. Core receives only verified sources and package digests with no filesystem, network or Git access.

**Notifications** are sent by the client that wrote the event. Sending begins after the commit. A delivery receipt does not change the result of the graph.

**Worktree release.** After a successful job or audit, `git.rs` checks ownership, registration, locks, HEAD, index, submodules and the files against the accepted author version or the version opened for the copy. Each path uses the latest output saved in that checkout. Before restoring HEAD it removes ignored files and verified outputs outside the checked version, keeping the ignore rules until their contents are gone. Git removes the worktree and its registration. Unexpected edits, initialized submodules and removal failures retain the checkout. Unconfirmed ownership or loss of a saved copy stops the run. A temporary dynamic `foreach` group worktree (`group-*`) has its own release phase: once all processes using it stop and accepted member artifacts are verified in storage, `git.rs` checks ownership, registration, locks, HEAD, index and submodules, records a release marker for crash-safe resumption, removes untracked and ignored files without following symlinks, restores tracked files and removes the worktree without `--force`; loss of ownership, unexpected registration, HEAD, index, lock or removal errors preserve the doubtful tree with an obstacle showing the reason and path without weakening protection of author or copy worktrees. At successful closure `app/materials.rs` requires the same job and audit exports as `status`, `inspect` and the cleanup preview.

**Run cleanup and build release.** `app/history.rs` and `app/cleanup.rs` validate only the shared summary facts from the owner (ignoring detail fields of `status` that may differ across builds) against the shared index. `git/cleanup.rs` checks ownership, registrations, contents, refs and the outer `(run, attempt, payload)` Git receipt header, then moves or removes the authorized worktrees before Storage commits the shared removal receipt (including the series commit and every independent commit). The materials directory of a run is removed without following symlinks once the receipt is committed; a committed receipt lets any build finish cleanup without the earlier binary and no longer retains that binary. `installation.rs` releases idle builds without references across all projects in the kit automatically during `clean` and `update`, retrying busy builds on the next `clean` or `update` even when the project history is empty or the version is unchanged. [How to clean up](guide.md#history-and-cleanup).

## From a tree to the run result

[generate](../examples/generate/workflows/generate.toml) calls `git-delivery`. In `ap plan --graph` expand `J1/ship`. In [review](../examples/generate/workflows/review.toml) the same steps are written explicitly.

| Step | What it confirms |
| --- | --- |
| `snapshot` | A snapshot after the last edit. In `specs` only moving the assigned spec and adding its log are allowed |
| `verify` | The required reviews passed on this snapshot. The author's commit is created, and the project command passed on a clean copy of it |
| `candidate` | The changes are combined with the last accepted result H. If this makes a new commit B, the check is repeated on it |
| `deliver` | The audit and the approvals of the graph have passed, the owner's criteria are confirmed and the pair H → B is current |

Authors can work in parallel from base A. Jobs and milestone audits use the same integration, one commit at a time. The Scheduler gives a free integration to the first ready job by priority. The Engine derives who holds it from the state of the candidate, so a conflict, a question or a recovery cannot let another job through. It becomes free on acceptance or on removal of the job. A commit that fails `verify` goes back to its author before the integration starts, so nothing returns from there. The first integration takes H = A. On `Next::Accept` the engine compares H and the candidate and writes `base` and `commit` together. The next integration gets H = B. A failure of a later export does not cancel the acceptance.

**Milestones.** Before the first full group, the queue compiler expands each pending audit in a disposable plan. The same checks apply to the real calls. Only integrated jobs count towards a group. At a shared boundary all audits open on the last job commit. Their delivery chains compete for the same integration. The next group waits for all audit calls to succeed, including any exports after acceptance. The journal orders the accepted pairs from both jobs and audits.

**Independent delivery.** The compiler looks at the source of `deliver.inputs.candidate`. Without a `candidate` step it is `verify.commit`, and the chain of the job in the plan has no `candidate` field. `Queue::base` keeps A for such a job, and `Queue::accepted` leaves it out. So it moves neither H nor the groups of audits, never takes the integration and is not compared with the last accepted pair. The rules for consumers of the commit, the criteria, the check of the target and the recovery are the same. The adapter also checks that A is the only parent of the commit. Its service ref is the only thing that holds it, so the receipt of a cleanup lists every accepted commit before the history is deleted.

Git holds the objects in `refs/autopilot/`. The journal decides which commits are accepted. [Comparing the result and applying it to a branch](guide.md#run-result) is up to the owner.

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
