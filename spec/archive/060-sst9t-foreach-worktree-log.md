+++
format = 1
state = "completed"
+++

# 060-sst9t. Одно временное дерево для анализа проекта в динамическом foreach: лог

2026-12-25

Зависимости подтверждены в базовом коммите `b9e39b5ffad8fb3641df8b778923b2e96ba8ed42`:
- `059-sst9t`: `spec/archive/059-sst9t-dynamic-foreach.md` и `spec/archive/059-sst9t-dynamic-foreach-log.md`, `state = "completed"`.
- `052`: `spec/archive/052-worktree-release.md` и `spec/archive/052-worktree-release-log.md`, `state = "completed"`.

Внешняя сдача, `ownerCriteria = []`, индекс и `HEAD` не изменяются.

## Что сделано

### Этап 1. Контракт, модель, очередь и правила разработки

- `src/contract.rs`: добавлены фазы `Phase::{GroupCheckout, PrepareGroup, GroupExecute, GroupRelease}`, опциональное поле `Work::generation` (для отвязанного освобождения после `remove --abandon`) и предикаты `Phase::producer`, `Work::{group_member, group_checkout, group_release}`.
- `src/core/model.rs`: добавлены `group_prepare_node`, `group_release_node`, `split_group_prepare`, `split_group_release`, `group_prepare_step`, `group_release_step`, `group_prepare_definition`, `group_release_definition`, `Action::is_group_release`; `Plan::step` поддерживает исторические пути `/@prepare/<v>` и `/@release/<v>`.
- `src/core/queue.rs`: удалён прежний общий запрет динамического `foreach` в Git-очереди.
- `src/development.rs`: в `configure` добавлена проверка допустимых позиций динамического `foreach` в Git (разрешено для обычных заданий без поставки и перед единственным `git.snapshot` задания с поставкой; запрещено в аудитах вех и вне `before[snapshot]` в поставке); в `routes` для шаблона задаётся маршрут `[GroupCheckout, (PrepareGroup), GroupExecute, GroupRelease]`, `service_retry` (`PrepareGroup`) и `timed_phases` (`GroupExecute`); в `initial`, `transition` и `assignment` поддержаны подготовка временного дерева из закреплённой базы задания (`{job}/@base`), общий слот `group-<group>-<version>`, `GroupExecute` и `GroupRelease` с проверкой принятых артефактов группы (в `@cleanup/{job}` пропущены `group_member`).

### Этап 2. Движок и приложение

- `src/core/engine/state.rs`, `src/core/engine.rs`: добавлены `TreeStage` и `GroupTree` (`State::group_trees`) для владения временным деревом версии группы; в `effective_plan` и `select` для непустой группы в Git создаются узлы `@prepare/<v>`, участники с зависимостью от `@prepare/<v>` и `@release/<v>` (пустая, пропущенная и сбойная по входам группа дерево не открывает); поддержаны сохранение дерева при паузе/остановке/вопросе/сбое участника или подготовки, освобождение при обычном завершении, отзыве версии (`repeat`), отмене (`cancel` и `abandon_releases` после остановки всех процессов с допуском только `GroupRelease` в `Mode::Abandon`) и снятии задания (`revise` / `remove --abandon` с сохранением отвязанного `@release/<v>` и его `Work` до освобождения или препятствия); запрещено открытие второго дерева до освобождения предыдущего.
- `src/app.rs`: в `dispatch_one`, `drive` и `Poll::Prepared` допуск в `Mode::Abandon` разрешён только для `GroupRelease` через `State::can_admit` / `can_admit_attempt`.
- `src/app/protocol.rs`: включён отдельный пустой `artifactDir` на каждый старт `GroupExecute` с файловым выходом, обновлено описание `Request::artifact_dir` в схеме.
- `src/app/runs.rs`: в `PreparedTools::for_action` для `PrepareGroup` проверяется относительный исполняемый файл операции группы.
- `src/app/steps.rs`, `src/app/inspection.rs`, `src/app/view.rs`: `Plan::service` различает `Prepare group` и `Release group`; `same_generation`, `current_attempts`, `question`, `step`, `rejected` и `inspect_attempt` согласованы для отвязанного `@release/<v>` снятого задания; `attention` и `advise` показывают ожидающую или заблокированную уборку группы (в том числе в `Mode::Abandon` и при пустой очереди).

### Этап 3. Адаптер Git и уборка

- `src/git.rs`: `Git::attempt` использует `work.generation` как запасной источник поколения после `remove --abandon`; `Workspace::path`, `recover`, `Attempt::{create, perform, recover}` поддержали `GroupCheckout` (с `recover_checkout`) и `GroupRelease` (`release_group`); `release_group` проверяет сохранённые артефакты, префикс `group-`, маркер `.owned` (и безопасно снимает пустой зарезервированный каталог прерванного `GroupCheckout` с совпадающим `.reserved` и без регистрации), регистрацию, блокировки, `HEAD`, индекс и субмодули, пишет атомарный маркер `.releasing` для безопасного возобновления прерванного удаления, удаляет неотслеживаемые и игнорируемые файлы без следования по симлинкам, восстанавливает отслеживаемые файлы и вызывает `git worktree remove` без `--force`, а при сомнительном состоянии сохраняет дерево и возвращает `Fact::Obstacle` с причиной и путём; `Attempt::cleanup` сохраняет прежнюю защиту дерева автора, пропускает маркеры `group-*.{reserved,releasing}` и убирает пустой зарезервированный каталог `group-*`.
- `src/git/cleanup.rs`: `markers` проверяет слоты `group-*` и маркеры `group-*.{reserved,releasing}` без ослабления проверок `clean`.

### Этап 4. План, справка, переводы, документация и пример

- `src/cli/plan.rs`: для динамической группы в Git выводятся разделение областей, известная база или правило закреплённой базы, временность файлов и удаление незаявленных правок (с видимостью соседям до удаления), `artifactDir`, условная однократная подготовка и самостоятельность подготовки дерева автора, `verify` и `candidate`.
- `examples/analyze/{.gitignore,autopilot.toml,workflows/{analyze,reports}.toml,bin/{analyze,prepare,verify},modules/{auth,billing,search}.txt}`: запускаемый без моделей Git-пример для поставки `discover → analyze × N → write → ship` и экспорта `reports` без коммита.
- `src/cli/examples.rs`, `src/cli/help.rs`, `locales/{en,ru}/{commands.toml,examples.toml,guide.txt,messages.toml}`, `docs/{architecture.md,guide.md,guide.ru.md}`: обновлены пример, справка, переводы, протокол `artifactDir`, граница доверия и отличие от самостоятельных заданий очереди.

### Этап 5. Тесты

- `src/simulation/queue.rs`, `src/simulation/queue/{delivery,format}.rs`, `tests/simulation.rs`: расширены `queue-delivery` (0/1/20 позиций -> 0/1/1 подготовок, отключённая подготовка, пропуск, отказ `PrepareGroup` и повтор без повторного `GroupCheckout`, повтор одного `external`- и `agent`-участника, порядок сборки до снимка, не-поставочное задание), `queue-invalid-graphs` (аудит вехи, позиции после/параллельно `snapshot`, `reuse` в Git, параллельные авторы, обязательный автор спеки) и `queue-specs`; добавлены пример `analyze` и `INV-030` в `tests/simulation.rs`.
- `src/simulation/model_checking/delivery.rs`, `docs/invariants.md`: добавлена проверка `INV-030` в `model-check-delivery` (подготовленная группа, допущенный участник `0` и резерв соседа `1`, глубина 5, перестановки допуска соседа, окончания, остановки, отмены, сверки резерва и выпуска дерева; достигнуты обычное завершение и отмена при занятом дереве в обоих порядках, исключены раннее удаление, неполный массив и допуск после отзыва).
- `tests/delivery/mod.rs`, `tests/integration.rs`, `tests/examples.py`: добавлены `foreach_worktree` (настоящий Git, два параллельных участника на базе без утечки правок владельца, разные `report.md` в отдельных `artifactDir`, грязные правки отслеживаемого и нового файлов + ложный `report.md` в корне, отказ и повтор одного участника, проверка чистоты коммита, исходного `HEAD` владельца и отсутствия регистраций), `foreach_release` (обрыв до и после `git worktree remove` + повторное открытие, экспорт без коммита, отказ от удаления при утрате владения + сохранённая защита дерева автора, остановка/сверка/`remove --abandon` с чистой уборкой и с препятствием в CLI) и `analyze()` в `tests/examples.py`.

### Исправления

- `src/core/engine.rs`, `src/core/engine/state.rs`: в `repeat()` вызов `detach_tree()` перенесён до удаления `prep_id` из `self.nodes`, а в `issue()` заменена индексация `self.nodes[id]` на безопасный поиск `self.nodes.get(id)`; в `note_tree_checkout()`, `reconcile()` и `cancel()` устранены утечка дерева и тупик при `Outcome::Unknown` на `GroupCheckout`; в `Mode::Abandon` при `Fact::Obstacle` или ошибке `GroupRelease` сохраняются статус `Blocked`/`Failed` и незакрытое состояние запуска, а повторный `ap cancel --run ID` повторяет уборку; дублирование построения узлов группы в `effective_plan()` и `select()` вынесено в общие функции от скомпилированного шаблона (`group_prepare_spec`, `insert_group_prepare`, `insert_group_member`, `insert_group_release`), удалено неиспользуемое поле `GroupTree::version`.
- `src/git.rs`: в `Attempt::cleanup()` и `Attempt::release_group()` добавлена безопасная очистка пустого зарезервированного каталога `group-*` от прерванного `GroupCheckout` с совпадающим `.reserved` и без регистрации.
- `src/app/steps.rs`, `src/app/view.rs`, `src/app/inspection.rs`: введён общий предикат `same_generation` для `current_attempts`, `question`, `step`, `track_questions`, `issuance`, `rejected` и `inspect_attempt`; в `view::attention()` и `view::advise()` препятствия `GroupRelease` в `Mode::Abandon` показываются явно с `nextRead` на `inspect`, при пустой очереди без ожидающей уборки сохранена прежняя подсказка `add`/`cancel`.
- `src/simulation/queue.rs`, `src/simulation/queue/delivery.rs`, `tests/delivery/mod.rs`: добавлены регрессионные проверки отзыва активной группы через `repeat()`, цепочки `Stop → Unknown GroupCheckout → Cancel`, а также сохранения препятствия `GroupRelease` при `ap cancel` до устранения причины и последующего закрытия повторным `ap cancel`.

## Ревью

Независимый подагент `independent-code-reviewer` (свежая сессия без контекста) проверил весь дифф относительно `b9e39b5ffad8fb3641df8b778923b2e96ba8ed42`, включая все новые файлы `examples/analyze/`.

- Паника движка при отзыве (`repeat`) динамической группы в Git после завершения `@prepare/<v>` (`src/core/engine.rs`): исправлено, добавлена регрессионная проверка в `queue-delivery`.
- Потеря владения деревом или тупик при `Outcome::Unknown` на `GroupCheckout` (`src/core/engine.rs`): исправлено, добавлена регрессионная проверка `Stop → Unknown GroupCheckout → Cancel` в `queue-delivery`.
- Молчаливое скрытие препятствия/ошибки `GroupRelease` при `ap cancel` (`src/core/engine.rs`, `src/app/view.rs`): исправлено, добавлена реальная проверка `ap cancel` с препятствием и повторным `ap cancel` в `tests/delivery/mod.rs` (`foreach_release`).
- Ошибка `@cleanup/{job}` на пустом зарезервированном каталоге `group-*` от прерванного `GroupCheckout` (`src/git.rs`): исправлено.
- Неполное согласование `generation` для отвязанного `@release/<v>` после `remove --abandon` (`src/app/{steps,view,inspection}.rs`): исправлено через общий предикат `same_generation`.
- Дублирование правил `development::routes` в `effective_plan()` и `select()` и неиспользуемое поле `GroupTree::version` (`src/core/engine.rs`, `src/core/engine/state.rs`): исправлено.

Самопроверка всех исправлений подтвердила прохождение регрессионных сценариев, `queue-control` и полной общей проверки проекта.

## Готовность

1. Симуляция `queue-delivery`, `queue-invalid-graphs`, `queue-specs` — `autopilot simulate --scenario queue-delivery --seed 42 --json`, `autopilot simulate --scenario queue-invalid-graphs --seed 42 --json`, `autopilot simulate --scenario queue-specs --seed 42 --json` (и все seeds `0..11, 42..45` в `cargo test --locked --test simulation`) прошли с кодом 0: на 0, 1 и 20 позициях при включённом `git.prepare` доказано 0, 1 и 1 подготовок группы соответственно; проверены отключённая подготовка, пропуск, отказ `PrepareGroup` и повтор без повторного `GroupCheckout`, повтор одного `external`- и `agent`-участника, отзыв активной группы через `repeat()`, `Stop → Unknown GroupCheckout → Cancel`, порядок сборки до снимка, запрещённые позиции (аудит вехи, после/параллельно `snapshot`, `reuse` в Git), отказ двум обычным параллельным авторам и проверка обязательного автора спеки.
2. Проверка модели `model-check-delivery` — `autopilot simulate --scenario model-check-delivery --seed 42 --json` прошёл с кодом 0: добавлен `INV-030` (глубина 5 от подготовленной группы с допущенным `analyze/0` и резервом `analyze/1`, перестановки допуска соседа, окончания, остановки, отмены, сверки резерва и `GroupRelease`); достигнуты оба порядка обычного завершения с полным массивом `["r0", "r1"]` и оба порядка отмены при занятом дереве с закрытием только после `GroupRelease`; исключены раннее удаление, выдача неполного массива и допуск после отзыва; границы зафиксированы в `docs/invariants.md`.
3. Интеграция `tests/delivery/mod.rs` (`foreach_worktree`) — `cargo test --locked --offline --test integration -- release` и полный `./tools/check` прошли: в настоящем Git два одновременно работающих исполнителя читали файл закреплённой базы без утечки правок владельца, писали разные `report.md` в собственные `artifactDir`, оставляли грязные правки отслеживаемого и нового файлов и ложный `report.md` в корне; после сбоя и разрешённого повтора `beta` подтверждены одно общее дерево группы с одной подготовкой, три отдельных `artifactDir`, точные байты отчётов и отсутствие лишних правок в проверенном коммите, исходный `HEAD` и рабочие правки владельца, отсутствие лишних регистраций в `git worktree list`.
4. Освобождение, обрыв, `remove --abandon`, пример, справка, схемы и поиск остатков — `tests/delivery/mod.rs` (`foreach_release`), `tests/examples.py` (`analyze`), `tests/simulation.rs` и `./tools/check` прошли: воспроизведены обрывы `SIGKILL` до и после `git worktree remove` с повторным открытием и завершением, подтверждена сохранность экспортированных материалов без коммита, отказ от удаления при утрате владения с сохранением защиты дерева автора при неожиданных правках, `remove --abandon` после остановки и сверки с чистой уборкой и с препятствием в `status`/`inspect`/`cancel`; сопоставлены пример `examples/analyze`, `ap plan`/`--graph`/`--json`, справка и схемы `get plan`/`get run`; поиск `rg` по `src/`, `tests/`, `docs/`, `locales/`, `examples/`, `scenarios/`, `spec/actual/`, `spec/draft/` не выявил остатков прежнего общего запрета динамического `foreach` в Git или устаревшей формулировки `artifactDir` в Git.

## Общая проверка проекта

`./tools/check` (с временным `CARGO_TARGET_DIR` вне дерева, удалённым после проверки) завершился с кодом 0: `cargo fmt --all -- --check`, `cargo check --locked --all-targets`, `cargo clippy --locked --all-targets -- -D warnings`, `Architecture OK (113 modules)`, `Locales OK (1018 phrases)`, `Site OK (2 languages)`, `Integration OK` (включая `foreach_worktree`, `foreach_release`, `Examples OK`, `Pinned runs OK 0.0.1-nightly.1 1.6.0`) и `Simulation OK (63 scenarios, seeds 0..11, 42..45)`.

## Внешняя сдача

Кандидат готов для фиксации и приёмки Autopilot. Критериев для отдельного решения владельца нет (`ownerCriteria = []`). Спека перенесена в `spec/archive/060-sst9t-foreach-worktree.md` без изменения имени, байтов и режима `100644`. Соседние документы, индекс и `HEAD` (`b9e39b5ffad8fb3641df8b778923b2e96ba8ed42`) оставлены в исходном состоянии.
