+++
format = 1
state = "completed"
+++

# 070-ls6rt. Агент разрешает конфликт двух изменений в Git: лог

2026-12-27

Зависимости подтверждены закрытыми парами в базовом коммите `d9ee397`:
- `066-ynl3b` (`spec/archive/066-ynl3b-demo-git.md` / `spec/archive/066-ynl3b-demo-git-log.md`, `state = "completed"`),
- `068-ls6rt` (`spec/archive/068-ls6rt-demo-agents.md` / `spec/archive/068-ls6rt-demo-agents-log.md`, `state = "completed"`),
- транзитивная `063-ynl3b` (`spec/archive/063-ynl3b-demo-gallery.md` / `spec/archive/063-ynl3b-demo-gallery-log.md`, `state = "completed"`).

## Что сделано

### Этап 1. Единый слой протокола и окружения для локального имитатора

- `examples/agents/bin/demo-env`: добавлено определение потребности в Git по `autopilot.toml` (`[git]` или `queueWorkspace = "git"`), при наличии — обёртка `git` рядом с `python3` в изолированном `demo-tools` и изоляция `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_NOSYSTEM=1`, а также проверка обычного файла `bin/story.py` без симлинков. Для не-Git проектов (`agents`) поведение и работа без Git сохранены.
- `examples/agents/bin/claude`, `examples/agents/bin/story.py`: общий протокол Claude Code (проверка чистой среды, `--help`, разбор аргументов, `Session` и события `tool_use`/`tool_result`/`result`) вынесен в `bin/claude` с отключённым bytecode (`sys.dont_write_bytecode = True`), сюжет афиши `Clay Yard` вынесен в `bin/story.py`.

### Этап 2. Учебный проект `examples/conflict`, регистрация в каталоге, план и локали

- `examples/conflict/`:
  - `channels.json` (`["email"]`), `requests/push.txt`, `requests/sms.txt`;
  - `autopilot.toml`, `workflows/conflict.toml`: штатная очередь Git (`queueWorkspace = "git"`, `maxParallel = 2`), источник `files` (`requests`), `[git] verify = ["./bin/verify"], maxRepairs = 1`, `[integration] resolve = "resolve@1"` (операция `agent` без портов, `executor = "claude"`), `channels.author@1`, штатный `git-delivery`, `channels.show@1` для чтения `channels.json` на чистой копии принятого коммита;
  - `bin/claude`, `bin/demo-env`: побайтно совпадают с `examples/agents/bin/{claude,demo-env}`;
  - `bin/story.py`: читает фактический конфликтующий `channels.json` в дереве интеграции и коммиты `base`/`target`/`source` из контекста разрешения (только read-only команды Git без коммитов и изменения индекса/ветки), показывает чтения и запись в сессии, сохраняет `email`, объединяет `sms` и `push` в фиксированном порядке `["email","sms","push"]`, отклоняет неизвестное содержимое с объяснением;
  - `bin/channels`, `bin/verify`, `tests/test_channels.py`: авторы читают текст задания, меняют одну строку `channels.json` и добавляют отдельный регрессионный тест (`tests/test_sms.py` / `tests/test_push.py`); `verify` проверяет чистую копию коммита и на объединённом коммите независимо требует `email`, обе добавки, порядок `["email","sms","push"]`, оба теста и отсутствие маркеров и лишних записей.
- `src/app/demo/catalog.rs`: добавлена декларативная запись `conflict` (`repository: Some(...)`, `tools: &["python3", "git"]`, `clients: &["claude"]`, `Start::Queue(Inputs::Files("requests"), &[Add::Remaining(&["push.txt", "sms.txt"])])`) и `bin/story.py` в `agents` — без отдельных веток для `conflict` и без правок `src/app/demo.rs`, `src/app/demo/files.rs`, `src/git.rs`, `src/main.rs`, Core или адаптеров.
- `src/cli/examples/gallery.rs`: в общий краткий план `overview` добавлен вывод `plan["queue"]["settings"]` (`verify`, `maxRepairs`, `resolve`) с использованием существующих фраз локали.
- `locales/en/examples.toml`, `locales/ru/examples.toml`, `locales/en/guide.txt`, `locales/ru/guide.txt`: карточка `[conflict]` и инструкции копии с `./bin/demo-env` в обеих локалях, ссылки в справке.

### Этап 3. Проверки и тесты

- `tests/simulation.rs`: проверки метаданных `demos["conflict"]`, `missing_tool` без создания `.local`, побайтного совпадения общих `bin/claude` и `bin/demo-env` между `agents` и `conflict`, контракта `conflict` и `resolve@1`.
- `tests/examples.py`: обновлены правки `bin/story.py` в `agents()`; добавлена `conflict_demo()` — реальный конфликт и разрешение агентом без системного `claude`, сверка баз/правок/родителей/`git show`, `resolution = "agent"`, `conflictPaths = ["channels.json"]`, проверка финального SHA на `Recheck`, изоляция постороннего репозитория, повтор, отказы при пропаже/симлинке/подмене имитатора и отсутствии Git, прохождение копии по инструкции с контролем чистой среды `--help` и запуска, отклонение зелёного ответа агента с потерей одного канала (сохранность первого вклада, `maxRepairs=1 exhausted`, без бесконечных вызовов) и отказ имитатора на неизвестном канале `fax`.
- `tests/terminal/mod.rs`: добавлена `gallery_conflict()` — реальный PTY с контрольным `claude` на PATH: карточка EN/RU, предупреждение при копировании, план `p`, прохождение очереди и экран итога, переход `w` → граф конфликтующей задачи → `ship/candidate` (`Recheck` финального SHA, `[` → сессия `Resolve` с раскрытием инструментов по Enter, `[` → `Integrate` с `merge conflict` и `channels.json`), и деградация при отказе Git на `--attr-source`.

### Исправления

- `examples/conflict/bin/story.py`, `examples/conflict/tests/test_channels.py`, `examples/conflict/bin/verify`, `examples/conflict/bin/channels`: добавлены проверки обычного файла без следования по симлинкам (`os.lstat` + `stat.S_ISREG`), проверка режимов blob в `git ls-tree` (`100644`/`100755`) и структурированный отказ `session.failed(...)` на симлинках и не-UTF-8 содержимом `channels.json` и выводе `git_read`.
- `tests/examples.py`: добавлена регрессионная проверка отказа имитатора `examples/conflict/bin/claude` на симлинке и не-UTF-8 в `channels.json` без чтения и изменения целевого файла.

## Ревью

Независимое ревью выполнено свежим read-only подагентом `Independent Code Reviewer` (`research`, сессия `c1fe567a-c6db-4b97-baf3-9e283d0ddaa4`) по полному диффу от `d9ee397` и всем новым файлам. Подтверждены повторное использование подготовки Git (`066-ynl3b`) и локального имитатора (`068-ls6rt`) через декларативную запись `conflict` без отдельной ветки, отсутствие правок Core/адаптеров/правил доставки, побайтное совпадение общих `bin/claude` и `bin/demo-env`, совместимость с `tests/pinned.py` и `tools/release`, а также соответствие требованиям 1–6 и критериям 1–3. Найдена 1 критичная находка:

1. `examples/conflict/bin/story.py:101-106,157` (и чтение в `tests/test_channels.py:14,55-56`, `bin/verify:30`) — следование по симлинку при чтении/записи `channels.json` и необработанный `UnicodeDecodeError` вместо `session.failed(...)`: исправлено (добавлены проверки `os.lstat` + `S_ISREG`, проверка режимов `git ls-tree`, обработка `UnicodeDecodeError` и регрессионный тест в `tests/examples.py`).

После исправления выполнена самопроверка диффа доработки и повторный полный прогон `./tools/check`.

## Готовность

1. **Два исходных успеха приводят к конфликту и проверке нового SHA** — `tests/examples.py::conflict_demo()` (в составе `./tools/check`, `Examples OK`). На реальном Git с контрольным `claude` на PATH и фиктивными `HTTPS_PROXY`/`HTTP_PROXY`/`ANTHROPIC_API_KEY`/`CLAUDE_API_KEY` пройден `ap demo conflict --json` из постороннего репозитория с незакоммиченными правками. Через `status`, `inspect`, `inspect --attempt` и `git show` без фиксации порядка приёмки подтверждены: база `A` (`["email"]`), правки обоих авторов (`["email","push"]` и `["email","sms"]` со своими регрессионными тестами), реальный `MergeConflict` на `["channels.json"]`, `resolution = "agent"`, два родителя и `["email","sms","push"]` на финальном SHA, успешный `Recheck` именно финального SHA (`Ran 3 tests`, `OK`), чистая ветка `main` на `A` без оставшихся worktree, нетронутый посторонний репозиторий, повтор с сохранением первого результата и ноль вызовов контрольного `claude`.
2. **Зелёный ответ агента не заменяет проверку** — `tests/examples.py::conflict_demo()` (`Examples OK`) и `autopilot simulate --scenario model-check-delivery --seed 42 --json` (код 0; допустимые порядки приёмки покрыты `INV-027` и `INV-028` в `Simulation OK`). В отдельной копии `conflict-drop-channel` имитатор вернул `status = "completed"` с единственной добавкой в корректном JSON без маркеров конфликта: `run` завершился с кодом 1 (`state = "attention"`, `complete = false`, `partial = true`), первый принятый вклад сохранён в Git, объединённый коммит не принят (`deliver` не запускался), `ship/candidate` завершился с `maxRepairs=1 exhausted`, ровно 1 вызов `Resolve` и 1 вызов `Recheck` без бесконечных повторов и без вызовов контрольного `claude`. Дополнительно подтверждены отказ имитатора на неизвестном канале `fax`, симлинке и не-UTF-8.
3. **Ход разрешения виден из галереи** — `tests/terminal/mod.rs::gallery_conflict()` (`Integration OK`), `tests/examples.py::conflict_demo()` (`Examples OK`) и независимое ревью. В реальном PTY с контрольным `claude` на PATH пройдены карточка EN/RU (две заявки, `["email"]`, Git + Python 3, локальный имитатор, отсутствие отправки уведомлений), предупреждение при копировании, проверенный план `p` (`resolve@1`, `claude`, `project repair limit 1`), итог в EN/RU, переход `w` → граф конфликтующей задачи → `ship/candidate` (`Recheck` финального SHA, `[` → `Resolve` с раскрытием `#call-read-conflict`/`<<<<<<<`/`#call-read-versions`/`#call-write-channels` по `Enter`, `[` → `Integrate` с `merge conflict` и `channels.json`), и деградация при отказе Git на `--attr-source` с сохранением причины, границ, `["email","sms","push"]` и команды сохранения. В `conflict-copy-instructions` воспроизведён старт копии по инструкции без внешней модели (подтверждены `probe:clean`, `exec:clean` и отказ `./bin/demo-env` без вызова контрольного `claude` при отсутствии/симлинке/снятии прав имитатора). Независимое ревью подтвердило повторное использование подготовки Git и локального клиента без отдельной ветки для `conflict`.

## Общая проверка проекта

`CARGO_TARGET_DIR=/tmp/ap-target-070-ls6rt ./tools/check` завершился с кодом 0 (временный каталог сборки удалён после проверки):
- `cargo fmt --all -- --check` — OK
- `cargo check --locked --all-targets` — OK
- `cargo clippy --locked --all-targets -- -D warnings` — OK
- `Architecture OK (119 modules)`
- `Locales OK (1146 phrases)`
- `Site OK (2 languages)`
- `Integration OK (child processes, SQLite recovery, Git worktrees)` (включая `Examples OK`, `Pinned demo OK`, `Pinned runs OK`, `History and cleanup OK`, `Specs delivery OK`, `Git packages OK`, `terminal::gallery` + `gallery_conflict`)
- `Simulation OK (63 scenarios, seeds 0..11, 42..45)`

`autopilot simulate --scenario model-check-delivery --seed 42 --json` — код 0 (`model-check-delivery OK`).

Внешняя сдача: `ownerCriteria = []`, пара `070-ls6rt-demo-conflict.md` (без изменения байтов, имени и режима) и `070-ls6rt-demo-conflict-log.md` (`state = "completed"`) перенесена в `spec/archive/`. Временный `CARGO_TARGET_DIR` удалён, индекс и `HEAD` не изменялись.
