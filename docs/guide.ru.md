# Руководство Autopilot

[English](guide.md) · **Русский**

[Установка](#установка-и-первый-запуск) · [Граф](#составление-графа) · [Агенты](#агенты-и-обязательные-проверки) · [Очередь](#локальная-очередь-и-входы) · [Git](#очередь-локальной-ветки) · [Управление](#наблюдение-и-продолжение) · [Симуляция](#симуляция-и-проверки)

## Установка и первый запуск

Для галереи офлайн-демо начните с [README](../README.ru.md#первый-запуск). Чтобы установить только CLI, выполните в Bash или Zsh следующий блок.

```sh
url=https://github.com/AlexanderGureev/autopilot/releases/latest/download/install.sh
installer=$(curl -qfsSL --proto '=https' --proto-redir '=https' \
  --connect-timeout 10 --max-time 60 "$url") &&
printf '%s\n' "$installer" | sh
```

Готовые сборки есть для macOS на Apple Silicon и Linux, включая WSL 2 (glibc 2.34+ на x86-64 или 2.39+ на ARM64).

**Публичная альфа.** Запускайте только доверенные проекты. Программы работают с вашими правами и могут передавать данные провайдерам. Храните ключи, ответы и историю запусков у себя.

### Короткая команда ap

Установщик сохраняет программу в `~/.local/bin`. Справку всегда можно открыть командой `~/.local/bin/autopilot get`.

Для коротких команд из руководства выполните эту строку в текущем окне терминала.

```sh
export PATH="$HOME/.local/bin:$PATH"
```

Терминал будет искать команды и в папке установки. Теперь попробуйте `ap get` или `ap demo`. Если установщик сообщил, что имя `ap` занято, пишите `autopilot` вместо `ap`.

Для русского интерфейса выполните `export AUTOPILOT_LANG=ru`. Чтобы сохранить настройки для новых окон, добавьте нужные строки `export` в файл запуска оболочки (обычно `~/.zshrc` для Zsh или `~/.bashrc` для Bash).

### Галерея демо

`ap demo` открывает галерею. Нажмите `Enter` для запуска, `p` для просмотра плана, `h` для истории, `c` для сохранения копии. Нужен Python 3, для `git` и `conflict` ещё и Git 2.36+. Просмотр плана создаёт учебный проект и может заполнить его локальную очередь.

В галерее нажмите `g` для упражнения. После копирования появятся команды для вашей установки. Например, запустите копию `invoices`, замените 95.00 на 90.00 в `inbox/INV-102.txt` и повторите команды с добавления задач. Заново потребуется разобрать только этот счёт.

При просмотре плана `g` открывает полный план, `j` показывает JSON. Во время работы `q` возвращает в галерею. По `h` → `Enter` можно наблюдать за выполнением или открыть готовый результат. В итоге `f` открывает проверенные файлы, `w` показывает граф и попытки, а `i` даёт пути и команды Git для сравнения и сохранения коммитов до очистки.

Возвращайтесь к `agents` и `conflict` через `ap demo NAME`. В их папках и копиях выполняйте команды через `./bin/demo-env`, например `./bin/demo-env ap resume --run ID`. Тогда вместо установленного Claude запустится имитатор.

## Составление графа

Создайте в пустой папке [два файла](../examples/checks). В `autopilot.toml` опишите операции, в `workflows/checks.toml` свяжите их в граф.

```sh
mkdir workflows
cat > autopilot.toml <<'TOML'
version = 2

[operations."project.format@1"]
kind = "command"
argv = ["/bin/echo", "format"]

[operations."project.test@1"]
kind = "command"
argv = ["/bin/echo", "test"]
TOML

cat > workflows/checks.toml <<'TOML'
version = 1

[[nodes]]
id = "format"
uses = "project.format@1"

[[nodes]]
id = "test"
uses = "project.test@1"
after = ["format"]
TOML
```

```sh
autopilot plan --workflow checks
autopilot run --workflow checks
autopilot status --workflow checks
```

`plan` проверит типы и связи без запуска программ. `run` дважды по порядку вызовет `/bin/echo`. В результате увидите два выполненных шага. Для примера достаточно CLI и оболочки.

Каждому узлу дайте уникальный `id` и укажите операцию в `uses`. Независимые шаги могут идти параллельно. Их число ограничивает `maxParallel` в `[execution]`, по умолчанию 1.

| Задача | TOML |
| --- | --- |
| Дождаться шага | `after = ["format"]` |
| Дождаться результата и прочитать его | `inputs.left = { from = "A.text" }` |
| Передать константу | `inputs.topic = { value = "History" }` |
| Прочитать вход графа | `inputs = ["topic"]` в корне, затем `inputs.topic = { from = "input.topic" }` в узле |
| Задать условие | `when = { from = "gate.text", eq = "yes" }` |
| Вернуть результат графа | `report = { from = "combine.report" }` в `[outputs]` |
| Вызвать вложенный граф | `kind = "workflow"` и `workflow = "submission"` в операции |

У пропущенного шага нет выходов. Задайте то же условие шагам, которые их читают. Связь `after` определяет только порядок.

`ap get examples NAME` показывает файлы и команды подготовки. В [research](../examples/research) попробуйте `ap plan --workflow research --input 'text=One two' --graph`. Строки после `=` передавайте буквально, другие типы в JSON.

Чтобы исправить связь, сверьте `ap get workflows research` и `ap get operations words@1`. При ошибке `plan --json` укажет файл, узел, поле и доступные ссылки.

### Внешняя программа

Для фиксированного `argv` и проверки кода выхода используйте `command`. Для `external` прочитайте один JSON-запрос из stdin, пишите диагностику в stderr, верните один JSON-ответ в stdout и завершите программу с кодом 0. [Счётчик слов](../examples/research/bin/analyse) читает `inputs.text`.

```toml
[operations."words@1"]
kind = "external"
argv = ["./bin/analyse", "words"]
inputs.text = { type = "string", minLength = 1 }
outputs.count = { type = "integer" }
```

```json
{"status":"completed","message":"Counting is done","outputs":{"count":6}}
```

Только `completed` возвращает результаты. Статус `blocked` задаёт вопрос, `failed` сообщает об ошибке. Схемы обмена есть в `ap get run --json`.

- Для файла укажите `{ type = "string", format = "artifact" }` на обоих портах. Читайте `inputs` и `previousOutputs` относительно `workspace`.
- Если запрос содержит `artifactDir`, запишите `artifactDir/report.txt` и верните `"report.txt"`. Остальные шаги Git используют пути рабочего дерева. Выбирайте обычные файлы без симлинков и `..`.
- Ограничьте время каждой попытки через `timeout = "10m"` в узле. Имена дополнительных переменных окружения перечислите в `env` раздела `[execution]`. Они доступны всем шагам. Значения оставьте вне TOML.

### Повторное использование файла

Задавайте `reuse = true` только для детерминированных операций `external` в очереди `local`. Укажите путь к исполняемому файлу проекта, например `./bin/prepare`. В [documents](../examples/documents/autopilot.toml) можно повторно использовать результат подготовки, а доставку нужно выполнять всякий раз. Причину решения смотрите в `diagnostics.reuse` через `inspect --attempt`.

### Подключаемые Git-пакеты

Объявите доверенные проекты в `[packages]` и выполните `ap sync`. Чтобы сначала увидеть новые версии, выполните `ap sync --dry-run`. Открытая очередь остаётся на версиях, с которыми создана. Для работы офлайн передайте вместе с проектом `autopilot.lock` и `autopilot.vendor/`. Импортируются только операции и графы. Пример есть в `ap get examples packages`.

## Агенты и обязательные проверки

В `autopilot.toml` объявите агента в `[agents.ИМЯ]`. Поле `executor` выбирает адаптер и программу (`codex`, `claude`, `agy` или `opencode2`). Настройте CLI провайдера и проверьте его права. В операции `kind = "agent"` укажите имя в `agent` и задачу в `instruction` или `skill`. Для встроенных авторов задайте ссылку `agent` в `[implementation]`.

Команда `ap get agents` показывает список, а `ap get agents ИМЯ --json` — одно объявление. Обе читают только корневой `autopilot.toml`. Операции пакета выбирают агентов внутри пакета. В плане у их имён есть префикс пакета.

1. Укажите каждому ревьюеру `check = true`, общий `inputs.subject` и логический выход `accepted`.
2. Разрешите автору одну доработку через `maxRepairs = 1`. Ревьюеры заново проверят исправленную версию. В [примере](../examples/article/workflows/report-recheck.toml) отдельная проверка получает замечания прошлых раундов через `rejections`.
3. После проверок добавьте шаг `approval`. Передайте на экспорт его `subject`, чтобы выгрузить только одобренную версию.

### Подключение Codex и Claude

В `ap demo` выберите `feature`, нажмите `c` и сохраните копию `autopilot-feature`. Войдите в [Codex CLI](https://github.com/openai/codex) и [Claude Code](https://github.com/anthropics/claude-code). В `autopilot.toml` копии объявите агентов и замените операции `implement@1` и `review@1`. Оставьте [граф](../examples/feature/workflows/feature.toml) и тесты без изменений.

```toml
[agents.codex]
executor = "codex"
args = ["--sandbox", "workspace-write"]

[agents.claude]
executor = "claude"

[operations."implement@1"]
kind = "agent"
agent = "codex"
instruction = """
Write tasks.py under request.artifactDir for inputs.task. On repair read previousOutputs.script.value
relative to workspace and save the corrected script under the new request.artifactDir.
Run it to check both modes. Return outputs.script = "tasks.py".
"""
inputs.task = { type = "string", minLength = 1 }
outputs.script = { type = "string", format = "artifact" }

[operations."review@1"]
kind = "agent"
agent = "claude"
instruction = """
Review the script inputs.subject without editing it. inputs.mode names the output to check, json or text.
Return outputs.accepted. If it is false, list the issues in message.
"""
inputs.subject = { type = "string", format = "artifact" }
inputs.mode = { type = "string", enum = ["json", "text"] }
outputs.accepted = { type = "boolean" }
```

```sh
cd autopilot-feature
ap add 010-json.txt
ap plan
ap run
```

`workspace-write` разрешает Codex писать в рабочую папку задачи. `ap run` вызовет настоящие модели. Эти запросы могут быть платными.

### Настройки провайдера

Каждый элемент `args` у агента передаётся как один буквальный аргумент. Аргументы могут расширять права и видны в плане и списке процессов. Не передавайте в них секреты. Проверьте, что провайдер поддерживает выбранные `model` и `effort`. Для каждого поля отдельно Autopilot берёт значение узла, затем операции или `[implementation]`, затем агента. Если поле нигде не задано, выбор остаётся за провайдером.

**Переход со старой записи.** Сохраните `version = 2`. Перенесите `executor`, `args` и общие настройки модели из операции или `[implementation]` в `[agents.ИМЯ]`. На их месте укажите `agent = "ИМЯ"`. Одинаковые настройки можно объединить. Правка объявления меняет все ссылающиеся на него операции с учётом их уточнений. Чтобы перевести часть операций на другого агента, поменяйте ссылку в каждой из них. Если узел раньше заменял `args`, заведите отдельного агента и операцию, как в примере ниже. Все `git.candidate@1` используют одну операцию `integration.resolve`. Отдельных аргументов для кандидата нет. Его `model` и `effort` действуют только в фазе `Resolve`. Открытые запуски сохраняют свои определения и сборку.

#### Модель и уровень рассуждения

<details>
<summary>Codex с двумя уровнями рассуждения · <code>ap plan --workflow reviews</code></summary>

```toml
# autopilot.toml
version = 2

[agents.codex]
executor = "codex"
model = "gpt-5.4"

[operations."review@1"]
kind = "agent"
agent = "codex"
effort = "medium"
instruction = "Review inputs.topic without editing and list the issues in message."
inputs.topic = { type = "string" }
```

```toml
# workflows/reviews.toml
version = 1

[[nodes]]
id = "docs"
uses = "review@1"
inputs.topic = { value = "Examples in the documentation" }

[[nodes]]
id = "logic"
uses = "review@1"
effort = "high"
inputs.topic = { value = "State transitions" }
```

</details>

#### Дополнительные аргументы агента

<details>
<summary>Antigravity с настройками для одного шага · <code>ap plan --workflow review</code></summary>

```toml
# autopilot.toml
version = 2

[agents.report]
executor = "agy"
args = ["--settings", '{"permissions":{"allow":["read_file(/tmp/report data)"]}}']

[agents.plain]
executor = "agy"
args = []

[operations."review@1"]
kind = "agent"
agent = "report"
instruction = "Review the document and report the issues."

[operations."plain@1"]
kind = "agent"
agent = "plain"
instruction = "Review the document and report the issues."
```

```toml
# workflows/review.toml
version = 1

[[nodes]]
id = "withAccess"
uses = "review@1"

[[nodes]]
id = "plain"
uses = "plain@1"
```

</details>

#### OpenCode 2

Если задаёте `effort`, укажите и `model`. Передавайте их отдельными полями. Сохраните сессию и её папку для ответов и доработок.

<details>
<summary>OpenCode с условным именем модели · <code>ap plan --workflow opencode-review</code></summary>

```toml
# autopilot.toml
version = 2

[agents.opencode2]
executor = "opencode2"
model = "acme/review"

[operations."review@1"]
kind = "agent"
agent = "opencode2"
effort = "medium"
instruction = "Review request.inputs.topic without editing and write the conclusion to outputs.text."
inputs.topic = { type = "string" }
outputs.text = { type = "string" }
```

```toml
# workflows/opencode-review.toml
version = 1

[[nodes]]
id = "docs"
uses = "review@1"
inputs.topic = { value = "Examples in the documentation" }

[[nodes]]
id = "logic"
uses = "review@1"
effort = "high"
inputs.topic = { value = "State transitions" }
```

</details>

## Локальная очередь и входы

Прямая команда `ap run --workflow checks` работает в корне проекта. В локальной очереди у каждой задачи своя папка. В [проекте checks](../examples/checks) начните с пустой очереди.

```sh
ap add --workflow checks --dry-run
ap add --workflow checks
ap add --workflow checks --after J1
ap queue
ap plan
ap run
ap inspect J2
```

С `--after J1` вторая задача ждёт успешного завершения первой. Без зависимости приоритет определяет, какая из готовых задач начнётся первой. `ap move J2 --first` повышает приоритет, `ap remove J2` снимает ожидающую задачу без потребителей.

Первый `add` закрепляет определения и сборку CLI. Работающая очередь может сразу запустить новые задачи. Если ответ потерялся, проверьте `ap queue` до повторного ручного добавления.

### Один отчёт по списку

Для типизированного массива задайте `foreach = { from = "search.competitors", as = "company" }` в шаге `agent` или `external`. Результаты сохранят порядок элементов. Если список известен при планировании, можно повторять и `workflow`. См. [competitors](../examples/competitors/workflows/competitors.toml).

## Источники и документы

В [documents](../examples/documents) источник `files` читает `inbox/`. Для обычного файла `file` передаёт артефакт, `text` передаёт текст UTF-8 до 128 КиБ, `path` передаёт имя. Скрипту нужны Perl, JSON::PP и File::Copy.

```sh
ap available --source documents
ap add --source documents --all --dry-run
ap add --source documents --all
ap plan
ap run
ap inspect J1 --json
```

Для `add` укажите ключ источника, для `--after`, `move` и `remove` используйте ID задачи. `--all` пропускает недоступные записи. При добавлении `add` снова читает входы и сохраняет их вместе с задачей.

### Программа как источник

В [issues](../examples/issues) скрипт выдаёт задачи в порядке трекера. **Даже `available` и `add --dry-run` запускают программу источника** и могут обратиться к сети. Программа должна только читать. `run` использует сохранённые записи.

```toml
[sources.jira]
adapter = "external"
argv = ["./bin/read-issues", "ready"]
workflow = "fix"
inputs.issue = { from = "key" }
inputs.prompt = { from = "text" }
```

<details>
<summary>Ответ источника и список доступных задач</summary>

Завершите программу с кодом 0 и выведите один документ JSON.

```json
{"version":1,"items":[{"key":"Z-101","text":"Check a 10% coupon on a 100 order."},{"key":"QA-7","text":"Check the same order without a coupon."},{"key":"A-20","text":"Find the same product with spaces and mixed case."},{"key":"UI-4","text":"Check the hint and checkout button for an empty cart."},{"key":"DOC-3","text":"Compare the refund example with the 14-day policy."}]}
```

```text
$ ap available
Источник jira · local · записей 5
Доступно 5 · назначено 0 · препятствия или изменения 0

Ключ   Состояние
Z-101  Доступно
QA-7   Доступно
A-20   Доступно
UI-4   Доступно
DOC-3  Доступно
```

</details>

### Снимок и замена

Проверьте исправленный вход через `ap add KEY --replace --dry-run`. После выдачи можно заменить только файл, обработка которого завершилась ошибкой в `local`. Сначала остановите запуск и сверьте последствия. Если появился вопрос `replace-assignment`, повторите `ap add KEY --replace` **после согласия и до `resume`**. ID задачи и зависимости сохранятся. Пример есть в `ap get examples drawings`.

## Очередь локальной ветки

Нужны Git 2.36+ и локальная ветка. Задайте `queueWorkspace = "git"` в `[execution]` и команду `verify` в `[git]`. Закоммитьте файлы проекта и права на исполнение скриптов. Для пробы без моделей подготовьте отдельный репозиторий по `ap get examples generate`.

```sh
ap add --workflow generate --dry-run
ap add --workflow generate
ap plan --graph
ap run
ap status --json
```

Первый `add` закрепляет базовый коммит. Авторы работают в отдельных деревьях. Autopilot проверяет каждый коммит на чистой копии, объединяет готовые задачи по одной и проверяет каждый новый коммит слияния. Задайте обязательный порядок через `--after`.

- При конфликте исправьте файлы в указанном дереве интеграции без коммита. Перед согласием проверьте вопрос `recheck-integration`.
- Задайте `every` и `workflow` в `[[milestones]]` для аудита перед следующей группой задач.
- В Git динамическая группа `foreach` делит одно временное дерево от базы задачи. Разместите её до `git.snapshot` или в задаче без поставки. В задачу вернутся только объявленные выходы.

### Рабочие деревья и экспорт файлов

После успеха задачи или аудита Autopilot может сразу удалить рабочие деревья вместе с игнорируемыми файлами. Чтобы сохранить файл, объявите выход `artifact` и верните его через `[outputs]` графа. До очистки скопируйте файл по пути из `ap inspect J1`.

### Приёмка результата

Используйте [implement](../examples/implement/autopilot.toml) с Codex или [publish](../examples/specs) без модели. Источник `specs` передаёт `path` обязательному шагу автора. Начните файл `spec/actual/010-label.md` с шапки TOML.

```markdown
+++
format = 1
depends = []
ownerCriteria = [2]
+++

# 010. Product name

1. label.txt holds the line Autopilot.
2. The owner confirms the spelling of the name.
```

В `depends` перечислите полные ID задач, в `ownerCriteria` укажите номера критериев владельца. Пустые списки задавайте явно. Закоммитьте спеку и выполните `ap available` и `ap add 010 --with-deps --dry-run`. Проверьте зависимости перед `ap add 010 --with-deps`, `ap plan` и `ap run`.

При внешней сдаче перенесите в `spec/archive/` только эту спеку. Сохраните имя, байты и режим файла. Добавьте рядом `010-label-log.md` с шапкой между `+++`, полями `format = 1` и `state = "completed"`. Укажите доказательства по каждому пункту и результат общей проверки.

Для `accept-criteria` откройте `ap show Q`. Сверьте оба документа, номера пунктов и оба хеша коммитов. Владелец принимает решение по этому кандидату.

### Независимые коммиты

В [independent](../examples/generate/workflows/independent.toml) шаг `deliver` получает `verify.commit` напрямую. Каждая задача начинается от базы очереди и даёт отдельный коммит вне серии. См. `data.jobs[].accepted` в `ap status --json`.

### Результат запуска

**Рабочая ветка остаётся без изменений.** В `ap status --run ID --json` проверьте `data.gitResult` для всей серии, включая `complete`, `resultSha` и `diff`. После ошибки возможен частичный результат. Вклад одной задачи показан в `data.delivery` через `ap inspect J1 --run ID --json`.

`ap clean --run ID --dry-run` перечислит все коммиты. Перед очисткой сохраните каждый нужный SHA отдельной веткой.

```sh
git branch NAME FINAL_SHA
```

Для применения серии сверьте целевую ветку, HEAD и `git status --short`. На чистой ветке выполните `git merge --ff-only FINAL_SHA`.

## Наблюдение и продолжение

Найдите `ID` через `ap history` в проекте. Читать по ID можно из любой папки. Управляйте запуском из исходного рабочего каталога.

| Задача | Команда |
| --- | --- |
| Посмотреть ход работы и причины ожидания | `ap status --run ID` или `ap watch --run ID` |
| Разобрать шаг | `ap inspect J1/words --run ID` |
| Сверить входы, исход попытки и решение | `ap inspect --run ID --attempt A --json` |
| Следить за логом попытки | `ap logs --run ID --attempt A --follow` |
| Посмотреть порядок событий | `ap events --run ID --timeline` |
| Дождаться запроса внимания | `ap wait --run ID` |
| Приостановить выдачу новых шагов | `ap pause --run ID` |
| Прервать активные шаги | `ap stop --run ID` |
| Сверить результаты и продолжить | `ap resume --run ID` |
| Отменить окончательно с сохранением истории | `ap cancel --run ID` |

Вместо `A` укажите `attemptId` из `inspect`. В `run` клавиша `q` оставляет работу в фоне, в `watch` закрывает просмотр.

<details>
<summary>Все клавиши терминала</summary>

| Режим | Клавиши | Действие |
| --- | --- | --- |
| Просмотр | `↑↓` | Выбрать задачу или шаг, прокрутить текст |
| Просмотр | `Enter` | Открыть граф задачи, затем сессию шага. На группе — свернуть или раскрыть. Также → |
| Просмотр | `Esc` | Вернуться на уровень выше, отменить ввод или чтение источника. Также ← |
| Просмотр | `g` | Перейти к активному шагу и следить за ним |
| Просмотр | `?` | Открыть вопрос, повторно — следующий |
| Просмотр | `Enter` | В сессии агента показать или скрыть отдельные вызовы |
| Просмотр | `[ ]` | В сессии выбрать соседнюю попытку |
| Просмотр | `G` | В сессии вернуться к концу последней попытки |
| Просмотр | `h` | Открыть справку |
| Управление из проекта | `Enter` | Ввести и отправить ответ или подтвердить предложенный повтор с продолжением |
| Управление из проекта | `a` | Выбрать одобрение с продолжением, если оно предложено. Enter подтверждает |
| Управление из проекта | `r` | Отклонить показанную версию. Enter подтверждает |
| Управление из проекта | `p` | Приостановить или продолжить выдачу новых шагов |
| Управление из проекта | `s` | Открыть подтверждение остановки. Enter прерывает текущие шаги, Esc возвращает |
| Управление из проекта | `c` | Выбрать окончательную отмену с очисткой или без неё |
| Управление из проекта | `R` | Открыть вопрос шага или предложение повтора. Выбрать сессию клавишей 1 или 2 и подтвердить клавишей Enter |
| Управление из проекта | `:` | Ввести switch, команду очереди или ответ из файла |
| Команды | `:add 010` | Предпросмотр добавления, возможна немедленная выдача |
| Команды | `y` | Подтвердить добавление или переключение после предпросмотра |
| Команды | `:move J2 --first` | Повысить приоритет |
| Команды | `:remove J2` | Снять задачу без потребителей |
| Команды | `:answer ID --file PATH` | Ответить на открытый вопрос из файла |
| Ведущий | `Ctrl+C` | Остановить с возможностью resume |
| Ведущий | `q` | Продолжить в фоне и освободить терминал. Вернуться к просмотру через ap watch |
| Наблюдатель | `q` | Закрыть просмотр. Ctrl+C у наблюдателя также оставляет работу активной |

</details>

### Ответ владельца

1. Выполните `ap inbox --run ID`, затем `ap show Q --run ID` с ID запроса. Сверьте предмет и версию.
2. Передайте текст через `ap answer Q --run ID --file -` до Ctrl+D. Для согласования используйте `ap answer Q --run ID --approve` или `--reject` только по решению владельца. Исполнитель видит ответ.
3. Сначала разберите `remainingRequests` и завершите [замены](#снимок-и-замена). При `needsResume=true` выполните `ap resume --run ID`. При `stale_request` откройте список вопросов заново.

### После сбоя

Проверьте `attention` и `nextRead` в `ap status --run ID --json`. При неизвестном исходе сверьте файлы и внешние сервисы. **Повтор может привести к повторной оплате или публикации.**

При сбое внешней программы выполните `resume` и проверьте список вопросов. Для агента нажмите `R` на шаге или выполните `ap retry STEP --run ID` с полным путём шага. Если есть открытый вопрос, появится он. Иначе сверьте причину и следующего агента. Выделен первый вариант. Выберите клавишей `1` или `2`, подтвердите клавишей Enter или отмените через Esc. Вне терминала для каждого варианта есть отдельная команда. После паузы или остановки могут продолжиться и другие задачи.

**Продолжить сессию** запрашивает у провайдера прежний разговор. Этот вариант возможен даже после отказа на первом ходе. Предпросмотр опирается только на сохранённые факты. Если провайдер сообщит о потере сессии, шаг завершится с ошибкой. Для новой сессии понадобится ещё одно решение. **Новая сессия** сохраняет рабочие файлы, текущую задачу, входы, замечания и действующие ответы. Агент начнёт без адреса прежнего разговора и частных логов провайдера. Он может заново проверить сделанное. Если у следующего провайдера нет подтверждённого адреса, доступна только новая сессия.

В примере с `jq` переменные `run` и `step` содержат ID запуска и полный путь шага. Код 3 может означать и вопрос. В таком случае используйте `answer`.

```sh
offer=$(ap retry "$step" --run "$run" --json) || test "$?" -eq 3
printf '%s\n' "$offer" | jq '.data | {reason, nextAgent, resolution, nextRead, sessionChoices}'
```

Когда есть оба токена, следующая команда отправляет только выбранную владельцем **новую** сессию. Для продолжения прежней выберите в фильтре `continue`. При `version_conflict` заново прочитайте предложение и запросите новое решение.

```sh
token=$(printf '%s\n' "$offer" | jq -er '.data.sessionChoices[] | select(.mode == "new") | .confirmation') &&
  ap retry "$step" --run "$run" --confirm "$token"
```

**Клиент Orca** показывает «Продолжить сессию» и «Новая сессия» в порядке `data.sessionChoices` и передаёт `confirmation` выбранного варианта. «Диагностика» открывает `nextRead` без отправки задания. Вопрос обрабатывается как вопрос. Если закреплённая сборка возвращает только `data.confirmation`, доступно лишь «Повторить». В текущей сборке это токен первого варианта. Не определяйте варианты по провайдеру или тексту ошибки. В `events` выбор записан в `sessionMode`, а `resume` относится к запуску. В `inspect --attempt` сопоставьте `requestedSession` и подтверждённую `session`.

#### Смена агента

Смена провайдера до допуска отзывает согласие на продолжение сессии. Проверьте `steps[].continuationRevoked` и откройте исходный отказ через предложенный `nextStep`. Закрытые резервы останутся в истории.

Если у агента закончился лимит, посмотрите замену, сверьте аргументы и права, затем запишите переключение. Проверьте новое предложение повтора и используйте его токен только с согласия владельца. Пока запуск открыт, можно вернуть всем подходящим шагам агентов из плана.

```sh
ap get agents
ap switch codex --from agy --run ID --dry-run
ap switch codex --from agy --run ID
ap switch --step J1/impl --model MODEL --effort high --run ID
ap retry J1/impl --run ID --json
ap retry J1/impl --run ID --confirm TOKEN
ap switch --reset --from codex --run ID
```

`--from` выбирает по имени агента следующего хода. Сузьте выбор через `--operation review@1` или `--step J1`. Оба ключа работают и по отдельности. Выбор группы `J1/read` охватывает и будущие списки. Выбор отдельного элемента `J1/read/0` действует до смены динамического списка. Для уточнения одних настроек нужно одно имя агента. Если указать агента, берётся его текущее объявление в проекте. Для исходного имени сохраняются уточнения операции и узла. Ключи команды имеют высший приоритет. Аргументы всегда берутся из объявления.

Правило действует и для добавляемых позже задач этого запуска. Принятые результаты сохраняются, допущенные попытки продолжаются на прежнем агенте. Другой провайдер получит ту же рабочую папку, входы, незавершённый ход, замечания и историю с действующими ответами. Сессии и сырые потоки провайдера ему не передаются. При смене одних настроек подтверждённая сессия сохраняется. Переключение само шагов не запускает. Без ведущего следуйте подсказке `nextStep`. В `watch` введите `:switch codex --from agy` и подтвердите клавишей `y`.

Для предпросмотра и записи переключения нужны программы выбранных агентов. Планирование, предпросмотр добавления и добавление до старта работают без них. При старте и добавлении работы в начатую очередь проверяются программы итоговых назначений. Доступность модели не проверяется. В `inspect --json` смотрите `nextAgent` и изменившееся правило повтора в `nextRetry`.

#### Автоматические повторы

По умолчанию выключены. Для временных сбоев до старта задайте `retry = { limit = 2, delay = "30s", on = ["unstarted"] }` в `[execution]`. Узел заменяет правило целиком. Допустимые причины есть в `ap get plan --json`.

### Уведомления

В `[notifications]` задайте `channels = ["terminal", "desktop"]` и при необходимости `longRunningAfter = "45m"`. Порог только включает уведомление. В фоне терминальный канал отключается. Для уведомлений рабочего стола в Linux нужен `notify-send`.

### Команды оператора

`ap get commands` перечисляет команды. `ap get COMMAND --json` показывает схемы. `ap run --json` пишет план в stderr и отчёт в stdout. В `status --json` признак успеха запуска — `data.state = "succeeded"` и `active = false`. Код 0 у `status` подтверждает только успешное чтение.

| Код | Значение |
| --- | --- |
| 0 | Команда выполнена |
| 1 | Ошибка исполнения или окружения, тайм-аут или расхождение со сценарием |
| 2 | Ошибка запроса или проекта, устаревшее решение или конфликт версий |
| 3 | Нужно решение, продолжение или ответ для симуляции |
| 4 | Запуск отменён или очистка отклонена |

### История и очистка

**Очистка необратима.** Сохраните [коммиты](#результат-запуска) и файлы, закройте наблюдателей и выполните `ap clean --run ID --dry-run`. Проверьте `preserve` и `artifacts` перед `ap clean --run ID`. Если очистка прервалась, повторите предпросмотр и сверьте `nextCommand`. Сохраняйте рабочие деревья до проверки их принадлежности и изменений.

## Установка и хранение

`autopilot update` обновляет управляемую установку в выбранном канале. `ap get update` описывает `stable` и `nightly`. Для локальной сборки выполните `cargo fetch --locked` и `cargo build --release --locked --offline`. Бинарник появится в `target/release/autopilot`.

Храните состояние (`~/.local/state/autopilot`) и сборки (`~/.local/share/autopilot`) вместе. Если используете XDG, проверьте оба пути `XDG_STATE_HOME` и `XDG_DATA_HOME`. При ошибке хранилища сохраните базу, сборки и рабочие деревья. Сверьте пути до любых изменений.

### Восстановление сборки

Каждый запуск закреплён за своим бинарником. Возьмите указанный в ошибке файл из резервной копии или из архива платформы, сверенного с `SHA256SUMS`. Проверьте SHA-256 бинарника. Восстановите `versions/<version>-<sha256>/` вместе с файлом `owner` в каталоге данных. Сохраните текущую ссылку и сверьте `data.build` в `ap status --run ID --json`.

## Симуляция и проверки

В [checks](../examples/checks) выполните `ap simulate --workflow checks`. Программы не запускаются. Код 3 означает, что не хватает ответа. См. `data.waitingFor` в JSON. Для успешной симуляции сохраните `checks.json` и выполните команду ниже.

```json
{"format":1,"nodes":{"format":[{"exit":0}],"test":[{"exit":0}]}}
```

```sh
ap simulate --workflow checks --answers checks.json --json
```

Для встроенного сценария выполните `ap simulate --scenario parallel-review --seed 42 --json`. Список сценариев и примеры ответов есть в `ap get simulate`.

[Архитектура](../docs/architecture.md) · [Инварианты](../docs/invariants.md) · [Выпуск](../docs/release.md)
