+++
format = 1
state = "completed"
+++

# 067-ynl3b. Один быстрый старт и проверка всей галереи: лог

2026-12-27

Зависимости подтверждены закрытыми парами в `spec/archive/` (`state = "completed"`) и реализацией в базовом коммите `158de3a`:
- `064-ynl3b`, `065-ynl3b`, `069-ls6rt`, `070-ls6rt` (и транзитивные `063-ynl3b`, `066-ynl3b`, `068-ls6rt`).

## Что сделано

### Этап 1. Порядок галереи и отображение на небольшом экране

- `src/app/demo/catalog.rs`: упорядочена регистрация `EXAMPLES` так, что десять демо следуют в итоговом порядке `feature`, `agents`, `issues`, `team`, `competitors`, `newsroom`, `invoices`, `recovery`, `git`, `conflict` (учебный `checks` остался первым в каталоге примеров без демо).
- `src/cli/examples/screen.rs`: добавлено поле `follow: bool` в `Screen`; при открытии, возврате и выборе `↑`/`↓` выбранная строка `› ` автоматически удерживается в видимой области на небольшом экране (включая вторую строку при переносе, когда `room >= 2`), а `PgUp`/`PgDn` снимают привязку для прокрутки описания карточки.
- `src/cli/examples/gallery.rs`, `locales/ru/messages.toml`: переключена навигация `list()` и `history()` на `screen.follow = true`; строка метаданных карточки (`timing`) собирается из непустых частей (`≈ {seconds} s`, программы, `Offline`, `Local simulator`, ответ), чтобы показ без внешних инструментов (`tools: &[]`) отображался без пустого разделителя.
- `tests/simulation.rs`, `tests/terminal/mod.rs`: добавлена проверка точного порядка 10 демо в `get demo` / `demo feature --help`, обновлены переходы стрелками в тестах галереи и добавлена проверка прокрутки к 10-му демо (`conflict`), видимости подсказки прокрутки и действий и сохранения выбранной строки после возврата на узком экране 38×14 в EN и RU.

### Этап 2. Единый быстрый старт на сайте, в README, руководствах, справке и навыке

- `tools/pages.py`: `EDITIONS["ru"]["setup"]` заменён на `"AUTOPILOT_LANG=ru "` (для EN — `""`), в `Site.check()` добавлена обязательная сверка первого блока ```` ```sh ```` в `README.md` и `README.ru.md` со сгенерированным `<kbd id="quickstart">` EN и RU страниц.
- `docs/index.html`, `docs/site.js`, `docs/style.css`, `locales/ru/site.toml`:
  - удалены скачивание второго архива `archive/refs/tags/v$version.tar.gz`, переход в `examples/checks`, перенаправление в `run.json` и соответствующие кадры/переводы;
  - введён единый блок для Bash и Zsh со штатным стабильным установщиком (`curl -qfsSL --proto '=https' --proto-redir '=https' --connect-timeout 10 --max-time 60`), проверкой `"$cli" demo feature --help` до открытия галереи (с диагностикой и командой `"$HOME/.local/bin/autopilot" --version` при отказе) и вызовом `"$cli" demo` (`AUTOPILOT_LANG=ru "$cli" demo` в RU без правки профиля);
  - до блока копирования вынесены требования среды (macOS/Linux/WSL 2, Python 3, Git только для `git`/`conflict`), предупреждение о локальных имитаторах и реальных файлах, предупреждение о переходе со старого формата и зависимость набора сюжетов от версии (`ap get demo`);
  - кадры быстрого старта заменены на реальную последовательность: `sh install.sh` → запуск `"$HOME/.local/bin/autopilot" demo` (список галереи) → нажатие `Enter` (`data-key="Enter"`) и выполнение `feature` (`4 of 4 steps`, `repair 1`);
  - кнопка `#clipboard` получила видимый текст (`Copy` / `Копировать`), согласованные `aria-label`/`title` и статус `#copied`; при `prefers-reduced-motion: reduce` сразу показываются все шаги и заголовки без анимации, `#replay` воспроизводит всю последовательность заново; в `#resume` добавлена явная пометка браузерной иллюстрации; под терминалом объяснены повторный запуск `ap demo`, полный путь и случай занятого `ap`; в блоке `04` оставлена опора на `ap get demo`, `ap demo NAME`, `ap get examples NAME`, `./bin/demo-env` и предупреждение о расходах при подключении реальных моделей в копии.
- `README.md`, `README.ru.md`, `tools/locales.rs`: синхронизирован единый копируемый блок EN/RU, требования до копирования, описание галереи, `./bin/demo-env` для `agents`/`conflict` (включая продолжение после выхода) и предупреждение о расходах для копии с Codex/Claude; в `tools/locales.rs` добавлена нормализация локализованного первого блока README с сохранением строгой сверки всех команд и всех остальных блоков.
- `docs/guide.md`, `docs/guide.ru.md`, `locales/{en,ru}/guide.txt`, `locales/{en,ru}/commands.toml`, `skills/autopilot/SKILL.md`: синхронизированы первый запуск, порядок 10 демо, просмотр плана, возврат, повтор, результаты, копирование, безопасные команды `./bin/demo-env` для `agents`/`conflict` и предупреждение для реальных моделей; самостоятельная установка без демо и учебный `checks` сохранены.
- `art/demo.tape`, `docs/assets/demo.gif`, `docs/assets/demo.ru.gif`, `art/README.md`, `docs/release.md`: обновлена запись реальной галереи (10 демо, запуск `feature`, план `agents`, запуск `issues`, возврат к проверенному `tasks.py`) в EN и RU; инструкции проверки в `art/README.md` и `docs/release.md` приведены в соответствие с новым быстрым стартом.

### Этап 3. Расширение автоматических проверок

- `tests/release.py`: расширена `quickstart()` — проверяется совпадение EN/RU блоков сайта и `README.md`/`README.ru.md`, отсутствие старых ссылок (`archive/refs/tags`, `examples/checks`, `run.json`), работа в Bash и Zsh через реальный PTY (`pty.openpty`) при чистом PATH, занятых именах `ap` и `autopilot` на PATH и каталоге без прав записи (`0555`), передача клавиш, отсутствие правок профиля оболочки, остановка при сбое `curl` и `install.sh` без вызова постороннего/прежнего CLI, отказ на имитации старого Latest (без вызова `demo` и создания `./autopilot-demo`, с причиной и `--version`) и открытие галереи для Latest с отличающимся подмножеством сюжетов.
- `tests/examples.py`: добавлена `gallery_delivery()` (выполняется и в обычном прогоне, и при `installed_home` из `tools/check-install`) — проверяет регистрацию и точный порядок 10 демо в `get demo`, `demo feature --help` и `get examples`, полноту файлов/байтов/прав относительно исходников и архива, запуск каждого демо из постороннего каталога без установленных модельных клиентов (`claude`, `codex`, `agy`, `opencode2`), запуск 8 не-Git демо без `git` на PATH и совпадение файлов и начального плана с самостоятельной копией по инструкции карточки.

### Исправления

- `tools/pages.py`: по итогам ревью заменён молчаливый `if readme.is_file():` на явный `if not readme.is_file(): raise FileNotFoundError(readme)`.
- `docs/style.css`: по итогам ревью удалено перекрывавшее `, #clipboard:hover` из строки `#replay:hover`, чтобы действовало `#clipboard:hover { color: var(--orange); }`.
- `docs/architecture.md`: при прогоне локальной сборки архива `./tools/release` (Критерий 1) обнаружена ссылка `[architecture check](../tools/architecture.rs)` (из `063-ynl3b`), выходящая за пределы архива выпуска; заменена на встроенный код `` `tools/architecture.rs` `` по аналогии с `tools/locales.rs` в том же документе.
- `tests/integration.rs`: обновлена `quickstart()` под новый блок быстрого старта (декодирование HTML-сущностей из `<kbd id="quickstart">` для EN и RU и проверка остановки при отказе загрузки `install.sh` без вызова уже установленного CLI и без изменения каталога проекта).

## Отступления и находки

- При прогоне `./tools/release` в рамках Критерия 1 выявлена предсуществовавшая в `docs/architecture.md:73` относительная Markdown-ссылка `../tools/architecture.rs`, блокирующая упаковку архива (проверка `Links leave the archive`); исправлена на inline-код `` `tools/architecture.rs` ``.

## Ревью

Независимое ревью выполнено свежим read-only подагентом `Independent Code Reviewer` (`research`, сессия `2cb204ff-d993-44cb-b8d2-ba5cf7791063`) по полному диффу от `158de3a6` и всей 10-демо серии `e64663b..HEAD` (включая Критерий 6). Критических находок нет. Выявлены 2 существенные находки:

1. `tools/pages.py:128` (Принцип 8 / Принцип 12) — тихий пропуск сверки быстрого старта при отсутствии README (`if readme.is_file():`): исправлено (явный `FileNotFoundError`).
2. `docs/style.css:1367,1371` (Принцип 10) — старое правило `#replay:hover, #clipboard:hover { color: var(--paper); }` перекрывало `#clipboard:hover { color: var(--orange); }`: исправлено (удалено `, #clipboard:hover` из общего правила).

После исправлений и правок по итогам `./tools/release` и `./tools/check` выполнена самопроверка диффа и повторный полный прогон `./tools/check`.

## Готовность

1. **Копируемый путь работает с реальным терминалом** —
   - `tests/release.py::quickstart()` (в составе `./tools/check` и отдельно `python3 -B -I tests/release.py`): проверены сгенерированные EN/RU страницы и `README.md`/`README.ru.md` в Bash и Zsh через `pty.openpty()` при чистом PATH, занятых `ap` и `autopilot`, каталоге `0555`, без скачивания архива исходников, без правки профиля, при отказе `curl` и `install.sh`, при имитации старого Latest (без вызова `demo` и создания `./autopilot-demo`, с причиной и `--version`), и при Latest с подмножеством `feature, issues`.
   - Локальный выпуск в изолированной копии по `docs/release.md` (без публикации): `./tools/release` (`autopilot-macos-arm64.tar.gz`, `v1.6.0`), `./tools/release-assets prepare macos-arm64`, `./tools/check-install macos-arm64` — всё успешно (`CHECK_INSTALL_OK: macos-arm64 v1.6.0`). На этом реальном `dist/install.sh` и `dist/autopilot-macos-arm64.tar.gz` с подставным `curl` выполнены сами скопированные блоки из `index.html`, `ru/index.html`, `README.md` и `README.ru.md` в `/bin/bash` и `/bin/zsh` в реальном PTY при чистом PATH, занятых `ap`/`autopilot` и каталоге `0555`: в каждом из четырёх прогонов (`en/bash`, `en/zsh`, `ru/bash`, `ru/zsh`) скачались только `install.sh` и `autopilot-macos-arm64.tar.gz`, открылась галерея в нужном языке без правки профиля, нажатие `Enter` запустило и довело `feature` до `Completed` / `Завершено`.
2. **Страница и запись показывают доступное поведение** —
   - `./tools/landing --check` — `Site OK (2 languages)` (включая побайтную сверку `README.md` и `README.ru.md` с `<kbd id="quickstart">` EN и RU).
   - Локальная проверка в реальном headless Google Chrome (CDP) на `/` и `/ru/` на широком (1440×900), мобильном (390×844) экране и в режиме `prefers-reduced-motion: reduce`: 0 ошибок консоли и страницы, 0 горизонтального переполнения, проверены активация глав, `#replay` и `#clipboard` с клавиатуры (`Enter`), совпадение содержимого буфера обмена с `README.md`/`README.ru.md`, смена статуса (`Copied`/`Скопировано`), читаемость всех команд при отключённой анимации. Снимки широкого, мобильного (включая блок терминала и подвал) и reduced-motion экранов визуально осмотрены и сверены с реальным терминалом.
   - Перезаписаны `docs/assets/demo.gif` и `docs/assets/demo.ru.gif` через `vhs art/demo.tape` на релизной сборке; извлечённые кадры обеих записей визуально осмотрены (10 демо, запуск `feature`, план `agents`, запуск `issues`, возврат к проверенному `tasks.py`).
   - Поиск `rg -n 'archive/refs/tags|example\.tar\.gz|run\.json|autopilot-demo' docs/ locales/ README* skills/ art/ tools/ tests/ spec/draft/ spec/actual/` подтвердил отсутствие остатков старого обязательного быстрого старта (остались только пример `jq` в руководстве, автономная проверка `checks` в `tools/check-install`, негативные регрессионные тесты и сама постановка/лог).
3. **В установке доступны все десять проектов** — `tests/examples.py::gallery_delivery()` (в составе `./tools/check` и `./tools/check-install macos-arm64` на установленном бинарнике и релизном архиве `autopilot-macos-arm64.tar.gz`: `Installed routes OK (..., all 10 gallery demos)`, `Examples OK`). Проверены регистрация и точный порядок 10 демо в `get demo`, `demo feature --help` и `get examples`, совпадение всех файлов, байтов и прав с исходниками и архивом, запуск всех 10 из постороннего каталога без модельных клиентов (`claude`, `codex`, `agy`, `opencode2`), работа 8 не-Git демо без `git` на PATH и совпадение файлов и начального плана с самостоятельными копиями по инструкциям карточек.
4. **Знакомство укладывается в один короткий сеанс** — живой PTY-сеанс в чистом `HOME` на установленной релизной сборке `ap` (`macos-arm64 v1.6.0`, без исходного репозитория):
   - `0.4s` — открытие `ap demo` (10 демо, выбрана `feature`), `0.5s` — старт `feature` по `Enter`, `2.6s` — выход в список (`q`, работа идёт в фоне), `2.7s` — просмотр проверенного плана `agents` (`p`), `4.4s` — старт `agents` до вопроса автора;
   - **`14.0s` (время до первого результата)** — `feature` завершилась в фоне, открыты история (`h`), итог и проверенный `tasks.py` (`f`);
   - `21.9s` — ответ автору афиши (`Saturday in Clay`), автоматический повтор проверки после HTTP 429, просмотр `flyer.md` (`f`); `22.0s` — сохранение копии `autopilot-agents` (`c → Enter`, с `./bin/demo-env`); `22.7s` — выход (`q`); `23.0s` — повторный вход, открытие истории `feature` и старт повтора (`Enter`);
   - **За первые две минуты (`88.7s` на весь сеанс)** пройдены и все оставшиеся 8 показов из установленной версии: `issues` (`30.0s`), `team` (`36.9s`), `competitors` (`42.7s`), `newsroom` (`50.7s`), `invoices` (`60.3s`), `recovery` с подтверждённой остановкой `s → Enter` (`64.0s`) и сверкой/повтором (`66.8s`), `git` со сравнением серии и отдельного коммита `J3` + `support.patch` (`76.9s`), прокрутка к 10-му демо `conflict` на небольшом экране 80×14 с видимым выбором, индикатором прокрутки и действиями (`77.4s`), и завершение `conflict` с `["email","sms","push"]` (`88.0s`).
5. **Одиннадцатый показ добавляется данными** — на отдельной временной копии проверяемых исходников с временным `CARGO_TARGET_DIR` вне дерева включён `checks` в галерею правкой ровно 3 файлов (`src/app/demo/catalog.rs`, `locales/en/examples.toml`, `locales/ru/examples.toml`) без изменения логики, CLI/TUI, Core, адаптеров, установщика, упаковки и анализатора. Проверено: `cargo build --locked --offline`, `cargo run --locked --offline --quiet --example architecture` (`Architecture OK (119 modules)`), 11 демо в `get demo --json` и справке (`checks`), `ap demo checks --json` (`succeeded`, `format → test`), а также в PTY с пустым `PATH=""` (без Python, Git и моделей): 11-я строка в списке (`≈ 1 s · Offline`), план `format → test` (`p`, `g`), запуск (`Steps passed 2/2`), повтор (`Enter`) и копирование (`c → Enter`, `autopilot-checks`). Временные копии удалены; в основной поставке остались 10 показов и обычный пример `checks`.
6. **Общая граница выдержана** — подтверждено независимым ревью (`2cb204ff-d993-44cb-b8d2-ba5cf7791063`) по всей серии `e64663b..HEAD` и текущему дереву в сопоставлении с `docs/architecture.md`: `0` правок в `src/core/`, `src/development/`, `src/storage/`, `src/process/provider/`; единственный владелец каталога и логики демо — `src/app/demo.rs` с приватными `catalog.rs` и `files.rs`; параллельных реестров, обратных импортов, исключений `tools/architecture.rs`, специальных режимов демо и развилок по именам в общем исполнении нет.

## Общая проверка проекта

`CARGO_TARGET_DIR=/tmp/autopilot-067-target CARGO_NET_OFFLINE=true ./tools/check` завершился с кодом 0 (временный каталог сборки удалён после проверки):
- `cargo fmt --all -- --check` — OK
- `cargo check --locked --all-targets` — OK
- `cargo clippy --locked --all-targets -- -D warnings` — OK
- `Architecture OK (119 modules)`
- `Locales OK (1149 phrases)`
- `Site OK (2 languages)`
- `Integration OK (child processes, SQLite recovery, Git worktrees)` (включая `Examples OK`, `Pinned demo OK`, `Pinned runs OK`, `History and cleanup OK`, `Specs delivery OK`, `Git packages OK`, `quickstart` EN/RU, `release.py`, `terminal::gallery`)
- `Simulation OK (63 scenarios, seeds 0..11, 42..45)`

Предупреждение Git о смене LF на CRLF относится к временному файлу `spec/actual/010-label.md` из проверки окончаний строк в `tests/specs.py`.

Внешняя сдача: `ownerCriteria = []`, отдельных критериев приёмки владельца не назначено. Пара `067-ynl3b-demo-start.md` (без изменения имени, байтов и режима) и `067-ynl3b-demo-start-log.md` (`state = "completed"`) перенесена в `spec/archive/` для внешней приёмки версии. Индекс и `HEAD` не изменялись.
