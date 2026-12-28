+++
format = 1
state = "completed"
+++

# 071-xr0ha. Агенты проекта в одном месте. Лог

2026-12-28

## Что сделано

### Этап 1. Описание и компиляция

- В `src/contract.rs` и `src/core/source.rs` разделены полные `AgentSettings` и уточнения `ModelSettings`. Общая проверка модели и усилия сохранена. В `Project` добавлены именованные агенты.
- `Project::check_agents` и `agent_operation` в `src/core/compiler.rs` проверяют ссылки в своей области и объединяют настройки. `src/main.rs` передаёт проверку провайдера компилятору, включая неиспользуемых агентов пакета. `src/app/runs.rs` проверяет полноту сочетания в выбранном плане. `src/core/model.rs`, `src/development.rs` и `src/process/provider.rs` сохраняют имя в определении и назначении, исполнитель выбирает адаптер.
- Проба `cargo build --locked --offline` и `target/debug/autopilot plan --workflow graph --json` в изоляции подтвердила приоритеты, запрет agent у узла и отказ для зарезервированного аргумента у неиспользуемого агента.

### Этап 2. Ошибки

- `src/core/source.rs` распознаёт удалённые поля до десериализации. Подсказка предлагает готовую ссылку, повторно использует совпадающее объявление либо выбирает свободное имя. Для кандидата указана общая операция слияния. Для старого пакета указано, что необходима обновлённая версия.
- Проверены отказы `get operations --json` на исходном проекте и примерах implement и agents. Ошибка указывает файл и поле, предлагает TOML для объявления и ссылки.

### Этап 3. Отображение

- В `src/project.rs`, `src/main.rs` и `src/cli/help.rs` добавлены список и карточка `get agents`. Проверены текст и JSON без агентов, с двумя агентами одного исполнителя, при неразобранном workflow и отсутствующем пакете.
- `src/app/{schema,steps,view,control,events}.rs` и представления в `src/cli/` передают имя вместе с исполнителем. `src/process/output.rs` выбирает формат вывода по исполнителю. В тексте плана, событий, попыток и TUI одинаковые имена выводятся один раз. Условия предупреждения о правах сохранены.

### Этап 4. Перевод и регрессии

- Переведены `autopilot.toml` проекта и семи примеров. Автор и слияние ссылаются на общий раздел `[agents.agy]`. В `docs/guide*.md`, `docs/development.md`, `docs/architecture.md`, `docs/workbench.js`, `src/cli.rs`, `src/cli/help.rs` и `locales/` обновлены описания, данные и примеры. Обе версии руководства используют одни и те же блоки TOML.
- В `src/simulation/` и `tests/` переведены фикстуры. Уточнения шага не могут менять права, поэтому для разных аргументов в одной задаче используются разные операции. `queue-candidate` сверяет имя, настройки и аргументы при выдаче и продолжении, а также отсутствие настроек в остальных фазах.
- `tests/simulation.rs` проверяет приоритеты, независимость операций, вложенный вызов и foreach, авторов, диагностику и применимость предложенного TOML, изолированное чтение списка и карточки. `tests/packages.py` проверяет на локальном Git изоляцию имён при публикации пакета и отказ от обновления при старой записи. Симуляция без sync не обнаружила бы подмену объявлений при публикации.

### Исправления

- В `src/core/source.rs` уточнено поле `agent` для ссылки неверного типа. Иначе Serde сообщал только имя операции. В `tests/simulation.rs` закреплён отказ.
- Предпроверка обнаружила прямую зависимость CLI от Intent и цикл между отображением плана и событий. В `src/app/events.rs` представление передаёт операцию, `src/cli/observation.rs` форматирует имя для остальных представлений.
- Для preflight в `tests/delivery/mod.rs` используется готовый claude из development. Изолированный `run --workflow tools --json` вернул ожидаемый missing_tool вместо ошибки duplicate key.
- В `src/project.rs` и `src/core/compiler.rs` чтение агентов исключает таблицу packages до разбора её полей. `get agents --json` успешно при неверном rev, `get operations --json` указывает packages.bad.rev. В `src/core/source.rs` подсказка старого args зависит от зарегистрированной роли. Для обычной операции и кандидата с одним именем проверены разные отказы. Обе пробы добавлены в `tests/simulation.rs`.

## Отступления и находки

- В песочнице `./tools/check` дошёл до Integration. Работа с терминалом получила Operation not permitted, локальный сервер имитатора не запустился. Повтор вне песочницы начат до выхода оставшихся тестов первого прогона. В первом прогоне pinned.py дополнительно не нашёл ap-fixture при пересборке этого файла вторым прогоном. Для зачёта используется результат полного прогона вне песочницы.

## Готовность

1. Настройки шага. Проверены `agent_settings`, `opencode_settings`, `queue_guide` и `queue_scope` из `tests/simulation.rs` с изолированным PATH. `target/debug/autopilot simulate --scenario queue-candidate --seed 42 --json` завершился с кодом 0. У автора свои аргументы, у всех выдач Resolve общий список агента resolver и уточнения кандидата, у остальных фаз настроек агента нет.
2. Ошибочные объявления. В `invalid_agent_settings`, `agent_migration` и `project_agents` подтверждены отказ до запуска, подсказки и успешное применение замены для двух операций и встроенного автора, в том числе при занятом имени. Неиспользуемый агент без установленной программы не препятствует запуску команды.
3. Пакеты. `test_package_agents` в `tests/packages.py` прошёл. При двух агентах reviewer получены reviewer с --project и team.reviewer с --package. Ошибочные обновления отклонены, сохранён прежний план.
4. Сопоставлены 15 планов и 33 шага с агентом. Выполнены `cargo build --locked --offline` для исходной 9300b51 и рабочего дерева, затем во временных Git-репозиториях с отдельным HOME без AUTOPILOT_ROLE сравнивались пути шагов, операции, executor, model, effort и args. Для кандидатов операция взята из queue.settings.resolve. Все значения совпали. В примерах модель, усилие и аргументы не заданы.
   - `ap plan --workflow ИМЯ --json` для agents/agents с brief=inbox/workshop.txt дал author, review (Claude). Для article/article получены facts, review, write. В article/report и report-recheck проверены left, right, article/write, facts, review и дополнительно recheck во втором графе. В article/submission с left=A и right=B проверен write. У review используется Claude, у остальных Codex. В development/report с topic=plan проверен report (Codex). Входы передавались через --input.
   - `ap add --workflow ИМЯ … --dry-run --json`, поле data.plan, префикс шагов J1/. В conflict/conflict с --input request=channel проверен ship/candidate (Claude). В developer/reviewed и develop с --input prompt=change, а также implement с --source tasks 010 проверен impl (Codex).
   - В development/implement-heavy с 009a проверены impl, architecture, performance, candidate, audit. В development/implement с 009a проверены impl, candidate. У performance используется Claude, у остальных Codex. В implement/implement с копией спеки 010 из page проверен impl, в page/page с 010 проверен author (оба Codex).
   - В проекте `ap add --workflow implement 071-xr0ha --dry-run --json` с копией исходной спеки дал J1/impl и J1/commit/candidate. У обоих agy, gemini-4-neon, xhigh и `["--dangerously-skip-permissions"]`.
5. Справка и перевод. Для `get agents` проверены список и карточка в обоих форматах с корректным проектом, ошибкой в workflow, отсутствующим пакетом и неверным rev. Пустой список успешен. На локальном симуляторе Claude в копии agents проверены `events --json`, `events --timeline` и `inspect J1/author` с именем artist. JSON сохраняет artist и claude, текст показывает artist (claude). `schemas` проверяет TOML обоих руководств и планы примеров. Поиск по рабочим материалам не выявил использования прежних полей вне миграции и проверок отказа.

## Ревью

- Независимое ревью подагентом review по чек-листу кода. В `tests/delivery/mod.rs` preflight повторно объявлял агента claude из примера development, поэтому разбор TOML прерывал проверку отсутствующей программы. Исправлено.
- Неверный `rev` пакета в корневом файле блокировал чтение списка агентов. Исправлено.
- В диагностике старого `args` обычная операция с именем git.candidate@1 без Git получала подсказку для слияния. Исправлено.

## Общая проверка проекта

`./tools/check` вне песочницы, офлайн, код 0. Прошли rustfmt, cargo check, Clippy с запретом предупреждений, проверка архитектуры (119 модулей), переводов (1167 фраз) и сайта (2 языка). Integration прошёл с дочерними процессами, восстановлением SQLite и Git worktree. Simulation прошёл 63 сценария с seed 0..11 и 42..45.

Все пять критериев подтверждены. В `ownerCriteria` нет назначенных владельцу проверок. Пара закрыта в обычном порядке.
