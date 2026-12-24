# Autopilot and alternatives for local automation

21 December 2026 · macOS arm64 · some of the trials on Linux arm64

**Autopilot is worth keeping for development by spec and for bug fixes.** It ties together a review of an exact version, a check of the combined changes and a saved commit. For reports and file processing on a schedule try **Dagu** first, for integrations with services try **n8n**.

The target scenario is an employee behind a VPN who describes a workflow to an agent, checks the plan, runs it locally and shares the graph and the scripts through an internal Git.

## What to choose

| Tool and licence | When to consider it | What limits the choice |
| --- | --- | --- |
| Autopilot 1.4.0 · [MIT](../LICENSE) | [Parallel reviews](../examples/development/workflows/implement-heavy.toml), returns to the author, one-by-one [acceptance of commits](architecture.md#from-a-tree-to-the-run-result) | A schedule and an import from Jira need an external program. Windows needs WSL 2 |
| Dagu 2.31.1 · [GPLv3+](https://github.com/dagucloud/dagu/blob/v2.31.1/LICENSING.md) | One binary, YAML, a schedule, collections, [OpenCode](https://github.com/dagucloud/dagu/blob/v2.31.1/skills/dagu/references/harnesses.md#managed-opencode-sessions) | In the Git experiment the merge order and the repeated checks had to be written in a script |
| afactory 0.15.4 · [Apache 2.0](https://github.com/PakhomovAlexander/afactory/blob/v0.15.4/LICENSE) | Independent acceptance, a token budget, [shared catalogs with pinned versions](https://github.com/PakhomovAlexander/afactory/blob/v0.15.4/docs/task-execution/shared-catalogs.md) | There is no built-in [OpenCode adapter](https://github.com/PakhomovAlexander/afactory/blob/v0.15.4/docs/providers.md). The [Jira source](https://github.com/PakhomovAlexander/afactory/blob/v0.15.4/crates/af-source-issue/src/jira.rs) needs Jira Cloud |
| Archon 0.20.2 · [MIT](https://github.com/coleam00/Archon/blob/v0.20.2/LICENSE) | Nested repair loops in YAML, sharing sets of workflows and scripts | OpenCode needs a [separate plugin](https://github.com/coleam00/Archon/blob/v0.20.2/packages/docs-web/src/content/docs/getting-started/ai-assistants.md) |
| Kandev 0.109.0 · [AGPLv3](https://github.com/kdlbs/kandev/blob/v0.109.0/LICENSE) | A development board, Git worktrees, [polling Jira Server/Data Center with JQL](https://github.com/kdlbs/kandev/blob/v0.109.0/docs/public/integrations.md#jira-issue-watches) | It needs a running service. According to the documentation polling sees only the first 50 matches |
| n8n 3.6.8 · [Sustainable Use License](https://docs.n8n.io/n8n-community-license/community-license) | Integrations of services, visual debugging, graphs built with an [SDK and MCP](https://docs.n8n.io/connect/workflow-sdk) | The local 3.x version needs [Docker](https://docs.n8n.io/changelog/v30-breaking-changes.md). Ordinary branches of one run go [one after another](https://docs.n8n.io/build/flow-logic/understand-execution-order) |

We also studied the documentation of [Ork](https://github.com/mimshins/ork) for a first run through an agent, [TAKT](https://github.com/nrslib/takt) for team roles and [Ralph Workflow](https://github.com/Ralph-Workflow/Ralph-Workflow) for integrating parallel changes. They were not part of the measurements.

## Short experiments

- **[Counting words and lines](../examples/research/workflows/research.toml).** The two steps ran in parallel in Autopilot and one after another in n8n with `executionOrder: v1`. When `count` was changed to `coutn`, Autopilot rejected the plan. The local Workflow SDK 1.6.3 let the typo through, and n8n returned `success` and `Words: , lines: 2`. Explicit `If` and `Stop And Error` caught the error during execution.
- **From zero to Markdown.** Two agents installed the CLI, built a short guide and checked it. Autopilot **1.3.0** took 1 min 54 s and four files. Dagu took 2 min 03 s and two files thanks to a template. Each graph reproduced its file byte for byte seven times. To move to `1.4.0-nightly.11` and a local 1.4.0 only the project version in `autopilot.toml` changed from 1 to 2.
- **Two independent changes without models.** Autopilot and Dagu combined the changes from two Git worktrees and kept the original branch. In Autopilot the queue set the order, in Dagu a script with `cherry-pick` did.
- **A repeated import.** Autopilot left out the files that were already assigned, but offered both again once the queue was closed. In Dagu [storage of processed IDs](https://github.com/dagucloud/dagu/blob/v2.31.1/specs/068-state.md) was added. Three polls `[101,102]` → `[101,102]` → `[101,103]` gave 2, 0 and 1 new jobs.
- **Portability of afactory.** In 0.15.4 and 0.16.0-rc.8 `task deliver` left the checked change without a commit in a separate worktree. After `catalog sync` a second project reproduced the short guide. Changing an imported script without updating its checksum stopped the planning.
- **Autonomy of Kandev.** Without an external network `/ready` returned HTTP 200, although the update check on GitHub ended with an error. The Jira polling was judged by its documentation.

## Two bugs, four engines, real models

Four independent GPT-6.3-Astra max agents started at the same time from the same assignment on copies of a Python project. Each installed its tool and built a graph. Local HTTP services stood in for Jira and Confluence. A shared service called the models and recorded the time and the file versions.

1. Get a bug from Jira, reproduce it and pass it to GPT-6.2-Sol medium.
2. Check the logic with Gemini Helium high and the architecture with Claude Sonnet 5.5 high in parallel. On a refusal return it to the author and repeat both reviews.
3. After two approvals run the tests and publish a report to Confluence.

**ORD-101**: a search lost orders after midnight of the last day in UTC. **ORD-102**: the last full page returned `has_next=True`. The second bug was fixed on top of the first result, with the graph and the scripts pinned. Then ORD-102 was repeated.

| Engine | Binary, MiB | CLI ready | Plan checked | First report | ORD-101 | ORD-102 | Lines of code |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Autopilot 1.4.0 | 11.8 | 0:30 | 1:19 | 5:23 | 47.4 s | 86.6 s | 503 |
| Dagu 2.31.1 | 200.3 | 1:07 | 2:37 | 5:06 | 46.5 s | 76.5 s | 359 |
| afactory 0.15.4 | 80.0 | 0:34 | 3:34 | 6:53 | 49.4 s | 82.7 s | 543 |
| Archon 0.20.2 | 90.4 | 1:30 | 2:47 | 6:48 | 38.9 s | 66.4 s | 489 |

**Autopilot was the first to check a plan, Dagu the first to publish a report.** The first three times are counted from the start of the agent (min:s), the ORD columns from reading Jira to publishing. Model calls, with overlaps taken into account, used **97.7%** of the time spent on the tickets. One pass says nothing about the speed of the engines.

The lines of code count the graphs, the adapters and the launch scripts with isolation. For afactory 678 lines of generated JSON are left out. In the chosen afactory setup with Scenario a Python wrapper provided the parallel work and the return to the author. In the others the engine did.

All eight fixes passed hidden tests. In 12 pairs the reviewers checked the same files at the same time. In total there were 36 requests to the models and 8 publications, without duplicates on a repeat. Autopilot repeated the graph with the saved receipts of the adapters. Dagu and Archon skipped the processing after checking the receipt.

**Two approvals do not guarantee that an issue is closed.** All 24 verdicts of the models were positive. On the first review of ORD-102 the test bench added a refusal that asked to check a page past the end of the list. The authors got the issue, but the repeated reviewers did not see it. When this case was broken on purpose in copies of the results, only the tests from the Dagu run caught the error. No graph required this particular test.

## Autopilot 1.4.0 with its built-in adapters and Git

The release CLI called the same models directly through Codex, agy and Claude. In a trial Codex was refused when it wrote a file. So the author returned the contents of the files through a typed output, and a separate step wrote the checked bytes to the worktree.

- **Repair.** Claude saw the criterion in every round and rejected ORD-102 itself. Autopilot waited for Gemini, returned the issue to the earlier Codex session and repeated the reviews in new sessions. A required step confirmed that the added test catches the control error.
- **A failed publication.** The Confluence stand-in saved the page and returned HTTP 400. Autopilot stopped before the commit. After a check the operator permitted a retry. The corrected service recognised the same request and returned the earlier receipt. The models were not called again.
- **Git.** All 30 of 30 nodes finished. Once the publications were confirmed, Autopilot created the commits `3da7063` → `c7664b6` in a training repository. The trees matched those named in the reports, and `main` stayed on its earlier commit. In a clean clone 8 project tests and 6 hidden checks passed. A repeated `resume` added no events. When a bug that was already fixed was assigned again, the reproduction step returned an error.

The graph and the scripts took 315 lines, against 503 for Autopilot in the shared experiment. Nine CLI calls used 274 thousand tokens against 125 thousand. The instructions, the context and the checks changed, so the difference cannot be put down to the adapters alone.

## What to check before adopting it

1. Check direct editing of a worktree and continuing a session through [OpenCode 2](guide.md#opencode-2) with the corporate GLM 5.3. Real Jira, Confluence and DocHub and a fully closed network were not checked in these experiments.
2. Pass open issues to the repeated review. Pin critical criteria with [separate checks](guide.md#agents-and-required-checks), as the pagination experiment shows.
3. Give another team a checked set of graphs and scripts through an internal Git. To poll Jira every 30 minutes begin with an external scheduler. Keep the link "ticket + version → run → result", and after a failure check the consequences before a retry.

To check the saved archives of the experiments offline use `python3 -BI control/verify_reports.py` from `bugfix-evidence.zip` and `python3 -BI kit/offline.py` from `native-1.4.0.zip`. The archives are kept outside the repository.
