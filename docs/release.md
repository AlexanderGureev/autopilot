# Releasing Autopilot

To install the CLI open the [guide](guide.md#installation-and-first-run). The commands below are for the owner of the repository. Run them in the root of the sources.

| Action | Result |
| --- | --- |
| `./tools/check` | Static checks, Simulation and Integration offline |
| `./tools/release` | An archive of the current platform in `target/release/` |
| A push to `main`, documentation changes included | `vX.Y.Z-nightly.N` is published for the final SHA. N is the number of the Release run |
| A push of the tag `vX.Y.Z` | A new stable build of a checked nightly commit |

## Preparing an alpha locally

You need Git, Bash, stable Rust with rustfmt and Clippy, Python 3, Perl with JSON::PP, tar, file and shasum. Prepare the cache with `cargo fetch --locked`. For a fully autonomous check set `export CARGO_NET_OFFLINE=true`.

1. Check `git status --short --untracked-files=all`, `git diff` and `git diff --cached`. The **current bytes** of the tracked inputs are copied. List new paths after `set --`. Leave out private data and unrelated changes.
2. Run the block below. It creates separate sources, HOME, cache and a results directory. The installation is checked with a local replacement for curl. Without the offline mode the network is needed only for `cargo fetch`.
3. In the results directory repeat `shasum -a 256 -c inputs.sha256 files.sha256`. Keep HEAD, the list of inputs with permissions and hashes, `candidate` and the logs. After a successful check share only the three files from `dist/`.

<details>
<summary>Build and check one platform in an isolated copy (Bash)</summary>

The results directory is created in HOME. You can set `RESULTS_ROOT` outside the project and the temporary tree.

```bash
(
set -eu
set --
work=$(mktemp -d "${TMPDIR:-/tmp}/ap-build.XXXXXXXX")
work=$(cd "$work" && pwd -P)
out=$(mktemp -d "${RESULTS_ROOT:-$HOME}/ap-result.XXXXXXXX")
out=$(cd "$out" && pwd -P)
echo "Working copy $work, results $out"
mkdir "$work/src" "$work/home" "$work/tmp" "$work/cargo" "$out/dist"
git rev-parse HEAD > "$out/HEAD"
git ls-files -z -- Cargo.toml Cargo.lock LICENSE README.md README.ru.md AGENTS.md \
  .github/workflows art docs examples locales scenarios skills/autopilot src tests tools > "$work/tracked"
python3 -I - "$work" "$out" "$@" <<'PY'
from pathlib import Path
import hashlib, shutil, stat, sys
work, out = map(Path, sys.argv[1:3])
paths = set((work / "tracked").read_bytes().decode().split("\0")[:-1])
paths.update(sys.argv[3:])
with (out / "inputs").open("x") as log:
    for name in sorted(paths):
        src = Path(name)
        if src.is_absolute() or ".." in src.parts or src.resolve() != Path.cwd() / src:
            raise ValueError(name)
        dst = work / "src" / src
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(src, dst)
        mode = stat.S_IMODE(dst.stat().st_mode)
        print(f"{mode:04o}", hashlib.sha256(dst.read_bytes()).hexdigest(), name, file=log)
PY
if [ "${CARGO_NET_OFFLINE:-false}" = true ]; then
  registry="${CARGO_HOME:-$HOME/.cargo}/registry"
  mkdir "$work/cargo/registry"
  cp -R "$registry/cache" "$registry/index" "$work/cargo/registry/"
fi
cd "$work/src"
env -i PATH="$PATH" HOME="$work/home" TMPDIR="$work/tmp" OUT="$out" \
  RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}" CARGO_HOME="$work/cargo" \
  CARGO_NET_OFFLINE="${CARGO_NET_OFFLINE:-false}" GIT_CONFIG_NOSYSTEM=1 \
  GIT_ALLOW_PROTOCOL='' bash <<'BUILD'
set -eu
cargo fetch --locked
export CARGO_NET_OFFLINE=true
./tools/check > "$OUT/check.log" 2>&1
archive=$(./tools/release)
platform=${archive##*/autopilot-}
platform=${platform%.tar.gz}
version=$(target/release/autopilot --version)
export GITHUB_REPOSITORY=AlexanderGureev/autopilot RELEASE_TAG="v${version#autopilot }"
mkdir dist
cp "$archive" dist/
./tools/release-assets prepare "$platform"
./tools/check-install "$platform" > "$OUT/install.log" 2>&1
(cd dist && shasum -a 256 -c SHA256SUMS)
shasum -a 256 dist/* > "$OUT/files.sha256"
cp dist/* "$OUT/dist/"
cd "$OUT"
shasum -a 256 -c files.sha256
shasum -a 256 inputs > inputs.sha256
printf '%s %s %s\n' "$platform" "$RELEASE_TAG" "$GITHUB_REPOSITORY" > candidate
wc -c dist/* >> candidate
cat HEAD inputs.sha256 candidate files.sha256
BUILD
)
```

</details>

## Publishing a release

Turn on Actions and choose GitHub Actions in Settings → Pages. To protect tags and files turn on immutable releases. Publish only when the owner decides so.

**1. Choose a free version.** Put the next number in place of the example. Both commands have to succeed with an empty output.

```sh
tag=v1.4.0
git tag --list "$tag" &&
git ls-remote --tags origin "refs/tags/$tag" "refs/tags/$tag^{}"
```

Set the same version without `v` for the package `autopilot` in `Cargo.toml` and `Cargo.lock`. Separate private run format changes from shared contract changes:

- **Private formats** (plan body, event records, executor/notification/Git receipt payloads, detail fields of `status` outside the shared summary facts) stay within shared format 8. Each saved run is served by its own pinned build, so no move is needed.
- **Shared contract** (SQLite shared index, kit binding, header version 8, command transfer protocol, shared `history`/`clean` summary facts, Git worktree/ref/receipt ownership header, cleanup receipt) requires a deliberate decision to bump the shared format and update the [move guide](guide.md#moving-to-format-8).

Before publishing, verify two-way compatibility of command transfer, summary checking (`history` and `clean`), and cleanup completion (including recovery without the earlier binary) via `./tools/check`. Check the build and include both files in the commit. A push to `main` publishes a nightly.

**2. Choose a tested nightly.** Put in the real Pre-release tag with three archives, `SHA256SUMS` and `install.sh`. Compare the full SHA with the description of the release.

```sh
nightly=v1.4.0-nightly.142
tag=${nightly%-nightly.*}
git fetch origin "refs/tags/$nightly" &&
sha=$(git rev-parse --verify 'FETCH_HEAD^{commit}') &&
git show --no-patch --format='%H %s' "$sha"
```

**3. Publish stable.** In the same terminal repeat the check for a free tag from step 1 for the resulting `$tag`. Put the tag on the checked SHA even if `main` has already moved on.

```sh
git tag -a "$tag" "$sha" -m "Autopilot ${tag#v}" &&
test "$(git rev-parse "refs/tags/$tag^{commit}")" = "$sha" &&
git push origin "refs/tags/$tag"
```

If the local tag already exists, compare the SHA and push only a tag that is missing on the server. If they differ, begin a new cycle. Do not replace published tags and files.

## Checking and repeating

- **Release.** macOS on arm64 and Linux on arm64 and x86_64 go through `stamp`, `fetch`, `check`, packaging and `check-install`. The common installer needs one more check on Linux x86_64. Four confirmations in `verified/` tie together the tag, the SHA of the commit and the checksums of the files. Only `publish` publishes the five files. Builds for Intel Macs are off, the last one is in 1.4.0. Latest goes to the highest stable version.
- **No runner.** GitHub cancels a job that waited 15 minutes for a hosted runner. The workflow Retry release repeats only such jobs, up to 10 attempts, and then updates the site. It doesn't repeat failed checks.
- **Failure.** Check Actions, the draft and the public release. With **Re-run failed jobs** in the same run use the saved `release-candidate`. The missing files of the draft are uploaded. On a conflict or if the checked set is lost, begin a new cycle.
- **Pages.** After a Release has finished or the site has changed, the workflow checks the releases and shows the latest stable version in the sample output and the footer. The quick start downloads only the stable installer through GitHub Latest, checks `"$HOME/.local/bin/autopilot" demo feature --help`, and opens the live gallery in the matching language (`ap get demo` shows the demos in the installed version). If Latest predates the gallery, the block exits with an explanation instead of calling legacy `demo`. The file `nightly.sh` is for choosing the nightly channel explicitly. On an error the earlier site stays. After a fix start Deploy landing page on `main`.
- **After publishing.** With `cmp` compare the Latest installer with `install.sh` of the stable tag, and `nightly.sh` with the installer of the published nightly with the highest N. In a clean HOME (Bash and Zsh, with Python 3) check the copied quick start from `/` and `/ru/`. Verify the installed version matches the footer, no source archive is downloaded, the gallery opens without editing the shell profile, and pressing `Enter` runs `feature` to completion. Standalone installation without demos and `examples/checks` remain covered by `./tools/check-install`.
