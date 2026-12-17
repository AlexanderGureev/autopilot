# 010. История запусков и безопасная очистка: лог

2026-12-17

Состояние — выполнена

## Что сделано

### Этап 1. История проекта

- `src/app/history.rs` отбирает строки по workspace, сверяет ответ владельца с адресом и ревизией. `src/main.rs` и `src/process/transfer.rs` используют сводку текущего владельца или status закреплённого CLI. `src/cli.rs` выдаёт текст и JSON.
- `src/storage.rs` отделяет повреждение частной истории от ошибки общего индекса. `src/storage/materials.rs` обходит каталог через файловые дескрипторы без перехода по ссылкам.
- `cargo check --offline --locked` и `cargo build --offline --locked` прошли. В копии examples/checks команды `history` и `history --json` показали две строки 009 в порядке создания от новой к старой, обе succeeded, 2232 и 1338 байт.

### Этап 2. Команды очистки

- `src/app/cleanup.rs` формирует план, проверяет повторно только принятые ревизии и сравнивает отпечатки материалов. `src/main.rs` подключает владельцев и проверяет AUTOPILOT_ROLE. `src/cli/cleanup.rs` выводит план и запрашивает yes через терминал с обработкой Ctrl+C и конца ввода.
- `cargo fmt --all` разобрала новые модули. Проверка выполнения команды совмещена с реализацией прав доступа и удаления на этапе 3.

### Этап 3. Сохранность и восстановление

- `src/storage/cleanup.rs` получает исключительное право на ID, повторно сверяет индекс, сохраняет свидетельство в cleanups в транзакции удаления runs, history и deliveries. Повтор использует свидетельство без плана. `src/storage/materials.rs` сверяет каталог, тип, устройство, inode, время изменения и SHA-256 файлов. Удаление идёт по дескрипторам родителей, от файлов к пустым папкам, затем снимается файл доступа.
- `src/git/cleanup.rs` проверяет регистрацию рабочих деревьев, ссылки, квитанции и маркеры Git. `src/installation.rs` использует collect и retire совместно для update, предварительного просмотра и очистки. `src/main.rs` передаёт ссылки всех проектов.
- `cargo fmt --all && cargo build --locked --offline` прошла. В изолированном проекте с двумя запусками 009 `clean --dry-run --json` перечислил оба ID и одну сборку, `clean --json < /dev/null` вернул 2, `clean --run ID --json` удалил только очередь. Сохранились прямая история, её каталог, доступ, сборка и исходное рабочее дерево.

### Этап 4. Контракт, границы и инструкции

- `src/cli/help.rs`, `src/cli/observation.rs`, README и руководство описывают команды, выбор, последствия, сохранность Git и восстановление. В карте AGENTS отмечены владельцы, `tools/architecture.rs` ограничивает чтение состояния приложением через сводку и индекс.
- `tests/simulation.rs` проверяет доступность новой справки без проекта, `tests/pinned.py` проверяет команды на двух версиях, Git, SQLite и TTY, включая обрывы и подмену.
- Предпроверка прошла. `cargo fmt --all -- --check`, `git diff --check`, `cargo check --locked --offline --all-targets`, `cargo clippy --locked --offline --all-targets -- -D warnings`, `cargo run --offline --locked --quiet --example architecture` (59 модулей), синтаксис Python через ast.parse. Обнаруженные архитектурной проверкой циклы устранены переносом общего показа в observation и проверки занятости ID свидетельством в общий индекс Storage.

### Исправления

- `src/app/receipt.rs` и `src/storage/materials.rs` сверяют контрольную сумму имеющейся квитанции, её runId и ключ attemptId. События и исходы разбирает только владелец истории. `src/git/cleanup.rs` проверяет оба маркера author перед фиксацией.
- `src/storage.rs` отделяет принятые удаления от потери истории по числу вставок в cleanups. Счётчик SQLite изменяется в транзакции удаления, после завершения сами записи свидетельств не сохраняются. `src/process/transfer.rs` передаёт уже выбранный адрес с правом чтения в status прежнего владельца.
- В `src/app/cleanup.rs` восстановление прерванной подготовки включает отдельную проверку Git при удержании права Storage. Отчёт о частичной ошибке включает также причины пропуска. `tests/pinned.py` воспроизводит все четыре ошибки поведения.
- Отдельные пробы до исправлений показали принятие чужой попытки и неполной пары маркеров, блокировку индекса после прерванного старта и отсутствие третьего ID в частичной ошибке. После исправления все пробы прошли, включая вариант с владельцем 009. Для этого варианта обращаются через текущий CLI. При самостоятельном выборе записи старая сборка не умеет отличить штатный пропуск номера от потери истории в сочетании с пустым каталогом несохранённого старта. Повторная предпроверка успешна.

## Отступления и находки

- Зависимость 009 проверена по решениям, логу и коммиту `bff5f1f`. Сборка из `git archive bff5f1f` во временном HOME выполнила прямой граф и очередь checks. В сводке есть ID, сборка, workspace, active, state и cursor. При восстановлении Storage сверяет closed с результатом Engine. Индекс старого CLI считает каталог с ID без строки признаком потери истории.
- Для проверки нужны настоящие SQLite, Git, процессы и терминалы. Симуляция не обнаружит расхождение строк и файлов после аварии, подмену пути, потерю регистрации worktree и конфликт файловых блокировок между версиями CLI.
- Проба со сборкой 009 в общем target выявила повторное использование Cargo бинарника из архива при одинаковом имени пакета. Проверено по autopilot.d, вход архивной копии помечен изменённым, текущий CLI пересобран из рабочей папки. Для двух сборок в интеграции используются разные имена.
- Уточнение по 009. До транзакции Storage под исключительным правом обратимо меняет имя проверенного каталога, чтобы старая сборка не принимала остатки за потерянную историю. При ошибке возвращает имя, после аварии до фиксации обычное чтение через текущий CLI сверяет владельца и Git перед возвратом. После фиксации свидетельство в дополнительной таблице формата 5 не удерживает сборку. Просмотр не восстанавливает файлы.
- Имя тестового проекта interrupt совпало с командой обрыва у локального curl. Оно заменено на recover-cleanup. В терминальной проверке уточнена подпись «Удалить остатки».

## Ревью

Независимый ревьюер review010 проверил весь дифф от bff5f1f и новые файлы. Единственное решение о закрытии осталось в `State::closed`, при восстановлении его проверяет `Database::load`. У update и clean один механизм освобождения сборок `installation::collect` и `retire`. Исправления проверил автор реализации.

- Совпадающие имена каталогов попыток двух запусков позволяют переставить каталоги с чужой квитанцией result. Исправлено.
- После штатного удаления проверка пропуска в порядке создания считала несохранённый старт потерей истории. Исправлено.
- При частичной ошибке пропадала причина пропуска других принятых ID. Исправлено.
- При восстановлении до фиксации Storage вызывала Git через переданный callback. Исправлено.
- У author.owned до фиксации отсутствовала встречная проверка author.reserved. Исправлено.

## Локальное воспроизведение

macOS ARM64, debug. Пробы выполнялись с временными HOME, TMPDIR, Git и ответами локального curl, без сети и реальных моделей. Старые бинарники из `bff5f1f` используют код 009. Для варианта nightly изменены только версия в Cargo.toml и Cargo.lock и имя цели для отдельного артефакта. Команды ниже из корня репозитория. Имя цели архивной копии в примере меняется у обеих версий для изоляции от сборки рабочей папки.

```sh
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
export CARGO_NET_OFFLINE=true GIT_CONFIG_NOSYSTEM=1 GIT_ALLOW_PROTOCOL=file
D=$(mktemp -d)
export HOME="$D/home" TMPDIR="$D/tmp"
mkdir "$HOME" "$TMPDIR"
cargo build --locked --offline
mkdir -p "$D/legacy"
git archive bff5f1f | tar -x -C "$D/legacy"
for version in 0.1.2 0.1.1-nightly.1; do
    python3 - "$D/legacy" "$version" <<'PY'
import sys, pathlib
d = pathlib.Path(sys.argv[1])
for name in ('Cargo.toml','Cargo.lock'):
    path=d/name
    s=path.read_text().replace('[[bin]]\nname = "autopilot"','[[bin]]\nname = "ap-legacy"')
    path.write_text(s.replace('name = "autopilot"\nversion = "0.1.2"', 'name = "autopilot"\nversion = "'+sys.argv[2]+'"'))
PY
    cargo build --locked --offline --manifest-path "$D/legacy/Cargo.toml" --target-dir "$PWD/target" --bin ap-legacy
    cp target/debug/ap-legacy "$D/ap-$version"
done
python3 -I tests/pinned.py target/debug/autopilot "$D/ap-0.1.1-nightly.1" "$D/ap-0.1.2"
```

### Замер history

Отдельная копия examples/checks и чистый HOME для каждого варианта. Прямые завершённые запуски, одна текущая сборка или чередование с 009 поровну. Измерен весь процесс history --json, один прогрев и три вызова, каждый со сверкой числа строк, сборок и состояний. Порога скорости нет.

| Сборок | Запусков | Три вызова, мс | Медиана, мс |
| --- | --- | --- | --- |
| 1 | 4 | 21,2 / 20,8 / 21,5 | 21,2 |
| 1 | 16 | 26,3 / 26,6 / 26,6 | 26,6 |
| 2 | 4 | 88,1 / 88,9 / 88,2 | 88,2 |
| 2 | 16 | 297,1 / 291,1 / 293,0 | 293,0 |

```sh
python3 -I - target/debug/autopilot "$D/ap-0.1.1-nightly.1" <<'PY'
import json, os, shutil, statistics, subprocess, sys, tempfile, time
from pathlib import Path

cli, old = [Path(p).resolve() for p in sys.argv[1:]]
for owners in (1, 2):
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp).resolve()
        project = home / 'checks'
        shutil.copytree('examples/checks', project)
        env = dict(HOME=str(home), PATH='/usr/bin:/bin', TMPDIR=tmp)
        version = subprocess.check_output([cli,'--version'], env=env).decode().split()[1]
        subprocess.run([cli], env=dict(env, AUTOPILOT_INSTALL='v'+version), check=True)
        ap = home / '.local/bin/autopilot'
        for n in range(1, 17):
            binary = old if owners == 2 and n%2 else ap
            subprocess.run([binary,'run','--workflow','checks','--json'], env=env,
                           cwd=project, capture_output=True, check=True)
            if n in (4,16):
                elapsed = []
                for _ in range(4):
                    start = time.perf_counter()
                    output = subprocess.check_output([ap, 'history', '--json'], env=env, cwd=project)
                    elapsed.append(round((time.perf_counter()-start)*1000,1))
                    rows = json.loads(output)['data']['runs']
                    assert len(rows)==n and len({row['build']['sha256'] for row in rows}) == owners
                    assert all(row['state']=='succeeded' for row in rows)
                print(owners, n, elapsed[1:], statistics.median(elapsed[1:]), flush=True)
PY
```

Поиск прежней инструкции выполнен до переноса в архив. Единственное совпадение — подсказка штатного `ap clean --run ID` в `src/cli/cleanup.rs`.

```sh
rg -n '(удалите|удал[еяи]ть|удал[еяи]тся|стереть|чистить|очистить|rm -rf).{0,60}(каталог|материал|папк|истори|runId|запуск)' src README.md docs spec/actual --glob '!010-*.md'
```

## Готовность

| Критерий / проверка | Доказательство |
| --- | --- |
| 1. История и план | `tests/pinned.py`, функции history и batch. В пустом HOME нет файлов состояния. Проверены точная папка, второе дерево и другой проект, две ветки, detached HEAD, повреждённый TOML, порядок после события отмены, версии, байты и совпадение со status. Проверены пропавший каталог, недоступная сборка, повреждённое событие и отказ при ошибке индекса. Замеры выше. |
| 1. Сохранность | history и repositories. Проверены пустая очередь после remove и отмена до запуска, ожидание, пауза, отказ, чужой ID, AUTOPILOT_ROLE, подмена каталога и попытки, внешняя ссылка, отсутствие маркера, регистрация без дерева и дерево с изменениями. Сверены Git, файлы, строки SQLite, последний запуск и освобождение только после снятия ссылки из другого проекта. |
| 1. Подтверждение | batch и prompt. В PTY приняты только yes и Enter. Отказ, y, EOF и SIGINT дали 4 и пустые массивы. Без TTY проверены команды в тексте и JSON с пустым планом, кандидатами и одними остатками. Проверены коды 0, 1 storage, 2 invalid_request и 4. В stdout JSON один документ. |
| 2. Две версии, аварии и повтор | Команда выше вернула `History and cleanup OK 0.1.1-nightly.1 0.1.2` (legacy1.log). watch 009 сохранил закрытый ID при удалении другого и освободил его после SIGKILL. Во время вопроса сохранены новый ID и занятый запуск. interrupted проверяет обрыв при BEGIN IMMEDIATE до фиксации и на барьере Git после неё. update 009 освободил прежний бинарник, повтор по ID прошёл без него. Проверены частично удалённые файлы, массовый повтор, подмена файла с сохранением свидетельства, отчёт при ошибке транзакции. aborted_start проверяет прерывание до первой записи после удаления. |
| 3. Команды и границы | Во временном HOME у checks с `[notifications]` и `channels=["terminal"]` выполнены get commands, get history, get clean, history, status, watch, inspect format, logs format, events --timeline по ID и оба варианта просмотра (example.log). После `ap clean --run ID` числа строк runs, history, deliveries изменились с 1, 3, 1 на 0, 0, 0. Поиск по src, README, docs и остальным spec/actual не выявил рекомендаций удалить папку запуска. Независимое ревью и архитектурная проверка описаны выше. |
| Общая проверка проекта | `./tools/check` прошла с кодом 0 в изолированных HOME и TMPDIR, сеть Cargo отключена. Пройдены rustfmt, cargo check, Clippy с запретом предупреждений, Architecture OK (59 модулей), History and cleanup OK и Pinned runs OK (0.0.1-nightly.1 и 0.1.2), Integration OK и Simulation OK (36 сценариев, seeds 0–11, 42, 43, 44). Локальные логи в `target/010.AEPRZjOh/` — check1.log, legacy1.log, example.log и measure.log. |
