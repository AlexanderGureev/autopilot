# Developing Autopilot with Autopilot

Start the installed `autopilot` from the root of the repository on a local branch. Version 1.4.0 is fine for the first run. The first `add` pins the CLI build, the definitions and the base commit. The tests start a CLI built from the sources being checked. The driver process keeps working on the pinned build.

## Prepare a task

1. Prepare the [build tools](release.md#preparing-an-alpha-locally) and the Cargo cache with `cargo fetch --locked`. In the worktrees the checks run offline.
2. Check that `codex` and `agy` are in PATH, that you are signed in to both CLIs and that the permissions are set. The author needs to write in its worktree and to run the checks, the reviewers only need to read and to use Git commands. Both providers get access to the materials of the task.
3. For a new task ask `$spec` to prepare a spec. Check the full IDs in `depends` and the numbers of the owner's criteria in `ownerCriteria`. Before you queue them, commit the finished specs in `spec/actual/` and the changes to the workflow in Git. Drafts and tasks whose log was started by hand are not picked up.

For a short series, you can run `$impl` by hand. Sort `spec/actual/` by name. In `054-k7m2x-storage.md` and `055-k7m2x-import.md`, the first three digits suggest which task to start with. Both tasks share the suffix `k7m2x`. If import requires storage, its header must include `depends = ["054-k7m2x"]`.

Use `$impl 054` when the prefix is unique. If a merge brings in `054-p9w3z-auth.md`, use `$impl 054-k` or the full ID for storage. An exact ID takes priority over a prefix.

## Check the plan and run

Take the series 040–042 as an example. Put in your own IDs from `available`. Diagnostics about documents of the old format in `spec/archive/` do not stop you from choosing finished specs.

```sh
autopilot available
autopilot add 040 041 042 --with-deps --dry-run
```

For one task give only its ID. For example, `autopilot add 041 --with-deps --dry-run` includes the missing 040. In the full series 041 and 042 can be prepared in parallel once 040 is accepted. The one that is ready first is integrated first.

In Codex you can ask [`$autopilot`](../skills/autopilot/SKILL.md) for the same preview. For example, "`$autopilot` show the plan of 041 with its dependencies without writing to the queue".

When you have checked the series and are ready to start the models, create the queue and check the plan before `run`.

```sh
autopilot add 040 041 042 --with-deps
autopilot plan
autopilot run
```

In a queue that is already working `add` may dispatch a new job at once. To watch, open `autopilot watch` in a second terminal from the same directory.

## How a result is accepted

[Operations and limits](../autopilot.toml) · [The graph of one task](../workflows/implement.toml)

1. Codex with GPT-6.3-Astra runs `$impl` in a separate worktree, checks the result and moves the spec with its log to the archive of the candidate.
2. Two independent sessions check copies of one snapshot. Astra goes through the criteria and looks for defects. Gemini 4 Neon checks the architecture and complexity through `agy`. All three executors have the effort `xhigh`. On a refusal the author gets the issues of the finished round together. After the fixes both reviews are repeated. The limit is two automatic repairs per task.
3. After both approvals the snapshot is committed and `./tools/check` runs on a clean copy of this commit. It runs again only if the integration makes a new commit. If `ownerCriteria` is not empty, the owner has to decide on this version.

If a decision is needed, open `autopilot inbox` and `autopilot show Q` with the ID of the question. [How to answer and continue](guide.md#the-owners-answer). On an integration conflict check the files named in the integration tree and fix them without a commit before you confirm the repeated check.

**The working branch stays as it was.** In `autopilot status --json` check `data.gitResult`, including `complete`, `diff` and `resultSha`. Before `clean` [save the commit you need as a separate branch](guide.md#run-result). Applying it to the working branch and publishing it are up to the owner.
