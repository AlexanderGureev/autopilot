# Autopilot

**Autopilot — универсальный инструмент для описания и автоматизации процессов.**

Соберите **команды, скрипты, ИИ-агентов и согласования с людьми** в один процесс. Опишите его один раз в TOML и запускайте локально одной командой из терминала.

Autopilot проверяет план, следит за порядком шагов и передаёт результаты между ними. Вам не нужно вручную запускать каждую программу и копировать данные. Независимые шаги можно выполнять параллельно, а готовый процесс использовать как шаг в другом.

## Что можно автоматизировать

| Процесс | Как он работает |
| --- | --- |
| Обработка данных | Один скрипт проверяет CSV-файлы. Если всё в порядке, второй удаляет дубликаты, а третий строит сводку. |
| [Подготовка отчёта](examples/article/workflows/report.toml) | Агенты собирают материалы, пишут текст и проверяют факты. Программа экспортирует отчёт только с вашего согласия. |
| [Разработка](examples/development/workflows/implement-heavy.toml) | Агент пишет код. Два рецензента параллельно проверяют изменения. После успешных проверок Autopilot обновляет локальную ветку Git. |

## Установка

Готовые сборки для macOS и Linux с glibc (ARM64 и x86-64) работают без Rust и Cargo. На Windows выполните эти же команды в терминале Linux внутри [WSL 2](https://learn.microsoft.com/ru-ru/windows/wsl/install).

```sh
curl -fsSL --proto '=https' https://github.com/AlexanderGureev/autopilot/releases/latest/download/install.sh | sh
export PATH="$HOME/.local/bin:$PATH"
autopilot get
```

Установщик проверит SHA-256 архива и положит CLI в `~/.local/bin`. Повторите команду с `curl` для обновления. [Установка вручную и сборка из исходников](docs/guide.md#установка-и-первый-запуск).

## Первый запуск без Git и ИИ

Примеры входят в [архив выпуска](https://github.com/AlexanderGureev/autopilot/releases/latest) и исходники. Из корня распакованного архива или репозитория выполните следующие команды.

```sh
cd examples/checks
autopilot plan --workflow checks
autopilot run --workflow checks
autopilot status --workflow checks
```

`plan` покажет порядок `format → test` без запуска команд. `run` выполнит оба шага, а `status` покажет **✓ Completed**. В этом [примере](examples/checks) команды просто печатают свои имена.

## Как связать шаги

В [autopilot.toml](examples/article/autopilot.toml) вы описываете доступные действия, а в `workflows/<имя>.toml` задаёте связи и условия. Вот последний шаг [подготовки отчёта](examples/article/workflows/report.toml).

```toml
[[nodes]]
id = "export"
uses = "project.export@1"
inputs.document = { from = "approve.subject" }
```

Строка `inputs.document` задаёт и источник документа, и порядок действий. Экспорт дождётся вашего согласия и получит именно ту версию, которую вы одобрили.

Посмотреть весь план без вызова моделей можно командой `autopilot plan --workflow report` в папке `examples/article`.

[Руководство](docs/guide.md) · [Готовые примеры](examples) · Справка в терминале — `autopilot get`
