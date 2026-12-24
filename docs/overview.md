
Autopilot is a local CLI in Rust. It runs commands and AI agents by a graph, passes results between steps and asks a person for decisions. Programs work with the user's rights, without a sandbox.

- [`autopilot.toml`](../examples/research/autopilot.toml) declares operations, the types of inputs and outputs, and resource limits.
- [`workflows/<name>.toml`](../examples/research/workflows/research.toml) links operations into a graph. A step can call another graph.

## Architecture of Autopilot

```text
                              AUTOPILOT
                              CLI / TUI
                                  │
          ┌───────────────────────┼───────────────────────┐
          ▼                       ▼                       ▼
       Sources             Graphs in TOML             Executors
          │                       │                       │
  files · directory      implement · spec         command · program
  specs · Markdown        develop · prompt         external · JSON
                        git-delivery · commit        agent · AI
                          + project graphs                │
                                  │                       ▼
                                  │                codex · claude
                                  │                agy · opencode2
                                  ▼
                             Run control
                                  │
          ┌───────────────────────┼───────────────────────┐
          ▼                       ▼                       ▼
     Workspace                  State               Notifications
  local · directories     SQLite · journal            terminal
   git · worktrees        Files · materials        desktop · macOS
```

[Three development graphs](../src/development/) come with the CLI. `research` and `implement-heavy` below are examples of project graphs. [Notifications](guide.md#notifications) are turned on separately.

## 1. Two reports without AI

In [research](../examples/research) every file from `inbox/` becomes a job in the queue. The shared limit is two steps at a time (`maxParallel = 2`). A [Python script](../examples/research/bin/analyse) reads JSON from stdin and writes its reply to stdout.

```text
                 monday.txt
                      │
         ┌────────────┴────────────┐
         ▼                         ▼
       words                     lines
      6 words                  2 lines
         │                         │
         └────────────┬────────────┘
                      ▼
           Build the report · combine
                      │
                      ▼
           Approval · approve
       Did the owner approve it?
         ┌────────────┴────────────┐
        yes                       no
         ▼                         ▼
      export                  No export
    report.txt
```

Each job has its own directory. **The export gets only the approved version.** After a change a new consent is needed.

### How the queue shares two slots

`autopilot add --source notes --all` puts two jobs in the [queue](guide.md#local-queue-and-inputs): `monday.txt` (J1) and `tuesday.txt` (J2). On `run` the scheduler chooses ready steps by the priority of their jobs. The drawing shows one run from the journal `autopilot events --timeline`.

```text
                 run · maxParallel = 2
                           │
                  ┌────────┴────────┐
                  ▼                 ▼
   Time        Slot 1            Slot 2        Wait for the owner
     │        J1/lines          J1/words               —
     │        J2/lines          J1/words               —
     │        J2/lines         J1/combine              —
     │        J2/words         J1/combine              —
     │        J2/words            free                J1
     │       J2/combine           free                J1
     ▼          free              free              J1, J2
```

**One step takes one slot.** At first J1 gets both slots. When `J1/lines` finishes, `J2/lines` takes its slot. While J1 waits for an approval, both slots are available to other jobs. If you add J2 with `--after J1`, it starts only after J1 succeeds.

## 2. From a task in Markdown to a checked commit

[implement-heavy](../examples/development/workflows/implement-heavy.toml) has eight nodes. **Each frame is one `[[nodes]]` block in the TOML.** The `id` of the node is at the top and its actions are inside. Both reviewers get one snapshot of the files.

```text
                  A task in Markdown
                          ▼
            ┌────────── impl ───────────┐
            │     Author · Codex #A     │◄── repair ──────────┐
            └─────────────┬─────────────┘                     │
                          ▼                                   │
            ┌──────── snapshot ─────────┐                     │
            │   Snapshot of the files   │                     │
            └─────────────┬─────────────┘                     │
             ┌────────────┴────────────┐                      │
             ▼                         ▼                      │
  ┌─── architecture ────┐   ┌──── performance ────┐           │
  │      Codex #B       │   │      Claude #C      │           │
  └──────────┬──────────┘   └──────────┬──────────┘           │
             └────────────┬────────────┘                      │
                          ▼                                   │
                   Both approved? ─── no ─────────────────────┤
                          │ yes                               │
                          ▼                                   │
            ┌───────── verify ──────────┐                     │
            │ Author's commit, checked  │── error ────────────┘
            └─────────────┬─────────────┘
                          │ verify.commit
                          ▼
           ┌───────── candidate ─────────┐
           │  Integrate the changes      │
           │  Check a new commit again   │
           └──────────────┬──────────────┘
                          │ candidate.commit
                          ├───────────────────────────┐
                          ▼ from                      │
           ┌─────────── audit ───────────┐            │
           │ Codex · commit architecture │            │
           └──────────────┬──────────────┘            │
                          │ after                     │ from
                          ▼                           │
           ┌────────── deliver ──────────┐            │
           │      Accept the commit      │◄───────────┘
           └─────────────────────────────┘
```

With `check = true` **the field `accepted` is the verdict**. The value `false` means a refusal, even if the reviewer wrote "approve". The engine waits for both replies and passes the issues on together.

A refusal by a reviewer or an error in `verify` can return the code to author #A. This graph permits one automatic return (`maxRepairs = 1`). Both reviewers check the new snapshot.

### Audit of the commit

`verify` commits the snapshot and runs the project command `vp run verify` on a clean copy of this commit. `candidate` combines the changes. If a merge makes a new commit, the command runs on it again. Then, in a **separate node `audit`**, Codex checks the architecture of the resulting commit. If there is a blocking problem, it asks the owner a question. The [built-in graph `implement`](../src/development/implement.toml) has no audit.

```toml
[[nodes]]
id = "audit"
uses = "project.audit@1"
inputs.commit = { from = "candidate.commit" }

[[nodes]]
id = "deliver"
uses = "git.deliver@1"
inputs.candidate = { from = "candidate.commit" }
after = ["audit"]
```

Through `from` the nodes `audit` and `deliver` get the same commit SHA. The `after` link permits the acceptance only after a successful audit.

### How parallel changes are combined

In a [Git queue](guide.md#local-branch-queue) the tasks [009a](../examples/development/spec/actual/009a-equipment.md) (J1) and [010](../examples/development/spec/actual/010-inventory.md) (J2) begin from commit A in different worktrees. The integration takes one job at a time. The job that is ready first goes first, and of two ready jobs the one with the higher priority. If J1 is waiting for an answer before its integration, J2 is accepted without it. In the diagram J1 was ready first.

```text
                        A · source commit
                ┌───────────────┴───────────────┐
                ▼                               ▼
         J1 · equipment                  J2 · inventory
           worktree 1                      worktree 2
                │                               │
             Reviews                         Reviews
                ▼                               ▼
   ┌─────── J1/verify ───────┐     ┌─────── J2/verify ───────┐
   │      The J1 commit      │     │      The J2 commit      │
   └────────────┬────────────┘     └────────────┬────────────┘
                ▼                               │
   ┌───── J1/candidate ──────┐                  │
   │   B is the J1 commit    │                  │
   │   No merge is needed    │                  │
   └────────────┬────────────┘                  │
                ▼                    Waits for the integration
   ┌─────── J1/audit ────────┐                  │
   │     Codex checks B      │                  │
   └────────────┬────────────┘                  │
                ▼                               │
   ┌────── J1/deliver ───────┐                  │
   │     Accepted · A → B    │                  │
   └────────────┬────────────┘                  │
                └───────────────┬───────────────┘
                                ▼
            ┌──────────── J2/candidate ─────────────┐
            │     Merge B with the J2 commit        │
            │   Resolve the modules.txt conflict    │
            │     Check the new C = B + J2 again    │
            └───────────────────┬───────────────────┘
                                ▼
                ┌────────── J2/audit ───────────┐
                │        Codex checks C         │
                └───────────────┬───────────────┘
                                ▼
                ┌───────── J2/deliver ──────────┐
                │       Accepted · B → C        │
                │  Both changes are the result  │
                └───────────────────────────────┘
```

Both tasks add a line at the top of `modules.txt`. In [this project](../examples/development/autopilot.toml) Autopilot asks a Codex agent to resolve the conflict through `integration.resolve`. Without this setting the owner deals with the conflict.

**Why check C again?** Two changes may pass the check separately and break the build together. B was already checked as the commit of J1. Until J2 is accepted, the result is still B.

Autopilot keeps the [final commit](guide.md#run-result) until `clean`. The owner decides whether to apply it to the working branch.

A separate fix does not have to join this series. In a graph without `candidate` the job gives [an independent commit](guide.md#independent-commits) made from A. It does not wait for the integration.

### Audit of a group of tasks

In this project `[[milestones]]` with `every = 4` starts a [separate graph](../examples/development/workflows/audit.toml) after every four integrated tasks. In the example with two tasks it does not start.

```text
      base of the first accepted      commit of the last accepted
                └───────────────┬───────────────┘
                                ▼
               ┌────────── M1-1/audit ───────────┐
               │  Codex · check of the J1–J4 set │
               └────────────────┬────────────────┘
                                ▼
                          J5 may begin
```

Inside a group the jobs are accepted as they become ready. In the plan both inputs refer to the step `M1-1/@base`, which opens the worktree of the audit after all four acceptances. If J2 was accepted first and J1 last, the audit gets the base of J2 and the commit of J1.

## How a step starts

```text
                TOML + inputs
                      │
                      ▼
                  Compiler
              The checked plan
                      │
                      ▼
                  Scheduler
        Dependencies, slots, resources
                      │
                      ▼
              Engine · decision ◄──────────────┐
                      │                        │
                      ▼                        │
       The admission goes to SQLite            │
                      │                        │
                      ▼                        │
             The program starts ─────────► Result
```

[`autopilot plan`](architecture.md#the-path-of-a-command) expands nested graphs and checks types and links without executing anything. On `run` the scheduler proposes ready steps. Only the engine changes the state of the run. The application saves the decision before the program starts.

After a failure `resume` restores the state from the journal. If an exporter may have written the file but the confirmation was lost, [a retry needs the owner's decision](guide.md#after-a-failure).

## How the engine is checked

[Model checking](architecture.md#checking-the-execution-model) helps to find errors that depend on the order of events. On a small graph the test goes through sequences of events to a given depth and checks at each step that the rules hold. For example, while the second version is being checked, the engine has to [reject a late reply of a reviewer about the first one](invariants.md#review).
