+++
format = 1
state = "completed"
+++

# 042. Собрать и исправить граф по встроенной справке CLI — лог

2026-12-23

## Что сделано

Зависимость 040 подтверждена архивной парой с completed и реализацией Rejections и NonEmpty в компиляторе и движке. Назначенных владельцу критериев нет.

Базовый замер на 8e64729 после `cargo build --locked --offline` в корне. Из `examples/article` по одному запросу, UTF-8 stdout с переводом строки.

- `../../target/debug/autopilot get operations project.review@1 --json` — 5086 байт.
- `../../target/debug/autopilot plan --workflow report --json` — 4012 байт.

### Этап 1. Справка и карточка графа

- В `src/cli/guide.txt` разделены просмотр без проекта, каталог с диска, прямой план, симуляция и предпросмотр Git. В `src/cli/help.rs` функция `workflows` выводит пары локальных ID и операций, сохраняя обратную связь uses.
- В `tests/simulation.rs` расширены `guide` и `review_plans`. После `cargo build --locked --offline` в examples/article сверены `get workflows report` и `get workflows submission --json`. У report семь пар, у submission один автор и ссылка из project.submission@1.

### Этап 2. Компактный вывод

- В `src/cli/help.rs` сокращены checks, continuation и response. Подробности и схемы протокола собраны в `get run --json`.
- В `src/app/schema.rs` функция `compact_plans` обрабатывает только parent и when шагов публичного плана, включая события ревизии. Её используют обычный ответ и поток в `src/cli.rs`, а также проверка ответа в `src/simulation.rs`. В `src/core/model.rs` уточнены типы полей схемы. Сериализация для SQLite и подтверждения очереди не менялась.
- В `tests/simulation.rs` проверяются пользовательские null, ноль, false, коллекции, вложенный parent и условие. После сборки сверены plan и simulate для report с исходным планом за вычетом пустых parent и when, а также J1/article/write в предпросмотре report-recheck.

### Этап 3. Диагностика ссылок

- В `src/core/compiler.rs` функции `Catalog::compile` и `check` передают тип ошибки и контекст из проверки операции, входа, выхода, after, rejections и when.from. Варианты берутся из локальных имён и контрактов, включая экспорты. При неверной форме ссылки, типе или цикле сохраняется обычная ошибка.
- В `src/core/mod.rs`, `src/app.rs`, `src/app/error.rs`, `src/main.rs`, `src/project.rs`, `src/app/control.rs` и потребителях Simulation проведён тип ProjectError. В `src/cli.rs` Failure сохраняет отдельный diagnostic. В `tests/simulation.rs` расширены проверки примеров и компиляции.
- В изолированной копии двух TOML research для `plan --workflow research --input text=Notes --json` до правки подтверждён только message при коде 2. После сборки есть все шесть полей и один вариант words.count.

### Этап 4. Общий ответ и схемы

- В `src/app/schema.rs` описан diagnostic с ограничением на код invalid_project, опубликованы схемы get и simulate. В `src/cli/help.rs` и `guide.txt` исправление опирается на сведения из ошибки и доступные без компиляции источники.
- В `tests/simulation.rs` путь research проверяет один отказ через несколько команд, потоки, историю, исправление по JSON и сверку со схемами. В изолированном каталоге plan, simulate, get workflows, add --dry-run и run вернули одинаковый error, код 2 и ни одного runId. История осталась пустой.

### Этап 5. Терминальный план и руководство

- В `src/cli/plan.rs` функция `render` использует ближайшие зависимости для заголовков в обоих видах. Ветви помечены ∥, объединение показывает предшественников, согласование отмечено ромбом. Вложенные шаги сохраняют пути. При условии виден результат пропуска.
- В `docs/guide.md` и `src/cli/examples.rs` добавлен маршрут от двух TOML к проверке и симуляции research. В `tests/simulation.rs` сопоставлены виды checks, report-recheck и очереди Git, в том числе повтор verify и разметка с управляющим символом.

### Исправления

- В `src/cli/guide.txt` для команд available и add --all в проекте developer указан источник prompts. В изолированном Git-проекте без выбора источника обе команды вернули invalid_request, с `--source prompts` прошли просмотр и предпросмотр.
- В `src/core/compiler.rs` для неверно оформленного input сохранено текстовое сообщение, управляющие символы экранированы. Проба с LF и ESC до исправления разбивала ошибку на две строки, после исправления выводит одну. В `tests/simulation.rs` проверены текст и исходное received для ошибки uses.
- При осмотре очереди Git знак параллельности без имени оказывался на соседних последовательных шагах разных уровней. В `src/cli/plan.rs` сохранены явные имена независимых ветвей рядом с первым шагом группы.
- Первый `./tools/check` прошёл Integration и воспроизвёл несовпадение схемы шага в inspect на queue-direct-delivery, seed 42. В `src/app/schema.rs` одна функция compact_step опускает отсутствующие parent и when и в плане, и в data.nodes.ID.planned ответа inspect. Существующие проверки схемы в `simulate --scenario queue-direct-delivery --seed 42 --json` и `simulate --scenario parallel-review --seed 42 --json` после исправления завершились с кодом 0.

## Отступления и находки

- В исходной версии при синтаксической ошибке autopilot.toml команда plan без аргументов не может определить область очереди. Это выбор области в `src/app/control.rs` и `src/project.rs`. Просмотр по ID через `inspect J1 --run ID` доступен. Испорченный workflow на диске не мешает чтению закреплённого плана. Правила выбора очереди сохранены.

## Ревью

- Независимое ревью отдельного агента Codex по реализации 042 и границам ядра, сериализации, хранения и подтверждения очереди завершено без замечаний. Проверены одинаковые ошибки шести команд, пустая история и планы в событиях и симуляции.
- Самопроверка выявила пропущенный источник в командах developer, управляющие символы в ошибке неверного input и неоднозначную метку ветви. Исправлено в этапе «Исправления».

## Готовность

1. Составление и исправление графа. Копия собранного бинарника в отдельном каталоге bin, пустой HOME, в PATH только этот bin. В пустом проекте из `get examples research --json` сохранены два TOML по ключам data.files. В `get workflows --json` найден research, в `get workflows research --json` по nodes.words найден words@1, в `get operations words@1 --json` подтверждён целочисленный count. Введена опечатка words.coutn. Команда `plan --workflow research --input text=Notes --json` вернула код 2 и объект diagnostic из руководства. По file, node и field найдено значение received, выбран available[0]. Исправленный файл побайтно совпал с исходным. Повтор plan дал код 0. У `simulate --workflow research --input text=Notes --json` код 3, waitingFor.action.nodeId равен lines и план совпадает. Два чтения history до и после вернули пустые списки. Маршрут занял 9 запросов с двумя чтениями истории, от ошибки до верного плана — 2 запроса без разбора message.
2. Три вида. Проверены `plan`, `plan --graph` и `plan --json` для `--workflow checks` и `--workflow report-recheck` в каталогах примеров, а также без --workflow в изолированной очереди Git примера developer после `add --workflow developer --input prompt=Manual` и `add --source tasks 010`. Осмотрен вывод PTY, после нормализации переводов строк он совпадает с трубой при NO_COLOR=1. Все пути из JSON видны в тексте и Markdown. У checks виден порядок format → test. У статьи видны обе ветви, article/write, один возврат, повтор вердиктов, пропуск сверки и согласование до экспорта. В Git видны J2/verify → J2/candidate, повтор проверки коммита, согласование критериев, приёмка в журнал и область результата. В очереди ноль попыток.
3. Цена чтения. Повтор базовых команд в той же папке examples/article с теми же входами. Подсчёт `wc -c` по stdout без преобразования. На каждую команду один запрос до и один после.

| Команда из examples/article | До, байт UTF-8 | После, байт UTF-8 |
| --- | ---: | ---: |
| `../../target/debug/autopilot get operations project.review@1 --json` | 5086 | 2345 |
| `../../target/debug/autopilot plan --workflow report --json` | 4012 | 3818 |

В карточке сопоставлены все поля. Отличаются только checks, continuation, response и usage. Схемы портов, executor, permissions, описание и пример совпадают. В плане после исключения 15 отсутствующих parent и when полное равенство JSON, включая настройки, определения и привязки.

## Общая проверка проекта

Итоговый `./tools/check` завершился с кодом 0. Форматирование, проверка типов и Clippy прошли. Architecture OK (101 модуль). Integration OK (дочерние процессы, восстановление SQLite, Git worktrees). Simulation OK (63 сценария, seed 0–11 и 42–45). В том числе прошли guide, schemas, examples, compilation, review_plans и queue_scope. Отдельный повтор Simulation — `cargo test --locked --offline --test simulation`. Предупреждение о LF → CRLF относится к временному проекту с принудительным eol=crlf в tests/specs.py.

Все три критерия подтверждены. В ownerCriteria нет проверок владельца. Обычная сдача завершена 2026-12-23.
