+++
format = 1
state = "completed"
+++

# 061-n3e7n. Обновление CLI без потери закреплённых запусков: лог

2026-12-25

Зависимость `059-sst9t` подтверждена в базовом коммите `b9e39b5ffad8fb3641df8b778923b2e96ba8ed42` (`spec/archive/059-sst9t-dynamic-foreach.md` и `spec/archive/059-sst9t-dynamic-foreach-log.md`, `state = "completed"`). Внешняя сдача, `ownerCriteria = []`.

## Что сделано

### Этап 1. Воспроизведение дефекта разбора чужой сводки

- На неизменённом коде воспроизведена поломка `history` и адресного предпросмотра `clean` при переименовании поля `waits` -> `waitDetails` во второй сборке (`0.0.1-nightly.1`): `status --run ID` вернул `succeeded` (`waitDetails` присутствует), `history` вернул `state = null` (`The pinned build sent a summary of an unknown form`), а `clean --run ID --dry-run` отказал с кодом 1 и `error.code = "storage"`.

### Этап 2. Общий формат 8, проверка комплекта среды и установщик

- `src/app.rs`: `FORMAT = 8`; добавлены `Build::parse_version` и `Build::valid` (единый источник правил проверки версии и SHA-256 сборки); в `local()` проверка существования `autopilot` переведена на `symlink_metadata()` (исключён обход запрета симлинка через битую ссылку).
- `src/app/environment.rs`: добавлена структура `Kit` (`resolve`, `check_state`, `check_builds`, `bind`, `bind_state`, `mark_database`), связывающая `state/autopilot` и `share/autopilot` файлами привязки `kit` формата 8 и маркером `database` без открытия SQLite.
- `src/storage.rs`: добавлены единые `check_environment()`, `check_sqlite_header()` (проверка 100-байтного заголовка SQLite без открытия базы и восстановления чужого журнала, проверка сигнатуры/параметров страницы/кодировки/зарезервированных байтов и `user_version == 8`) и `check_leftover_state()` (обнаружение материалов, `.access`, `.new-*`, `.clean-*` и журналов SQLite без `runs.sqlite3`); в `SCHEMA` поля `history(run, seq)` и `deliveries(run, key)` закреплены как `NOT NULL`; в `entries()` добавлена проверка `a.build.valid()` и непустого `repository_id`; `Database::open()` при `Use::Create` связывает `kit` и отмечает `database`.
- `src/storage/cleanup.rs`: в `pending()` усилена проверка квитанции удаления (`version > 0`, `created > 0`, абсолютный `workspace`, `build.valid()`).
- `src/git.rs`, `src/git/cleanup.rs`: внешняя форма квитанции Git закреплена как `(run, attempt, payload)` — в `git.rs` полезная нагрузка `(phase, result)` вынесена в третий элемент, а `git/cleanup.rs` проверяет заголовок `(String, String, IgnoredAny)` и принадлежность по `run == id` и `key(&attempt)`.
- `tools/install.sh.in`: выбор `state_dir` приведён к правилам CLI для абсолютного `XDG_STATE_HOME` с учётом ссылок на стандартные каталоги; в `internal-install` передаются `XDG_DATA_HOME` и `XDG_STATE_HOME` при сохранении полной изоляции `curl` и `--version`; обновлена ссылка на формат 8 (`#moving-to-format-8`).

### Этап 3. Проверка кандидата обновления, SHA-256 бинарника, общая сводка и освобождение сборок

- `src/installation.rs`: `version()` переведён на `Build::parse_version`; в `lease()` добавлена проверка SHA-256 самого исполняемого файла (защищает `open`, `running`, повторное использование в `save` и `selected`); в `Invocation` добавлен вариант `Damaged(Message)` при несовпадении SHA-256/метки/версии у запущенной копии из `versions/` (исключает работу со своим запуском и создание новых запусков, сохраняя доступ к соседним); добавлена `check_candidate()` (строгая проверка кода 0, единственного JSON 2 ответа `"get"` без `error` и целого `data.storageVersion == 8`, раздельная диагностика несовместимого формата с каналом/выпуском/обоими номерами и сбоя пробы/неверного ответа без догадок и без старого совета ждать выпуск); в `install()` проверка `dest` выполняется до `prepare()` и создания `versions/`/`kit`; упрощена ошибка распаковки `tar`.
- `src/app/history.rs`: введён узкий общий контракт `Facts` (`Counts`, `Task`, `Accepted`, `Series`, `Facts::from_summary`, `tasks`, `independent`) без `deny_unknown_fields`, игнорирующий несвязанные поля подробного `status`; в `state()` добавлены проверки `storageVersion == 8`, эквивалентности `entry.closed == (succeeded | cancelled)`, допустимости `queued` только для открытой очереди, `active == (!closed && !queued)`, точного совпадения области, дайджестов артефактов, непустых ключей `unknown`, уникальности и поколений/SHA принятых Git-задач/аудитов, исключения `independent` из серии и сохранения планового `order` при пустой серии.
- `src/process/transfer.rs`: `status()` разбирает `Reply.data` в `app::history::Facts` без утечки частного ответа и stderr.
- `src/app/cleanup.rs`: `Results::of`, `Check::Saved` и `clean()` переведены на `app::history::Facts` (`Results::of` учитывает независимые коммиты по `summary.independent()` для заданий и аудитов); прогноз `preview.builds` считается по `plan` и при пустой истории, фактическое освобождение `result.builds = builds(None)` выполняется при каждой очистке, включая пустую историю после `cancel --clean`.
- `src/main.rs`: `InternalInstall` и `update()` вызывают `storage::check_environment()`; `Help` и `Get` выполняются без `installation::running()` (сохраняя доступ к `--version` и `get status --json` при любой ошибке состояния или сборок); `Client::owner_status` проецирует собственную сводку в `Facts` без хранения второй копии; обработан `Invocation::Damaged` в `pin` и `read_source`.
- `locales/ru/messages.toml`: добавлены переводы всех новых шаблонов и удалены три устаревших.

### Этап 4. Документация, справка, переводы и правила выпуска

- `AGENTS.md`, `README.md`, `README.ru.md`, `skills/autopilot/SKILL.md`: обновлены раздел «Статус», ссылки на переход на формат 8 и описание времени жизни закреплённой сборки.
- `docs/guide.md`, `docs/guide.ru.md`: переписан раздел перехода на формат 8 и отката в том же `HOME` (с сохранением файловых систем, inode, всех рабочих и XDG-путей и регистраций Git-деревьев); разъяснены срок жизни сборок, случай канала прежнего формата и восстановление сборки с учётом `XDG_DATA_HOME` и изоляцией обоих корней XDG во временном `HOME`.
- `docs/architecture.md`, `docs/release.md`: зафиксированы граница общего формата 8 и частных данных, проверка комплекта и SHA-256, разделение частных и общих изменений в правилах выпуска и обязательная двусторонняя проверка передачи, сводки и завершения очистки.
- `locales/{en,ru}/{guide.txt,commands.toml}`: обновлены тексты `update`, `clean` и встроенного руководства; сверен `docs/index.html`.

### Этап 5. Тесты и прогон перехода

- `tests/simulation.rs`: обновлены ожидания `storageVersion == 8`.
- `tests/update.py`: расширены проверки форматов 6, 7, 9, повреждённой сигнатуры с `user_version = 8`, материалов без базы и файла вместо каталога состояния (с проверкой неизменности файлов/журналов/ссылок и доступности `--version`/`get status --json`/`get update`), базы только в `XDG_STATE_HOME`, чистой установки с обоими XDG через ссылки на стандартные каталоги, обновления до первого запуска, совпадения путей с CLI и различения несовместимого выпуска, сбоя пробы и некорректного ответа в тексте и JSON.
- `tests/pinned.py`: в `variant()` переименован `waits` -> `waitDetails`, сделаны несовместимыми частные квитанции `deliveries` (`{"v2":...}`), процессов (`attempts/*/result`) и Git (`git/<hash>` с объектом в третьем элементе), сохранено плановое `order` при пустой серии, добавлена сборка `alternate_clone` той же версии с другими байтами; добавлены `cross_build_private_and_cleanup()` и проверки подменённого исполняемого файла той же версии в `safety()`.
- В изолированной среде без сети пройдены буквальные команды перехода и отката из `docs/guide.md` между реальной сборкой формата 7 (`1.5.9` из `HEAD`) и сборкой формата 8 с живым зарегистрированным деревом Git, а также обычное обновление и восстановление сборки при заданных `XDG_STATE_HOME` и `XDG_DATA_HOME`.

### Исправления

- `docs/guide.md`, `docs/guide.ru.md`: блоки команд перехода (`move_aside`) и отката (`swap_back`) обёрнуты в подоболочку `( set -eu ... )`, а проверки `test ! -e ... && test ! -L ...` связаны с `mv` через `&&` для безопасного выполнения в интерактивной оболочке.
- `src/storage.rs`, `tests/update.py`: в `inspect_environment()` проверка `kit.state.symlink_metadata()` и типа каталога перенесена до обращения к `runs.sqlite3` (возвращает `{path}: expected a directory.` со ссылкой на `docs/guide.md` вместо голой `ENOTDIR`), удалена недостижимая проверка из `check_leftover_state()`, добавлен регрессионный кейс `state-file` в `tests/update.py`.
- `tests/pinned.py`: в `variant()` убраны повторная сборка `ap-fixture` с `--features pinned-fixture` и лишнее `shutil.copy2`.

## Отступления и находки

- В `tests/pinned.py` `first_commit()` держит `BEGIN EXCLUSIVE` на `runs.sqlite3` во время `ap update`, чтобы проверить порядок блокировок сборщика сборок. Привязка комплекта вынесена в симметричные файлы `kit` в `share/autopilot/` и `state/autopilot/` (плюс маркер `share/autopilot/database`) вместо таблицы в SQLite: `check_environment()` вообще не открывает SQLite, не конкурирует за блокировки с живыми процессами и сохраняет исходную схему из 4 таблиц `runs.sqlite3`.

## Ревью

Независимый подагент `independent-code-reviewer` (свежая сессия без контекста, только чтение) проверил весь дифф относительно `b9e39b5ffad8fb3641df8b778923b2e96ba8ed42`, лог, границы владения, общий формат 8 и отсутствие второго пути выбора или очистки.

- Непроверенные `test`-защиты без `set -eu` и `&&` в блоках `move_aside` и `swap_back` (`docs/guide.md`, `docs/guide.ru.md`): исправлено.
- Обращение к `runs.sqlite3` до проверки типа `state/autopilot` и недостижимая ветка `!meta.is_dir()` в `check_leftover_state` (`src/storage.rs`): исправлено.
- Лишняя пересборка `ap-fixture` и мёртвое копирование `shutil.copy2` в `variant()` (`tests/pinned.py`): исправлено.

Самопроверка подтвердила остановку обновлённых `move_aside` и `swap_back` в `/bin/sh -c` без `-e` при наличии существующих резервных путей (без перезаписи и вложения), прохождение `state-file` в `tests/update.py` и сокращение сборок в `tests/pinned.py`.

## Готовность

1. Установщик, XDG, повреждённая среда и разбор пробы кандидата — `python3 -B -I tests/update.py "$CARGO_TARGET_DIR/debug/autopilot" macos-arm64` прошёл с выводом `Update OK macos-arm64 1.6.0 999.0.10`: проверены отказ установщика, `update` и адресного чтения без изменения файлов, журналов SQLite и ссылок при форматах 6, 7, 9, испорченной сигнатуре с сохранённым номером 8, материалах без базы и файле вместо каталога состояния; доступность `--version`, `get status --json` (`storageVersion = 8`) и `get update`; база только в `XDG_STATE_HOME`; чистая установка с обоими XDG через ссылки на стандартные каталоги, обновление до первого запуска и совпадение путей с CLI; различение несовместимого выпуска, сбоя пробы и некорректного ответа в тексте и JSON.
2. Воспроизведение `waits`, частные квитанции и противоречивый ответ владельца — сначала воспроизведены потеря состояния в `history` (`None`) и отказ `clean --run ID --dry-run` (`error.code = "storage"`) при переименовании `waits` -> `waitDetails` на исходном коде; затем в `tests/pinned.py` (в составе `cargo test --locked --offline --test integration`) подтверждены двусторонние чтение, продолжение и очистка с несовместимыми планами, событиями, квитанциями `deliveries`, `attempts/*/result` и `git/<hash>` без перезаписи чужих данных, сохранение планового `order` при пустой серии, изоляция противоречивого ответа `running` + `active=false` для закрытой записи в `history`/`clean` без утечки stdout и stderr.
3. Передача, конкуренция первой записи и подмена бинарника той же версии — в `tests/pinned.py` (`first_commit`, `direct`, `queue`, `transfer`, `safety`, `workspaces`, `reused_artifacts` в составе `cargo test --locked --offline --test integration`) подтверждены смена канала с активным `watch`, работающим исполнителем и ожидающей очередью, гонка первой записи, различение устаревшей правки и чтения прогресса, сохранение покрытия INV-025 (симуляция `recovery`, `operator`, `queue-edits`, `documents`), отказ при замене исполняемого файла той же версии с другими байтами и неизменной меткой `owner` (как со стороны другой сборки, так и при совпадении метки с текущей сборкой), доступность соседних запусков и восстановление точной копии.
4. Смешанная история, защита сборок, `cancel --clean` и Git — в `tests/pinned.py` (`history`, `cross_build_private_and_cleanup`, `older_index`, `repositories`, `interrupted`, `restart` в составе `cargo test --locked --offline --test integration`) подтверждены освобождение бинарника только после последней ссылки двух проектов, отказ `update` при пустом другом `$XDG_STATE_HOME/autopilot` и сохранение бинарников при некорректном SHA-256 в индексе другого проекта с восстановлением доступа после возврата данных, `cancel --clean` последней очереди другой сборки (`cleanup.builds == []` до выхода владельца) -> прогноз `clean --dry-run` и освобождение через `clean` при пустой истории (плюс отложенное освобождение через `update`), предупреждения `preserve` о результате серии и независимом коммите между сборками, проверка принадлежности квитанций Git с разными телами и отказ при неверном ID, прерывание очистки до фиксации (возврат доступа через `status`) и после фиксации (завершение уборки без прежнего бинарника).
5. Переход и откат в изолированной среде, справка, ссылки и ревью — в изолированной среде без сети пройдены буквальные блоки перехода и отката из `docs/guide.md` между реальной сборкой формата 7 (`1.5.9` из `HEAD`) и сборкой формата 8 с живым зарегистрированным деревом Git (сохранены регистрации без `prunable`, версия и `status --run ID` после отката), а также обычное обновление и восстановление сборки при заданных `XDG_STATE_HOME` и `XDG_DATA_HOME`; проверены защитные `set -eu` и `&&` в `/bin/sh -c` без `-e`; проверены справка на обоих языках, схемы JSON, все ссылки и якоря в 8 документах; поиском по коду, тестам, документации, локалям и актуальным спекам исключены остатки заменённого поведения; независимое ревью `independent-code-reviewer` подтвердило границы владения и общего формата 8.

## Общая проверка проекта

`./tools/check` (с временным `CARGO_TARGET_DIR` вне дерева, удалённым после проверки) завершился с кодом 0: `cargo fmt --all -- --check`, `cargo check --locked --all-targets`, `cargo clippy --locked --all-targets -- -D warnings`, `Architecture OK (113 modules)`, `Locales OK (1029 phrases)`, `Site OK (2 languages)`, `Integration OK (child processes, SQLite recovery, Git worktrees)` (включая `Private materials OK`, `Program source OK`, `Git document lifecycle OK`, `Document lifecycle OK`, `Specs delivery OK`, `Examples OK`, `History and cleanup OK 0.0.1-nightly.1 1.6.0`, `Pinned runs OK 0.0.1-nightly.1 1.6.0`, `Workspaces OK`, `Notification receivers OK`, `Reused artifacts OK`) и `Simulation OK (63 scenarios, seeds 0..11, 42..45)`.

## Внешняя сдача

Кандидат готов для фиксации и приёмки Autopilot. Критериев для отдельного решения владельца нет (`ownerCriteria = []`). Спека перенесена в `spec/archive/061-n3e7n-pinned-storage.md` без изменения имени, байтов и режима `100644`. Индекс и HEAD (`b9e39b5ffad8fb3641df8b778923b2e96ba8ed42`) оставлены в исходном состоянии.
