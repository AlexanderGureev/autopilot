# Autopilot

Локальный CLI для проверки и выполнения графов TOML. Один запуск выполняет одно задание в текущей папке. Очереди и восстановления после выхода нет.

## Установка и первый запуск

Нужны Unix (macOS или Linux), Rust stable и Cargo. Для полной проверки нужны также rustfmt, Clippy и /usr/bin/perl с JSON::PP. Для работы установленного бинарника нужен только сам бинарник и программы выбранного проекта.

```sh
cargo fetch --locked
cargo build --release --locked --offline
cargo install --path . --locked --offline
autopilot --help
autopilot get
```

Скопируйте [пример checks](examples/checks) в пустую папку или перейдите в него из корня репозитория. В примере используются две команды /bin/echo.

```sh
cd examples/checks
autopilot get workflows
autopilot get workflows checks
autopilot get operations project.format@1
autopilot plan --workflow checks
autopilot plan --workflow checks --graph
autopilot plan --workflow checks --json
autopilot simulate --workflow checks
```

Последняя команда завершается с кодом 3. Она показывает, что для продолжения нужен результат format. При поручении на исполнение проверьте команды в плане и запустите граф.

```sh
autopilot run --workflow checks --json
```

Ожидайте код 0, `data.state.result.status = "succeeded"` и две выдачи в `data.history`. Команда test получает управление после успеха format. Если указать в argv отсутствующий инструмент, план по-прежнему доступен, а запуск завершится с ошибкой `missing_tool` до первого действия.

## Составление графа

В корне проекта находится [autopilot.toml](examples/checks/autopilot.toml), в [workflows/checks.toml](examples/checks/workflows/checks.toml) — граф. Версия документа 1. Задавайте идентификаторы строками, например `"001"`. Для имён портов, узлов и workflow подходят буквы, цифры, дефис и подчёркивание. Имя узла `input` зарезервировано.

- `uses = "project.format@1"` выбирает одно объявление в таблице operations. Вид command принимает фиксированный массив argv. Код 0 означает успех.
- В корне workflow `inputs = ["topic"]` задаёт имена. Прямой вызов принимает до одного строкового входа через `--input`. У external поле `inputs.topic = { type = "string" }` задаёт JSON Schema порта. Все объявленные машинные порты обязательны. Если у входа графа несколько разных схем получателей, в каталоге видны их общий тип и список schemas. Значение должно пройти каждую исходную схему. Для значений с начальным дефисом используйте запись `--input=-строка`.
- В узле `inputs.topic = { from = "input.topic" }` читает вход графа. Запись `inputs.left = { from = "A.text" }` передаёт результат и устанавливает зависимость. Запись `inputs.right = { value = { from = "A.text" } }` передаёт объект буквально. Для порядка без передачи данных служит `after = ["A"]`.
- `when = { from = "gate.text", eq = "yes" }` проверяется после предшественников до получения остальных входов. При ложном условии пропуск разрешает продолжение по after, обязательная ссылка на отсутствующий результат приводит к ошибке.
- `[outputs]` связывает имя результата графа с выходом узла через from. Вложенная операция `kind = "workflow"` с `workflow = "checks"` открывает доступ к результатам только после успеха всего вызова. Для двух объектных входов см. [pair](scenarios/workflows/pair.toml) и [вызывающий граф](scenarios/workflows/bindings.toml).
- В [проекте сценариев](scenarios/autopilot.toml) поле `execution.maxParallel` ограничивает число одновременно выполняемых действий (по умолчанию 1). Запись `resources.gpu = 1` задаёт ёмкость. Узел запрашивает `resources = ["gpu"]`. В [составном графе](scenarios/workflows/nested-join.toml) ограничения наследуются, одинаковый ресурс на пути учитывается один раз.

`plan` проверяет все определения проекта без запуска программ. План в JSON содержит definitions и nodes с полными путями. В inputs и outputs виден исходный производитель, в needs — непосредственные зависимости, в parent — граница вложенного вызова. Вариант --graph можно сохранить в Markdown и сворачивать группы в просмотрщике с HTML details. Получить схемы разобранных TOML и плана можно через `autopilot get plan --json` в `data.schemas`.

## Внешняя программа

Добавьте в autopilot.toml операцию и в workflows/greet.toml граф.

```toml
[operations."greet@1"]
kind = "external"
argv = ["/usr/bin/perl", "greet.pl"]
inputs.name = { type = "string", minLength = 1 }
outputs.text = { type = "string" }
```

```toml
version = 1
inputs = ["name"]

[[nodes]]
id = "hello"
uses = "greet@1"
inputs.name = { from = "input.name" }

[outputs]
greeting = { from = "hello.text" }
```

Сохраните greet.pl в корне проекта. Проверка — `autopilot plan --workflow greet --input Ada`. Для исполнения замените plan на run.

```perl
use JSON::PP;
my $request = decode_json(do { local $/; <STDIN> });
print encode_json({
    status => "completed", message => "Done",
    outputs => { text => "Hello, " . $request->{inputs}->{name} }
});
```

Программа получает один JSON UTF-8 в stdin с полями version, runId, jobId, nodeId, attemptId, workspace, inputs. В stdout нужен один JSON с непустым Markdown в message и статусом completed, failed или blocked. Только completed может вернуть outputs. Диагностика идёт в stderr. Для приёмки нужны код 0 и соответствие всех результатов схемам. `autopilot get run --json` содержит схемы запроса и ответа.

Запускайте только доверенные проекты. Команды работают с правами пользователя в корне проекта, наследуют PATH и HOME и получают отдельный AUTOPILOT_OUTPUT_DIR. Полные stdout и stderr остаются в этом приватном временном каталоге, путь указан в diagnostics.directory. После разбора результата каталог можно удалить. В истории сохраняются первые 32 КиБ каждого диагностического потока и разобранный ответ external до 8 МиБ. Не помещайте секреты в TOML, входы, сообщения и вывод команд. Для отмены используйте Ctrl+C. Исполнитель останавливает группу процессов, команды должны оставаться в ней.

## Симуляция и проверки

```sh
autopilot simulate --scenario parallel-join --seed 42 --json
autopilot simulate --scenario parallel-join --seed 43 --json
autopilot get simulate
autopilot get events
```

Первый вариант завершает A раньше B, второй — наоборот. Сценарии вшиты в бинарник, используют [ответы TOML](scenarios/answers.toml) и виртуальное время. Проект для них не нужен. Для именованного сценария совпадение с ожиданиями даёт 0, расхождение — 1 с командой повтора. Пробы missing-response, foreign-attempt и deadline демонстрируют расхождения. Запуск симуляции workflow останавливается перед первым отсутствующим результатом.

С --json в stdout поступает один документ с version, command, для запуска runId и одним из полей data или error. У ошибки есть code и message. Коды выхода — 0 при успехе, 1 при ошибке исполнения, 2 при неверном запросе или конфигурации, 3 при ожидании решения или ответа, 4 при отмене. При blocked вопрос остаётся в результате.

Из корня репозитория после `cargo fetch --locked` общая офлайн-проверка выполняется одной командой.

```sh
./tools/check
```

Она проверяет форматирование, типы, предупреждения Clippy, границы модулей, Simulation и Integration. Для двух наборов отдельно от статики используйте `cargo test --locked --offline`. Тестовые процессы работают во временных папках с очищенным окружением. Для добавления сценария измените исходные TOML, подключите пример и проверку публичного результата в src/simulation/scenarios.rs и внесите имя в обязательный набор tests/simulation.rs.
