![Autopilot — один граф, весь процесс](docs/assets/banner.ru.webp)

# Autopilot

[English](README.md) · **Русский**

Autopilot запускает команды и ИИ-агентов на вашей машине. Задайте в TOML, какие шаги идут по очереди, какие можно выполнять параллельно и где нужно ваше согласие.

Например, скрипту нужен список задач в JSON. Вы пишете промпт «Добавь флаг `--json` к команде `list`. Без флага оставь вывод как есть».

```text
                              ┌─→ Ревью Codex ──┐
Задача → Промпт → Реализация ─┤                 ├─→ Статические проверки → Коммит
                              └─→ Ревью Claude ─┘
```

В [примере с параллельным ревью](examples/development/workflows/implement-heavy.toml) Codex проверяет архитектуру, а Claude — производительность. Если есть замечания, автор получает их вместе. После доработки обе модели заново проверяют код.

Только после одобрения обеих моделей Autopilot запускает проверки проекта. Если они проходят, вы получаете коммит. Рабочая ветка остаётся прежней. [Сохраните коммит до `clean`](docs/guide.ru.md#результат-запуска) и решите, применять ли его.

**Публичная альфа.** Программы работают с вашими правами и могут передать данные модели. Используйте только доверенные проекты и провайдеров. Перед обновлением проверьте [совместимость хранилища](docs/guide.ru.md#переход-на-формат-6).

## Первый запуск

Установите последнюю стабильную версию на macOS или Linux (включая WSL 2). Выполните блок целиком в Bash или Zsh.

```sh
url=https://github.com/AlexanderGureev/autopilot/releases/latest/download/install.sh
installer=$(curl -qfsSL --proto '=https' --proto-redir '=https' \
  --connect-timeout 10 --max-time 60 "$url") &&
printf '%s\n' "$installer" | sh &&
export PATH="$HOME/.local/bin:$PATH" &&
autopilot --version
```

Скачайте примеры и запустите [developer](examples/developer). Нужны Git и Python 3, модель не нужна.

```sh
git clone --depth 1 https://github.com/AlexanderGureev/autopilot.git
cd autopilot/examples/developer
autopilot run --workflow developer --input prompt=Hello
```

Откроется экран с ходом работы. Шаг `describe` выполняется около пяти секунд, затем экран закроется, а в терминале останется `title = "Hello"`.

Теперь запустите две команды по порядку. Перейдите в [examples/checks](examples/checks) командой `cd ../checks`. Если установлен только CLI, [создайте два файла в пустой папке](docs/guide.ru.md#первый-запуск).

```sh
autopilot plan --workflow checks
autopilot run --workflow checks
autopilot status --workflow checks
```

`plan` покажет `format → test`. Обе команды просто печатают свои имена. **✓ Completed** означает, что обе прошли. Чтобы подключить свои проверки, замените `argv` в [autopilot.toml](examples/checks/autopilot.toml). Порядок задаёт `after` в [workflows/checks.toml](examples/checks/workflows/checks.toml).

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
