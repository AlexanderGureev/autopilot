# Releasing Autopilot

For installation see the [guide](guide.md#installation-and-first-run). Run release commands from the repository root. Publishing requires the owner's decision.

## Preparing an alpha locally

Use Bash, Git, stable Rust with rustfmt and Clippy, Python 3, Perl with JSON::PP, tar, file and shasum. Prepare the Cargo cache with `cargo fetch --locked`. Start in a clean checkout without `dist/`.

```sh
(
  set -eu
  export CARGO_NET_OFFLINE=true
  ./tools/check
  archive=$(./tools/release)
  platform=$(basename "$archive" .tar.gz)
  platform=${platform#autopilot-}
  version=$("${CARGO_TARGET_DIR:-target}/release/autopilot" --version)
  export GITHUB_REPOSITORY=AlexanderGureev/autopilot RELEASE_TAG="v${version#autopilot }"
  mkdir dist
  cp "$archive" dist/
  ./tools/release-assets prepare "$platform"
  ./tools/check-install "$platform"
  (cd dist && shasum -a 256 -c SHA256SUMS)
)
```

The local check installs from the archive in a temporary HOME with a local substitute for curl. Keep the commit SHA and check logs with the three files in `dist/`.

## Publishing a release

1. Choose an unused `vX.Y.Z`. Set `X.Y.Z` for `autopilot` in both `Cargo.toml` and `Cargo.lock`. Check the diff and run `./tools/check`.
2. Push to `main` to publish `vX.Y.Z-nightly.N`. Every push triggers Release, including documentation changes. Check the commit SHA, archives for macOS arm64 and Linux arm64/x86-64, `SHA256SUMS` and `install.sh`.
3. Set `nightly` to the tested tag. Fetch its commit and compare the full SHA with the release. Both tag lookups must succeed with empty output.

```sh
tag=${nightly%-nightly.*}
git fetch origin "refs/tags/$nightly" &&
sha=$(git rev-parse --verify 'FETCH_HEAD^{commit}') &&
git show --no-patch --format='%H %s' "$sha" &&
git tag --list "$tag" &&
git ls-remote --tags origin "refs/tags/$tag" "refs/tags/$tag^{}"
```

Publish the stable tag on that exact commit in the same shell.

```sh
git tag -a "$tag" "$sha" -m "Autopilot ${tag#v}" &&
test "$(git rev-parse "refs/tags/$tag^{commit}")" = "$sha" &&
git push origin "refs/tags/$tag"
```

## Verification and recovery

- Release verifies each archive and the common installer before publication. The highest stable version becomes Latest. Never replace a published tag or asset.
- On failure, inspect Actions and the draft. Use **Re-run failed jobs** in the same run to reuse the verified candidate. If the files conflict or the candidate is lost, choose a new version.
- Pages verifies the releases and builds both languages. Check the footer against Latest. In a clean HOME, try the copied commands from `/` and `/ru/` in Bash and Zsh with Python 3. Press `Enter` and verify that `feature` finishes. After a site fix, run **Deploy landing page** on `main`.
