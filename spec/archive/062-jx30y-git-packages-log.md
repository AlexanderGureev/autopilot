+++
format = 1
state = "completed"
+++

# 062-jx30y. Подключаемые Git-пакеты с графами и программами: лог

2026-12-25

В принятой базе `f23e38b` проверена зависимость `056-ldh4q` (`spec/archive/056-ldh4q-reuse.md` и `spec/archive/056-ldh4q-reuse-log.md`, `state = "completed"`), сверены реализация `reuse` в `src/app/reuse.rs`, `src/app/runs.rs`, `src/app/materials.rs`, `src/storage.rs` и правила границ в `tools/architecture.rs`.

## Что сделано

### Этап 1. Объявления пакетов и единый компилятор в Core
- `src/core/source.rs`, `src/core/ports.rs`, `src/core/mod.rs`: добавлена таблица `[packages]` (`Package`), строгая проверка URL `https://` и `file://` (`validate_git_url`, запрет реквизитов, запроса и фрагмента), разбор `rev` (`PackageRev`, `parse_rev`, `is_commit_oid`), проверка сегментов и неоднозначных имён (`validate_packages`). `segment` перенесён в `core::source` без цикла между `core::model`, `core::source` и `core::ports`.
- `src/core/model.rs`: добавлены `PackageInfo`, `PackageBinding`, `PackageSources`, поля `Sources.packages`, `Plan.packages`, `Definition.package`, `Assignment.package` и `Assignment.package_sha256`.
- `src/core/compiler.rs`, `src/core/queue.rs`, `src/development.rs`: единый `Catalog::compile(&Sources, ...)` загружает только операции и графы подключённых пакетов, отклоняет транзитивные `[packages]`, квалифицирует имена (`<pkg>.<op>` и `<pkg>.<wf>`), разрешает внутренние `uses` и `kind = "workflow"` строго внутри пакета и доступных встроенных определений потребителя, диагностирует коллизии с указанием обоих источников и сохраняет путь к TOML пакета в ошибках. Проверен запрет выхода относительного `argv[0]` за пределы пакета. В `development::assignment` заполняются `Assignment.package` и `Assignment.package_sha256`.

### Этап 2. Lockfile, проверка файлов, получение из Git и `ap sync`
- `src/app/packages.rs`: реализованы `Lock`, `LockedPackage`, `SyncResult`, канонический расчёт SHA-256 пакета (`walk_tree`, `digest_entries` по байтам относительного пути, режиму `100644`/`100755` и 32 байтам SHA-256 файла), локальная сверка `autopilot.toml`, `autopilot.lock` и `autopilot.vendor/` (`load_project_sources`) без сети и без обхода `autopilot.vendor/` при отсутствии объявлений и lock, очистка `[packages]` из сохраняемого `Sources.project` (`sanitize_project`), атомарная публикация через `.sync.lock` и `.sync.journal` с восстановлением или откатом после сбоя (`sync`).
- `src/process/capture.rs`: добавлен `run_guarded` поверх существующей группы процессов `Group` + `guardian` + `Signals` с пределом ожидания, отбрасыванием `stderr` без накопления в памяти и потоковым выводом `stdout` в файл или ограниченный буфер.
- `src/git/packages.rs`, `src/git.rs`: получение коммита системным `git` с лимитом 120 с на пакет (2 с в `pinned-fixture`), строгим `GIT_ALLOW_PROTOCOL` (`https` или `file`), отключёнными хуками/фильтрами/подмодулями/подсказками, разрешением `HEAD`, явных веток, тегов (со свёртыванием к коммиту) и полных коммитов, извлечением через `ls-tree -r -z` и `cat-file --batch` без исполнения скриптов пакета и без утечки URL и stderr.
- `src/project.rs`, `src/app.rs`, `src/main.rs`: подключены `raw_sources`, `load_project_sources`, единый `validate_catalog` и команда `Command::Sync` с отказом при `AUTOPILOT_ROLE=executor`.

### Этап 3. Фиксация пакетов в материалах запуска, проверки целостности и `reuse`
- `src/storage.rs`, `src/app/materials.rs`: при первой записи запуска (`version == 0`) использованные пакеты прямого запуска или все пакеты каталога очереди копируются с проверкой SHA-256 в `.new-<id>/packages/` под кратким shared `.sync.lock` (конкурентная подмена даёт `version_conflict`), `Registry::packages_dir` возвращает закреплённый каталог, `Plan::restore_inputs` проверяет метаданные пакетов, а `FORMAT = 7`, подсчёт размера и `clean` работают штатно.
- `src/app/runs.rs`, `src/app/work.rs`, `src/app/control.rs`, `src/process.rs`: добавлены `PinnedPackage` и расширен `PreparedTools`; относительный `argv[0]` пакетных программ разрешается исключительно из закреплённой копии запуска (включая очереди Git с одноимённым файлом в worktree); целостность пакета проверяется в `preflight`, до допуска (`launch`), перед стартом (`Running::release`), при завершении (`Running::finish`), при сверке после сбоя (`Environment::reconcile`) и перед переносом из истории.
- `src/app/reuse.rs`: при переносе проверяются целостность пакета источника и путь исполняемого файла именно исходного запуска; в ключе сравнения участвует `Assignment.package_sha256`, без временных путей запуска.

### Этап 4. Интерфейс, представления, схемы, переводы, документация и пример
- `src/cli.rs`, `src/cli/help.rs`, `src/cli/plan.rs`, `src/cli/observation.rs`, `src/app/inspection.rs`, `src/app/schema.rs`: команда `sync`, схема `sync` и обновлённые схемы `plan`/`get`/`inspect`, отображение происхождения пакета (имя, коммит, SHA-256, `rev`) в карточках `get workflows`/`get operations`, тексте и `--graph` плана, JSON плана и `inspect` без пустых полей у местных определений.
- `examples/packages/`, `src/cli/examples.rs`, `locales/{en,ru}/`, `docs/guide.md`, `docs/guide.ru.md`, `docs/architecture.md`, `AGENTS.md`: добавлен воспроизводимый пример на двух локальных репозиториях без моделей, обновлены справка, переводы, руководства, описание архитектуры и карта проекта.

### Этап 5. Покрытие Simulation и Integration
- `tests/simulation.rs`, `src/simulation/agents.rs`, `src/simulation/clients.rs`: расширены проверки каталога, схем, `packages()`, `examples()` и `package_material()` в сценарии `material`.
- `tests/packages.py`, `tests/integration.rs`, `tests/pinned.py`, `tests/documents.py`, `tests/examples.py`: добавлены интеграционные проверки критериев 2–6.

### Исправления
- `src/app/packages.rs`: в `open_shared_sync_lock` и `acquire_exclusive_sync_lock` добавлена сверка `(dev, ino)` открытого fd с путём после `flock`, а `cleanup_empty_vendor` вызывается до освобождения `sync_lock`.
- `src/app/packages.rs`: создание каталога стейджинга и блокировка `.in-use` выполняются под префиксом `.sync-init-` с последующим переименованием в `.sync-stage-`; `stage_guard.disarm()` перенесён после `write_journal_atomic`.
- `src/core/compiler.rs`, `src/core/queue.rs`, `tests/simulation.rs`: запись `graph.package` в `plan.packages` перенесена в `Catalog::expand`, чтобы обёртка локальной операции `kind = "workflow"` над пакетным графом без собственных пакетных операций сохраняла пакет в `plan.packages`; добавлена проверка в `tests/simulation.rs`.
- `src/storage.rs`: при `version == 0` проверка `programSha256` скопированных пакетных программ берёт определения из `Event::Revise { plan, .. }` для новой очереди, а не из пустого `commit.before.plan`.
- `src/app/runs.rs`, `src/app/control.rs`, `tests/pinned.py`: `runs::preflight` возвращает `Result<(), Error>` (`Error::Storage` при порче закреплённого пакета, `Error::Conflict` при смене `autopilot.vendor` до старта прямого запуска, `Error::MissingTool` только при недоступности программы); добавлена регрессионная проверка в `tests/pinned.py`.
- `src/project.rs`, `src/app/packages.rs`, `src/main.rs`: чтение `autopilot.toml` и `workflows/` потребителя вынесено в общий `project::raw_sources`.
- `src/cli/observation.rs`, `src/cli.rs`, `src/cli/plan.rs`: форматирование строки пакета вынесено в единую функцию `observation::package_line`.
- `src/app/packages.rs`, `src/core/source.rs`: удалены неиспользуемые параметр `check_package_rules` в `walk_tree` и поле `raw` в `PackageRev::Tag`, сужена видимость внутренних функций `read_package_sources`, `parse_lock`, `format_lock`, `sanitize_project`.

## Ревью

Независимый подагент `Independent Code Reviewer` (отдельная сессия без контекста) проверил полный дифф от `f23e38b`, все новые файлы, спеку и лог по чек-листу кода, принципам и `AGENTS.md`. Подтверждено наличие единого компилятора, чистых границ ядра, владения материалами и отсутствие лишних требований для простых графов. Все 8 подтверждённых замечаний (5 критичных и 3 существенных) исправлены и перепроверены полным `./tools/check`:

- Удаление `.sync.lock` после освобождения блокировки и отсутствие проверки `(dev, ino)` после `flock`: исправлено.
- Гонка создания `.sync-stage-*` с `cleanup_orphan_temps` и ранний `stage_guard.disarm()` до записи журнала: исправлено.
- Пропуск пакета в `plan.packages` при обёртке пакетного графа без пакетных операций в локальную операцию `kind = "workflow"`: исправлено, добавлена проверка в `tests/simulation.rs`.
- Пропуск проверки `programSha256` в `Storage::append` для новой очереди (`Event::Revise`): исправлено.
- Классификация порчи закреплённого пакета как `missing_tool` и отсутствие сверки `autopilot.vendor` в `runs::preflight`: исправлено, добавлена проверка в `tests/pinned.py`.
- Дублирование чтения `workflows/` потребителя между `project.rs` и `app/packages.rs`: исправлено.
- Дублирование форматирования строки происхождения пакета в 4 местах CLI: исправлено.
- Неиспользуемые параметр `check_package_rules`, поле `PackageRev::Tag::raw` и избыточная видимость хелперов: исправлено.

## Готовность

1. `tests/simulation.rs` (`packages()`, `examples()`, `guide()`, `languages()`, `schemas()`): проверены два пакета `alpha`/`beta` с одинаковыми внутренними именами, пакетный подграф, обёртка пакетного графа без пакетных операций в локальную `kind = "workflow"`, вызов встроенного `git-delivery` и отказ при отсутствии `[git]` (в том числе при наличии одноимённого локального `workflows/git-delivery.toml`), коллизия полного имени с локальной и встроенной операцией с указанием обоих источников, прямой запуск графа пакета, источник заданий, опечатка с сохранением пути `autopilot.vendor/alpha/workflows/run.toml`, цикл, неверный тип, отсутствие активации скрытых настроек и ресурсов пакета, отказ транзитивных `[packages]` и неверных объявлений, `get`, `plan`, `--graph`, JSON-схемы, симуляция и простой `examples/checks` без пакетов и Git — пройдено в `cargo test --locked --test simulation` (`Simulation OK (63 scenarios, seeds 0..11, 42..45)`).
2. `tests/packages.py` (`test_criterion_2()`): временные репозитории и подставной HTTPS-транспорт с проверкой `GIT_ALLOW_PROTOCOL=https` и `GIT_TERMINAL_PROMPT=0`; подключение без `rev` на основной ветке `stable`, продвижение и смена HEAD на ветку `next`, различие повтора без изменений (`changed=false`, неизменные inode) и обновления, независимая явная ветка `refs/heads/stable`, аннотированный/обычный тег и отказ blob-тега, полный коммит с восстановлением после удаления каталога, чистый bare-репозиторий, игнорирование незакоммиченных файлов, независимая сверка SHA-256 lock и байтов для вложенного файла и режима `100755`/`100644`, появление/исчезновение `rev` при переходе HEAD ↔ тег того же коммита, отказ пустой `rev`, офлайн-поведение при удалённом источнике (успех `sync` для тега, ошибка `git` и офлайн-`run` без `rev`), отсутствие запуска скриптов при `sync`/`plan` и отказ при `AUTOPILOT_ROLE=executor` — `Criterion 2 OK`.
3. `tests/packages.py` (`test_criterion_3()`) и `tests/pinned.py` (`sync_timeout()`): неразрешимый HEAD второго источника, отсутствие тега при исправном HEAD, зависший транспорт с дочерним процессом и >2 MiB stderr (прерывание `SIGINT` -> `runtime` код 1 и таймаут `ap-fixture` -> `git` код 1, завершение обоих процессов, очистка временных каталогов, отсутствие маркера stderr в диагностике), перенос тега (сохранение `c1` при целой копии, восстановление `c1` при удалённом каталоге, отказ `git` при недоступном `c1`), подмодуль, симлинк, локальные правки с пояснением, удаление объявлений, неизвестный каталог, изоляция `vendor/research/` vs `autopilot.vendor/research/` (включая `invalid_project` в `plan` при наличии копии только в `vendor/research/`), прерывание публикации (отказ чтения до восстановления и завершение повторным `sync`), конкурентное чтение и два конкурирующих `sync` (`version_conflict`, отсутствие смеси версий, сохранность посторонних файлов) — `Criterion 3 OK`, `Git packages OK`, `Reused artifacts and pinned packages OK`.
4. `tests/pinned.py` (`pinned_packages()`): открытая очередь на V1 → обновление до V2 и удаление источника, `autopilot.vendor/` и `autopilot.lock` → добавление задания с ранее не использованной операцией `pkg.op2@1` даёт V1 в старой очереди и V2 в новой; прямой запуск, остановленный на вопросе; очередь Git с одноимённой теневой программой `./bin/run` в рабочем дереве (запуск из закреплённой копии пакета с `cwd` в worktree и неизменным HEAD); проверка `inspect` и независимой очистки; отсутствие маркера пути `file://` (`UNIQUE-FILE-MARKER-062`) в JSON, плане, событиях и SQLite; порча сохранённого шаблона перед `run` (`storage`), во время выполнения и после сбоя до приёма (`failed`, `programStart=confirmed`, указание запуска и пакета, запрет выдачи и повторного использования) — `Reused artifacts and pinned packages OK`.
5. `src/simulation/agents.rs` (`package_material()` в `material`), регрессионные прогоны `autopilot simulate --scenario {queue-edits,recovery,model-check-admission,material} --seed 42 --json` (код 0 для всех четырёх), и `tests/documents.py` (`package_reuse()`): проверены идентичность `Assignment`, повторное использование при точном совпадении и при обновлении соседнего пакета `beta`, пересчёт при смене только шаблона `alpha/templates/prefix.txt`, обязательный запуск `export@1` без `reuse` — `Document lifecycle OK` и все 4 сценария с `--seed 42` пройдены.
6. `tests/examples.py` (`packages_example()`): чистая временная распаковка `ap get examples packages`, сверка команд `get sync`, `get workflows`, `get operations` на `en` и `ru`, машинных схем, выполнение сценария с двумя локальными репозиториями и запуск готового (`research.scan`) и составного (`brief`) графов после переноса в другой абсолютный путь без исходных репозиториев — `Examples OK`.

## Общая проверка проекта

`CARGO_TARGET_DIR=/tmp/ap-build-062 ./tools/check` завершён с кодом 0 (временный `CARGO_TARGET_DIR` удалён после проверки):
- `cargo fmt --all -- --check` — OK
- `cargo check --locked --all-targets` — OK
- `cargo clippy --locked --all-targets -- -D warnings` — OK
- `cargo run --locked --quiet --example architecture` — `Architecture OK (115 modules)`
- `cargo run --locked --quiet --example locales` — `Locales OK (1034 phrases)`
- `./tools/landing --check` — `Site OK (2 languages)`
- `cargo test --locked --test integration` — `Integration OK (child processes, SQLite recovery, Git worktrees)` (включая `tests/packages.py`, `tests/pinned.py`, `tests/documents.py`, `tests/examples.py`)
- `cargo test --locked --test simulation` — `Simulation OK (63 scenarios, seeds 0..11, 42..45)`
- Дополнительно: `autopilot simulate --scenario {queue-edits,recovery,model-check-admission,material} --seed 42 --json` — код 0.

## Внешняя сдача

Кандидат готов для фиксации Autopilot. Критериев для отдельного решения владельца нет (`ownerCriteria = []`). Из `spec/actual/` в `spec/archive/` перенесена только назначенная пара (`062-jx30y-git-packages.md` и `062-jx30y-git-packages-log.md`). Имя, байты и режим `100644` постановки сохранены, индекс и `HEAD` (`f23e38beb41cae7ca44e5b0c7546576875a93ef3`) не изменялись. Приёмка конкретной версии остаётся за внешней системой.
