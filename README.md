![Autopilot — один файл, весь процесс](docs/assets/banner.webp)

# Autopilot

Autopilot — локальный инструмент командной строки для запуска скриптов и ИИ-агентов по общему плану. Вы описываете в TOML, как связаны шаги и где нужно ваше согласие. Autopilot проверяет план, запускает независимые шаги параллельно и передаёт результаты дальше.

Например, при [подготовке отчёта](examples/article/workflows/report.toml) один агент проверяет текст, другой сверяет факты. После обеих проверок Autopilot запрашивает ваше согласие и передаёт на экспорт только одобренную версию.

## Установка

На macOS и Linux выполните весь блок в Bash или Zsh. На Windows используйте [WSL 2](https://learn.microsoft.com/ru-ru/windows/wsl/install).

```sh
url=https://github.com/AlexanderGureev/autopilot/releases/latest/download/install.sh
installer=$(curl -qfsSL --proto '=https' --proto-redir '=https' \
  --connect-timeout 10 --max-time 60 "$url") &&
printf '%s\n' "$installer" | sh &&
export PATH="$HOME/.local/bin:$PATH" &&
autopilot --version
```

## Первый запуск без Git и ИИ

Установщик добавляет только CLI. Выполните команды из корня репозитория или распакованного [архива с примерами](https://github.com/AlexanderGureev/autopilot/releases/latest).

```sh
cd examples/checks
autopilot plan --workflow checks
autopilot run --workflow checks
autopilot status --workflow checks
```

`plan` покажет порядок шагов без запуска. `run` выполнит сначала `format`, затем `test`. Оба шага просто печатают свои имена. Если в выводе `status` есть **✓ Completed**, оба шага завершились успешно.

## Как связать шаги

В [autopilot.toml](examples/checks/autopilot.toml) указаны команды, а в [workflows/checks.toml](examples/checks/workflows/checks.toml) — шаги и связи между ними.

```toml
[[nodes]]
id = "test"
uses = "project.test@1"
after = ["format"]
```

Строка `after = ["format"]` означает, что `test` начнётся только после успешного завершения `format`. Чтобы адаптировать пример под свой проект, замените вызовы `/bin/echo` в `autopilot.toml` своими командами.

## Что попробовать дальше

- [Разработка с ревью](examples/development/workflows/implement-heavy.toml) — как проверить код перед обновлением локальной ветки Git.
- [Составление графа](docs/guide.md#составление-графа) — как передавать данные между шагами и вкладывать один процесс в другой.
- [Наблюдение и продолжение](docs/guide.md#наблюдение-и-продолжение) — как посмотреть ход работы, ответить на вопрос и продолжить запуск после сбоя.

[Руководство](docs/guide.md) · [Все примеры](examples) · [Лицензия MIT](LICENSE) · Справка в терминале — `autopilot get`
