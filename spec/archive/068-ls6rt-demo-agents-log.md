+++
format = 1
state = "completed"
+++

# 068-ls6rt. Команда ИИ-агентов готовит афишу: лог

2026-12-27

## Что сделано

Зависимость `063-ynl3b` подтверждена закрытой парой `spec/archive/063-ynl3b-demo-gallery.md` и `spec/archive/063-ynl3b-demo-gallery-log.md` (`state = "completed"`) и реализацией в `5ab3a9f`, `d79b74d`, `69a659c`.

### Этап 1. Политика окружения и выбор локального клиента в модуле демо

- `src/app/environment.rs`: `offline`, `inherited` — выделено наследование базового и локального окружения без переменных `NETWORK` (прокси и сертификаты) и без секретов; штатный `inherited()` сохранён без изменения для всех обычных проектов.
- `src/process/transfer.rs`, `src/main.rs`: `client`, `app::demo::Host::invoke` — адаптер запуска клиента принимает явное окружение конкретного запуска от `app::demo` без собственной политики.
- `src/app/demo/catalog.rs`, `src/app/demo.rs`, `src/app/demo/files.rs`: `Demo.clients`, `Demo.answer`, `Requirements.clients`, `Requirements.answer`, `verify_clients`, `prepare_tools_dir`, `client_env`, `tool_only_env`, `metadata_env`, `Example::commands` — выбор и проверка локальных клиентов (`bin/<client>`) полностью задаются данными карточки (единый механизм для `agents` и будущей `070-ls6rt`). До запуска проверяются наличие, обычный файл (без симлинков), права на исполнение, целостность байтов и исключительный приоритет в изолированном `PATH = <root>/bin:<cache>/autopilot/demo-tools/<hash>`, куда попадают только обёртки объявленных инструментов (`tools`), без родительского `PATH`, прокси и ключей API.
- `src/cli/examples/gallery.rs`, `locales/ru/messages.toml`: `Browser::list`, `Browser::open` (`overview`), `Browser::details`, `Browser::paths`, `Browser::copy` — по данным `requirements.clients` / `requirements.answer` отображаются пометка локального имитатора на карточке, при просмотре плана и на экране итогов/входа в сессию, предупреждение до подтверждения копирования об установленном клиенте вне учебного окружения и готовые команды через `./bin/demo-env`.

### Этап 2. Учебный проект `examples/agents` и локализация

- `examples/agents/inbox/workshop.txt` — исходный файл занятия в студии `Clay Yard` (Saturday, 11:00, 8 мест, 25 USD, просьба придумать только заголовок, например `Saturday in Clay`).
- `examples/agents/autopilot.toml`, `examples/agents/workflows/agents.toml` — локальная очередь с источником `files` (`inbox`) для `add workshop.txt`, реальные операции `kind = "agent"`, `executor = "claude"` (`author@1`, `review@1` с `check = true` и `retry = { limit = 1, delay = "3s", on = ["transient"] }`, без автоповтора у остальных шагов и без доработки автора `maxRepairs = 0`) и внешний шаг выпуска `publish@1`.
- `examples/agents/bin/claude` (`0755`, Python 3 stdlib) — локальный имитатор протокола Claude Code: проверяет отсутствие прокси и ключей API в окружении на `--help` и при исполнении (не выводя значений), отвечает на `--help`, на попытке 1 автора читает переданную копию `workshop.txt` со связанными по ID событиями `tool_use`/`tool_result` (`#call-read-workshop`) и возвращает `blocked`, на попытке 2 продолжает тот же `--resume` ID сессии с `requestId` и дословным `answer` как данными, записывает `flyer.md` в `artifactDir` (`#call-write-flyer`); на попытке 1 проверяющего возвращает единственный корневой `result` с `is_error = true` и числовым `api_error_status = 429` до инструментов и записей, на попытке 2 в отдельной сессии читает оба файла (`#call-review-brief`, `#call-review-draft`), сверяет студию, день, время, число мест и цену и возвращает `accepted` с конкретным замечанием при расхождении.
- `examples/agents/bin/demo-env` (`0755`, Python 3 stdlib) — явный воспроизводимый запуск команд в копии и другой оболочке с проверкой `bin/claude`, очисткой прокси/секретов и изолированным `PATH`.
- `examples/agents/bin/publish` (`0755`, Python 3 stdlib) — выпускает одобренный `flyer.md` отдельным шагом.
- `locales/en/examples.toml`, `locales/ru/examples.toml`, `locales/en/guide.txt`, `locales/ru/guide.txt` — карточка `[agents]`, обе локали, предупреждение и команды цикла (`add`, `plan`, `run`, `watch`, `inbox`, `show`, `answer`, `resume`, `retry`, `inspect`) через `./bin/demo-env`.

### Этап 3. Проверки

- `tests/simulation.rs` — проверка `demos["agents"]` (`clients`, `answer`, `approval`, `workshop.txt`) и плана `add workshop.txt --dry-run` (три шага, `executor = "claude"`, `check = true`, `retry = 1 × 3s transient` только на `J1/review`, `maxRepairs = 0`).
- `tests/examples.py` — `agents()` с контрольным `claude` в `PATH` и фиктивными `HTTPS_PROXY`/`ANTHROPIC_API_KEY`: галерея, продолжение из другой оболочки, проверка отсутствия прокси и ключа у `--help` и исполнителя, 4 отказа при пропаже/симлинке/снятии прав/подмене имитатора в галерее и 3 отказа в `./bin/demo-env`, искажение цены в копии (отказ `review` без доработки и выпуска), подтверждённый ручной `retry` через `./bin/demo-env`, сохранение обычного выбора клиента в отдельном обычном проекте.
- `tests/terminal/mod.rs` — `gallery_agents()` на реальном PTY с контрольным `claude` в `PATH`: карточка, предупреждение при копировании, план, раскрытие и сворачивание чтения `workshop.txt` по Enter, уход с вопроса и возврат из другой папки к тому же ID, ввод заголовка с пробелами и кавычками `Clay & "Coffee" Morning`, сверка `requestedSession`, `requestId`, `answer`, `HTTP 429`, `retryCause = transient`, `retry.kind = automatic`, `dueAt`, 2/2/1 попыток и байтов `flyer.md`, сравнение попыток проверяющего клавишами `[` и `]`, раскрытие чтений проверяющего, просмотр файла по `f`, русская карточка.
- `tests/pinned.py` — проверка открытого запуска `demo agents` на старой закреплённой сборке после обновления до новой с контрольным `claude` и фиктивными прокси/ключом API.

### Исправления

- `src/app/demo/files.rs`: `canonical_path`, `cache_root`, `prepare_tools_dir`, `tool_only_env`, `client_env` — канонизация `XDG_CACHE_HOME` и `.cache` до проверки разделения с `share/autopilot` и `state/autopilot`, явный возврат `Result` из `tool_only_env` и пропуск отсутствующих инструментов по отдельности в нестрогом режиме (для `070-ls6rt` с `tools = ["git", "python3"]`).
- `src/app/demo.rs`: `Gallery::execute`, `Gallery::cleanup_preview` — для закрытого `Watch` и не-Git `Cancel`/`Clean`/`cleanup_preview` передаётся `metadata_env` без записи обёрток в кэш.
- `examples/agents/bin/demo-env`: `check_no_symlinks`, `cache_root` — обработка `FileExistsError` при конкурентном `mkdir` и канонизация `XDG_*` через `os.path.realpath`.
- `tests/examples.py`: добавлена регрессионная проверка `XDG_CACHE_HOME`, ссылающегося на `XDG_DATA_HOME` через симлинк, для `./bin/demo-env` и `ap demo agents`.

## Отступления и находки

- Независимая находка вне границ задачи: в существующем тесте `tests/terminal/mod.rs` (`gallery_recovery`, строка 2738) `key(&mut tty, b"?", "Leave without answering")` под высокой нагрузкой иногда успевает вернуть управление до завершения отрисовки кадра, после чего следующий `Enter` отбрасывается штатной защитой от опережающего ввода (`!shown`) в `src/cli/watch.rs`. Чужой тест не изменялся; в новом `gallery_agents` ожидание привязано к завершению кадра.

## Ревью

Независимое ревью подагентом `Independent Code Reviewer` по диффу от `69a659c` и новым файлам подтвердило выполнение требований 1–8, сохранность границ (`src/process/provider/claude.rs`, `src/app/runs.rs`, `src/core/`, `src/cli/watch*` не менялись, веток по имени `"agents"` нет, механизм переиспользуется в `070-ls6rt`) и выявило 3 находки (2 критичные и 1 существенную). Все три исправлены и перепроверены.

- `src/app/demo/files.rs:105-130`, `examples/agents/bin/demo-env:53-79` (Критично — обход проверки разделения XDG через симлинки и `..`): исправлено, добавлена канонизация путей и регрессионная проверка в `tests/examples.py`.
- `examples/agents/bin/demo-env:38-50` (Критично — необработанный `FileExistsError` при конкурентном `mkdir`): исправлено перехватом `FileExistsError` с повторной проверкой `os.lstat` / `S_ISDIR`.
- `src/app/demo/files.rs:229-243`, `src/app/demo.rs:627,647` (Существенно — подавление ошибок и побочный эффект записи в `tool_only_env`): исправлено возвратом `Result`, нестрогим пропуском отсутствующих инструментов и использованием `metadata_env` для закрытого `Watch` и не-Git `Cancel`/`Clean`/`cleanup_preview`.

## Готовность

1. **Внешний клиент не запустился** — `tests/examples.py` (`agents()`), `tests/pinned.py` (`gallery()`), `tests/terminal/mod.rs` (`gallery_agents()`), `tests/simulation.rs` (`examples()`): с контрольным `claude` в `PATH` и фиктивными `HTTPS_PROXY`/`HTTP_PROXY`/`ANTHROPIC_API_KEY`/`CLAUDE_API_KEY` пройдены `ap demo agents --json`, возврат и продолжение из другой оболочки, обновление закреплённой сборки (`old` → `new`), инструкции копии с `./bin/demo-env`, проверка отсутствия прокси и ключа у `--help` и исполнителя (`probe:clean` и `exec:clean`, без записи содержимого окружения), отказы при пропаже/симлинке/снятии прав/подмене имитатора в галерее и копии, ручной `retry` через `./bin/demo-env` и регрессия симлинка `XDG_CACHE_HOME` — ноль отметок контрольного `claude`. В отдельном обычном проекте `ordinary-claude` контрольный `claude` вызван штатно (`--help` и `-p`). Независимое ревью подтвердило отсутствие правок и условий в `src/process/provider/claude.rs` и `src/app/runs.rs`.
2. **Диалог и инструменты видны в штатной сессии** — `tests/terminal/mod.rs` (`gallery_agents()`): на реальном PTY проверены карточка EN/RU, предупреждение при копировании, план, раскрытие и сворачивание чтения `workshop.txt` по `Enter` (`#call-read-workshop`, `Studio: Clay Yard`, `Seats: 8`, `Price: 25 USD`), отсутствие `review`/`publish`/`artifacts` до ответа, уход с вопроса и возврат из другого каталога к тому же `runId` и `requestId`, ввод заголовка с пробелами и кавычками `Clay & "Coffee" Morning`, сверка `requestedSession == sid1`, `turn.requestId`, `turn.answer`, байтов `flyer.md`, открытие сессии `review` с графа, сравнение попыток клавишами `[` и `]` и раскрытие чтений проверяющего. Переходы при ответе дополнительно подтверждены `autopilot simulate --scenario blocked-and-resume --seed 42 --json` (код 0).
3. **Повтор вызвал движок** — `tests/examples.py` (`agents()`) и `tests/terminal/mod.rs` (`gallery_agents()`): в том же запуске через `inspect --attempt` и `events --json` подтверждены `J1:J1/review:1` (`failed`, `exitCode = 1`, `HTTP 429`, `retryCause = "transient"`), `J1:J1/review:2` (`retry.kind = "automatic"`, `retry.attemptId = "J1:J1/review:1"`, `dueAt`, отдельная сессия, совпадающие артефакты `brief` и `subject`), различие событий `answer` и автоповтора, число попыток `2/2/1` и один итог `flyer.md` (без проверки секунд настенных часов). В отдельной копии `agents-bad-price` с ценой `35 USD` подтверждены отказ `review` (`accepted = false`, замечание про `25 USD` и `35 USD`), отсутствие доработки `author` (`2` попытки) и отсутствие запуска `publish` и артефактов. Правила причин и лимитов повтора дополнительно подтверждены `autopilot simulate --scenario model-check-retry --seed 42 --json` (INV-021, код 0).

## Общая проверка проекта

`CARGO_TARGET_DIR=/tmp/autopilot-068-target ./tools/check` завершился с кодом 0 (временный каталог сборки удалён после проверки): `cargo fmt --all -- --check`, `cargo check --locked --all-targets`, `cargo clippy --locked --all-targets -- -D warnings`, `Architecture OK (119 modules)`, `Locales OK (1140 phrases)`, `Site OK (2 languages)`, `Integration OK (child processes, SQLite recovery, Git worktrees)` (включая `Examples OK`, `Pinned demo OK`, `gallery_agents`), `Simulation OK (63 scenarios, seeds 0..11, 42..45)`. Предупреждение Git о замене LF на CRLF относится к временному файлу `spec/actual/010-label.md` в `tests/specs.py`.

Внешняя сдача. Все три критерия подтверждены. В шапке `ownerCriteria = []`, отдельных критериев приёмки владельца не назначено; пара `068-ls6rt` перенесена в `spec/archive/` с побайтным сохранением спеки для внешней приёмки версии. Индекс и `HEAD` не изменялись.
