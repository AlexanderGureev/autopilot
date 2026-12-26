![Autopilot — один граф, весь процесс](docs/assets/banner.ru.webp)

# Autopilot

[English](README.md) · **Русский**

Autopilot запускает команды и ИИ-агентов на вашей машине. Задайте в TOML, какие шаги идут по очереди, какие можно выполнять параллельно и где нужно ваше согласие.

![Запись ap demo с разработкой фичи и очередью магазина](docs/assets/demo.ru.gif)

В `feature` автор добавляет флаг `--json`. Два ревьюера проверяют файл параллельно. После замечания о сломанном текстовом выводе автор исправляет код, оба ревьюера проверяют его снова, затем идут тесты. На записи мы оставляем эту работу в фоне, запускаем очередь магазина и возвращаемся к проверенному скрипту через историю. Запись ускорена в 1,5 раза.

**Публичная альфа.** Программы работают с вашими правами и могут передать данные модели. Используйте только доверенные проекты и провайдеров. Перед обновлением проверьте [совместимость хранилища](docs/guide.ru.md#переход-на-формат-8).

## Первый запуск

Нужны macOS или Linux (включая WSL 2) и Python 3. Выполните в Bash или Zsh.

```sh
curl -fsSL https://github.com/AlexanderGureev/autopilot/releases/latest/download/install.sh | sh
export PATH="$HOME/.local/bin:$PATH"
ap demo
```

`ap demo` открывает галерею из любой папки. Нажмите `Enter` для `feature` или выберите стрелкой `issues`. В первом примере [скрипт](examples/feature/bin/agent) играет автора и двух ревьюеров, во втором два исполнителя проверяют пять заявок из локальной Jira. Модели, ключи API и сеть для демо не нужны. Для русского интерфейса выполните `export AUTOPILOT_LANG=ru` перед запуском.

`p` в галерее сохраняет учебный проект для просмотра плана. В демо с очередью она также добавляет задания. Во время работы `q` возвращает к списку и оставляет запуск в фоне. Откройте его снова по `Enter` или командой `ap demo feature` либо `ap demo issues`. После завершения `Enter` запускает пример заново, а `h` открывает историю и результаты. На экране итога нажмите `f` для просмотра файлов или `i`, чтобы узнать их пути.

Если имя `ap` занято, пишите `autopilot`. [Требования и установка с проверками](docs/guide.ru.md#установка-и-первый-запуск).

## Подключите Codex и Claude

Выберите `feature` в галерее и нажмите `c`, затем подтвердите сохранение копии `autopilot-feature`. Меняйте файлы только в этой копии.

Установите [Codex CLI](https://github.com/openai/codex) и [Claude Code](https://github.com/anthropics/claude-code) и войдите в оба. В `autopilot-feature/autopilot.toml` замените блоки `implement@1` и `review@1`. Теперь код пишет Codex, а проверяет Claude.

```toml
[operations."implement@1"]
kind = "agent"
executor = "codex"
args = ["--sandbox", "workspace-write"]
instruction = """
Write tasks.py under request.artifactDir for inputs.task. On repair read previousOutputs.script.value
relative to workspace and save the corrected script under the new request.artifactDir.
Run it to check both modes. Return outputs.script = "tasks.py".
"""
inputs.task = { type = "string", minLength = 1 }
outputs.script = { type = "string", format = "artifact" }

[operations."review@1"]
kind = "agent"
executor = "claude"
instruction = """
Review the script inputs.subject without editing it. inputs.mode names the output to check, json or text.
Return outputs.accepted. If it is false, list the issues in message.
"""
inputs.subject = { type = "string", format = "artifact" }
inputs.mode = { type = "string", enum = ["json", "text"] }
outputs.accepted = { type = "boolean" }
```

[Граф](examples/feature/workflows/feature.toml) и тесты остаются прежними. Флаг `--sandbox workspace-write` разрешает Codex создавать файлы в рабочей папке задачи. Она лежит отдельно от вашего проекта.

```sh
cd autopilot-feature
ap add 010-json.txt
ap plan
ap run
```

Запуск расходует лимиты ваших подписок. Без доработок это три вызова моделей, у нас они заняли 79 секунд.

## Получите коммит

В репозитории Git такой же процесс заканчивается коммитом.

```text
                              ┌─→ Ревью Codex ──┐
Задача → Промпт → Реализация ─┤                 ├─→ Статические проверки → Коммит
                              └─→ Ревью Claude ─┘
```

В [примере с параллельным ревью](examples/development/workflows/implement-heavy.toml) Codex проверяет архитектуру, а Claude — производительность. Автор получает все замечания вместе. Когда обе модели одобрят код, Autopilot запускает проверки проекта и создаёт коммит.

Рабочая ветка остаётся прежней. [Сохраните коммит до `clean`](docs/guide.ru.md#результат-запуска) и решите, применять ли его. Чтобы настроить это у себя, начните с [разработки по спеке](docs/guide.ru.md#приёмка-результата).

## Что дальше

| Задача | С чего начать |
| --- | --- |
| Собрать свой процесс | [Связи, условия и проверки](docs/guide.ru.md#составление-графа) |
| Обработать папку файлов | [Очередь и результаты](docs/guide.ru.md#источники-и-документы) |
| Взять задачи из Jira или другого сервиса | [Программа как источник](docs/guide.ru.md#программа-как-источник) |
| Получить проверенный коммит | [Пример без модели](examples/generate) или [разработка по спеке](docs/guide.ru.md#приёмка-результата) |
| Ответить на вопрос или продолжить после сбоя | [Управление запуском](docs/guide.ru.md#наблюдение-и-продолжение) |

`autopilot get` открывает справку установленной версии. `autopilot get examples` показывает готовые проекты с файлами и командами. `AUTOPILOT_LANG=ru` включает русский интерфейс.

[Руководство](docs/guide.ru.md) · [Архитектура](docs/architecture.md) · [Инварианты](docs/invariants.md) · [Выпуск](docs/release.md) (на английском) · [MIT](LICENSE)
