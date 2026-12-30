# Execution invariants

Choose a guarantee in the table. The link in the "Check" column leads to its bounds and to the commands that repeat it.

- **Model Checked** is a [search over event orders](architecture.md#checking-the-execution-model) on a given graph. Depth N includes all probes after 0…N−1 new records.
- **Simulation** covers concrete histories with given inputs and answers. Two levels in a row mean that scenarios check cases outside the search.

| ID | Guarantee | Check | Level |
| --- | --- | --- | --- |
| `INV-001` | Stop and Cancel withdraw the original reservations of A and B forever | [Admission](#admission) | Model Checked |
| `INV-002` | One attempt ID gets at most one admission | [Admission](#admission) | Model Checked |
| `INV-003` | From Pause to Resume, or to Retry with an explicit continuation, admission is forbidden | [Admission](#admission) | Model Checked |
| `INV-004` | Before admission a program result is rejected. After a withdrawal it gives no success and does not open C | [Admission](#admission) | Model Checked |
| `INV-005` | C gets both accepted outputs with the right sources, IDs and revisions only outside a pause and without Stop or Cancel in the history | [Admission](#admission) | Model Checked |
| `INV-006` | With an unknown outcome a retry needs consent to a current question | [Retry](#retry) | Model Checked |
| `INV-007` | One consent permits one new attempt with a new ID within the bounds of the model | [Retry](#retry) | Model Checked |
| `INV-008` | After the consent and before the dispatch a new reconciliation Unknown of the same attempt is needed | [Retry](#retry) | Model Checked |
| `INV-009` | A success of the current T1 before T2 is dispatched closes the question and rules out a retry | [Retry](#retry) | Model Checked |
| `INV-010` | A duplicate fact creates no question and no dispatch | [Retry](#retry) | Model Checked |
| `INV-011` | The number of reservations does not exceed `maxParallel` | [Resources](#resources) | Model Checked |
| `INV-012` | The GPU has at most one owner | [Resources](#resources) | Model Checked |
| `INV-013` | A reservation belongs to its attempt from the dispatch until the release is confirmed | [Resources](#resources) | Model Checked |
| `INV-014` | Dispatch is forbidden from Stop to Resume, or to Retry with an explicit continuation, and forever after Cancel | [Resources](#resources) | Model Checked |
| `INV-015` | When dispatch is permitted, after Finished or Wake both slots and the GPU are taken | [Resources](#resources) | Model Checked |
| `INV-016` | Once T2 is dispatched, a late fact of T1 does not change T2, the node or the dispatches | [Isolation](#isolation) | Model Checked + Simulation |
| `INV-017` | Cancel fixes the contents of the queue. Closing waits until all reservations are released | [Cancellation](#cancel) | Model Checked + Simulation |
| `INV-018` | A success needs finished work and available outputs. A closed result does not change | [Completion](#closure) | Simulation |
| `INV-019` | The first withdrawal of a live attempt gives one stop. Its result is not accepted | [Receipts](#timeout) | Model Checked |
| `INV-020` | Reconciliation keeps proven facts and rejects contradictions. A success of the current attempt is accepted once, after the release | [Receipts](#timeout) | Model Checked |
| `INV-021` | An automatic retry needs a confirmed cause, its due time and something left of the shared limit of the turn. A consent is counted separately | [Limits](#limits) | Model Checked + Simulation |
| `INV-022` | An input, a condition and an export use the accepted version | [Materials](#material) | Simulation |
| `INV-023` | An export needs consent to an open question about the same material | [Consent](#approval) | Model Checked + Simulation |
| `INV-024` | All verdicts belong to one version. Refusals make up one round | [Reviews](#review) | Model Checked + Simulation |
| `INV-025` | A program starts only after its admission is written on the current version | [Writing](#commit) | Simulation |
| `INV-026` | A retry of the earlier assignment and its replacement rule each other out | [Replacement](#replacement) | Model Checked + Simulation |
| `INV-027` | A job or audit is accepted at most once. The check on a clean copy, the consents and the check of the target belong to exactly this pair of commits | [Acceptance](#delivery) | Model Checked + Simulation |
| `INV-028` | One job or audit is integrated at a time, and each accepted pair continues the last accepted one. An independent acceptance does not change the series | [Integration](#order) | Model Checked + Simulation |
| `INV-029` | A fresh marked reservation can receive one verified transfer or a program admission. Admission alone never proves a start | [Admission](#admission) | Model Checked |
| `INV-030` | A temporary foreach group worktree is released only after all processes using it stop, never emits a partial array, and forbids admission after withdrawal | [Group worktree](#group-worktree) | Model Checked + Simulation |

Only a write moves the search forward. The plan changes only on `Revise`. A conflict, a refusal, a stale answer and a redundant command leave the plan, the journal and the state as they were. Repeated requests and closed IDs are checked too.

**How to read a result.** Code 0 confirms the whole bounded search, and `data.history` shows one branch. The seed does not shorten the search. On `scenario_mismatch` see the ID, the start, the shortest continuation and the repeat command in `error.message`. On a tie the order of the starts matters, then the order of the requests.

The models check decisions made on the facts they are given. They do not prove that every run finishes or that an external effect happens once. Real processes, SQLite on disk, Git and the terminal are checked by `cargo test --locked --offline --test integration`.

Below T is an attempt, Q a question, J a job and V a version. The time of a request equals the length of the journal in milliseconds, except in the timeout model, where the step is 1 s.

<a name="admission"></a>

## INV-001–INV-005. Admission and passing results

**INV-029 · 4 records after Begin.** For one marked nested member, probe Pause, Resume, Stop, Cancel, receipt of a verified transfer, admission on a miss a confirmed program result and late start evidence during reconciliation. Repeat requests even after a decision. Both a transfer and an executed result must reach the check once in separate branches. Neither can authorize the other. Stop and Cancel withdraw the reservation and Pause suspends it.

**One agent · 4 records after Begin.** Nine requests cover Switch, Pause, Stop, Resume, Wake and admission and completion of T1 and T2. Every admission must match the current executor. Both Admit(T1) → Switch → Finished(T1) and Switch → Wake → Admit(T2) → Finished(T2) reach a single accepted result. A late admission of T1 after withdrawal is rejected. A stopped call can report an outcome without a success.

**parallel-join · 6 records after Begin.** A and B are reserved. The options in order are Pause, Resume, Stop, Cancel, then Admit and a successful Finished for A, then for B.

- `Stop → Resume → Admit(A)` rejects the admission. After a pause with a continuation it is permitted once. An early Finished is rejected.
- `Admit(A) → Cancel → Finished(A)` keeps the fact without a success of A. C is not dispatched.
- In both orders of completion C gets `A.text = first` on the left and `B.text = ok` on the right. The later record of acceptance has the higher revision.

The [list variant](../scenarios/foreach/workflows/parallel-join.toml) starts with two reservations for `read/0` and `read/1`. The same eight probes run to depth six. Both success orders must reach C with exactly two entries in input order, including the sources, attempts and revisions of the accepted results. The dynamic list variant starts after `Admit(search)` before receiving a two-element array, probing `Finished(search)` (and its duplicate), `Admit` for each member once created, `Pause`, `Resume`, `Stop`, `Cancel` and `Wake` to depth six; both admissions and cancellation before admission are reached, and actions must never show a partial or repeated composition. The `parallel-join` simulation also finishes 20 static and 20 dynamic reads (including duplicates) in reverse order with a failure and approved retry of `read/6`, and checks source vs stricter-element errors, 128 KiB limit, skip, empty arrays and `invalidResponse` retries on the source. The `nested-join` simulation checks a repair before collection and approval of empty and nonempty lists.

```sh
autopilot simulate --scenario model-check-admission --seed 42 --json
```

<a name="retry"></a>

## INV-006–INV-010. Recovery and retry

**protocol · 6 records after Unknown(T1).** The step `one` is admitted, the group has stopped and Q1 is open. The options are Resume, Wake, Unknown and Success for T1, a consent and a refusal for each question. Once T2 is dispatched, its Admit, Unknown and Success are added.

- `Approve(Q1) → Wake` does not dispatch T2. `Approve(Q1) → Unknown(T1) → Wake` dispatches it once. Repeating Unknown before the facts change is redundant.
- `Reject(Q1) → Resume` opens Q2. A consent to Q1 is stale.
- Even after a consent and a new reconciliation, a success of the current T1 before the dispatch of T2 keeps `first`. The material of T2 is `ok`.

An automatic retry, the withdrawal of a reservation before admission and the timer are checked separately.

```sh
autopilot simulate --scenario model-check-retry --seed 42 --json
```

<a name="resources"></a>

## INV-011–INV-015. Holding and releasing resources

**resources · 4 records after A and E are admitted.** Two slots, one GPU. A–D need the GPU, E and F need only a slot. The probes are Stop, Cancel, Resume, Wake, Unknown(A), Busy(A), Released(A), Done(A) and Done(E). Unknown has no confirmation that the group stopped, and with Busy the group is working.

`Busy(A) → Done(E) → Released(A) → Wake` gives the slot of E to job F. B gets the GPU only after A is released, although the question about retrying A is open. After Cancel the release of both reservations closes the run. New assignments are not executed in this model.

```sh
autopilot simulate --scenario model-check-resources --seed 42 --json
```

<a name="isolation"></a>

## INV-016. Isolation of attempts

Within the six records of the [retry model](#retry), once T2 is dispatched and even before its admission, a late success of T1 does not change the reservation, the receipt or the question of T2. Before the dispatch INV-009 applies.

```sh
autopilot simulate --scenario model-check-retry --seed 42 --json
```

**Simulation**

After a consent to Q2 the sequence `Success(T1) → Wake` creates no dispatch. Only `Unknown(T2) → Wake` opens T3.

```sh
autopilot simulate --scenario engine-state --seed 42 --json
```

<a name="cancel"></a>

## INV-017. Final cancellation

**local, checks · 3 records after J1/format is admitted.** The probes are Cancel, adding J2 before its first record, a failure of the original attempt with its group stopped, and Resume.

`Add(J2) → Cancel` keeps J2. In the reverse order the change is rejected. `Cancel → Finished` releases the last slot and closes the run with code 4.

```sh
autopilot simulate --scenario model-check-cancel --seed 42 --json
```

**Simulation**

Clients check changes after Stop, that even a preview is forbidden after Cancel, and the conflict of an old confirmation. A cancellation closes the withdrawal question and keeps the unknown outcome of a neighbour.

```sh
autopilot simulate --scenario queue-control --seed 42 --json
autopilot simulate --scenario documents --seed 42 --json
```

<a name="closure"></a>

## INV-018. Success and finality

**Simulation**

In Git, removing the last job keeps the base and the open queue. After it is filled again no second Begin is needed. In local, removing a failed job may leave only successful ones and close the queue. An empty direct graph without required outputs is successful.

An open question, a live attempt, a refusal by a nested check or a missing required output rule out a success. Before closing a repair is allowed. After closing late facts, answers, Resume and Wake do not change the result.

```sh
autopilot simulate --scenario queue-control --seed 42 --json
autopilot simulate --scenario documents --seed 42 --json
autopilot simulate --scenario queue-edits --seed 42 --json
autopilot simulate --scenario nested-failure --seed 42 --json
autopilot simulate --scenario missing-output --seed 42 --json
autopilot simulate --scenario conditions --seed 42 --json
autopilot simulate --scenario operator --seed 42 --json
autopilot simulate --scenario parallel-review --seed 42 --json
```

<a name="timeout"></a>

## INV-019–INV-020. Withdrawal, receipts and retry

**protocol · a timeout of 1 s, no automatic retries.** The success X returns `first`, Y returns `ok`.

| Start | Probes in order | Depth |
| --- | --- | --- |
| T1 is admitted | The timer of T1, Stop, Cancel, X with a live group and an effect, a weak reconciliation with a release, X, Y, proof that nothing started, an unknown outcome with session S1, the same with session S2 | 3 |
| The timer of T1, then Busy, Resume and Unknown with a release | A consent to Q1, Unknown and Success of T1, Wake, Cancel, Stop, the timer of T1, Pause, Resume. Once T2 is dispatched, also Admit, Success and Unknown of T2 | 5 |
| Stop instead of the timer, then the same sequence | As in the second row | 5 |

A timer after completion is redundant. A timer before the success gives one stop, even with a Stop that follows. The slot is taken until the release. A weak reconciliation keeps X, the start and the effect, and after an unknown outcome also the session, the exit code and stderr. The contradicting Y, the absence of a start and a second session of one attempt are rejected.

After a withdrawal and a consent a new reconciliation of T1 is needed. Its late success stays in the receipt. T2 is possible on Wake, and the old timer does not stop it. `attempt-timeout` checks the edge of the timeout separately.

```sh
autopilot simulate --scenario model-check-timeout --seed 42 --json
```

<a name="limits"></a>

## INV-021. Grounds and limits of retries

**A switched retry · 5 records after confirmed failure or 3 after automatic dispatch.** The common search probes Switch, Wake, Pause, Stop, Resume and admissions of T2 and T3. The manual branch probes both original choices at every prefix. New → Wake → Switch → Wake → Admit(T3) is reachable. After Continue → Wake → Switch, T2 is closed without admission. Wake cannot issue a fresh call and the next proposal names T1 and offers only New. The automatic branch starts with T2 reserved at its deadline of 4 s and advances in 1 s steps. Compatible reissues reach T3 with one retry mark and no second delay. T2 remains inadmissible. At most one admission is possible across both IDs. INV-007 bounds dispatches only in the search without reservation reissue.

**A waiting agent · 4 records with a step of 1 s.** After invalidResponse T1 is permitted one retry in 2 s. The shared search checks Wake, a targeted Retry, Pause, Resume, Stop, Cancel and Admit(T2). INV-003, INV-014 and INV-021 are checked by the times and the actions in the journal. A dispatch is possible once, from the due time on, and an admission needs a current reservation and a permitted mode. A refusal to a competing Retry, a dispatch on the edge and the admission that follows are all reached.

**An agent · 4 records after a known failure of T1 with a session.** For INV-003, INV-007, INV-014 and INV-021 the search probes both confirmations of the original version, a new proposal when the version changes, Pause, Resume, Stop, Cancel, Wake and Admit(T2). Repeating a choice or submitting the other choice after the write gives a conflict. Both Continue → Wake → Admit and New → Wake → Admit are reachable. The journal must show the selected address or its absence and at most one dispatch and admission. Stop → Retry with a continuation → Wake → Admit is reachable. Cancel prevents further dispatch and admission.

```sh
autopilot simulate --scenario model-check-retry --seed 42 --json
```

**Simulation**

With `retry = { limit = 1, on = ["unstarted"] }` a second temporary refusal before the start uses up the budget even across a pause and a recovery. A limit of 0, a permanent failure, a timer and an unknown effect give no automatic retry by themselves.

For unstarted → transient → transient with a limit of 2 three dispatches are checked. The delay begins when the group is released. Dispatch is forbidden 1 ms before the due time and while the slot is taken. A late success, news of consequences and a cancellation end the waiting. Continuing after the due time and the rest of the limit after a manual retry are checked.

If the driver is lost after T2 is dispatched and before its admission, Resume confirms that nothing started and dispatches T3 with the same inputs. After Pause the reservation of T2 is kept until an explicit continuation. After Stop it is withdrawn. A late admission of a closed or withdrawn T2 is forbidden. The recovery T3 has no second mark of a manual or automatic retry and is not charged twice. This case is outside the bounds of INV-007.

With seed 42, `operator` checks both session choices after replay, loss without another dispatch, driver handoff and the retry advice after a switch. `recovery` checks New across automatic failures before start and the availability of the old address after exhaustion. `review-interruption` checks the reviewer’s inputs and the author’s outstanding feedback, then fresh checks and approval for the next revision.

```sh
autopilot simulate --scenario recovery --seed 42 --json
autopilot simulate --scenario engine-state --seed 42 --json
```

<a name="material"></a>

## INV-022. Fitness of the material

**Simulation**

The source, the value, the revision and the IDs of the attempt and the file are compared. Literals and inputs of the plan keep revision 0 without an attempt.

- A skip is allowed for `after`. A missing required input, condition or output, an incompatible schema and a refusal by a nested check block the work that depends on them.
- Both orders in which the branches finish have to give the collector the right ports. For `nested-join` seed 43 changes the name of the author.
- In `material` a lost file version (42) and a failed program (43) rule out the export. In `external-repair` a new summary is passed after the repair. Seed 1 adds a check, 2 leaves the condition false, 4 gives an incomplete reply and 11 breaks a limit of the input.

```sh
autopilot simulate --scenario conditions --seed 42 --json
autopilot simulate --scenario missing-input --seed 42 --json
autopilot simulate --scenario missing-condition --seed 42 --json
autopilot simulate --scenario missing-output --seed 42 --json
autopilot simulate --scenario parallel-failure --seed 42 --json
autopilot simulate --scenario enum --seed 42 --json
autopilot simulate --scenario nested-failure --seed 42 --json
autopilot simulate --scenario skip-call --seed 42 --json
autopilot simulate --scenario nested-join --seed 42 --json
autopilot simulate --scenario parallel-join --seed 42 --json
autopilot simulate --scenario bindings --seed 42 --json
autopilot simulate --scenario queue-jobs --seed 42 --json
autopilot simulate --scenario material --seed 42 --json
autopilot simulate --scenario external-repair --seed 42 --json
```

<a name="approval"></a>

## INV-023. A consent in force

**report · two slots.** The sign is the value of `accepted` in a successful check. INV-023 and INV-024 use three starts.

| Start | Probes in order | Depth |
| --- | --- | --- |
| Both reviewers of V1 are admitted | facts+, facts−, review+, review−, Pause, Resume, Wake, Cancel | 3 |
| After facts− and review+ the repaired V2 is being checked | The two earlier verdicts on V1, then the same eight probes for V2 | 3 |
| After two positive verdicts on V2 Q1 is open | Resume, Wake, Pause, Cancel, then a consent, a refusal and a text for each question | 5 |

In `Reject(Q1) → Resume → Wake → Approve(Q2) → Wake` the export gets V2 exactly once. An answer to Q1 does not replace a consent to Q2. A pause holds the dispatch and a cancellation withdraws the question.

```sh
autopilot simulate --scenario model-check-review --seed 42 --json
```

**[Early approval](../scenarios/approval/workflows/early.toml) · two slots.** C compares the article with table Z. D checks Z. U stays open on another material. Extra starts of the same `model-check-review` search check that P loses its grounds when D refuses.

| Start | Probes in order | Depth |
| --- | --- | --- |
| After C the first question P is open and D is admitted | D−, a consent, a refusal, Pause, Resume, Wake | 3 |
| The consent is written and E is reserved | The same six and the admission of E | 3 |
| After the reservation is withdrawn, Z repaired and C successful, a new question P is open for the same version | A new consent, the old consent, the old admission of E, Wake | 3 |

The same search also replaces E with a two-member static foreach and a two-member dynamic foreach over `P.subject`. Each reader has its own `item` and the shared `document`. While D occupies one slot, only `E/0` is reserved. The three-record bound includes both orders of D− and admission of that reservation, and a late answer to P. A withdrawal blocks the old admission and the old answer cannot restore consent. One more trace completes both readers before D− and checks that the reserved consumer of their list cannot start afterwards. For the dynamic variant a separate trace repairs the list to new values at the same indices (`E/0`, `E/1`), verifies that the old V1 outcome and admission are rejected for index 0 while the old attempt stays inspectable, and checks that F receives only the V2 results.

Both orders of an answer and a return, duplicates, a late answer, both orders of an admission and a return, a pause and a continuation are checked. After D− there is no old output of P, no new admission based on it and no successful completion. With a new consent two Wake events give exactly one new dispatch of E.

**Simulation**

`autopilot simulate --scenario parallel-review --seed 42 --json` checks versions and history, including a version without a question, a chain of nested approvals, a skip, a kept receipt and a dialogue before and after a withdrawal. A withdrawn reply takes the permission of a retry with it, so a closed dialogue does not hold its job. An attempt that has already run with this reply stays in the evidence without its words. In Integration `cargo test --locked --offline --test integration -- terminal` checks a prepared consent during a repaint, the move to the question of exactly the selected step and a separate answer.

After the candidate changes, an old consent does not open the audit of the new pair. The authors are not started again.

```sh
autopilot simulate --scenario queue-delivery --seed 42 --json
```

<a name="review"></a>

## INV-024. Integrity of a round

In the [three starts of report](#approval) both orders of each pair of verdicts are checked. The text contradicts `accepted` on purpose. Until the second verdict there is neither a repair nor an approval.

Two refusals of V1 give one return to the author with the same session, inputs, material and the issues in the order of the paths. V2 at the same path gets a new file ID and new sessions of the reviewers. Late replies on V1 are rejected. A repeated refusal uses up the limit.

The variants of [report-recheck](../examples/article/workflows/report-recheck.toml) use two slots. From each start a search to depth 2 checks both orders of completion and duplicates, confirms that both permutations are reachable and replays the decisions. A is `facts`, B is `review` and C is `recheck`. The recheck takes only the refusals of A.

| Start | Probes | Required outcome |
| --- | --- | --- |
| After A+ and B− on V1, A and B are admitted on V2 | A+, B+ and two late replies on V1 | C is skipped, the next refusal by `final` returns V2 |
| After A− and B+ on V1, A and B are admitted on V2 | The same four probes | C gets exactly the refusal by A with V1 and the subject V2. After C+ a refusal by `final` returns V2 |
| After A+, B and the independent D (`delay`) are admitted, C waits for D through `after` in one group with B | B−, D finished | C is skipped, exactly one return from B, no approval and no export |

After two successes on V2 both late replies on V1 are sent as well. They are rejected. The continuation up to the refusal by `final` is checked from each order reached.

```sh
autopilot simulate --scenario model-check-review --seed 42 --json
```

**Simulation**

In two rechecks after different returns both earlier refusals are kept. A skip ends the waiting through `after`, and reading a missing output gives an error. A manual fix of a snapshot keeps the issue only in its own job. The scenarios take the export to the end and check an interruption and a manual repair above the limit. Repeating a round is not charged twice. After fixes by the author and of the integration the author's own spending is 1 and the shared one is 2. An independent neighbour runs once.

```sh
autopilot simulate --scenario parallel-review --seed 42 --json
autopilot simulate --scenario review-interruption --seed 42 --json
autopilot simulate --scenario engine-state --seed 42 --json
autopilot simulate --scenario queue-review-budget --seed 42 --json
autopilot simulate --scenario queue-delivery --seed 42 --json
autopilot simulate --scenario queue-editions --seed 42 --json
```

<a name="commit"></a>

## INV-025. The write comes before the action

**Simulation**

Two sessions read one version of the journal in memory. After a conflict the state and the next decisions are compared with a full recovery.

- Pause or Stop gets ahead of Admit. On a conflict or a storage error the program gets no work.
- A duplicate answer is redundant, a different one is stale. Of two competing changes one is written. After J2 is added the old Begin is rejected.
- In `documents` with seed 42 the consent to a retry is written first, and the withdrawal request gets `version_conflict`. With seed 43 the withdrawal is written first, and the old answer gets `stale_request`.

```sh
autopilot simulate --scenario recovery --seed 42 --json
autopilot simulate --scenario operator --seed 42 --json
autopilot simulate --scenario queue-edits --seed 42 --json
autopilot simulate --scenario documents --seed 42 --json
```

<a name="replacement"></a>

## INV-026. Retry and replacement of an assignment

**local · 3 records from each start.** J1 has the document first/A, T1 ended with a failure and released its slot. J2 is successful and J3 waits for J1. The generation is 0 and the queue revision is 2.

1. Q1 about a retry is open after Stop, Resume, Stop. The cursor is 10.
2. In addition the withdrawal Q2 is open and approved. The cursor is 12 and the plan is the same.

The probes are the withdrawal request and the write of a replacement on the current and on a stale cursor before the generation changes, a late irreversible effect of T1, Resume, Stop, Wake, a consent and a refusal for each question.

A consent to a retry keeps the earlier input. A withdrawal displaces Q1. In `Review → Approve(Q2) → Revise` only the write of Revise changes the generation to 1 and the revision to 3. Resume without a replacement or a confirmed effect removes the permission.

```sh
autopilot simulate --scenario model-check-replacement --seed 42 --json
```

**Simulation**

Blocking on an unknown outcome, a busy resource and a dispatched consumer, the new budget of J1 and the history and spending of a neighbour are checked. J3 opens once the new attempt succeeds. A dispatched Git job cannot be replaced or imported again after its removal.

```sh
autopilot simulate --scenario documents --seed 42 --json
autopilot simulate --scenario engine-state --seed 42 --json
autopilot simulate --scenario queue-edits --seed 42 --json
```

<a name="delivery"></a>

## INV-027. When acceptance is allowed

**Git · two slots.** J1 and J2 are independent, J1 has the priority. J1 is ready first, and J2 becomes ready while J1 is integrated. For J1 the snapshot, both reviews, the candidate B and its audit are checked. H is the accepted commit, at first the base A. The commit of J1 is checked once, on its clean copy, because its integration needs no merge. INV-027 and INV-028 use three starts for J1 and the third one again for J2 accepted before J1. Three more starts hold two target checks at once.

| Start | Probes in order | Depth |
| --- | --- | --- |
| The question of the graph G about H → B is open | A consent and a refusal for G, Wake, Cancel. Once CheckCriteria is dispatched, also Admit and a successful Finished with the documents of B | 4 |
| G is approved, K about items 3 and 7 is open | A consent and a refusal for G, a consent, a refusal and a text for K, Wake, Pause, Resume, Cancel | 3 |
| Both consents are written, CheckTarget is admitted | Finished, a reconciled success, a reconciled Unknown with a release, Stop, Cancel, Wake | 3 |
| J2 was ready first, J1 waits, CheckTarget of J2 is admitted | The same six for J2 | 3 |
| Two independent jobs, CheckTarget of both is admitted | Stop, Cancel, Wake, then for each job Finished, a reconciled success and a reconciled Unknown | 3 |
| An integration without a merge and an independent job, the same | The same nine | 3 |
| An integration with a merge after an accepted neighbour and an independent job, the same | The same nine | 3 |

A refusal for G blocks the check of the documents. A refusal for K holds the check of the target. In `Cancel → Finished` the result is not accepted. In the reverse order both outputs are kept. A success of an attempt already released after Unknown and Stop is accepted without a new dispatch. After Cancel it is not accepted, even while another job is still running.

With two target checks both orders of completion are reached, and every job is accepted at most once. For every acceptance the journal has a successful project check of exactly this commit in a worktree opened for it. In the first two starts `verify` made it, in the last one `candidate` checked the merge. An independent acceptance keeps `gitResult.resultSha`, its range, its statistics and `order`.

```sh
autopilot simulate --scenario model-check-delivery --seed 42 --json
```

**Simulation**

For each delivering audit, `queue-audit` checks a single acceptance of a commit verified on a clean copy, including a merge. Recovery and retry of a later export preserve that acceptance. A refusal of `verify` gives a new commit with a new check, and a consent to the earlier snapshot does not pass on. Without a merge the commit is checked once. A merge, a fixed conflict and a negative audit need a check of the new commit. An independent commit is checked and approved by the same rules. After a stop its step continues from the confirmed stage, and a created commit alone is not taken for a checked one. Reconsidering a refusal needs a new question ID. Without an approval in the graph and with empty criteria an automatic acceptance is possible after the candidate is checked.

```sh
autopilot simulate --scenario queue-candidate --seed 42 --json
autopilot simulate --scenario queue-delivery --seed 42 --json
autopilot simulate --scenario queue-owner-criteria --seed 42 --json
autopilot simulate --scenario queue-review --seed 42 --json
autopilot simulate --scenario queue-direct-delivery --seed 42 --json
autopilot simulate --scenario queue-audit --seed 42 --json
```

<a name="order"></a>

## INV-028. The choice and continuity of integration

The [delivery model](#delivery) has two more starts for the choice of the candidate. A job is ready once its own checked commit is recorded.

| Start | Probes in order | Depth |
| --- | --- | --- |
| Both slots confirm the checked copies of J1 and J2 | Pause, Resume, Wake, Cancel, a successful confirmation of J1, the same for J2 | 4 |
| Both checked commits are recorded during a pause | Pause, Resume, Wake, Cancel, Stop | 3 |

The next permitted Finished or Wake dispatches exactly one candidate. If one job is ready, it is that job. If both are ready, it is J1. After that no event dispatches the second candidate. It stays `waiting` with a barrier on the acceptance of the first. Both first candidates are reachable.

After the choice the same depths 4, 3, 3 and 3 are checked. In `Unknown → Success → Wake` only the second reconciliation accepts `base = A` and `commit = B` together. The integration of the other job gets the author's base A and the target B, in both orders of the jobs. A pair on another base is not accepted. A repeated receipt does not duplicate the acceptance or the dispatch. The completion of the second job is outside the search.

```sh
autopilot simulate --scenario model-check-delivery --seed 42 --json
```

**Simulation**

- J2 is accepted while J1 is being prepared or its author waits for an answer. Then J1 is integrated on the commit of J2 without a new preparation. A change of priority, an addition and a removal do not displace the current integration.
- A conflict, a failure, an unknown outcome and a question about the pair keep the integration. The next ready job is `held` and can be removed without a stop. Once the stopped job is removed after a reconciliation, the integration is free.
- If `verify` rejects the commit of J1, the integration stays free, J2 is accepted first and the repaired J1 is integrated on J2. A started integration never goes back to the author.
- Independent jobs are accepted during a conflict of the series and behind a closed barrier of an audit. They always start from the source commit, also when they are added late, and leave the groups, the bounds of an audit and the head of the series as they were.
- `--after` waits without bringing the code. A dependency on a result of this queue is refused for an independent job, a proof from the source commit is accepted.
- A failed export keeps the accepted pair and does not hold an independent job. A dependent job waits until the export is repeated successfully.
- A raised job replaces an undispatched one in the current group. The accepted and the dispatched jobs keep their places, also after a recovery. An audit gets the base of the first acceptance and the commit of the last one, in whatever order they came. Two audits at one boundary start from the same head. They integrate one at a time in either order of readiness. Only jobs count for the next group. A longer range includes the audit commits between its jobs.
- After a failed audit export, recovery preserves both accepted commits. The next group waits for that export and starts from the last acceptance without repeating the integration.

```sh
autopilot simulate --scenario queue --seed 42 --json
autopilot simulate --scenario queue-parallel-question --seed 42 --json
autopilot simulate --scenario queue-candidate --seed 42 --json
autopilot simulate --scenario queue-owner-criteria --seed 42 --json
autopilot simulate --scenario queue-delivery --seed 42 --json
autopilot simulate --scenario queue-audit --seed 42 --json
autopilot simulate --scenario queue-edits --seed 42 --json
autopilot simulate --scenario queue-control --seed 42 --json
```

<a name="group-worktree"></a>

## INV-030. Temporary foreach group worktree

The [delivery model](#delivery) also checks a prepared Git dynamic `foreach` group (`discover → analyze × N → combine`, `maxParallel = 2`) starting with `analyze/0` admitted and sibling `analyze/1` reserved (pending admission).

| Start | Probes in order | Depth |
| --- | --- | --- |
| Prepared group with `analyze/0` admitted and `analyze/1` reserved | `Admit(1)`, `Finished(0)`, `Finished(1)`, `Stop`, `Cancel`, `Reconcile(1)` when withdrawn, plus `Admit(release)` and `Finished(release)` once `GroupRelease` is dispatched | 5 |

Both orders of normal completion reach `GroupRelease` and emit the complete ordered two-element array `["r0", "r1"]` to `combine`. Both orders of cancellation with an occupied worktree stop `analyze/0`, withdraw and reconcile `analyze/1`, dispatch and admit `GroupRelease` only after both members stop, and close as `Cancelled`. Admission of `analyze/1` after `Stop` or `Cancel` is rejected, `Stop` with a late result preserves the worktree without `GroupRelease`, and no branch dispatches `GroupRelease` early or emits a partial array.

```sh
autopilot simulate --scenario model-check-delivery --seed 42 --json
```

**Simulation**

- On 0, 1 and 20 items with `git.prepare` enabled, `GroupCheckout`, `PrepareGroup` and `GroupRelease` run 0, 1 and 1 times respectively, keeping the group worktree separate from `author`, running `write` after `GroupRelease` and before `snapshot`, and preserving the worktree across a failed member retry or a failed `PrepareGroup` retry.
- Disabled `git.prepare` runs `GroupCheckout` and `GroupRelease` without `PrepareGroup`; a skipped group opens no worktree; a non-delivery Git job supports `agent` retries and artifact exports without a commit.
- Invalid placements (milestone audits, after or parallel to `snapshot` in a delivery job, `reuse = true` in Git, parallel ordinary writers, and replacing the mandatory spec author) are rejected before launch.

```sh
autopilot simulate --scenario queue-delivery --seed 42 --json
autopilot simulate --scenario queue-invalid-graphs --seed 42 --json
autopilot simulate --scenario queue-specs --seed 42 --json
```

## How to keep the registry

Keep the IDs when you refactor. Give a new guarantee a new ID. Change the bounds, the scenarios and the registry together. `tests/simulation.rs` compares the levels and the commands with the catalogue of the CLI.
