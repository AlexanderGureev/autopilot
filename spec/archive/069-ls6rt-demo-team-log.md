+++
format = 1
state = "completed"
+++

# 069-ls6rt. Управление командой с одним испытательным стендом: лог

2026-12-27

Зависимость `063-ynl3b` подтверждена закрытой парой `spec/archive/063-ynl3b-demo-gallery.md` / `spec/archive/063-ynl3b-demo-gallery-log.md` (`state = "completed"`) и реализацией в базовом коммите `481be9b`.

## Что сделано

### Этап 1. Учебный проект `examples/team`

- `examples/team/autopilot.toml` — локальная очередь (`maxParallel = 2`, ресурс `[resources] phone = 1`), один источник `files` (`checks`, граф по умолчанию `team`, входы `name = path` и `task = text`), операции `request@1`, `approve@1`, `phone@1`, `manual@1`.
- `examples/team/workflows/{start,team,manual}.toml` — граф `start` готовит заявку на испытание сборки 42 и открывает `approval`; граф `team` выполняет проверку сценария с требованием `resources = ["phone"]`; граф `manual` проверяет номер сборки в инструкции без `phone`.
- `examples/team/checks/{start,login,cart,manual,urgent}.txt` — текстовые входы для заявки сборки 42, входа тестового покупателя, корзины из двух позиций, проверки инструкции и доступной по выбору срочной проверки повторного нажатия оплаты.
- `examples/team/bin/team` (`0755`, Python 3 stdlib) — без состояния, сети, очередей, блокировок и реальных учётных записей/оплат; `start` сразу формирует заявку сборки 42, `phone` (~3 с) проверяет сценарий на локальной модели и пишет отчёт-артефакт, `manual` (~1 с, короче проверки на телефоне) сверяет сборку 42 в инструкции и пишет отчёт.

### Этап 2. Регистрация в каталоге, просмотр плана, порядок действий и локали

- `src/app/demo/catalog.rs`, `src/app/demo.rs` — обобщён `Add::Keys { keys, workflow, after }` для штатной постановки по ключам с опциональными `--workflow` и `--after`, расширена проверка `Requirements::complete` на `workflow` источника, добавлена декларативная запись `team` в `EXAMPLES` (`start.txt --workflow start`, `login.txt cart.txt --after J1`, `manual.txt --workflow manual --after J1`, `approval: true`, `tools: &["python3"]`). Алгоритм планировщика, движок, очередь, `cli::watch` и `src/main.rs` не изменялись.
- `src/cli/manual.rs`, `src/cli/examples/gallery.rs` — в краткий просмотр плана `overview` добавлен вывод `plan["resources"]` и `node["resources"]` (общий путь для любых графов с ресурсами, существующие фразы локали); в `Story` добавлено опциональное поле `guide`, открываемое по `g` в списке галереи и на экране деталей отдельно от `watch` на языке интерфейса.
- `locales/{en,ru}/examples.toml`, `locales/{en,ru}/guide.txt`, `locales/ru/messages.toml` — карточка `[team]` с обязательным стартом, опытом с перестановкой, обычным путём без правок, пошаговым `story.guide` (включая отмену по `Esc` и возврат при выходе ведущего через `r` / `ap resume --run ID`), инструкциями копии и пакетного возврата по `ID`, пунктами галереи в руководстве и двумя фразами для `g Steps`.

### Этап 3. Проверки

- `tests/simulation.rs` — проверка `demos["team"]`, `ap available` (5 файлов с `urgent.txt`), трёх команд `add` и плана (`maxParallel = 2`, `resources.phone = 1`, `phone` только у `J2/check` и `J3/check`, зависимости от `J1`).
- `tests/examples.py` — `team()` (только `python3` в `PATH`): сверка команд копии и плана, пакетный `ap demo team --json` (код 3, без ANSI, отказ дубля, возврат к `ID` без ведущего через `inbox`/`show`/`answer`/`resume`), обычный старт без правок в копии (4 задания, `J2` первой на телефоне, перекрытие с `J4`, без `urgent.txt`), добавление `urgent.txt` без перестановки (`J2 → J3 → J5`), отказ по `J1` (удержание `J2..J4` с 0 попыток и пересмотр по `resume`).
- `tests/terminal/mod.rs` — `gallery_team()` в реальном PTY: карточка, отдельный экран `g Steps` до и во время ожидания `J1`, план `p`, пауза `p`, `:add urgent.txt --after J1` + `Esc` (ничего не добавлено), подтверждение `y` (`J5` после `J1`), `:move J5 --first` (приоритет 1 с сохранением `after = ["J1"]`), `? → a → Enter` во время паузы (0 новых попыток), выход в галерею и возврат с сохранением ID и состояния, продолжение по `p`, наблюдение `status` при свободном месте (`running.len() == 1`, `J4` завершена, ожидающие телефонные проверки ждут исключительно `resource phone` с `attemptIds` текущего владельца) и отказ `move` выданного владельца без снятия ресурса и смены ревизии, показ `Waits for resource phone` на экране, сверка `events --timeline` (порядок `J5 → J2 → J3` без пересечений, перекрытие `J4` с `J5`), локаль `ru` и возврат через галерею после пакетного запуска (`r Resume` и `g Steps`). Также в существующем тесте `gallery()` для `competitors` выровнено ожидание подвала `q Quit` при возврате из `h`, чтобы остаток 8-строчного кадра галереи не перехватывался следующим `expect`.

### Исправления

- `tests/terminal/mod.rs` — по итогам независимого ревью снято закрепление победителя между независимыми завершениями `J4/check` и `J5/check` (удалён `assert!(ends["J4/check"] < ends["J5/check"])`, цикл ожидания в `gallery_team()` принимает любого активного владельца `phone` при свободном слоте после завершения `J4`); в русской и пакетной проверках ожидания `Terminal::expect` переведены на концы подвалов кадров (`ru_list_end`, `ru_plan_end`, `Esc Back`, `q Back`, `q Quit`).

## Ревью

Независимое ревью выполнено свежим read-only подагентом `Independent Code Reviewer` (сессия `1a266ee9-2a78-4361-bc8c-95e82a991d4f`) по полному диффу от `481be9b3` и всем новым файлам. Подтверждены полнота по требованиям 1–5 и границам `063-ynl3b` (пп. 17–21), неизменность `core`/`watch`/`main` и отсутствие веток по имени `team`/ресурсу `phone` в общем коде. Найдены 2 замечания в тесте `tests/terminal/mod.rs`:

1. `tests/terminal/mod.rs:3297-3335,3411` (Критично) — закрепление победителя между независимыми параллельными завершениями `J4/check` и `J5/check` вопреки критерию 2: исправлено (проверка перекрытия `starts["J4/check"] < ends["J5/check"] && starts["J5/check"] < ends["J4/check"]` сохранена, ожидание свободного слота принимает любого активного владельца `phone` после завершения `J4`).
2. `tests/terminal/mod.rs:3431-3439,3457-3461` (Существенно, Принцип 12) — раннее ожидание подстроки кадра PTY перед проверкой текста ниже в том же кадре: исправлено (все ожидания переведены на концы подвалов кадров).

После исправлений выполнена самопроверка диффа и повторный полный `./tools/check`.

## Готовность

1. **Управляет пользователь** — `tests/terminal/mod.rs::gallery_team()` (в составе `./tools/check`, `Integration OK`): в реальном PTY пройдены карточка, отдельный экран `g Steps` до и во время ожидания `J1`, план `p`, пауза `p`, `:add urgent.txt --after J1` + `Esc` (состав остался из 4 заданий), подтверждение `y` (добавлено ровно одно задание `J5` с `after = ["J1"]`), `:move J5 --first` (приоритет 1 с сохранением зависимости от `J1`), подтверждение заявки сборки 42 во время паузы (`? → a → Enter`, 0 новых попыток), выход в галерею по `q` и возврат по `Enter` с сохранением ID и состояния, продолжение по `p` и проверка `J5` первым на телефоне, а также локаль `ru` и возврат из пакетного запуска (`r Resume`, `g Steps`).
2. **Общий лимит и стенд различимы** — `tests/simulation.rs::examples()`, `tests/terminal/mod.rs::gallery_team()`, `autopilot simulate --scenario model-check-resources --seed 42 --json` (код 0, INV-011–015) и независимое ревью: проверены `maxParallel = 2`, `resources.phone = 1`, требование `phone` только на `J2/check`/`J3/check` (и `J5/check`), живой `status` при свободном месте (`running.len() == 1`, единственная причина `resource phone` с `attemptIds` текущего владельца) и `Waits for resource phone` на экране `watch`, сверка `events --timeline` (строгий порядок `J5 → J2 → J3` без пересечений и перекрытие `J4/check` с `J5/check` без фиксации миллисекунд, порядка отрисовки и победителя завершений). Независимое ревью подтвердило, что алгоритм планировщика и обработчики клавиш `watch` не изменялись.
3. **Без учебных нажатий очередь остаётся обычной** — `tests/examples.py::team()` (в составе `./tools/check`, `Examples OK`), `tests/terminal/mod.rs::gallery_team()`, `autopilot simulate --scenario queue-edits --seed 42 --json` (код 0), `autopilot simulate --scenario queue-control --seed 42 --json` (код 0): проверены подтверждение старта в копии без правок (4 задания, `J2` первой на телефоне, без `urgent.txt`), добавление `urgent.txt` без перестановки (`J2 → J3 → J5`), отказ по `J1` (удержание `J2..J4` с 0 попыток и пересмотр по `resume`), пакетный `ap demo team --json` (код 3, отказ дубля, возврат к `ID` без ведущего через CLI и галерею) и отказ `move` выданного владельца `phone` без снятия ресурса и смены ревизии очереди.

## Общая проверка проекта

`CARGO_TARGET_DIR=/tmp/ap-target-069-ls6rt CARGO_NET_OFFLINE=true ./tools/check` завершился с кодом 0 (временный `CARGO_TARGET_DIR` удалён после проверки):
- `cargo fmt --all -- --check` — OK
- `cargo check --locked --all-targets` — OK
- `cargo clippy --locked --all-targets -- -D warnings` — OK
- `Architecture OK (119 modules)`
- `Locales OK (1134 phrases)`
- `Site OK (2 languages)`
- `Integration OK (child processes, SQLite recovery, Git worktrees)` (включая `Examples OK`, `Pinned demo OK`, `Pinned runs OK`, `History and cleanup OK`, `Specs delivery OK`, `Git packages OK`, `gallery` + `gallery_team()`)
- `Simulation OK (63 scenarios, seeds 0..11, 42..45)`

Дополнительно подтверждены с кодом 0 на итоговой сборке: `autopilot simulate --scenario model-check-resources --seed 42 --json`, `autopilot simulate --scenario queue-edits --seed 42 --json`, `autopilot simulate --scenario queue-control --seed 42 --json`. Предупреждение Git о переходе LF в CRLF относится к временному файлу `spec/actual/010-label.md` из проверки окончаний строк в `tests/specs.py`.

Внешняя сдача: `ownerCriteria = []`, отдельных критериев приёмки владельца не назначено. Пара `069-ls6rt-demo-team.md` (без изменения байтов, имени и режима) и `069-ls6rt-demo-team-log.md` (`state = "completed"`) перенесена в `spec/archive/` для внешней приёмки версии. Индекс и `HEAD` не изменялись.
