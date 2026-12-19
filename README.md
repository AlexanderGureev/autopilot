![Autopilot — один файл, весь процесс](docs/assets/banner.webp)

# Autopilot

Autopilot — локальный инструмент командной строки для запуска скриптов и ИИ-агентов по общему плану. Вы описываете в TOML, как связаны шаги и где нужно ваше согласие. Autopilot проверяет план, может выполнять независимые шаги параллельно в пределах лимитов и передаёт результаты дальше.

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

Начните с `autopilot get`. Установленный CLI содержит руководство и файлы примеров. В пустой папке выполните `autopilot get examples checks`, создайте каталог `workflows` и сохраните оба TOML по указанным путям, без строк с метками. Если у вас уже есть репозиторий или распакованный [архив выпуска](https://github.com/AlexanderGureev/autopilot/releases/latest), перейдите в `examples/checks`.

В папке с `autopilot.toml` проверьте план. После проверки запустите пример и посмотрите результат.

```sh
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

## Три рабочих примера

В отдельной папке откройте карточку и сохраните перечисленные файлы. Там же приведены требования к программам, команды для прав доступа и разбор первого отказа.

- Разработчику — `autopilot get examples developer` для ручных и файловых входов и `autopilot get examples generate` для поставки скриптом без модели. В Git сравните вклад задания через inspect и серию через status. Сохраните итог до clean. Применение к своей ветке выполняет владелец.
- Исследователю — `autopilot get examples research`. Два анализа читают один документ, экспорт ждёт согласия на конкретный отчёт.
- Архитектору — `autopilot get examples drawings`. Сохраните отдельные отчёты по SVG и PDF, затем замените повреждённый PDF в остановленной очереди.

[Разбор маршрутов и результатов](docs/guide.md#три-рабочих-примера)

## Что попробовать дальше

Для очереди в обычной папке можно дважды выполнить `ap add --workflow checks`, проверить `ap plan` и запустить обе задачи через `ap run`. Каждая получит отдельный каталог. Входы задаются по имени, например `--input topic=архитектура`. Для очереди с деревьями Git укажите `queueWorkspace = "git"` в `[execution]`. См. [очередь и именованные входы](docs/guide.md#локальная-очередь-и-входы) и [переход на формат 6](docs/guide.md#переход-на-формат-6).

`autopilot get commands` перечислит команды. Для любой из них доступны `autopilot КОМАНДА --help` и `autopilot get КОМАНДА`. Файлы примеров можно получить через `autopilot get examples` без Git и моделей.

- [Пакет документов](examples/documents) — импорт из папки, частные копии и [сохранение результата после запуска](docs/guide.md#источники-и-документы).
- [Коммит запуска без моделей](examples/generate) — как подключить проверку и получить SHA через `ap get examples generate`. Порядок [сравнения и применения](docs/guide.md#результат-запуска).
- [Разработка без обязательных навыков](examples/implement/autopilot.toml) — как назначить спеку встроенному автору. Чистый TOML выдаёт `ap get examples implement --json | jq -erj '.data.files["autopilot.toml"]'`.
- [Спеки формата 1](docs/guide.md#приёмка-результата) — поля `depends` и `ownerCriteria`, [чтение и внешняя сдача без модели](examples/specs) через `ap get examples publish`.
- [Собственная проверка](examples/page/workflows/page.toml) — как подключить локальный скрипт с `check = true` к снимку автора. Все файлы и условия запуска есть в `ap get examples page`.
- [Разработка с ревью](examples/development/workflows/implement-heavy.toml) — как проверить код перед приёмкой в результат запуска.
- [Составление графа](docs/guide.md#составление-графа) — как передавать данные между шагами и вкладывать один процесс в другой.
- [Наблюдение и продолжение](docs/guide.md#наблюдение-и-продолжение) — как посмотреть ход работы, ответить на вопрос и продолжить запуск после сбоя.

[Руководство](docs/guide.md) · [Архитектура и расширение графа](docs/architecture.md) · [Все примеры](examples) · [Лицензия MIT](LICENSE) · Справка в терминале — `autopilot get`
