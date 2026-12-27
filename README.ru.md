![Autopilot — один граф, весь процесс](docs/assets/banner.ru.webp)

# Autopilot

[English](README.md) · **Русский**

Autopilot запускает команды и ИИ-агентов на вашей машине. Задайте в TOML, какие шаги идут по очереди, какие можно выполнять параллельно и где нужно ваше согласие.

![Запись ap demo с галереей, разработкой фичи, планом agents и очередью магазина](docs/assets/demo.ru.gif)

В `feature` автор добавляет флаг `--json`. Два ревьюера проверяют файл параллельно. После замечания о сломанном текстовом выводе автор исправляет код, оба ревьюера проверяют его снова, затем идут тесты. На записи мы запускаем `feature` по `Enter`, уходим в список по `q`, смотрим проверенный план `agents` по `p`, запускаем `issues` и возвращаемся к готовому `tasks.py` через историю. Запись ускорена в 1,5 раза.

**Публичная альфа.** Программы работают с вашими правами и могут передать данные модели. Используйте только доверенные проекты и провайдеров. Перед обновлением проверьте [совместимость хранилища](docs/guide.ru.md#переход-на-формат-8).

## Первый запуск

Нужны macOS, Linux или Windows (WSL 2), Bash или Zsh и Python 3 (Git 2.36+ нужен только для `git` и `conflict`). Демо работают офлайн на локальных имитаторах без моделей и ключей API и создают реальные учебные файлы в `~/.local/share/autopilot/demos` и `~/.local/state/autopilot`. Набор сюжетов зависит от установленной версии (`ap get demo`), а блок заранее проверяет поддержку галереи. Перед обновлением со старого формата хранилища проверьте [переход на формат 8](docs/guide.ru.md#переход-на-формат-8).

```sh
(
  set -eu
  url=https://github.com/AlexanderGureev/autopilot/releases/latest/download/install.sh
  installer=$(curl -qfsSL --proto '=https' --proto-redir '=https' \
    --connect-timeout 10 --max-time 60 "$url")
  printf '%s\n' "$installer" | sh
  cli="$HOME/.local/bin/autopilot"
  if ! "$cli" demo feature --help >/dev/null 2>&1; then
    printf '%s\n' \
      'Установленная версия ещё не включает галерею демо.' \
      'Проверьте версию: "$HOME/.local/bin/autopilot" --version' >&2
    exit 1
  fi
  AUTOPILOT_LANG=ru "$cli" demo
)
```

Русский вариант сразу открывает русский экран, не меняя профиль оболочки. CLI уже установлен? Выполните `AUTOPILOT_LANG=ru ap demo` (или `ap demo`) и нажмите `Enter`. Чтобы снова открыть галерею без правки профиля, вызовите `AUTOPILOT_LANG=ru "$HOME/.local/bin/autopilot" demo`, либо добавьте `~/.local/bin` в `PATH` и используйте `ap demo` (`autopilot demo`, если имя `ap` занято).

`ap demo` открывает галерею из любой папки и первым выбирает `feature`, далее идут `agents`, `issues`, `team` и остальные сюжеты каталога (`ap get demo` покажет доступные в вашей версии). Нажмите `Enter` для старта или `p` для просмотра проверенного плана до запуска (создастся учебный проект, а для очередей добавятся локальные задания). Во время работы `q` возвращает к списку и оставляет запуск в фоне. Повторно открыть показ можно из списка или командой `ap demo NAME` (например `ap demo agents`), повторить после завершения — по `Enter`, открыть историю и результаты — по `h` (`f` показывает проверенные файлы, `i` — пути, `w` — граф и сессии). Клавиша `c` сохраняет самостоятельную копию для правок; файлы и обычный план любого примера также доступны через `ap get examples NAME` и `ap plan`.

В `agents` и `conflict` роль `claude` выполняет локальный имитатор. Возвращайтесь к ним через `ap demo agents` / `ap demo conflict` либо выполняйте команды в их папках и копиях через `./bin/demo-env` (включая продолжение после выхода: `./bin/demo-env ap watch --run ID`, `./bin/demo-env ap answer Q --run ID --text "..."`, `./bin/demo-env ap resume --run ID`, `./bin/demo-env ap retry STEP --run ID`), чтобы не вызвать установленный клиент `claude`. [Требования и отдельная установка](docs/guide.ru.md#установка-и-первый-запуск).

## Подключите Codex и Claude

Настоящие модели подключайте только в выбранной вами копии. Выберите `feature` в галерее и нажмите `c`, затем подтвердите сохранение копии `autopilot-feature`. Меняйте файлы только в этой копии.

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

Запуск расходует лимиты и средства ваших подписок или API. Без доработок это три вызова моделей, у нас они заняли 79 секунд.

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
