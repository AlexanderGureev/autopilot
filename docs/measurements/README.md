# Measuring large queues

From the repository root with the Cargo cache populated, Git, Python 3 and Perl available, run the offline benchmark.

```sh
CARGO_NET_OFFLINE=true python3 -I tests/scale.py > results.jsonl
```

The benchmark builds in `target/scale` and uses temporary home directories. Compare matching `case` values on the same machine. Check `environment` for conditions.

- `raw` contains individual measurements. `median` and `p95` summarize them. Small samples can make `p95` the maximum.
- `ms` includes startup and exit. `rss` measures peak memory of one process. `db` and `materials` are sizes in bytes.
- `journal` measures status reads. `control` measures observer updates. `batch` and `single` compare import strategies. `git` and `git-busy` cover concurrent worktrees and stopping.

[Recorded samples](025-revised.jsonl) · [Control](025-control.jsonl)
