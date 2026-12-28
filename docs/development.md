# Developing Autopilot with Autopilot

Use the installed CLI from the repository root on a local branch. Prepare the [build tools](release.md#preparing-an-alpha-locally) and run `cargo fetch --locked`. Checks run offline in separate worktrees.

## Prepare a task

1. Sign in to Antigravity CLI (`agy`). The [project configuration](../autopilot.toml) sets `--dangerously-skip-permissions` on `[agents.agy]`. Both implementation and conflict resolution use this agent and can execute commands with your permissions. Inspect the shared settings with `ap get agents agy`. `[agents.codex]` and `[agents.claude]` have comparable rights and take over only when you [switch agents](guide.md#switching-agents), so sign in to their CLIs first. Run trusted tasks only.
2. Ask [`$spec`](../.agents/skills/spec/SKILL.md) to prepare the task. List full IDs in `depends` and the owner's item numbers in `ownerCriteria`. Commit the ready specs in `spec/actual/` and any workflow changes.
3. Set the agent environment before starting or resuming. Choose an ID from `available` and review the proposed jobs and dependencies.

```sh
export AGY_CLI_AUTO_COMPACT_OVERRIDE=800K
autopilot available
autopilot add ID --with-deps --dry-run
```

## Run and verify

```sh
autopilot add ID --with-deps
autopilot plan
autopilot run
```

The first `add` pins the CLI, definitions and base commit. A running queue can start added jobs immediately. Use `autopilot watch` in another terminal.

The [workflow](../workflows/implement.toml) has two steps.

1. `impl` runs [`$impl`](../.agents/skills/impl/SKILL.md) with independent review. The author addresses findings, runs `./tools/check` and archives the unchanged spec with its log.
2. `commit` runs [git-delivery](../src/development/git-delivery.toml). On a clean checkout [`./tools/verify`](../tools/verify) runs `git diff --check HEAD^ HEAD` for a single parent or `./tools/check` for a merge. The owner confirms any `ownerCriteria` on the candidate.

Use `autopilot inbox` and `autopilot show Q` for [decisions](guide.md#the-owners-answer). Check `data.gitResult` in `autopilot status --json` and [save the result before cleanup](guide.md#run-result).
