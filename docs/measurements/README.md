# Large queues · measurements 025

Medians in milliseconds on one arm64 Mac. These are historical results of two builds. Compare equal `case` values on one machine.

| Operation | [Before](025-before.jsonl) | [After review](025-revised.jsonl) |
| --- | ---: | ---: |
| `status` on 9,999 events | 36.4 | 31.1 |
| Updating an open observer without waiting and output | 15.8 | 6.1 |
| `status` after 20 moves, 100 local jobs in one batch | 121.7 | 131.7 |
| The same with delivery to Git | 288.9 | 287.2 |

[First implementation](025-after.jsonl) · [Control pass on 9,999 events](025-control.jsonl). In the control the series go in the order "before, after, after, before" with a separate warm-up and a new database. After the review the TMPDIR path was four bytes shorter.

## Repeat

From the root of the sources with the local commit `722db62` and a filled Cargo cache. You need Git, Python 3 and Perl. The bench builds two versions of the CLI in `target/scale`, adds timers to temporary sources and uses separate HOME directories. The installer is local. No network or models are needed.

```sh
T=$(mktemp -d)
mkdir "$T/original"
git archive 722db62 | tar -xf - -C "$T/original"
export TMPDIR="$T" CARGO_NET_OFFLINE=true
python3 -I tests/scale.py --source "$T/original" > "$T/before.jsonl"
python3 -I tests/scale.py > "$T/after.jsonl"
python3 -I tests/scale.py --compare-control "$T/original" > "$T/control.jsonl"
```

Without `--source` the current copy is measured. The conditions are written to `environment`. The inputs are deterministic, and the related Simulation scenarios use seed 42.

## How to read the JSONL

- `raw` holds the measurements in order, `median` the median and `p95` the element of rank ⌈0.95 × N⌉. For a small sample this is the maximum. Some operations were measured once.
- `ms` includes starting the process, the output and the exit. `rss` is the peak of one process by `wait4`. Sizes are in bytes. `history` is the records, `db` the SQLite file and `materials` the other state files.
- `journal` is 11 calls of `status` after a warm-up. `control` is two observers and 12 changes. `observed` includes getting both snapshots, `refresh` measures the processing in an open client. `idle-driver` counts the passes in 1.05 s.
- `batch` and `single` compare importing texts of 8 KiB in a batch and one by one. `delivery` adds a delivery, `manual` adds manual Git jobs. `inline`, `limits` and `artifact` check the size limits.
- `local` and `installed` measure pinning a build, handing over control and recovery. `git` compares one and six authors on 1,024 files and checks the final SHA. `git-busy` delays the creation of the second worktree to measure the reaction to a stop.
