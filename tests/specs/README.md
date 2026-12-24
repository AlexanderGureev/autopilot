# Samples of spec format 1

The [contract](files.md) and the [samples with expected results](fixtures/README.md) are unmodified copies from `skills/spec/` of the ai-skills repository, in its own language. The source is task `6cc0f53w`, commit `815890383f9208f13b9b11733e6dbd94b47bfbe7`. The link to the setup template inside the contract belongs to that commit. The template itself is not part of the set.

Verify the [checksums](SHA256SUMS) from the project root

```sh
(cd tests/specs && shasum -a 256 -c SHA256SUMS)
```

Simulation checks the same files without access to ai-skills. The guide describes [how a result is accepted](../../docs/guide.md#accepting-a-result).
