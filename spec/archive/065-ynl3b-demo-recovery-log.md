+++
format = 1
state = "completed"
+++

# 065-ynl3b. Остановка публикации и восстановление после сбоя: лог

2026-12-26

## Что сделано

Зависимость `063-ynl3b` подтверждена парой в `spec/archive/063-ynl3b-demo-gallery.md` и `spec/archive/063-ynl3b-demo-gallery-log.md` (`state = "completed"`) и реализацией в `5ab3a9f` / `d79b74d`.

### Этап 1. Учебный проект `examples/recovery`

- `examples/recovery/changes/2.4.txt` — журнал изменений Notes 2.4 с двумя принятыми пунктами (поиск по тегам, экспорт в Markdown) и одним черновиком (общий доступ).
- `examples/recovery/autopilot.toml`, `examples/recovery/workflows/recovery.toml` — локальная очередь с источником `files` (`changes`) для `add 2.4.txt`, автоповтор выключен; четыре шага `build` → `check` → `publish` → `verify`, экспорты `release`, `receipt`, `summary`.
- `examples/recovery/bin/recovery` (`0755`, Python 3 stdlib) — `build` собирает `release.md` без черновика; `check` независимо проверяет версию и состав; `publish` определяется только номером попытки из `request["attemptId"]` (без случайности, времени, файлов-флагов и HTTP): на попытке 1 пишет строку в `stderr`, ждёт 6 с и возвращает `failed` (HTTP 503 до записи), а на попытке 2+ пишет локальную `receipt.json` с версией `2.4`, именем `release.md` и фактическим SHA-256; `verify` сверяет квитанцию с `build.release` и формирует сводку с текстом выпуска и квитанцией. Сигналы завершения не перехватываются, `unknown` программой не подделывается.

### Этап 2. Регистрация в каталоге и локализация

- `src/app/demo/catalog.rs` — добавлена декларативная запись `recovery` в `EXAMPLES` (`Start::Queue(Inputs::Files("changes"), &[Add::Key("2.4.txt")])`, `seconds: 10`, `tools: &["python3"]`, `approval: true`). Прочий код `src/` не изменялся; остановку, сверку, пересмотр, отказ и совмещённый повтор обрабатывает штатный путь управления.
- `locales/en/examples.toml`, `locales/ru/examples.toml`, `locales/en/guide.txt`, `locales/ru/guide.txt` — карточка `[recovery]` (оба опыта: HTTP 503 и `s → Enter`, предмет решения, отсутствие сети, ручные команды просмотра/ответа/продолжения, различие служебной записи и экспорта, отсутствие адресного `ap retry` для внешней программы) и пункты галереи в руководстве.

### Этап 3. Проверки

- `tests/simulation.rs` — проверка `demos["recovery"]` и плана `add 2.4.txt --dry-run` (узлы `J1`, `J1/build`, `J1/check`, `J1/publish`, `J1/verify`, зависимости, выключенный автоповтор).
- `tests/examples.py` — `recovery()` с `PATH` только с `python3`: пакетный `ap demo recovery --json` (код 1, подтверждённый HTTP 503, без экспорта), отказ `ap retry`, `resume` (код 3) и `inbox`/`show`, одобрение (`needsResume = true`), завершение с попытками `1/1/2/1`, совпадение SHA-256 входа обеих попыток `publish`, исключение черновика, повтор после закрытия с новым ID и новым 503, отдельная копия с подменённым SHA-256 квитанции (отказ `verify` без экспорта) и прохождение ручной инструкции в копии.
- `tests/terminal/mod.rs` — `gallery_recovery()` на реальном PTY: прохождение обоих путей в галерее, синхронизация по живому `stderr` `publish`, `s → Esc`, подтверждённый `s → Enter` с проверкой прекращения реальной группы процессов по PGID, `unknown`, сверка входа и отсутствия экспорта до решения, возврат из другой папки и `w → R` / `? → Enter` с проверкой `reconciled` перед допуском попытки 2 без повтора `build` и `check`; карточка на русском языке.

### Исправления

- `tests/terminal/mod.rs` — в `gallery_recovery()` выделены итоговые кадры `details()` после `\x1b[2J` (`failed_frame` и `stopped_frame`), добавлено открытие сбойного графа через `w` для проверки `"HTTP 503"` на стабильном экране и проверка `"HTTP 503"` на экране вопроса `q1_screen`.

## Ревью

Независимое ревью подагентом `Independent Code Reviewer` по диффу от `d79b74d` и новым файлам подтвердило соответствие требованиям 1–9, критериям 1–4, границам 063-ynl3b (в `src/` изменена только декларативная запись в `src/app/demo/catalog.rs`) и отсутствие критических находок.

- `tests/terminal/mod.rs:2485-2495` (Принцип 12): утверждение `failed.contains("HTTP 503")` сопоставлялось с предшествующим кадром `watch` до очистки экрана `\x1b[2J`, а не со стабильным кадром `details()` — исправлено, `cargo test --locked --test integration -- gallery` и полный `./tools/check` прошли после правки.

## Готовность

1. **Отказ нельзя спутать с готовым результатом** — `tests/examples.py` (`recovery()`): в изоляции с `PATH` только с `python3` выполнен `ap demo recovery --json` (код 1, без ANSI, `command = "run"`, `state = "attention"`, попытки `1/1/1`, без `verify`); `ap inspect J1/publish --run ID` и `ap inspect J1 --run ID` подтвердили статус `failed`, код выхода `0`, `"HTTP 503"` и пустые `artifacts`; `ap retry J1/publish --run ID` вернул код 2 (`invalid_request`); `ap resume --run ID` вернул код 3 без новой попытки; `ap inbox --run ID` и `ap show Q --run ID` показали единственный вопрос `approval` (`retry = true`) по `J1:J1/publish:1`. Штатные правила повторов подтверждены `autopilot simulate --scenario recovery --seed 42 --json` (код 0) и `autopilot simulate --scenario model-check-retry --seed 42 --json` (INV-006–010, INV-016, код 0).
2. **Решение не теряется при переключении** — `tests/terminal/mod.rs` (`gallery_recovery()`): в реальном PTY после 503 открыт граф `w` (видна причина `HTTP 503`, попыток остаётся 1), через `r` открыт вопрос `?` (`HTTP 503`, `Allow one retry`, `Version J1:J1/publish:1:`), выход по `Esc → q → q`, возврат из другой папки с теми же `runId` и `requestId`, отказ `r → Enter` без второй отправки, пересмотр через `r` (новый `requestId`), согласие `a → Enter` и завершение с просмотром `receipt.json` и `release.md` через `f` / `]`.
3. **Сохранён тот же материал** — `tests/examples.py` (`recovery()`) и `tests/terminal/mod.rs` (`gallery_recovery()`): попытки `1/1/2/1`, `inputs.release.artifact` (SHA-256) и `inputs.release.version` совпали у `J1:J1/publish:1` и `J1:J1/publish:2`; `release.md` содержит `Notes 2.4` и оба принятых пункта без черновика `Shared notebooks`; `receipt.json` содержит `version = "2.4"`, `file = "release.md"` и фактический SHA-256 `release.md`; повторный `ap demo recovery --json` после закрытия дал новый `runId` и новый 503; в отдельной копии подмена `sha256` в квитанции на `"0" * 64` привела к отказу `J1/verify` (код 1, пустые `artifacts`); ручная инструкция из `ap get examples recovery` пройдена целиком с одним `python3` без моделей, хостинга и ключей.
4. **Прерывание сохраняет проверенную работу** — `tests/terminal/mod.rs` (`gallery_recovery()`): на реальном PTY в галерее дождались реального старта `J1:J1/publish:1` по записи `Publishing release.md` в `logs`, проверили живой PGID, затем `s → Esc` (запуск остался `normal`, `live = true`) и `s → Enter` (проверено прекращение реальной группы процессов `kill(-pgid, 0) == ESRCH`, `mode = "stopped"`, `live = false`); проверены `outcome = "unknown"`, `programStart = "confirmed"`, `groupStopped = true`, SHA-256 входа `release.md` в `inspect --attempt` и пустые `artifacts` в `inspect J1` до решения; после ухода и повторного входа из другой папки с тем же `runId` открыты `w → R` и `? → Enter` (после `Esc` новой выдачи не было), подтверждено событие `reconciled` для `J1:J1/publish:1` после `answer` и до `admit` `J1:J1/publish:2`, попытки `1/1/2/1` без повтора `build`/`check` и исходный SHA-256 в `receipt.json`. Отдельная изолированная проба PTY проверила `q` во время активного `publish` (возврат в галерею с `Publishing Notes 2.4`, `mode = "normal"`, `live = true`, последующий штатный отказ HTTP 503) и узкий терминал 38×14 в EN/RU (`PgDn` до `recovery` и `HTTP 503`). Приёмка до остановки и поздний ответ после отзыва подтверждены `autopilot simulate --scenario model-check-timeout --seed 42 --json` (INV-019–020, код 0). Независимое ревью подтвердило, что правки ограничены данными (`src/app/demo/catalog.rs`), текстами, примером и проверками.

## Общая проверка проекта

`CARGO_TARGET_DIR=/tmp/autopilot-065-target.wOPZ7I ./tools/check` завершился с кодом 0 (временный каталог сборки удалён после проверки): `cargo fmt --all -- --check`, `cargo check --locked --all-targets`, `cargo clippy --locked --all-targets -- -D warnings`, `Architecture OK (119 modules)`, `Locales OK (1126 phrases)`, `Site OK (2 languages)`, `Integration OK (child processes, SQLite recovery, Git worktrees)` (включая `Examples OK`, `Pinned demo OK`, `gallery_recovery`) и `Simulation OK (63 scenarios, seeds 0..11, 42..45)`. Предупреждение Git о замене LF на CRLF относится к временному файлу `spec/actual/010-label.md` из проверки окончаний строк в `tests/specs.py`.

Внешняя сдача. Все четыре критерия подтверждены. В шапке `ownerCriteria = []`, отдельных критериев приёмки владельца не назначено; пару `065-ynl3b` перенесено в `spec/archive/` с побайтным сохранением спеки для внешней приёмки версии. Индекс и `HEAD` не изменялись.
