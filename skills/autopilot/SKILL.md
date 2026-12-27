---
name: autopilot
description: Helps build and check a local graph of work, manage the development queue, follow a run and continue an interrupted one with Autopilot.
---

Start with `autopilot get`. Look commands up with `ap get NAME`. If the name `ap` is taken, use `autopilot`.

Write to the owner in their language. `AUTOPILOT_LANG=ru` switches the interface to Russian. JSON is the same in every language.

## Before a run

- Work only with trusted projects and providers. Executors have the user's rights. Give colleagues the TOML, scripts and permitted inputs. Keep the history and keys in private storage.
- `ap demo` opens the offline gallery. Use `ap get demo` for controls and requirements. In `agents` and `conflict` directories and copies run commands through `./bin/demo-env ap ...` to keep using the local simulator. Connect real models only in a copy with owner consent. Calls can incur costs.
- Begin with `ap get examples`. For an example take `data.files` from the JSON and the `chmod` command from its card. `workflows` and `operations` need the whole project, nested graphs included. A skill for the author is optional. Declare quality checks as separate nodes, as in `page`.
- Check `plan` or `add --dry-run`. Show the dependencies, the priority and the audit groups. Git jobs are integrated one at a time, the first ready by priority. A graph without `git.candidate@1` gives an independent commit from the source commit of the queue and does not wait for the series. Say which way each job goes, and that a late fix still starts from the old base. For a required order use `depends` or `--after`. To start work, get the owner's instruction. A driver may dispatch an added job at once. After the start `move` works for jobs that are not dispatched yet and can change the current audit group.

## Specs and decisions

- Open `ap get add` and `ap get examples publish`. Check `format = 1`, the full IDs in `depends` and the items in `ownerCriteria`. Check `ap available` and `ap add ID --with-deps --dry-run`.
- A source with `adapter = "external"` is a program, see `ap get examples issues`. `available` and `add --dry-run` already start it, and it may use the network. Check the script first.
- To read in local pass `text` or `file`. To deliver from Git pass the original `path` to the required author. Keep the assignment, the neighbouring documents and the drafts. After the move look for the same pair in `archive`.
- `completed` in a candidate means that the author is done. For `accept-criteria` show the owner both documents from the given commit, all the item numbers and both SHAs. A new pair needs a new decision.
- Open `inbox` and `show`. Pass to `answer` only the owner's exact words or their explicit decision. The executor sees the answer. Do not pass secrets and do not copy the conversation into documents.

## Continuing and the result

- Check `status --run ID --json`, above all `build`, `live`, `attention` and `nextRead`. Compare `outcome` and `decision` with `inspect --attempt`. If the outcome is unknown, check the consequences before a retry. Closing `watch` does not stop the work, and `wait` does not resume it.
- A dispatched Git assignment cannot be replaced. For a failed local file, request a withdrawal after `stop` and a check. Once `replace-assignment` is approved, repeat `add --replace` before `resume`.
- Show the contribution from `data.delivery`, the checks, the conflicts, the diff commands and the overall `gitResult`. An independent commit is not in `gitResult`, take it from `jobs[].accepted`. If an export fails after acceptance, save the SHA and explain how to repeat the exporter.
- Before `clean` warn that the history and materials will be deleted. Show `git branch NAME SHA` for the result of the series and for every independent commit, all of them are in `preserve` of `clean --dry-run`. The owner applies the result of the series with `git merge --ff-only FINAL_SHA` after checking the branch, HEAD and that the directory is clean.
- Keep the pinned build for each saved run. `clean` and `update` release unused builds automatically.
