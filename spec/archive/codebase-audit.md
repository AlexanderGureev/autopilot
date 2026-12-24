# Детальный технический аудит кодовой базы `autopilot`

**Срез кодовой базы:** коммит `a7fecf1` (тег `v1.5.0`), чистая рабочая копия, Rust edition 2024.  
**Дата аудита:** 2026-12-24.

> **Примечание о расположении файла:** отчёт сохранён в `spec/actual/codebase-audit.md` по запросу владельца. По [src/app/specs.rs:254-300](../../src/app/specs.rs#L254-L300) адаптер `specs` сканирует все `*.md` в `spec/actual/` и `spec/archive/` и пометит файл без формата `<ID>-<slug>.md` / `+++ format = 1` диагностикой в `ap available` (независимые спеки при этом не блокируются; аналогично в `spec/archive/` уже лежат `priorities.md` и `review-rounds.md`). Проверка переводов (`tools/locales.rs`) разрешает русский текст в каталоге `spec/`.

---

## Резюме и вердикт к публичному релизу

### Верифицированные метрики кодовой базы
- **Исходники `src/`:** 111 файлов `.rs`, **62 945 LOC**.
  - Симуляция и model checking (`src/simulation.rs` + `src/simulation/**`): **21 579 LOC (34.3% всего `src/`)**.
  - Рукописный VT100 TUI (`src/cli/watch.rs` + `src/cli/watch/**`): **5 075 LOC (8.1%)**.
- **Тестовые обвязки:** `tests/simulation.rs` — **4 217 LOC**, `tests/integration.rs` — **3 204 LOC**.
- **Бинарники (`target/`):** `release` (`opt-level = "s"`, `lto = "thin"`, `strip = true`) — **14 MB**, `debug` — **66 MB**.
- **Статические проверки и симуляция на чистом дереве:**
  - `cargo run --locked --offline --quiet --example architecture` → `Architecture OK (111 modules)`
  - `cargo run --locked --offline --quiet --example locales` → `Locales OK (962 phrases)`
  - `cargo test --offline --locked --test simulation` → `Simulation OK (63 scenarios, seeds 0..11, 42..45)`
  - `#![forbid(unsafe_code)]` соблюдается, `#[allow(...)]` в `src/`, `tools/`, `tests/`: **0 вхождений**.

### Общий вердикт
**Кодовая база НЕ готова к широкому публичному релизу без закрытия P0-блокеров.**

Сильная сторона проекта — детерминированный конечный автомат ядра, чёткая фиксация фактов в журнале, симуляция и model checking (`63` сценария). Однако слой взаимодействия с ОС, Git, SQLite, внешними провайдерами, терминалом и процедурой релиза содержит ряд P0/P1-дефектов, приводящих к:
- вечному зависанию драйвера и перманентно незавершаемым запускам (`opencode2`, `Gate::Reask`);
- поломке `ap clean` на обычных `local`- и `git`-запусках;
- отказу работать в легитимных репозиториях (Git LFS, `target/`, `*.pem`, симлинки, субмодули, `=======` в Markdown) и рабочих окружениях (корпоративные прокси, API-ключи в env, XDG-конфиги, NixOS/symlink `~/.local`, Linux `desktop`);
- поломке собственной документированной процедуры релиза (`docs/release.md`) и битым ссылкам в релизном архиве.

### Сводная карта проблем по критичности

| Приоритет | Кол-во блоков | Главные риски |
|---|---|---|
| **P0 (блокеры релиза)** | 9 | Зависание/клин `opencode2`; поломка `ap clean` + 5× SHA-256; denylist + Git LFS; `Phase::Seal` на бинарниках и `=======`; сломанный `docs/release.md` + битые ссылки в tarball; `env_clear()`/`env -i`; отказ на symlink `~/.local`; баги `Receipt::merge` и `Gate::Reask` |
| **P1 (серьёзные дефекты)** | 12+ | Деградация SQLite ($O(E \cdot A)$, $O(N^2)$, `busy_timeout(0)`); зависание `opencode2/history.rs` и порядок `--session`; хрупкий скрейпер `--help`; Intel Mac installer; Linux `desktop`; `ap answer --run` вне workspace; `EINTR`/`SIGWINCH` и `O_NONBLOCK`; противоречие `ap inspect` |
| **Архитектура / сложность** | 12 | Обход `tools/architecture.rs` через `main.rs`; дырявый `contract.rs`; 34.3% тестов в релизном бинарнике; `arbitrary_precision`-костыли; 80ms шторм TUI; двойное самохеширование 14 MB при старте; параноидальная модель угроз без реальной изоляции |

---

## 1. Критические ошибки и блокеры к публичному релизу

### 1.1. [P0] Серверные провайдеры (`opencode2`): вечное зависание драйвера/таймаута/`Drop` + перманентный клин запуска без `pid`
- **Файлы:**
  - [src/process/server.rs:43-71](../../src/process/server.rs#L43-L71), [L170-196](../../src/process/server.rs#L170-L196)
  - [src/process.rs:276](../../src/process.rs#L276), [L291-305](../../src/process.rs#L291-L305), [L347](../../src/process.rs#L347), [L423-444](../../src/process.rs#L423-L444), [L754-763](../../src/process.rs#L754-L763), [L835-847](../../src/process.rs#L835-L847)
  - [src/process/group.rs:213-235](../../src/process/group.rs#L213-L235), [L243-258](../../src/process/group.rs#L243-L258), [L290](../../src/process/group.rs#L290)
  - [src/app.rs:455-478](../../src/app.rs#L455-L478), [docs/architecture.md:119](../../docs/architecture.md#L119)
- **Дефект A — зависший `opencode2 serve` никогда не завершается принудительно:**
  1. `internal-guard` запускает `opencode2 serve --stdio ...` и блокируется в `child.wait()` ([server.rs:194](../../src/process/server.rs#L194)).
  2. При смерти драйвера или получении `done\n` функция `watch()` ([server.rs:43-71](../../src/process/server.rs#L43-L71)) шлёт `SIGKILL` только клиентской группе и закрывает `stdin`/`cancel`, **никогда не отправляя `SIGTERM`/`SIGKILL` серверу** (закреплено как дизайн в [docs/architecture.md:119](../../docs/architecture.md#L119)).
  3. `Processes::stop` ([process.rs:754-763](../../src/process.rs#L754-L763)) и `Group::kill` ([group.rs:213-235](../../src/process/group.rs#L213-L235)) убивают только клиентский `pgid` (`self.to_kill`). После выхода клиента `Running::poll` ([process.rs:430](../../src/process.rs#L430)) вызывает неблокирующий `guard.try_wait()?` и бесконечно возвращает `Ok(None)`. При срабатывании `AttemptTimeout` `stop()` выставляет `revoked = true`, после чего `remaining()` ([process.rs:291-305](../../src/process.rs#L291-L305)) возвращает `Duration::MAX`, а дальнейшие `stop()` — no-op.
  4. На `Ctrl-C` / завершении драйвера `Group::drop` → `Group::dismiss` ([group.rs:243-258, 290](../../src/process/group.rs#L243-L258)) безусловно зависает на `guard.wait()`. В `Processes::reconcile` ([process.rs:845](../../src/process.rs#L845)) живой сервер также навечно возвращает `Ok(None)`.
  5. Кроме того, `stderr` клиента и сервера направлен в `Stdio::null()` ([process.rs:347](../../src/process.rs#L347), [server.rs:192](../../src/process/server.rs#L192)), полностью скрывая причины сбоев сервера.
- **Дефект B — перманентный клин запуска при краше между `Event::Admit` и записью `pid`:**
  1. `Session::admit` ([app.rs:455-478](../../src/app.rs#L455-L478)) **сначала** коммитит `Event::Admit` в SQLite, и лишь затем запускает `Running::spawn`, который публикует файл `pid` в самом конце ([process.rs:276](../../src/process.rs#L276)).
  2. В `Processes::reconcile` ([process.rs:835-846](../../src/process.rs#L835-L846)):
     ```rust
     let Some((run, id, client, server)) =
         receipt::read::<(String, String, i32, i32)>(&pid).map_err(error)?
     else {
         return Ok(None);
     };
     ```
  3. Для обычных команд ([process.rs:847](../../src/process.rs#L847)) отсутствие `pid` корректно проходит дальше к проверке маркеров `pending`/`started`/`released` и завершает попытку через `Event::Reconciled`. Для серверного провайдера отсутствие `pid` навсегда возвращает `Ok(None)` — ни `resume`, ни `stop`, ни `retry` не могут вывести запуск из состояния `Running`.

### 1.2. [P0] `ap clean` перманентно ломается на реальных `local`- и `git`-запусках + 5× SHA-256 и $O(D \cdot F)$
- **Файлы:**
  - [src/app/materials.rs:537-598](../../src/app/materials.rs#L537-L598), [src/app/receipt.rs:21-27](../../src/app/receipt.rs#L21-L27), [src/app/cleanup.rs:247, 295](../../src/app/cleanup.rs#L247)
  - [src/storage/cleanup.rs:132-265](../../src/storage/cleanup.rs#L132-L265), [src/storage/materials.rs:203-206](../../src/storage/materials.rs#L203-L206), [L251-301](../../src/storage/materials.rs#L251-L301), [L375-406](../../src/storage/materials.rs#L375-L406)
  - [src/git.rs:1000-1030](../../src/git.rs#L1000-L1030), [src/git/cleanup.rs:118-180](../../src/git/cleanup.rs#L118-L180)
- **Суть проблемы:**
  1. **Symlink, hardlink, спецфайлы и не-UTF-8 в `local`-очередях:** `Manifest::scan` ([storage/materials.rs:251-301](../../src/storage/materials.rs#L251-L301)) сканирует весь рабочий каталог задачи `<state>/<run_id>/work/<job>-<gen>/`:
     - любой symlink/FIFO/socket (например, `.venv`, `node_modules/.bin/*`) → отказ (`"Check the link or special file in the materials"`);
     - любой hardlink (`st_nlink != 1`, стандарт для `pnpm`, `cargo`, `cp -l`) → отказ в `receipt::regular` ([app/receipt.rs:26](../../src/app/receipt.rs#L26));
     - любое не-UTF-8 имя файла → отказ в `known()` ([storage/materials.rs:203-206](../../src/storage/materials.rs#L203-L206)).
  2. **Уязвимый маркер владения в CWD задачи (`local`):** `.autopilot-owner` ([app/materials.rs:537, 561](../../src/app/materials.rs#L537)) хранится как обычный записываемый файл прямо в рабочем каталоге задачи. Любой скрипт, очищающий свой scratch-каталог, удаляет его — и `check_local` ([app/materials.rs:592-598](../../src/app/materials.rs#L592-L598)) делает запуск неудаляемым через `ap clean`.
  3. **Сбой `git worktree add` в `Phase::Checkout`:** `Attempt::create` ([git.rs:1000-1030](../../src/git.rs#L1000-L1030)) создаёт пустой каталог `work/<job>-<gen>/author/` и файл `author.reserved` *до* `git worktree add` и записи `author.owned`. При ошибке `git worktree add` или обрыве процесса `git::cleanup::markers` ([git/cleanup.rs:118-180](../../src/git/cleanup.rs#L118-L180)) навсегда отвергает `ap clean` (отсутствует `author.owned` при наличии подкаталога `author/`).
  4. **5× полное SHA-256 хеширование и $O(D \cdot F)$ удаление:** за один вызов `ap clean` (даже `ap clean --run ID`) каждый файл в `work/` хешируется SHA-256 **пять раз**:
     - Pass 1: планирование `check()` → `lock()` ([app/cleanup.rs:247](../../src/app/cleanup.rs#L247), [storage/cleanup.rs:132](../../src/storage/cleanup.rs#L132))
     - Pass 2: выполнение `check()` → `lock()` ([app/cleanup.rs:295](../../src/app/cleanup.rs#L295))
     - Pass 3: `commit()` ([storage/cleanup.rs:205](../../src/storage/cleanup.rs#L205))
     - Pass 4: `finish()` ([storage/cleanup.rs:255](../../src/storage/cleanup.rs#L255))
     - Pass 5: `remove_one()` → `regular()` ([storage/materials.rs:395-405](../../src/storage/materials.rs#L395-L405)) перед каждым `unlinkat`.
     Плюс `remove_children` ([storage/materials.rs:375-391](../../src/storage/materials.rs#L375-L391)) фильтрует всю `BTreeMap` на каждый каталог ($O(D \cdot F)$) с `sync_all()` на каждую директорию и сохраняет весь JSON-манифест файлов `work/` в таблицу `cleanups`.

### 1.3. [P0] Жёсткий denylist путей, запрет symlink/submodule и поломка Git LFS в `src/git.rs`
- **Файлы:** [src/git.rs:510-540](../../src/git.rs#L510-L540), [L547-598](../../src/git.rs#L547-L598)
- **Дефект A — неконфигурируемый denylist и запрет symlink/submodule в `snapshot()`:**
  Отклоняются любые изменённые/добавленные/удалённые пути, если сегмент равен `target`, `credentials`, `credentials.json`, `node_modules`, `.env*` (кроме `.env.example`), или расширение `.key`, `.pem`, `.p12`, `.pfx`, `.sqlite3`, `.o`, `.class`, а также любой symlink или submodule (`file.is_symlink() || file.is_dir()`, [L536](../../src/git.rs#L536)). Блокируются легитимные репозитории (`src/target/mod.rs`, `pkg/credentials/`, тестовые TLS-фикстуры `*.pem`, `.env.template`, симлинки, субмодули), и задачей невозможно даже **удалить** случайно закоммиченный секрет или `.sqlite3`.
- **Дефект B — полная неработоспособность на репозиториях с Git LFS:**
  `worktree_change()` ([git.rs:547-598](../../src/git.rs#L547-L598)) отключает все `filter.*.clean`, `filter.*.process` и `filter.*.required` (`-c filter.lfs.clean= -c filter.lfs.process=`), тогда как `snapshot()` ([L539](../../src/git.rs#L539)) их не отключает. `git ls-files --modified` сравнивает реальные бинарные байты LFS-файлов в worktree со 130-байтным LFS-pointer blob в дереве и помечает **каждый** LFS-файл репозитория как «незаконно изменённый», роняя `Verify`, `Inspect`, `AcceptCopy`, `Confirm` и `Cleanup`.

### 1.4. [P0] `Phase::Seal` падает на бинарных конфликтах и отвергает любую строку `=======`
- **Файлы:** [src/git.rs:1267-1279](../../src/git.rs#L1267-L1279)
- **Суть проблемы:** резолверу запрещено менять индекс (`git add`), поэтому все разрешённые пути остаются в `git diff --name-only --diff-filter=U -z`. В `Phase::Seal` каждый такой файл читается целиком как UTF-8 строка:
  ```rust
  fs::read_to_string(file).map_err(error)?.lines().any(|l| {
      l.starts_with("<<<<<<<") || l.starts_with(">>>>>>>") || l == "======="
  })
  ```
  1. Любой разрешённый **бинарный файл** (PNG, PDF, шрифт, архив) роняет `read_to_string` с `InvalidData` → перманентный `Outcome::Failed`.
  2. Любой разрешённый **Markdown/reST/текстовый файл**, содержащий законную строку `=======` (подчёркивание заголовка Setext H1 или разделитель), навсегда отвергается как `Fact::Conflict`.

### 1.5. [P0] Сломанная документированная процедура релиза и битые ссылки в релизном архиве
- **Файлы:** [docs/release.md:33-69](../../docs/release.md#L33-L69), [tools/check:17-18](../../tools/check#L17-L18), [tools/locales.rs:185-195](../../tools/locales.rs#L185-L195), [tools/landing:22, 53-59](../../tools/landing#L22), [tools/release:35-41](../../tools/release#L35-L41)
- **Суть проблемы:**
  1. **Двойной отказ в `docs/release.md`:** официальный скрипт локальной сборки релиза копирует отслеживаемые файлы в `$work/src` **без каталога `.git`** и **без каталога `art/`**, после чего запускает `./tools/check`:
     - на шаге `tools/check:17` `cargo run --example locales` выполняет `git ls-files -z -co --exclude-standard` ([tools/locales.rs:186-190](../../tools/locales.rs#L186-L190)) и паникует (`exit 128: not a git repository`);
     - на шаге `tools/check:18` `./tools/landing --check` безусловно читает и рендерит `art/banner.html` ([tools/landing:22, 57](../../tools/landing#L22)) и падает с `FileNotFoundError`.
  2. **Битые относительные ссылки внутри публикуемого релизного архива:** три упакованных документа ([docs/guide.md:742](../../docs/guide.md#L742), [docs/guide.ru.md:746](../../docs/guide.ru.md#L746), [docs/invariants.md:241](../../docs/invariants.md#L241)) ссылаются на `../scenarios/approval/workflows/early.toml`, который не включён в [tools/release:35-41](../../tools/release#L35-L41).

### 1.6. [P0] Тотальный `env_clear()` / `env -i` ломает провайдеров, Git-коммиты, прокси, локализацию и установку
- **Файлы:**
  - [src/process/command.rs:3-10](../../src/process/command.rs#L3-L10), [src/process/provider/claude.rs:47-54](../../src/process/provider/claude.rs#L47-L54)
  - [src/git.rs:10-33](../../src/git.rs#L10-L33), [L1048](../../src/git.rs#L1048)
  - [src/process/transfer.rs:32-45](../../src/process/transfer.rs#L32-L45), [src/locale.rs:55](../../src/locale.rs#L55)
  - [src/installation.rs:407-413](../../src/installation.rs#L407-L413), [tools/install.sh.in:4-6](../../tools/install.sh.in#L4-L6)
- **Суть проблемы:**
  1. `process::command::isolate` оставляет только `{PATH, HOME}` (+ `USER` для Claude на macOS). Срезаются API-ключи (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY`, AWS/GCP/Vertex), прокси и корпоративные CA (`HTTPS_PROXY`, `NO_PROXY`, `SSL_CERT_FILE`, `NODE_EXTRA_CA_CERTS`), тулчейны (`CARGO_HOME`, `RUSTUP_HOME`, `VIRTUAL_ENV`, `TMPDIR`, `XDG_CONFIG_HOME`, `SSH_AUTH_SOCK`, `GH_TOKEN`) и локаль (`LANG`/`LC_ALL` → падения UTF-8 в Python/CLI на Linux).
  2. `git::command` срезает `XDG_CONFIG_HOME`, `GIT_CONFIG_GLOBAL`, `GIT_AUTHOR_*`, `GIT_COMMITTER_*`, `USER`, `TMPDIR`. Если `user.name`/`user.email` заданы через XDG (`$XDG_CONFIG_HOME/git/config`) или env, `git commit-tree` ([git.rs:1048](../../src/git.rs#L1048)) падает с `"Author identity unknown"` уже **после** работы агента.
  3. `process::transfer::notify` ([transfer.rs:36](../../src/process/transfer.rs#L36)) делает `.env_clear().env("HOME", ...)`, срезая `AUTOPILOT_LANG` вопреки комментарию в [locale.rs:55](../../src/locale.rs#L55): асинхронные desktop-уведомления после `ap answer` всегда приходят на английском.
  4. `installation::isolated` ([installation.rs:407-413](../../src/installation.rs#L407-L413)) и `tools/install.sh.in:5` (`env -i PATH="$PATH" curl`) срезают `HTTPS_PROXY`/`SSL_CERT_FILE`/`CURL_CA_BUNDLE`, ломая установку и `ap update` за корпоративным VPN/прокси (что прямо противоречит заявленному в [docs/comparison.md:7](../../docs/comparison.md#L7) сценарию *«сотрудник за VPN»*).

### 1.7. [P0] Отказ работать при symlink в `~/.local` и игнорирование XDG
- **Файлы:** [src/app.rs:902-917](../../src/app.rs#L902-L917)
- **Суть проблемы:** `app::local()` жёстко привязан к `$HOME/.local/...`, игнорирует `XDG_STATE_HOME`/`XDG_DATA_HOME` и возвращает `Err("unexpected symlink ...")`, если любой из `~/.local`, `~/.local/bin`, `~/.local/share`, `~/.local/state` — симлинк. Это полностью блокирует работу на NixOS, Home Manager, GNU Stow и конфигурациях с symlink-dotfiles.

### 1.8. [P0/P1] Три дефекта в `Receipt::merge`: потеря диагностик в реальном runtime, двойные сессии и ложный автоповтор `Unstarted`
- **Файлы:** [src/core/engine/state.rs:139-147](../../src/core/engine/state.rs#L139-L147), [L180-249](../../src/core/engine/state.rs#L180-L249), [L264-285](../../src/core/engine/state.rs#L264-L285), [src/core/engine.rs:1306-1326](../../src/core/engine.rs#L1306-L1326), [src/process.rs:885-917](../../src/process.rs#L885-L917)
- **Суть проблемы:** в ветке `if self.uncertain()` ([state.rs:217-222](../../src/core/engine/state.rs#L217-L222)) безусловно выполняется `self.diagnostics.clone_from(diagnostics)`, а `self.conflicting |= conflicting` стоит только в ветке `else` ([L226](../../src/core/engine/state.rs#L226)):
  1. **Стирание диагностик на реальном runtime-пути:** при таймауте/остановке с ещё живой группой (`Finished(Unknown, group_stopped: Some(false))` + заполненные `exit_code`/`session`/`agent_fact`/`pipe_errors`/`stdout`/`stderr`/`artifacts`/`duration_ms`) последующий `Event::Reconciled` из [process.rs:905-916](../../src/process.rs#L905-L916) присылает разреженный `Diagnostics { program_start, group_stopped: Some(true), workspace, directory, ..Default::default() }`. Строка [221](../../src/core/engine/state.rs#L221) затирает все прежние диагностики (строки [233-245](../../src/core/engine/state.rs#L233-L245) проверяют входящий `diagnostics`, а не `before`, поэтому в этой ветке бесполезны).
  2. **Подавление конфликтов и двойные сессии:** слияние `Unknown(session="s1", exit=1)` с `Completed`/`Failed`/`Unknown(session="s2", exit=0)` оставляет `conflicting = false`, регистрирует **обе** сессии `"s1"` и `"s2"` на одну попытку в `Journal.sessions` ([state.rs:140-146](../../src/core/engine/state.rs#L140-L146)) и проходит проверку `fresh` в `accept()` ([engine.rs:1311-1314](../../src/core/engine.rs#L1311-L1314)).
  3. **Ложный автоповтор `Unstarted`:** если первая квитанция — `Unknown` с `session: Some("s1"), exit_code: Some(1)` (`program_start: None | Some(Unknown)`), а вторая — `Unstarted` с пустой `diagnostics`, строка [221](../../src/core/engine/state.rs#L221) затирает `self.diagnostics` до проверки строк [229-232](../../src/core/engine/state.rs#L229-L232). В результате `conflicting` остаётся `false`, `program_start` становится `Some(NotStarted)`, и `Attempt::cause()` ([L264-275](../../src/core/engine/state.rs#L264-L275)) разрешает автоматический `RetryCause::Unstarted` несмотря на зафиксированный ранее запуск и сессию.

### 1.9. [P0/P1] `Gate::Reask` после принятой попытки стирает историю и клинит `can_withdraw`/`removable`
- **Файлы:** [src/core/engine.rs:432-454](../../src/core/engine.rs#L432-L454), [L795-841](../../src/core/engine.rs#L795-L841), [L922-955](../../src/core/engine.rs#L922-L955), [L1040-1056](../../src/core/engine.rs#L1040-L1056), [L1342-1350](../../src/core/engine.rs#L1342-L1350), [L1514-1546](../../src/core/engine.rs#L1514-L1546), [src/core/compiler.rs:1244-1267](../../src/core/compiler.rs#L1244-L1267)
- **Воспроизведение (на графе [scenarios/approval/workflows/early.toml](../../scenarios/approval/workflows/early.toml)):**
  1. Агент `E` потребляет раннее согласование `P` (для `A.text`), работая параллельно с проверкой `D` (для `Z.text`). `E` исключён из `review.repeat` и `Z`, и `A`.
  2. `E` на попытке `T1` возвращает `Blocked` → `Gate::Dialogue(T1)`. Владелец отвечает → `Evidence::Answer`, `Gate::Reply(T1)`.
  3. `E` запускает `T2` (`admitted`), которая падает (`Failed`/`Unknown`, `group_stopped: true`), записывая `Evidence::Attempt(T2)`.
  4. `D` отклоняет `Z` → `revoke_consumers` ([engine.rs:1536](../../src/core/engine.rs#L1536)) переводит `Gate::Reply(T1)` → `Gate::Reask(T1)`. Авторизация повтора `T2` (`Event::Retry` или `answer()`, [L922-925, 952](../../src/core/engine.rs#L922-L925)) сохраняет `Gate::Reask` и выставляет `T2.retry = Retry::Authorized`.
  5. После пересборки `Z` и повторного одобрения `P` ветка `Gate::Reask` в `select()` ([engine.rs:1040-1056](../../src/core/engine.rs#L1040-L1056)):
     - **Теряет историю исполнения (даже при прежней `v1`):** `evidence.truncate(answer)` ([L1053](../../src/core/engine.rs#L1053)) удаляет `Evidence::Attempt(T2)` (принятый запуск провайдера с логами/артефактами) вместе с `Evidence::Answer`.
     - **Временно клинит снятие задачи (при `v1 == v1`):** `T2.retry` остаётся `Retry::Authorized` на всё время открытого вопроса, из-за чего `can_withdraw("E")` ([L432-440](../../src/core/engine.rs#L432-L440)) возвращает `Err("active or unresolved attempt")` и `removable` = `false`.
     - **Перманентно клинит задачу (при смене `A.text` `v1 → v2` через `D- → Z repairs → C- → A repairs (v2) → C+ → P(v2)`):** `dialogue()` ([L814-840](../../src/core/engine.rs#L814-L840)) завершает диалог в `Status::Blocked` (`dialogue_stop`) без открытого вопроса. Никакой будущий dispatch уже не сбросит `T2.retry == Retry::Authorized` — навечно ломаются `can_withdraw`, `removable`, `ap remove`, `--replace` и `invalidate`/`repeat`.

### 1.10. [P1] Масштабирование, глобальные блокировки и утечка `busy_timeout` в SQLite (`src/storage.rs`)
- **Файлы:** [src/storage.rs:511-536](../../src/storage.rs#L511-L536), [L811](../../src/storage.rs#L811), [L914-958](../../src/storage.rs#L914-L958), [L1019](../../src/storage.rs#L1019), [L1063-1066](../../src/storage.rs#L1063-L1066), [L1116-1131](../../src/storage.rs#L1116-L1131), [src/app.rs:754](../../src/app.rs#L754), [src/app/notifications.rs:465-484](../../src/app/notifications.rs#L465-L484)
- **Суть проблемы:**
  1. **$O(E \cdot A)$ повторное хеширование артефактов на каждом событии:** `Database::append` ([storage.rs:914-947](../../src/storage.rs#L914-L947)) на **каждое** событие (`Admit`, `Finished`, `Wake`, `Activity`) добавляет все накопленные `verified.inputs` в `required` и повторно SHA-256-хеширует каждый артефакт с диска.
  2. **Квадратичная деградация $O(N^2)$ при параллельных запусках и серии записей:** `append()` ([storage.rs:1116-1131](../../src/storage.rs#L1116-L1131)) не обновляет `verified.data_version = change`. Все запуски всех репозиториев делят один глобальный `runs.sqlite3` без WAL (`TransactionBehavior::Exclusive`). Любой коммит параллельного запуска сдвигает `PRAGMA data_version` для всех соединений — подряд идущие `append()` и каждый `sync()` ([app.rs:754](../../src/app.rs#L754)) перечитывают и заново SHA-256-хешируют **всю** `history` с `seq = 1`.
  3. **Глобальный `PRAGMA quick_check` + `pragma_foreign_key_check` при каждом `open()`** ([storage.rs:511-536](../../src/storage.rs#L511-L536)): сканирует всю общую БД всех накопленных запусков на каждой короткой CLI-команде.
  4. **Утечка `busy_timeout(Duration::ZERO)`** ([storage.rs:954](../../src/storage.rs#L954)): в `Session::revise()` (`WriteCheck::Scope`) таймаут обнуляется и не восстанавливается. Последующие синхронные записи квитанций (`db.receipt()` в `Journal::acknowledge`, [notifications.rs:465-484](../../src/app/notifications.rs#L465-L484)) при конкурентной записи падают с `SQLITE_BUSY` и оставляют квитанцию в `Delivery::Unknown`.

### 1.11. [P1] Дефекты провайдеров, установщика и переносимости
- **Зависание `opencode2/history.rs` и порядок `--session`:**
  - В `history::verify()` ([src/process/provider/opencode2/history.rs:175-201](../../src/process/provider/opencode2/history.rs#L175-L201)) при ранней ошибке `Bounded` (`"oversized export field"`) или `serde_json::from_reader` `stdout` закрывается, а `child.wait()?` ([L195](../../src/process/provider/opencode2/history.rs#L195)) блокируется без `child.kill()` и таймаута прямо на этапе подключения сервера.
  - В [src/process/provider/opencode2.rs:166](../../src/process/provider/opencode2.rs#L166) `--session <id>` дописывается в конец через `args.extend(...)` *после* пользовательских `args` (тогда как `--server`/`--format` вставляются в начало через `splice(1..1, ...)`): любой пользовательский флаг с аргументом или позиционный аргумент поглощает `--session`.
  - В [src/process/provider/codex.rs:48-52](../../src/process/provider/codex.rs#L48-L52) пользовательские `settings.args` вставляются *перед* подкомандой `resume`; в [src/process/provider/claude.rs:253](../../src/process/provider/claude.rs#L253) `tool_result.content` разбирается только как строка, игнорируя массив content-блоков.
- **Хрупкий скрейпер `--help` ([src/process/provider.rs:116-205](../../src/process/provider.rs#L116-L205)):**
  - `options()` вычисляет `left = rows.map(|(col, _)| col).min()` и читает опции только на колонке `left` (и выровненной `long`). Любая строка, начинающаяся с `-` в колонке 0 (например, разделитель `---` или маркированный список), обнуляет `left = 0`, отбрасывает все флаги с отступом и роняет `probe()`.
  - `probe()` не кэшируется на уровне запуска и порождает 1–3 дополнительных процесса `--help` на каждую попытку агента.
- **Intel Mac (`Darwin-x86_64`) установщик и `ap update`:**
  - [tools/release-assets:21-28](../../tools/release-assets#L21-L28) исключает `macos-x86_64`, но [tools/install.sh.in:16-37](../../tools/install.sh.in#L16-L37) сначала скачивает архив (`curl -qfsSL`, падает с кодом `22`), и только затем проверяет `@SHA256SUMS@` — сообщение `"Autopilot @TAG@ has no build for $host"` на L35 недостижимо. В [src/installation.rs:488](../../src/installation.rs#L488) отсутствие платформы в `SHA256SUMS` выдаёт вводящее в заблуждение `"SHA-256 check failed"` вместо отсутствия сборки.
- **Незадокументированные минимальные версии Git:** `--path-format=absolute` ([src/git.rs:92, 127, 938, 975](../../src/git.rs#L92)) требует Git ≥ 2.31 (отказ на Ubuntu 20.04/RHEL 8), а `--attr-source=` ([src/git.rs:397](../../src/git.rs#L397)) — Git ≥ 2.40.
- **Linux `desktop` отсутствует ([src/notify.rs:13](../../src/notify.rs#L13), [src/main.rs:846](../../src/main.rs#L846)):** общий командный `autopilot.toml` с `channels = ["desktop"]` роняет на Linux даже `ap plan` (`check_channels`).

### 1.12. [P1] Дефекты CLI, уведомлений, терминала и инспекции
- **`ap answer --run ID` вне workspace молча теряет `desktop`-уведомления:** `Selection::Id` ([src/app/control.rs:720-733](../../src/app/control.rs#L720-L733)) разрешает отвечать из любой директории, но `process::transfer::notify` ([src/process/transfer.rs:32-45](../../src/process/transfer.rs#L32-L45)) не выставляет `.current_dir(&entry.address.workspace)` и глушит `stderr` в `/dev/null`, из-за чего `notify_answer` ([src/main.rs:515](../../src/main.rs#L515)) отвергает вызов с `"wrong notification owner"`.
- **Обработка `EINTR` (`SIGWINCH`) и escape-последовательностей:**
  - `cli::connected` ([src/cli.rs:891-907](../../src/cli.rs#L891-L907)) не повторяет `poll()` при `EINTR` — ресайз окна терминала роняет `ap logs --follow` и `ap watch --json` с кодом 1.
  - `watch::confirm` ([src/cli/watch.rs:220-246](../../src/cli/watch.rs#L220-L246)) падает на `EINTR` в `poll()`, а в raw mode читает ровно 1 байт и возвращает `Ok(false)` на `27` (`Esc`): нажатие стрелки (`\x1b[A`) отменяет подтверждение и оставляет `[A` в stdin терминала.
  - `cli::cleanup::confirm` ([src/cli/cleanup.rs:74-108](../../src/cli/cleanup.rs#L74-L108)) тихо отменяет `ap clean` на `EINTR` (`SIGWINCH`) и читает строго 5 байт `b"yes\n"` (отвергая `yes\r\n`).
- **Терминальные I/O-дефекты:**
  - `app::write_stderr` ([src/app/error.rs:143-155](../../src/app/error.rs#L143-L155)) временно ставит `O_NONBLOCK` на общий open file description `stderr`/TTY (вопреки комментарию в [src/cli/terminal.rs:14](../../src/cli/terminal.rs#L14)) — при сбое/сигнале флаг утекает в shell, а при `WouldBlock` пишется оборванная строка.
  - `cli::terminal::report` ([src/cli/terminal.rs:14-28](../../src/cli/terminal.rs#L14-L28)) глушит ошибки `tty.write_all` (`let _ = ...`), молча теряя финальную сводку при `EACCES`/`WouldBlock`.
  - `watch/queue.rs:clipped()` ([src/cli/watch/queue.rs:377-387](../../src/cli/watch/queue.rs#L377-L387)) дописывает `'…'` к строке шириной до `c.width` после `\x1b[0m`, давая переполнение `c.width + 1` и перенос строки в TUI.
- **Прочие логические баги:**
  - **Противоречие `ap inspect` по бюджету ремонтов ([src/app/inspection.rs:463-474](../../src/app/inspection.rs#L463-L474)):** для non-candidate ревью в Git-цепочке берётся `author_repairs(owner)` вместо общего бюджета цепочки `repairs[chain.owner()]`. Если `w1` израсходовал общий бюджет, а `chain.author` (`w2`) упал на `RepairScope::Git` (`maxRepairs exhausted`), `ap inspect` показывает `used: 0, remaining: N` для только что упавшего шага.
  - **Скрытый self-deadlock в `Operator::change()` ([src/app/control.rs:884-895](../../src/app/control.rs#L884-L895)):** в отличие от `confirm_retry` ([L932](../../src/app/control.rs#L932)), цикл ожидания завершения `Event::Stop | Event::Cancel` не проверяет `self.observed.is_none()`.
  - **Проверка прав исполнения:** `executable()` ([src/app/runs.rs:276-290](../../src/app/runs.rs#L276-L290)) проверяет `mode & 0o111 != 0` вместо `rustix::fs::access(p, Access::EXEC_OK)` (уже доступно через `rustix` `"fs"` в `Cargo.toml:25`); `installation::managed()` ([src/installation.rs:276-285](../../src/installation.rs#L276-L285)) проверяет только `is_file()`.
  - **Неочищаемый мусор обновлений:** прерванные `.stage-*`/`.retire-*` в `versions/` ([src/installation.rs:179, 645, 686-711](../../src/installation.rs#L179)) никогда не чистятся и выдают вечные предупреждения.
  - **Урезанные автоповторы для резолвера конфликтов:** [src/development.rs:505](../../src/development.rs#L505) фильтрует все non-producer фазы (включая агентский `Phase::Resolve`) к одному лишь `RetryCause::Unstarted`, лишая резолвер конфликтов настроенных автоповторов `transient`/`invalidResponse`.

---

## 2. Мёртвый код, дублирование и дрейф документации

### 2.1. Скрытый мёртвый код продакшн-слоя и 34.3% тестов в релизном бинарнике
Поскольку `mod simulation;` безусловно подключён в [src/main.rs:14](../../src/main.rs#L14), `rustc` не видит продакшн-методы, вызываемые **исключительно** из симуляции:
- [src/app.rs:269](../../src/app.rs#L269) — `Session::restore`
- [src/app.rs:494](../../src/app.rs#L494) — `Session::replay`
- [src/app/control.rs:1454](../../src/app/control.rs#L1454) — `Session::report`
- [src/app/inspection.rs:357](../../src/app/inspection.rs#L357) — `Session::inspect`
- [src/app.rs:171, 891](../../src/app.rs#L171) — `Poll::Yield` (возвращается только в `src/simulation.rs:214`)
- [src/app.rs:198](../../src/app.rs#L198) — параметр `can_wait: bool` в `Runtime::next` (игнорируется как `_can_wait` в [src/app/work.rs:264](../../src/app/work.rs#L264))
- [src/cli/help.rs:290](../../src/cli/help.rs#L290) — мёртвое поле схемы `"requiresGit": false`, безусловно захардкоженное для всех source-адаптеров.

Вся директория `src/simulation/` (**21 579 LOC / 34.3%** `src/`), 63 внутренних тестовых сценария и 7 фикстур `tests/specs/fixtures/*.md` (5 из них на русском, [src/simulation/queue/format.rs:51-59](../../src/simulation/queue/format.rs#L51-L59)) компилируются в публичный 14 MB бинарник, тогда как пользовательскому `ap simulate --workflow` нужны лишь ~850 LOC (`simulation.rs` + `answers.rs`).

### 2.2. Дублирование системных зависимостей и утилит с расходящимися инвариантами
- **Две POSIX-обёртки + `signal-hook`:** [Cargo.toml:24-25](../../Cargo.toml#L24-L25) тянет одновременно `nix` 0.31 (`signal`, `poll`, dev `term`), `rustix` 1.x (`fs`, `termios`, `stdio`, dev `process`) и `signal-hook` 0.4, и в одних и тех же файлах (`watch.rs`, `group.rs`, `foreground.rs`, `terminal.rs`) они используются вперемешку. Весь функционал `nix` покрывается `rustix`.
- **5 разных валидаторов SHA-256/hex:** [src/installation.rs:48](../../src/installation.rs#L48) принимает только lowercase hex, тогда как [src/storage.rs:237](../../src/storage.rs#L237), [src/git/cleanup.rs:115](../../src/git/cleanup.rs#L115), [src/storage/materials.rs:204](../../src/storage/materials.rs#L204) и [src/app/materials.rs:518](../../src/app/materials.rs#L518) принимают `is_ascii_hexdigit()` (включая uppercase — риск рассинхрона имён на case-insensitive APFS).
- **3 реализации безопасного открытия файла:** [src/app/receipt.rs:21](../../src/app/receipt.rs#L21) делает pre-`statat` до `openat` (отсекая FIFO), а [src/storage.rs:348](../../src/storage.rs#L348) и [src/installation.rs:81](../../src/installation.rs#L81) — нет.
- **4+ варианта shell-экранирования и санитайзинга терминала:** `shlex::try_quote` ([plan.rs:726](../../src/cli/plan.rs#L726), [help.rs:327](../../src/cli/help.rs#L327), [specs.rs:43](../../src/app/specs.rs#L43)), кастомный ANSI-C `$'...'` ([changes.rs:31-52](../../src/cli/changes.rs#L31-L52)), ручной `replace('\'', "'\"'\"'")` ([help.rs:468](../../src/cli/help.rs#L468)), отдельный `command_line` ([observation.rs:1408](../../src/cli/observation.rs#L1408)); контроль управляющих символов продублирован в `watch/paint.rs:24`, `observation.rs:14-25, 148`, `changes.rs:15-20`, `plan.rs:112-122` (BiDi-символы фильтруются только в `observation::display_control`); форматирование длительностей продублировано в `observation::duration`, `watch::frame` и `app::notifications::threshold`.
- **Раздвоенный и несогласованный парсинг ответов провайдеров ([src/process/provider.rs:369-388 vs L442-466](../../src/process/provider.rs#L369-L388)):** `reply()` (`claude`, `codex`) берёт уже распарсенный `Value`, сериализует его обратно в строку (`&payload.to_string()`) и перепарсивает через `protocol::parse()` (допускает отсутствие `outputs` через `#[serde(default)]` и голый объект без `{ "response": ... }`), тогда как `strict_reply()` (`agy`, `opencode2`) работает напрямую с `Value` через `protocol::response()` и строго требует 1-ключевую обёртку и явный объект `outputs` только на `completed`.

### 2.3. Дрейф документации, упаковки и тестов
- [docs/overview.md:10-30](../../docs/overview.md#L10-L30) в схеме источников указывает только `files` и `specs`, упуская `external`.
- `examples/developer/README.md` отслеживается в git, но отсутствует в [src/cli/examples.rs](../../src/cli/examples.rs) и не попадает в релизный архив (`tools/release`).
- Корневой [autopilot.toml:20-57](../../autopilot.toml#L20-L57) содержит закрытые/непубличные имена моделей (`gpt-6.3-astra`, `gemini-4-neon`), которые не запустятся у внешних контрибьюторов из коробки.
- [tests/integration.rs:420, 433, 519](../../tests/integration.rs#L420) и [tools/check-install:80, 105](../../tools/check-install#L80) вызывают `python3 -I` без `-B` (в отличие от `tools/landing:18` и `tools/release-assets:14`), оставляя неотслеживаемый байткод в `tests/__pycache__/*.pyc`.

---

## 3. Проблемы архитектуры, границ модулей и зон ответственности

### 3.1. Обход статического проверщика границ (`tools/architecture.rs`)
Хотя `cargo run --example architecture` рапортует `Architecture OK (111 modules)`, реальные зависимости нарушают заявленные в [AGENTS.md](../../AGENTS.md) и [docs/architecture.md](../../docs/architecture.md) границы:
1. **Скрытый цикл `app → main → adapters` через inherent `impl`-блоки в `src/main.rs`:**
   [src/main.rs:31-71](../../src/main.rs#L31-L71) и [L763-809](../../src/main.rs#L763-L809) навешивают inherent-методы прямо на типы слоя `app` (`app::Session::PROCESS`, `app::Catalog::read`, `app::Catalog::check_assignments`, `app::sources::Adapter::ALL`), внутри вызывая `development::*`, `process::provider::*`, `project::*`, `git::*`, `storage::*`. Модули `app` вызывают их напрямую без `use crate::main`, поэтому AST-проверщик цикла не видит. Выделить `app` в отдельный Cargo-крейт невозможно.
2. **Тотальный реэкспорт ядра через `src/app.rs` (56 типов):**
   [src/app.rs:24-25, 105-115](../../src/app.rs#L105-L115) реэкспортируют почти весь `core`. Адаптеры и `cli` формально не импортируют `crate::core`, но тесно связаны с его внутренними структурами.

### 3.2. «Дырявая» граница `core ↔ development` через `src/contract.rs`
- **Файлы:** [tools/architecture.rs:285](../../tools/architecture.rs#L285), [src/contract.rs](../../src/contract.rs), [src/core/model.rs:702-760](../../src/core/model.rs#L702-L760), [src/core/compiler.rs:124-127, 265](../../src/core/compiler.rs#L124-L127), [src/core/scheduler.rs:58-77](../../src/core/scheduler.rs#L58-L77), [src/development.rs](../../src/development.rs)
- **Суть:** запрет импорта `core → development` вынудил ввести `ProcessRule` ([model.rs:746](../../src/core/model.rs#L746)) и 3 функциональных коллбэка в `Catalog::compile` (`register`, `configure`, `routes`) при **одном-единственном** потребителе (`src/development.rs`). Одновременно `src/contract.rs` втаскивает в `core` всю предметную область разработки (`Git`, `Implementation`, `Integration`, `Milestone`, 21-вариантный `Phase`, 13-польный `Work`, `Fact`, `Role`, `Edition`, `Proof`, `Delivery`), так что `core` напрямую завязан на `git.candidate@1`, `@base`, `@group`, `@cleanup`, `RepairScope::Git`, `chains`, `editions`, `audits`, `bounds` и барьер интеграции в планировщике (`scheduler.rs:58-77`).
- Это прямое срабатывание риска из раздела *«Контроль сложности»* в `AGENTS.md`: ядро несёт сложность плагинного фреймворка без фактической изоляции от процесса разработки.

### 3.3. Утечки предметной области в `app`, TUI и зависимость `src/` от `tests/`
- **`specs` не изолирован в `src/project/`:** лежит в [src/app/specs.rs](../../src/app/specs.rs) со специальным исключением в [tools/architecture.rs:148-153](../../tools/architecture.rs#L148-L153), а [src/app/work.rs:316, 510+](../../src/app/work.rs#L316) напрямую вызывает `specs::working_copy`, `specs::changes`, `specs::folders`, `specs::read`, `specs::validate`.
- **Хардкод провайдеров и инструментов агентов в TUI:** [src/cli/watch/marks.rs:32-33](../../src/cli/watch/marks.rs#L32-L33) ветвится по `"claude"`/`"codex"`; [src/cli/watch/actions.rs:17-25, 46-51](../../src/cli/watch/actions.rs#L17-L25) хардкодит имена инструментов (`"Bash"`, `"run_command"`, `"Read"`, `"read_file"`, `"Grep"`, `"Glob"`, `"grep_search"`, `"Write"`, `"write_file"`, `"Edit"`, `"update"`, `"add"`, `"delete"`).
- **Обратная зависимость `src/ → tests/`:** [src/simulation/queue/format.rs:51-59](../../src/simulation/queue/format.rs#L51-L59) включает 7 файлов из `tests/specs/fixtures/` через `include_str!` — бинарник не компилируется без директории `tests/`.

### 3.4. God-trait `Host` и монолитные модули
- `app::control::Host` ([src/app/control.rs:46-114](../../src/app/control.rs#L46-L114)) объединяет **24 метода** (storage, self-exec transfer, runtime, уведомления, диагностика, Git, конфиг, чтение источников, окружение ОС).
- Крупнейшие монолиты (`LOC`):

| Модуль | LOC | Основная перегрузка |
|---|---:|---|
| `src/simulation/queue.rs` / `agents.rs` | 5 093 / 4 144 | Вся тестовая матрица в продакшн-дереве |
| `src/core/engine.rs` | 2 356 | Ревизии, диалоги, ремонты, ревокации, приёмка (`accept` ~260 LOC) |
| `src/app/view.rs` | 1 514 | Проекции очереди, статусов, внимания (`snapshot_with_attention` ~287 LOC) |
| `src/git.rs` | 1 488 | Все 21 фазы, worktree, патчи, снапшоты, валидация, очистка |
| `src/app/control.rs` | 1 457 | CLI-оркестрация, transfer, polling, репорт |
| `src/core/compiler.rs` | 1 443 | Разворачивание графов, ревью, `check` (~389 LOC) |
| `src/cli/observation.rs` | 1 414 | Логи, отчёты, форматирование, санитайзинг |
| `src/storage.rs` | 1 148 | Транзакции, верификация, `append` (~266 LOC) |
| `src/cli/watch/view.rs` / `watch.rs` | 1 134 / 1 121 | Рукописный TUI (`key` ~244 LOC) |
| `src/development.rs` | 958 | Правила графов разработки, маршруты, фазы |

---

## 4. Переусложнения и костыли

### 4.1. Каскад из трёх костылей из-за глобального `serde_json/arbitrary_precision`
- **Файлы:** [Cargo.toml:18-21](../../Cargo.toml#L18-L21), [src/core/ports.rs:267-320](../../src/core/ports.rs#L267-L320), [src/core/source.rs:190-270](../../src/core/source.rs#L190-L270), [src/app/receipt.rs:138-150](../../src/app/receipt.rs#L138-L150), [src/app/materials.rs:285-350](../../src/app/materials.rs#L285-L350)
- **Суть:** из-за глобального feature `serde_json/arbitrary_precision` (при котором числа десериализуются как `{"$serde_json::private::Number": "..."}`, неотличимые для обычного `serde::de::Visitor`) проект оброс тремя обходными механизмами:
  1. `json_located` сканирует сырой JSON на `$`/`\u`, пересобирает строку с вставкой `_` в начало каждой строки в кавычках, вручную отслеживает `depth <= 127 + layers` с `disable_recursion_limit()`, парсит в untagged `Field` и затем делает `String::remove(0)` ($O(N)$ memmove на каждую строку).
  2. `core::source::parse` делает 4-проходную конвертацию каждого TOML (`DeTable → toml::Value → serde_json::Value → toml::Value → serde_json::Value`) в `literal`/`schemas` ради защиты от подделки `$serde_json::private::Number`.
  3. Значения в `Plan`/`Record`/`Action`/`Outcome`/`Turn`/`Evidence`/`InputSchema`/`Condition` дважды сериализуются в JSON-строки через `pack`/`unpack`, так как обычный `serde_json::from_str` в `storage.rs`/`receipt.rs` сохраняет лимит глубины 128 и не прогоняет проверки `json_value`.

### 4.2. Трёхпроцессный self-exec танец и 20–50ms busy-poll циклы
- **Файлы:** [src/process.rs:165-365, 915-975](../../src/process.rs#L165-L365), [src/app/work.rs:233-257](../../src/app/work.rs#L233-L257), [src/app/control.rs:888, 957](../../src/app/control.rs#L888), [src/app/reading.rs:41](../../src/app/reading.rs#L41), [src/app/notifications.rs:282](../../src/app/notifications.rs#L282)
- Для любого `command`-шага (даже `echo hi`) поднимается цепочка `driver → autopilot internal-exec → autopilot internal-guard → target`, создаются и `fsync`-аются 6+ маркерных файлов (`owner`, `pending`, `pid`, `ready`, `released`, `started`, `result`), готовность опрашивается с диска каждые 20ms, создаются 2–3 потока пайпов. По всему `app/` (контроль, чтение, уведомления, ожидание Git-воркера) вместо condvar/eventfd/pipe используются `thread::sleep(20–50ms)` циклы.

### 4.3. Тяжёлый старт CLI и `transfer::notify`
- **Самохеширование 14 MB (66 MB в debug) на каждом вызове CLI:** [src/main.rs:478](../../src/main.rs#L478) вызывает `installation::running()` → SHA-256 всего исполняемого файла на каждой команде (включая `ap get`, `ap plan`, `ap status`), а на интерактивном `ap run`/`resume` — **дважды** (родитель + форкнутый `foreground` child; ради терпимой скорости debug-тестов в `Cargo.toml` даже добавлен `[profile.dev.package.sha2] opt-level = 3`). На каждом старте (включая `internal-exec`/`internal-guard`) также строится список 63 сценариев `simulation::scenarios::names()` ([src/main.rs:356](../../src/main.rs#L356)).
- **`transfer::notify` ([src/main.rs:506-519, 647](../../src/main.rs#L506-L519)):** ради одного `osascript` после `ap answer` спавнится detached-процесс `internal-transfer`, который с нуля SHA-256-хеширует 14 MB бинарник, открывает SQLite (`quick_check` + `foreign_key_check`), переигрывает всю историю и перехеширует артефакты (теряя при этом `AUTOPILOT_LANG` и падая вне workspace).

### 4.4. 80ms шторм пересчётов в рукописном TUI (5 075 LOC)
- **Файлы:** [src/cli/watch.rs:407-438](../../src/cli/watch.rs#L407-L438), [src/cli/watch/view.rs:552-575, 751-754](../../src/cli/watch/view.rs#L751-L754), [src/cli/watch/voice.rs:13-17](../../src/cli/watch/voice.rs#L13-L17)
- Каждые `FRAME_MS = 80ms` (12.5 FPS) при `live == true`, даже если `history.len()` не менялся:
  - `draw()` заново строит `s.summary()` (`display_order`, `waits`, `attention`, все `attempts`, `delivery`, `git_result`);
  - `voices.poll()` ([voice.rs:13-17](../../src/cli/watch/voice.rs#L13-L17)) сканирует `current_attempts()` **до** проверки `live`, впустую обходя историю даже при `!live`;
  - в Graph view `panel()` ([view.rs:751-753](../../src/cli/watch/view.rs#L751-L753)) вызывает **`s.inspect_at(...)` на каждом кадре**, второй раз пересчитывая всю сводку, `delivery`, `exports` и `advise` ради одной строки `d.nodes[id].message`.
- При этом 5 075 LOC рукописного VT100-движка (с пиксельным логотипом, анимациями провайдеров и сырым `termios`) всё равно содержат терминальные баги (`EINTR`, raw `Esc`/стрелки, переполнение `c.width + 1`).

### 4.5. Прочие переусложнения, узкие места и CI-костыль
- **`compact_plans` ([src/app/schema.rs:16-54](../../src/app/schema.rs#L16-L54)):** сериализует `"parent": null, "when": null`, а затем постфактум вырезает их из JSON `Value` по `match` на имени команды вместо отдельного DTO.
- **Плоская 13-польная `Work` ([src/contract.rs:115-135](../../src/contract.rs#L115-L135)):** вместо phase-specific `enum` для каждой из 21 фаз заполнены 2–4 поля, остальные пусты, корректность держится на соглашениях и `.unwrap()`.
- **Горячие пути ядра и view:** полный `State::clone()` на каждый `decide()` ([src/core/engine.rs:2182](../../src/core/engine.rs#L2182)) вместе со всеми прошлыми `Attempt` и `context.evidence` (с 32 KB `stdout`/`stderr`); перекомпиляция `jsonschema::validator_for()` на каждой проверке порта ([src/core/ports.rs:50](../../src/core/ports.rs#L50)); $O(V^3)$ `Plan::predecessors()` ([src/core/compiler.rs:1106](../../src/core/compiler.rs#L1106)) при каждом построении сводки ([src/app/view.rs:17](../../src/app/view.rs#L17)).
- **6-часовой polling-раннер в CI ([.github/workflows/retry.yml:21](../../.github/workflows/retry.yml#L21), [tools/release-assets:347-383](../../tools/release-assets#L347-L383)):** держит `ubuntu-24.04` раннер до `timeout-minutes: 350` (~5.8 часов) в цикле `while True: time.sleep(60)` ради перезапуска отменённых job'ов релиза.

---

## 5. Очень спорные архитектурные решения в целом

### 5.1. Параноидальная модель угроз локальной ФС без фактической изоляции
[AGENTS.md](../../AGENTS.md) и [README.md](../../README.md) прямо декларируют: *«Общего сервера и изоляции недоверенного кода нет. Используй только доверенные программы и провайдеры»*. Тем не менее тысячи строк в `storage/`, `git/`, `installation.rs`, `process/`, `app/receipt.rs` защищаются от враждебных TOCTOU-подмен локальных файлов (5× SHA-256 при `clean`, `nlink == 1`, `ctime`/`dev`/`ino`, `O_NOFOLLOW` на `~/.local`, самохеширование 14 MB на старте, тотальный `env_clear()`/`env -i`, `PRAGMA quick_check` при каждом `open()`, жёсткий denylist `.pem`/`target`/`credentials`, отключение clean-фильтров в Git).  
**Итог:** реальной песочницы нет (агент работает под полным UID пользователя), зато легитимные пользователи получают массу фатальных отказов на Nix/symlink `~/.local`, Git LFS, корпоративных прокси, XDG Git, `local`-задачах с симлинками/хардлинками и медленный CLI/`ap clean`.

### 5.2. Запрет юнит-тестов + упаковка 21 579 LOC тестовой симуляции в продакшн-бинарник
Догма *«Юнит-тесты не пишем»* (`[[bin]] test = false`) в сочетании с встраиванием 63 регрессионных сценариев и model checker в продакшн-модуль `src/simulation/` (и публичный `ap simulate --scenario`):
- раздувает релизный бинарник до 14 MB (+34.3% тестового кода), усугубляя самохеширование при старте;
- заставляет `src/` зависеть от `tests/` (`include_str!`) и скрывает мёртвый код в `app/`;
- повышает порог написания точечных тестов на граничные случаи утилит и провайдеров — из-за чего проскочили баги `Receipt::merge`, `Gate::Reask`, `opencode2/history.rs` и `provider.rs::options()`.

### 5.3. «Ноль обратной совместимости» и вечная привязка каждого запуска к SHA-256 бинарника
Вместо стандартных миграций схемы SQLite каждый запуск навсегда привязан к точному SHA-256 бинарника; при смене версии текущий CLI делает `exec` в старую 14 MB копию из `~/.local/share/autopilot/versions/<ver>-<sha256>/` ([src/installation.rs](../../src/installation.rs), [src/process/transfer.rs](../../src/process/transfer.rs)), а смена формата требует ручной эвакуации `HOME` ([docs/guide.md:988-1000](../../docs/guide.md#L988-L1000)). Это породило огромную сложность (`.pin-*` handoff, `internal-transfer`, `flock` бинарников, самохеширование при старте), плодит сотни мегабайт старых бинарников и превращает потерю локальной сборки в потерю доступа даже к `ap status` и `ap clean`.

### 5.4. Чистый event sourcing без снапшотов в единой глобальной SQLite без WAL
Каждая команда (`status`, `watch`, `inspect`, `answer`, `internal-transfer`) заново проигрывает всю историю запуска с `seq = 1` через `decide()` (с `State::clone()` на каждой записи) и перепроверяет SHA-256 записей и артефактов. Один файл `~/.local/state/autopilot/runs.sqlite3` для всех репозиториев без WAL + `TransactionBehavior::Exclusive` создаёт глобальную точку контеншена между независимыми проектами.

### 5.5. Вшивание персонального рабочего процесса автора в универсальный движок
В общий оркестратор жёстко вшиты проприетарный формат `specs` (`+++ format = 1`, `<ID>-<slug>.md` + `-log.md`, `ownerCriteria`), 21-фазная Git-машина прямо в `contract.rs`/`core` и узкоспециализированные провайдеры `agy`/`opencode2` при отсутствии механизма пользовательских адаптеров. Простой граф не может полностью отделиться от сложности процесса разработки.

### 5.6. Один Cargo-пакет + самописный AST-линтер (558 LOC) и 5k LOC самописного TUI
Единый пакет с 558-строчным `tools/architecture.rs` вместо Cargo workspace (`core`, `app`, `adapters`, `cli`) даёт иллюзию строгой инкапсуляции при реальных дырах (inherent `impl` в `main.rs`, 56 реэкспортов в `app.rs`, утечка домена через `contract.rs`). А 5 075 LOC рукописного VT100-рендерера создают высокую цену сопровождения и низкоуровневые POSIX-баги ради визуальной обвязки над CLI-инструментом.

---

## 6. Слепые зоны верификации, проверенные чистые участки и план действий

### 6.1. Пробелы model checking и тестов ([docs/invariants.md](../../docs/invariants.md) vs `src/simulation/model_checking/`)
- **`INV-020` ([src/simulation/model_checking/timeout.rs:38-80](../../src/simulation/model_checking/timeout.rs#L38-L80)):** не проверяет `Finished(Unknown, заполненные диагностики) → Reconciled(Unknown, разреженные)`, `Unknown(s1) → Completed(s2)` и `Unknown(s1, exit=1) → Unstarted` → пропустил баги **1.8**.
- **`INV-023` ([src/simulation/model_checking/review.rs:1014-1165](../../src/simulation/model_checking/review.rs#L1014-L1165)):** в сценарии раннего согласования не исследует цепочку `Blocked → Answer → T2 admitted → Failed/Unknown + Retry::Authorized → D- → (C- → A v2) → P re-approved` → пропустил баг **1.9**.
- **`INV-018`, `INV-022`, `INV-025`:** покрыты только точечными сценариями симуляции, но не model checking (зафиксировано в `docs/invariants.md`).
- **Нет тестов на:** парсер `--help` (`provider.rs::options`), `--session` с пользовательскими `args` (`opencode2.rs`), зависший/негабаритный `opencode2 session export` (`history.rs`), а также локальную процедуру сборки релиза без `.git` из `docs/release.md`.

### 6.2. Проверенные чистые участки и опровергнутые гипотезы
- **Без выявленных дефектов:** `src/process/{marks,signals,foreground,capture,files,demo,socket}.rs`, `src/app/{history,protocol,events,steps}.rs`, `src/project/{files,external}.rs`, `src/project.rs`, `src/message.rs`, `src/cli/{keys,manual}.rs`, `src/cli/watch/{graph,frame,closing,pages,session}.rs`.
- **Опровергнутые гипотезы (не являются багами):**
  - `src/notify.rs` `Receiver::drop` безопасен: в Rust `Child::kill`/`wait` после `try_wait` кэшируют статус и не переиспользуют PID.
  - `.github/workflows/release.yml:116` (`concurrency.queue: max`): валидный синтаксис GitHub Actions.
  - `src/core/model.rs:779` (`Plan::conditions` пропускает `Condition::NonEmpty`): безопасно, т.к. `compiler.rs:661-670` ограничивает `NonEmpty` к `check = true` по уже присутствующему в `needs` входу `rejections`.
  - `src/development.rs:835-839` (`Checkout → PrepareBase` для `@base`): безопасно, `engine.rs:1456, 1476` подставляет `q.bounds()`.
  - `src/app/steps.rs:251-258` (`track_questions`): безопасно, `replacement.rs:188` использует `job_id`, не открывающий обычных запросов.
  - Паритет `docs/guide.md` и `docs/guide.ru.md` подтверждён (51 заголовок и сверка кодовых блоков в `tools/locales.rs:312-324`).

### 6.3. Приоритизированный план исправлений

#### Волна 1 — Обязательно до публичного релиза (P0)
1. **`opencode2` и серверные процессы (1.1, 1.11):** обрабатывать отсутствие `pid` в `Processes::reconcile` через маркеры (`pending`/`started`/`released`); добавить graceful `SIGTERM` + таймаут + `SIGKILL` для серверного `pgid` при остановке/таймауте/`Drop`; убивать дочерний `opencode2 session export` по таймауту/ошибке в `history.rs`; вставлять `--session` до пользовательских `args`; не выбрасывать `stderr` сервера.
2. **Ядро — `Receipt::merge` и `Gate::Reask` (1.8, 1.9):** сохранять непустые поля `before` и распространять `conflicting` в ветке `self.uncertain()` (проверить переход `Unknown → Unstarted`); в `Gate::Reask` сбрасывать `retry` и не удалять `Evidence::Attempt` принятой попытки. Закрепить обоими тестами в `model_checking/timeout.rs` и `model_checking/review.rs`.
3. **Git и `Phase::Seal` (1.3, 1.4):** заменить `read_to_string` + `l == "======="` на байтовый/контекстный разбор конфликт-маркеров (не падать на бинарниках и Markdown); сделать denylist в `snapshot()` конфигурируемым и не блокировать удаление файлов; решить совместимость `worktree_change()` с Git LFS (или явно задокументировать и поддержать clean-фильтры).
4. **`ap clean` (1.2):** отделить проверку служебных метаданных от пользовательского дерева `work/` (не запрещать симлинки/хардлинки/не-UTF-8 в `local` workdir, вынести `.autopilot-owner` за пределы записываемого агентом каталога, корректно чистить прерванный `Attempt::create` без `author.owned`, убрать 5× SHA-256 и $O(D \cdot F)$ сканирование).
5. **Окружение и переносимость (1.6, 1.7):** пересмотреть политику `env_clear()`/`env -i` (сохранять или allowlist'ить прокси, CA, XDG, `LANG`/`LC_ALL`, `TMPDIR`, `AUTOPILOT_LANG`, API-ключи/настраиваемые `passEnv`); поддержать `XDG_STATE_HOME`/`XDG_DATA_HOME` и симлинки в `~/.local`.
6. **Процедура релиза и установщик (1.5, 1.11):** убрать зависимость `tools/locales.rs` от `.git` (или инициализировать/обойти в `docs/release.md`), включить `art/` в сборку и `scenarios/approval/workflows/early.toml` в `tools/release`; в `install.sh.in` проверять `@SHA256SUMS@` до `curl`; починить сообщение отсутствия сборки в `installation.rs:488`.

#### Волна 2 — Надёжность, производительность и UX (P1)
7. **SQLite (1.10):** перевести `runs.sqlite3` в WAL (или разнести по БД на запуск/проект), обновлять `verified.data_version = change` в `append()`, не перехешировать старые `verified.inputs` на каждом событии, убрать `quick_check` с каждого короткого `open()`, восстанавливать `busy_timeout`.
8. **CLI, терминал, инспекция и провайдеры (1.11, 1.12):** починить `EINTR` в `connected`/`watch::confirm`/`cleanup::confirm`, чтение multi-byte escape в `watch::confirm`, убрать глобальный `O_NONBLOCK` в `write_stderr`, исправить `clipped()` width overflow и `.current_dir` в `transfer::notify`, поправить бюджет ремонтов в `inspection.rs`, добавить `self.observed.is_none()` в `Operator::change`, заменить `mode & 0o111` на `rustix::fs::access(..., EXEC_OK)`, кэшировать и укрепить `provider::probe()`, поддержать `notify-send` (или предупреждение вместо ошибки `ap plan`) на Linux.
9. **Производительность старта и TUI (4.3, 4.4):** убрать пересчёт `inspect_at` из 80ms цикла `panel()` и холостой `voices.poll()`, не хешировать 14 MB бинарник на командах чтения/планирования.

#### Волна 3 — Архитектурный рефакторинг
10. **Отделить 21.5k LOC тестовой симуляции от релизного бинарника** (Cargo feature или отдельный тест-крейт; убрать `include_str!("../../../tests/...")` из `src/` и удалить мёртвые продакшн-методы `app`).
11. **Перейти на Cargo workspace (`core`, `app`, `adapters`, `cli`)** вместо одного пакета с обходимым `tools/architecture.rs`, убрать inherent `impl` в `src/main.rs`, разбить `Host` (24 метода) и God-модули, убрать дубль `nix` (оставить `rustix`), заменить плоский `Work` на phase-specific `enum` и пересмотреть стратегию версионирования формата хранилища (миграции вместо вечного парка SHA-256 бинарников).
