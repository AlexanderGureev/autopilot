![Autopilot — один файл, весь процесс. Скажите агенту словами, какой нужен процесс: агенты и скрипты сделают работу, а вас позовут только с блокирующим вопросом.](docs/assets/banner.webp)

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

Готовые сборки для macOS и Linux с glibc (ARM64 и x86-64) работают без Rust и Cargo. Запустите команды в Bash или Zsh. На Windows используйте терминал Linux внутри [WSL 2](https://learn.microsoft.com/ru-ru/windows/wsl/install).

```sh
installer=$(curl -qfsSL --proto '=https' https://github.com/AlexanderGureev/autopilot/releases/latest/download/install.sh) &&
printf '%s\n' "$installer" | sh &&
export PATH="$HOME/.local/bin:$PATH" &&
autopilot get
```

Установщик проверит SHA-256 архива и положит CLI в `~/.local/bin`. Если этого каталога нет в `PATH`, он покажет команду для настройки оболочки. Для обновления повторите весь блок. [Установка вручную и сборка из исходников](docs/guide.md#установка-и-первый-запуск).

## Первый запуск без Git и ИИ

Примеры входят в [архив выпуска](https://github.com/AlexanderGureev/autopilot/releases/latest) и исходники. Из корня распакованного архива или репозитория выполните следующие команды.

```sh
cd ./examples/checks &&
autopilot plan --workflow checks &&
autopilot run --workflow checks &&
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

[Руководство](docs/guide.md) · [Готовые примеры](examples) · [Лицензия MIT](LICENSE) · Справка в терминале — `autopilot get`
