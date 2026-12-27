+++
format = 1
state = "completed"
+++

# 066-ynl3b. Две задачи в серии Git и отдельное исправление: лог

2026-12-26

Зависимость `063-ynl3b` подтверждена закрытой парой `spec/archive/063-ynl3b-demo-gallery.md` / `spec/archive/063-ynl3b-demo-gallery-log.md` (`state = "completed"`) и реализацией в базовом коммите `d79b74d`.

## Что сделано

### Этап 1. Поддержка изолированного Git-репозитория для демо

- `src/git.rs`: `isolated_command`, `check_supported`, `init_repository`, `verify_repository`; добавлены общие операции проверки версии Git (>= 2.36), создания нового изолированного локального репозитория с явными веткой, тестовой личностью и коммитом (без наследования `GIT_*`, личных/системных конфигов, шаблонов, хуков и подписи) и сверки исходного репозитория (реальный `.git`, корень, ветка, корневой коммит без родителей, чистый индекс, точное дерево файлов и прав, локальная личность) без сброса изменений и повторной инициализации.
- `src/process/transfer.rs`: `client`; добавлен явный параметр `extra_env` для передачи изолированного окружения дочернему клиенту.
- `src/app/demo/catalog.rs`, `src/app/demo.rs`, `src/app/demo/files.rs`: добавлены декларативный `Repository` в `Demo`, `Inputs::Specs`, `Add::Workflow`, методы `Host::{check_git, init_git, verify_git}` и передача `GIT_ENV` (`GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_NOSYSTEM=1`) только для Git-демо. Расширены `Gallery::history` (поддержка `Scope::Git`), `intact`, `prepare_project`, `originals`, `Example::commands`, `Requirements::complete`, `Status` (`git_result`, `audits`, `order`, `jobs[].accepted`) и `Gallery::outputs` (сбор артефактов и заключений аудита). Проверка Git выполняется до создания проекта и записи очереди.
- `src/main.rs`: `impl app::demo::Host for Client`; подключение `git::{check_supported, init_repository, verify_repository}` и передача `env` в `process::transfer::client` в точке сборки без веток по имени примера.

### Этап 2. Учебный проект `examples/git`

- `examples/git/`: `autopilot.toml`, `workflows/{git,independent,audit}.toml`, `help.txt`, `store/{__init__,shipping,stock,order}.py`, `tests/test_order.py`, `spec/actual/{010-r4t3s-free-shipping,011-r4t3s-out-of-stock}.md`, `bin/{verify,store}` (режим `0755`, без генерации `.pyc`). Два автора-имитатора воспроизводят дефекты, правят только свой модуль, добавляют регрессионный тест и переносят только свою постановку с логом формата 1 (`completed`). Штатный `git-delivery` проверяет оба вклада и новый коммит после слияния. Аудит `M1-1` (`every = 2`) проверяет диапазон `base..head`, обе закрытые пары и сквозной сценарий магазина (50 USD в наличии с бесплатной доставкой и недоступность при остатке 0) без изменения файлов. Независимый граф `independent` (`snapshot → verify → deliver → export`) обновляет только `help.txt` от базы A и экспортирует `support.patch`.
- `src/app/demo/catalog.rs`: регистрация примера и демо `git` в `EXAMPLES` (`tools: &["python3", "git"]`, `repository: Some(...)`, `Add::Remaining` + `Add::Workflow("independent")`).

### Этап 3. Экран результата, план, локализация и документация

- `src/cli/observation.rs`: открыты `pub(super)` помощники `comparison` и `save` для переиспользования в галерее.
- `src/cli/examples/gallery.rs`: отображение `Git` на карточке, активных шагов аудита в списке, ролей серии/независимого коммита и аудитов `milestones` в кратком плане `overview`, и функция `render_git` на экране итога (исходный и итоговый SHA, состояние исходной ветки, статистика или причина `unavailable`, путь, границы, штатная команда `diff` без подмены, отдельные команды сохранения `git branch NAME <SHA>` до `clean`, независимый коммит и путь к `support.patch` рядом с серией, вклад и проверки каждого задания, заключение аудита, препятствия при частичном итоге).
- `locales/{en,ru}/{examples.toml,guide.txt,commands.toml}`, `locales/ru/messages.toml`, `docs/architecture.md`: карточка `git`, инструкции копии без `.git` с полным набором команд в обеих локалях, переводы новых шаблонов, описание границ подготовки Git-репозитория демо.

### Этап 4. Проверки и тесты

- `tests/examples.py`: добавлена `git_demo()` — изоляция чужого репозитория с незакоммиченными правками без личной конфигурации и под враждебными `GIT_*` и `~/.gitconfig`, отсутствие/устаревший Git до записи очереди и сохранность других карточек без Git, отказ при изменении базы демо без сброса, прохождение из копии по инструкции, проверка обоих вкладов, `recheck`, архивных пар, аудита диапазона, повтора, отклонения дефектного исправления, обнаружения ошибки на стыке аудитом с сохранением принятых коммитов, изоляция независимого коммита и применимость `support.patch` к копии A.
- `tests/terminal/mod.rs`: добавлена `gallery_git()` — PTY-просмотр плана, очереди, итога, патча `f`, путей `i`, графа `w` в EN и RU, деградация при отказе `--attr-source` с выводом причины и сохранением SHA/границ/команд, предпросмотр `clean --dry-run` с обоими SHA, сохранение обеих веток и адресная очистка с сохранностью соседнего запуска.
- `tests/simulation.rs`: расширена проверка `get demo`, `missing_tool` для `git` без создания `.local` и проверка графов `git`, `independent`, `audit`.

### Исправления

- `src/app/demo/catalog.rs`, `src/app/demo.rs`: удалена дублирующая функция `spec_id`; `Inputs::Specs` принимает декларативный список пар `(key, path)`.
- `src/cli/examples/gallery.rs`: `Browser::incomplete` выводит имя `workflow` для ручных заданий без источника.
- `src/app/demo/files.rs`: в `Gallery::outputs` пропущен контейнерный узел аудита (`step == id`), чтобы причина отказа аудита не дублировалась.

## Отступления и находки

- При первом прогоне `./tools/check` на фоне параллельной сборки фикстуры `pinned.py` воспроизвелась независимая ранее существовавшая гонка записи SQLite в тесте `tests/terminal/mod.rs:2195` (`cli(&issues, &["add", ...])` получил `version_conflict` на незавершённой фоновой записи `issues`). Повторный прогон `./tools/check` без изменений прошёл полностью с кодом 0. Существующий тест вне границ задачи не изменялся; о проблеме сообщено отдельно.

## Ревью

Независимое ревью выполнено свежим read-only подагентом `research` (сессия `1dc4d881-9a61-4119-aa3f-9fecd2845be7`) по полному диффу от `d79b74d` и всем новым файлам. Подтверждены подключение подготовки Git в точке сборки `src/main.rs` без веток по имени `git` и расширения доступа к `app::demo`, отсутствие импорта `app::demo` из `src/git.rs`, неизменность Core/разработки/очистки и соответствие всем 11 требованиям и 4 критериям. Критических находок нет; найдены 3 существенных замечания:

1. Дублирование разбора ID постановки (`spec_id` в `src/app/demo.rs`) вместо декларативного сопоставления — исправлено (`Inputs::Specs` переведён на пары `(key, path)`, `spec_id` удалён).
2. Пустое имя ручного задания в `Browser::incomplete` (`src/cli/examples/gallery.rs`) — исправлено (добавлен fallback на `job.workflow`).
3. Дублирование текста ошибки аудита с контейнерного узла `M1-1` в `Gallery::outputs` (`src/app/demo/files.rs`) — исправлено (`step == id` пропускается).

После исправлений выполнена самопроверка диффа доработки и повторный полный прогон `./tools/check`.

## Готовность

1. **Запуск из чужого репозитория изолирован** — `tests/examples.py::git_demo()` (в составе `./tools/check`, `Examples OK`) и независимое ревью. Проверены запуск из чужого репозитория на ветке `owner-work` с staged/unstaged/untracked правками без личной конфигурации Git и под враждебными `GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`, `GIT_CONFIG_GLOBAL`, `GIT_AUTHOR_*`, `EMAIL`, `GIT_TEMPLATE_DIR`, `GIT_CONFIG_PARAMETERS` и `~/.gitconfig` (`commit.gpgsign=true`, `hooksPath`, `excludesfile`, `autocrlf=true`, `templateDir`), неизменность ветки/HEAD/индекса/файлов/конфига чужого проекта, отказ при отсутствии Git и Git 2.30 до записи очереди при сохранении работы `competitors` без Git, отказы с сохранением состояния при правке файла/дополнительном коммите/detached HEAD/staged изменении в базе демо и прохождение копии по инструкции из `ap get examples git`. Подключение в `src/main.rs` без веток по имени `git` и расширения доступа подтверждено ревью и `Architecture OK (119 modules)`.
2. **Два вклада входят в проверенный результат** — `tests/examples.py::git_demo()` (`Examples OK`) и `ap simulate --scenario queue-audit --seed 42 --json` (код 0; порядки также покрыты INV-027 и INV-028 в `Simulation OK`). Без фиксации порядка завершения проверены обе базы, слияние, `recheck` на новом коммите, побайтное совпадение обеих архивных спек с `A` и логи `completed`, аудит `M1-1` точного диапазона `A..resultSha`, чистая ветка `main` на `A` без оставшихся worktree, повтор с сохранением первого результата, отклонение дефектного исправления на `verify` и обнаружение ошибки на стыке двух исправлений аудитом `M1-1` (`state = attention`, `complete = false`, `partial = true`, оба принятых вклада и `resultSha` сохранены).
3. **Проверенный коммит можно осмотреть и сохранить** — `tests/terminal/mod.rs::gallery_git()` (`cargo test --locked --test integration -- gallery` и `./tools/check`, `Integration OK`). В реальном PTY пройдены план `p` (`010-r4t3s`, `011-r4t3s`, `Independent commit`, `M1-1`), живая очередь, итог в EN и RU с проверкой фактического запуска команды `diff`, просмотр `support.patch` по `f`, путей по `i` и графа по `w`, отказ Git на `--attr-source` с выводом причины `unsupported --attr-source` и сохранением SHA/границ/команд без подмены, предпросмотр `clean --run ID --dry-run` с обоими SHA, сохранение веток `saved-series` и `saved-support` и адресная очистка первого запуска при сохранении обеих веток и соседнего второго запуска.
4. **Независимый патч не смешивается с серией** — `tests/examples.py::git_demo()` (`Examples OK`), `ap simulate --scenario queue-direct-delivery --seed 42 --json` (код 0) и `ap simulate --scenario queue-audit --seed 42 --json` (код 0). Проверены единственный родитель `A` у отдельного коммита `J3`, точные наборы файлов `git diff --no-renames --name-only` от `A` без перекрёстного попадания правок (`help.txt` против двух модулей, двух тестов и двух пар спек), применимость `support.patch` к чистой копии `A` с совпадением дерева `ind_sha^{tree}` и охват аудитом `M1-1` только `["J1", "J2"]`.

## Общая проверка проекта

`CARGO_TARGET_DIR=/tmp/ap-target-066-ynl3b ./tools/check` завершился с кодом 0:
- `cargo fmt --all -- --check` — OK
- `cargo check --locked --all-targets` — OK
- `cargo clippy --locked --all-targets -- -D warnings` — OK
- `Architecture OK (119 modules)`
- `Locales OK (1132 phrases)`
- `Site OK (2 languages)`
- `Integration OK (child processes, SQLite recovery, Git worktrees)` (включая `Examples OK`, `Pinned demo OK`, `Pinned runs OK`, `History and cleanup OK`, `Specs delivery OK`, `Git packages OK`, `terminal::gallery` + `gallery_git`)
- `Simulation OK (63 scenarios, seeds 0..11, 42..45)`

Внешняя сдача: `ownerCriteria = []`, пара `066-ynl3b-demo-git.md` (без изменения байтов, имени и режима) и `066-ynl3b-demo-git-log.md` (`state = "completed"`) перенесена в `spec/archive/`. Временный `CARGO_TARGET_DIR` удалён, индекс и `HEAD` не изменялись.
