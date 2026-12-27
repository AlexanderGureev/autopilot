# How a workflow runs

[`autopilot.toml`](../examples/research/autopilot.toml) defines operations and limits. A [workflow](../examples/research/workflows/research.toml) connects them. `ap plan` checks the graph. `ap run` executes it and records each decision.

## Two reports without AI

In [research](../examples/research), each file in `inbox/` becomes a separate [queue job](guide.md#local-queue-and-inputs). Both jobs share two execution slots.

```text
monday.txt  → words ─┐
            → lines ─┴→ combine → approve → export → report.txt

tuesday.txt → words ─┐
            → lines ─┴→ combine → approve → export → report.txt
```

While the owner reviews Monday's report, both slots are available for Tuesday's job. Each export writes the approved version in its own directory. Use `ap events --timeline` to see the actual order.

## From a spec to a checked commit

In [implement-heavy](../examples/development/workflows/implement-heavy.toml) two reviewers check the same snapshot. Each returns a boolean `accepted`. A refusal sends all issues to the author for one repair. Both reviewers check the replacement.

```text
                   ┌→ architecture ─┐
impl → snapshot ───┤                ├→ verify → candidate → audit → deliver
                   └→ performance ──┘
```

`verify` checks the author's commit on a clean copy. `candidate` integrates the changes. `audit` examines the resulting commit before `deliver` can accept it.

## Two jobs in Git

[Equipment](../examples/development/spec/actual/009a-equipment.md) and [inventory](../examples/development/spec/actual/010-inventory.md) start in separate worktrees at A. Both edit `modules.txt`. Suppose equipment is ready first.

```text
A ─┬→ equipment → B ─┐
   └→ inventory ─────┴→ merge → check C → accept C
```

Only one job integrates at a time. The merge gets a fresh check because both changes can pass alone and fail together. Until C is accepted, the result is B.

The [project](../examples/development/autopilot.toml) assigns conflict resolution to Codex and schedules a group audit every four integrated jobs. [Independent commits](guide.md#independent-commits) start from A and stay outside the series.

The [run result](guide.md#run-result) stays local until cleanup. The owner decides whether to apply it.

[Guide](guide.md) · [Execution and recovery](architecture.md) · [Invariants](invariants.md)
