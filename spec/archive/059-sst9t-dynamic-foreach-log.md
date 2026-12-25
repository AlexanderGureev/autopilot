+++
format = 1
state = "completed"
+++

# 059-sst9t. Динамический foreach по результату узла: лог

2026-12-25

Зависимость `055-ldh4q` подтверждена в базовом коммите `f23e38beb41cae7ca44e5b0c7546576875a93ef3` (`spec/archive/055-ldh4q-foreach.md` и `spec/archive/055-ldh4q-foreach-log.md`, `state = "completed"`). Внешняя сдача, `ownerCriteria = []`.

## Что сделано

### Этап 1. Модель, порты, компилятор и очередь

- `src/core/source.rs`: `Foreach::from` — снято ограничение `^input\.`, разрешены обычные ссылки `node.output`.
- `src/core/model.rs`: `Group::members` переведено в `Option<Vec<String>>` (опускается в JSON до определения состава, `Some([])` для известного пустого списка); добавлены `member_step`, `is_output_ref`, `Plan::dynamic_template`, `Plan::step`; `Plan::affected` учитывает `foreach.from`.
- `src/core/ports.rs`: `InputSchema::accepts_dynamic_list` проверяет тип `array`, наличие известного типа элементов `items` и совпадение файловых массивов (`format = "artifact"`).
- `src/core/compiler.rs`: `ListConsumer { path, item, static_only }`, разрешение `foreach.from` через `output()` с добавлением зависимости и проверкой циклов, проверка `accepts_dynamic_list` напрямую, через обычные вызовы workflow и через `approval`; сохранение запрета динамического списка для повторяемых подграфов (`workflow`); генерация единственного шаблона без фиктивных экземпляров в `Catalog::expand`; учёт `foreach.from` в `approval_repeats`.
- `src/core/queue.rs`: `Plan::compile_queue` отклоняет динамический `foreach` при планировании Git-очереди.

### Этап 2. Движок, состояние и приложение

- `src/core/engine.rs`: в `State` добавлены `groups: Map<Vec<String>>` и `retired: Map<String>` (для активных или неразрешённых попыток отозванного состава), `State::effective_plan`, `State::dynamic_owner`, `State::clear_retired`; в `State::material` поддержана адресация `<node>.<port>/<index>` с сохранением версий, источников, попыток и SHA-256 элементов предшествующей коллекции; в `State::select` добавлены проверка предела 128 КиБ, проверка версий файлов для `artifact` и проверка всех элементов по полному контракту `as` до первого допуска с атомарной фиксацией состава; обновлены `advance`, `close`, `collect`, `repeat`, `revoke_consumers`, `invalidate`, `accept`, `reconcile`, `answer`, `resume`, `revise` и `decide`.
- `src/core/scheduler.rs`: `candidates` и `waits` пропускают узлы вызовов (`plan.is_call`), исключая запуск группы как программы и занятие слота/ресурсов.
- `src/app.rs`, `src/storage.rs`, `src/app/{control,queue,notifications,view,runs,steps,inspection,activity}.rs`: в `Session` разделены `initial`, `pinned` (исходный закреплённый план для хранилища, `plan`, `propose`, `revise`, `replay`) и `plan` (эффективный план для исполнения, отчётов и представлений); `check_calls` и `preflight` проверяют динамические шаблоны; `steps`/`inspection`/`activity` читают `Step` исторических попыток через `Plan::step`; добавлена `Session::member_counts`; `Database::replay` синхронизирует `pinned` и `initial` после `restore_inputs`, формат хранилища 7 сохранён.

### Этап 3. Представления CLI, watch и симуляция

- `src/cli/plan.rs`: до определения состава шаблон отображается как `<id> × N` с `foreach <from> as <item>`, операцией и настройками, общими входами, условиями, ограничениями и сбором; в `--graph` закрываются узлы без дочерних элементов.
- `src/cli/observation.rs`: в `inspect` выводится состав `foreach` группы (`[...]` или `× N`).
- `src/cli/watch.rs`, `src/cli/watch/{frame,view}.rs`: отслеживание изменений состава и набора узлов (`layout_groups`, `layout_nodes`), отображение `<name> × N` до раскрытия и прогресса `<ready>/<total>` / `Done <ready> of <total>` через `member_counts`.
- `src/simulation/answers.rs`, `src/simulation.rs`, `src/simulation/model_checking.rs`: разбор путей `<group>/<index>` динамических шаблонов в `--answers`, снимок `Memory` от `initial`, проверка `pinned` и `effective_plan` в переборе.

### Этап 4. Пример, справка, документация и переводы

- `examples/competitors/{autopilot.toml,workflows/competitors.toml,bin/competitors}`: запускаемый без сети и моделей пример `search → research × N → combine` с `maxItems = 20` в схеме списка и `maxParallel = 2` в `[execution]`.
- `src/cli/examples.rs`, `src/cli/help.rs`, `locales/{en,ru}/{commands.toml,examples.toml,guide.txt}`, `docs/{guide.md,guide.ru.md,architecture.md}`: обновлены схемы CLI, справка, пример ответов симуляции `competitors`, оба руководства и описание архитектуры; снято прежнее ограничение для `external` и `agent`.

### Этап 5. Тесты

- `tests/simulation.rs`: расширена проверка `foreach` (три представления плана, предпросмотр очереди, каталог, схемы, симуляция с полными и неполными ответами, динамический список через обычный вызов, цепочка файловых групп, настройки агента на шаблоне, неизвестный выход, скаляр, путь к файлу, нетипизированный массив, несовместимый тип элемента, ложный файловый список, самоссылка и цикл через вход вызова, запрет повторяемого подграфа для динамического списка).
- `src/simulation/agents.rs`, `src/simulation/scenarios.rs`, `src/simulation/queue/format.rs`: расширены `parallel-join` (`dynamic_list_join`), `nested-join` (`member_counts`) и `queue-specs` (отклонение динамического `foreach` в Git-очереди).
- `src/simulation/model_checking/{admission,review}.rs`, `docs/invariants.md`: добавлены динамический старт в `model-check-admission` (глубина 6) и динамический ранний отзыв со сменой списка и поздним исходом на тот же индекс в `model-check-review` (глубина 3), обновлён реестр инвариантов.
- `tests/documents.py`, `tests/examples.py`: добавлены `dynamic_list()` (реальный перезапуск CLI с файловой SQLite, добавление и перемещение соседнего задания, одноимённые артефакты цепочки групп, порча файла, единственный запуск поиска) и `competitors()` (сверка фактического запуска и симуляции).

### Исправления

- `src/core/engine.rs`, `src/core/engine/state.rs`: исправлена обработка отозванных динамических попыток (`retired`) при `Stop`/`AttemptTimeout`/`Outcome::Unknown`/`Reconciled`/`Answer`/`Resume` и неиспользованного `Retry::Authorized` без вызова `reopen` на нераскрытую группу; в `State::advance` добавлен `break` после `reviews()` при пропуске проверки; согласованы `invalidate` и `repeat` при попадании динамических членов в `affected`; удалена структура `Expansion` с неиспользуемыми полями `generation` и `source_version` (`groups: Map<Vec<String>>`).
- `src/app/view.rs`, `src/cli/watch.rs`, `src/cli/watch/view.rs`: добавлено отслеживание `layout_nodes` в `Browser::layout` и `Session::member_counts` для отображения прогресса всех видов `foreach` в `watch`.
- `src/simulation/agents.rs`: добавлены регрессионные проверки в `parallel-join` и `nested-join` на пропуск проверки с отзывом динамической группы, сверку `retired`-попытки после `Stop`, снятие неиспользованного `Retry::Authorized` и `member_counts` для статического подграфа.

## Ревью

Независимый подагент `independent-code-reviewer` (свежая сессия без контекста) проверил весь дифф относительно `f23e38beb41cae7ca44e5b0c7546576875a93ef3`, включая новые файлы.

- Блокировка/ошибка `"unexpanded foreach group"` для неразрешённых `retired`-попыток и неиспользованного `Retry::Authorized` (`src/core/engine.rs`): исправлено.
- Паника в `State::advance` при отзыве динамической группы из пропущенной проверки (`src/core/engine.rs`): исправлено.
- Паника в `watch` после исчезновения `retired`-узла без смены `layout_groups` (`src/cli/watch.rs`): исправлено.
- `0/0` и `Done 0 of 0` в `watch` для статического `foreach` по вложенному workflow (`src/cli/watch/view.rs`): исправлено.
- Несогласованный контракт `State::invalidate` и `State::repeat` для раскрытой динамической группы (`src/core/engine.rs`): исправлено.
- Неиспользуемые поля `Expansion::generation` и `Expansion::source_version` (`src/core/engine/state.rs`): исправлено.

Самопроверка всех исправлений подтвердила замкнутость переходов `retired` (`Stop`, `AttemptTimeout`, `Unknown`, `Answer`, `Resume`, `Reconciled`, `Cancel`) и прохождение регрессионных сценариев.

## Готовность

1. Компиляция, схемы и предпросмотр — `tests/simulation.rs` (`foreach`) в составе `cargo test --locked --test simulation` прошёл: сверены `plan`, `--graph`, `--json`, `add --dry-run`, `get workflows` и схемы; проверены неизвестный выход, скаляр, путь к файлу, нетипизированный массив, несовместимый тип элемента, ложный файловый список, цикл через вход вызова, самоссылка `call.report`, динамический список через обычный вызов, статический список, шаблон `× N` и известный ноль `members = []`.
2. Симуляция `parallel-join` — `autopilot simulate --scenario parallel-join --seed 42 --json` (и все seeds `0..11, 42..45` в `tests/simulation.rs`) прошёл: 20 найденных значений с дублями, обратное завершение, отказ и повтор только `read/6` после восстановления, один запуск поиска и одна сводка в правильном порядке; отдельно проверены отказ источника против более строгой схемы последнего элемента, предел 128 КиБ, пропуск группы и источника, пустой массив, `invalidResponse` на агенте-источнике и отсутствие преждевременных стартов.
3. Проверка модели — `autopilot simulate --scenario model-check-admission --seed 42 --json`, `autopilot simulate --scenario model-check-review --seed 42 --json` и `autopilot simulate --scenario parallel-join --seed 42 --json` прошли с кодом 0: в `model-check-admission` достигнуты оба допуска и отмена до допуска в пределах 6 записей без частичного и повторного состава; в `model-check-review` достигнуты оба порядка `D-` и допуска в пределах 3 записей, отдельной трассой смена списка с доставкой старого исхода на индекс 0 отклонена при сохранении истории попытки; `docs/invariants.md` обновлён.
4. Интеграция SQLite и файлов — `tests/documents.py` (`dynamic_list`) и `tests/pinned.py` прошли в составе `./tools/check`: после реальных перезапусков CLI с файловой SQLite и добавления/перемещения соседнего задания `J2` подтверждены состав, одноимённые `result.bin` цепочки групп, версии и байты в `inspect`, единственный запуск поиска, отказ при порче артефакта и продолжение после восстановления; `tests/pinned.py` подтвердил доступ к прежним сборкам (`0.0.1-nightly.1` и `1.6.0`).
5. Пример из справки, симуляция и границы — `tests/examples.py` (`competitors`, `documents`, `checks`), `tests/simulation.rs` и `queue-specs` прошли в составе `./tools/check`: пути, счётчики и результат фактического запуска `examples/competitors` совпали с `simulate --answers` из `get simulate`, пропуск ответа останавливается на `search` и `research/1`; `checks` и `summary` сохранены; динамический `foreach` в Git-очереди отклоняется до исполнения; поиск по `src/`, `tests/`, `docs/`, `locales/`, `examples/`, `scenarios/`, `spec/draft/`, `spec/actual/` не выявил остатков прежнего запрета для `external` и `agent`.

## Общая проверка проекта

`./tools/check` (с временным `CARGO_TARGET_DIR` вне дерева, удалённым после проверки) завершился с кодом 0: `cargo fmt --all -- --check`, `cargo check --locked --all-targets`, `cargo clippy --locked --all-targets -- -D warnings`, `Architecture OK (113 modules)`, `Locales OK (1010 phrases)`, `Site OK (2 languages)`, `Integration OK` (включая `Document lifecycle OK`, `Examples OK`, `Pinned runs OK 0.0.1-nightly.1 1.6.0`) и `Simulation OK (63 scenarios, seeds 0..11, 42..45)`.

## Внешняя сдача

Кандидат готов для фиксации и приёмки Autopilot. Критериев для отдельного решения владельца нет (`ownerCriteria = []`). Спека перенесена в `spec/archive/059-sst9t-dynamic-foreach.md` без изменения имени, байтов и режима `100644`. Индекс и HEAD (`f23e38beb41cae7ca44e5b0c7546576875a93ef3`) оставлены в исходном состоянии.
