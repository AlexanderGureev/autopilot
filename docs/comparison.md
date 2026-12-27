# Choosing a local workflow tool

These observations come from local trials on macOS and Linux arm64. The tests used stand-ins for Jira and Confluence. They did not cover a corporate network or a live tracker.

| Task | Tool to try | Finding from the trials |
| --- | --- | --- |
| Review changes and deliver a checked Git commit | Autopilot | The graph tied both reviews to one snapshot and [checked the combined result](architecture.md#from-a-tree-to-the-run-result). |
| Schedule reports or file processing | [Dagu](https://github.com/dagucloud/dagu) | A template simplified the first workflow. Combining independent Git changes required a script. |
| Connect services visually | [n8n](https://docs.n8n.io/) | The word count example needed explicit validation to catch a misspelled output during execution. |
| Share a workflow catalogue | [afactory](https://github.com/PakhomovAlexander/afactory) | A second project reproduced the guide. Changing a script broke the checksum check. |
| Nest review and repair loops | [Archon](https://github.com/coleam00/Archon) | The graph coordinated reviewers and returned issues to the author. |

## What the bug-fix trials showed

Four tools ran the same two tasks, one about dates and one about pagination. Each workflow reproduced the bug, requested a fix, ran two parallel reviews and published a report. All eight fixes passed hidden tests. Model calls accounted for nearly all elapsed time, so a single run gives no reliable speed ranking.

- **Check the edge case directly.** All reviewers approved the pagination fixes. When the test harness broke behavior past the last page, only one project's tests caught it. Pass unresolved issues to the [next review](guide.md#agents-and-required-checks) and require a regression test.
- **Check external effects before retrying.** A test publisher stored a page and returned an error. Reusing the request ID recovered the receipt without a second page.
- **Keep the original branch intact.** In the Git trial the two commits matched the reported trees. [Save the accepted commit](guide.md#run-result) before cleanup.
