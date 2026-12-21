# Выпуск Autopilot

Для установки CLI откройте [руководство](guide.md#установка-и-первый-запуск). Ниже команды для владельца репозитория. Выполняйте их в корне исходников.

| Действие | Результат |
| --- | --- |
| `./tools/check` | Статика, Simulation и Integration офлайн |
| `./tools/release` | Архив текущей платформы в `target/release/` |
| Push в `main`, включая правки документации | Публикация `vX.Y.Z-nightly.N` по конечному SHA. N — номер запуска Release |
| Push тега `vX.Y.Z` | Новая сборка stable по проверенному коммиту nightly |

## Локальная подготовка альфы

Нужны Git, Bash, Rust stable с rustfmt и Clippy, Python 3, Perl с JSON::PP, tar, file и shasum. Подготовьте кеш через `cargo fetch --locked`. Для полностью автономной проверки задайте `export CARGO_NET_OFFLINE=true`.

1. Сверьте `git status --short --untracked-files=all`, `git diff` и `git diff --cached`. Копируются **текущие байты** отслеживаемых входов. Новые пути перечислите после `set --`. Исключите частные данные и посторонние правки.
2. Выполните блок ниже. Он создаст отдельные исходники, HOME, кеш и каталог результатов. Установка проверяется через локальную замену curl. Без офлайн-режима сеть нужна только для `cargo fetch`.
3. В каталоге результатов повторите `shasum -a 256 -c inputs.sha256 files.sha256`. Сохраните HEAD, список входов с правами и хешами, `candidate` и журналы. Передавайте только три файла из `dist/` после успешной проверки.

<details>
<summary>Собрать и проверить одну платформу в изолированной копии (Bash)</summary>

Каталог результатов создаётся в HOME. Можно задать `RESULTS_ROOT` вне проекта и временного дерева.

```bash
(
set -eu
set --
work=$(mktemp -d "${TMPDIR:-/tmp}/ap-build.XXXXXXXX")
work=$(cd "$work" && pwd -P)
out=$(mktemp -d "${RESULTS_ROOT:-$HOME}/ap-result.XXXXXXXX")
out=$(cd "$out" && pwd -P)
echo "Рабочая копия $work, результаты $out"
mkdir "$work/src" "$work/home" "$work/tmp" "$work/cargo" "$out/dist"
git rev-parse HEAD > "$out/HEAD"
git ls-files -z -- Cargo.toml Cargo.lock LICENSE README.md AGENTS.md \
  .github/workflows docs examples scenarios skills/autopilot src tests tools > "$work/tracked"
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

## Публикация выпуска

Включите Actions и выберите GitHub Actions в Settings → Pages. Для защиты тегов и файлов включите неизменяемые выпуски. Публикуйте только по решению владельца.

**1. Выберите свободную версию.** Укажите следующий номер вместо примера. Обе команды должны завершиться успешно с пустым выводом.

```sh
tag=v1.4.0
git tag --list "$tag" &&
git ls-remote --tags origin "refs/tags/$tag" "refs/tags/$tag^{}"
```

Укажите одинаковую версию без `v` у пакета `autopilot` в `Cargo.toml` и `Cargo.lock`. При несовместимости опишите изменения форматов и [переход](guide.md#переход-на-формат-6). Проверьте сборку, включите оба файла в коммит. Push в `main` публикует nightly.

**2. Выберите испытанную nightly.** Подставьте настоящий тег Pre-release с четырьмя архивами, `SHA256SUMS` и `install.sh`. Сверьте полный SHA с описанием выпуска.

```sh
nightly=v1.4.0-nightly.142
tag=${nightly%-nightly.*}
git fetch origin "refs/tags/$nightly" &&
sha=$(git rev-parse --verify 'FETCH_HEAD^{commit}') &&
git show --no-patch --format='%H %s' "$sha"
```

**3. Выпустите stable.** В том же терминале повторите проверку свободного тега из шага 1 для полученного `$tag`. Ставьте тег на проверенный SHA, даже если `main` уже ушла вперёд.

```sh
git tag -a "$tag" "$sha" -m "Autopilot ${tag#v}" &&
test "$(git rev-parse "refs/tags/$tag^{commit}")" = "$sha" &&
git push origin "refs/tags/$tag"
```

Если локальный тег уже существует, сверьте SHA и отправьте только отсутствующий на сервере тег. При несовпадении начните новый цикл. Опубликованные теги и файлы не заменяйте.

## Проверка и повтор

- **Release.** macOS и Linux на arm64 и x86_64 проходят `stamp`, `fetch`, `check`, упаковку и `check-install`. Для общего установщика нужна ещё одна проверка на Linux x86_64. Пять подтверждений в `verified/` связывают тег, SHA коммита и суммы файлов. Только `publish` публикует шесть файлов. Latest получает наибольшая версия stable.
- **Сбой.** Проверьте Actions, черновик и публичный выпуск. Через **Re-run failed jobs** в том же запуске используйте сохранённый `release-candidate`. Догрузятся недостающие файлы черновика. При конфликте или потере проверенного комплекта начните новый цикл.
- **Pages.** После завершения Release или изменения сайта workflow сверяет выпуски и показывает в примере вывода и подвале последнюю стабильную версию. Быстрый старт скачивает установщик через GitHub Latest и выбирает архив примера по выводу `autopilot --version`. Файл `nightly.sh` служит для явного выбора канала nightly. При ошибке остаётся прежний сайт. После исправления запустите Deploy landing page на `main`.
- **После публикации.** Сравните через `cmp` установщик Latest с `install.sh` тега stable, а `nightly.sh` с установщиком опубликованной nightly с наибольшим N. В чистом HOME проверьте быстрый старт с сайта. Версии в подвале, установщике и архиве примера должны совпадать. Для `checks` ожидается `format → test` и `✓ Completed`.
