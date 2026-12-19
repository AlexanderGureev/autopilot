# 026. Сквозная очистка кода и проверяемая архитектура: лог

2026-12-19

Состояние — выполнена

## Что сделано

### Этап 1. Аудит от 8a1e717 до 8bab274

- Сверены `git diff --numstat 8a1e717`, изменения 017–025 (194 файла), `git ls-files`, точки входа и потребители в 80 модулях src, обеих целях tests, tools, Makefile, CI, примерах, TOML, справке, шаблонах и активных спеках. В начале дерево и индекс чистые. Для 025 подтверждены `Storage::sync`, `Session::commit`, каналы и результаты замеров из docs/measurements. Публикация и испытания кандидата остаются предметом 027–028.
- В `src/simulation/queue.rs` выбор порядка в drive теперь сравнивает чётность без сложения с переполнением. До исправления `cargo run --locked --offline -- simulate --scenario queue --seed 18446744073709551615 --json` падал в drive (101). После — 0. В `tests/simulation.rs` та же граница для queue-review, проверяется и возврат полного seed.
- `src/storage.rs` сообщает об ошибках хранилища без ложной атрибуции SQLite. До изменения history с символьной ссылкой вместо ~/.local/state/autopilot выводил «SQLite: unexpected symlink», после — «Хранилище: unexpected symlink», код storage сохранён. Расширена safety в `tests/pinned.py` — подмену пути до открытия БД не видит виртуальный Storage. В `src/git.rs` у ошибки адаптера есть контекст Git.

### Этап 2. Потребители и поставка

- `src/app/materials.rs`, `src/installation.rs`, `src/storage/materials.rs` используют один потоковый copy для вычисления SHA-256 при копировании, проверке бинарника, уборке и чтении. Файлы и блокировки остаются у вызывающего. Проверки метаданных и чтение опубликованного бинарника перед использованием сохранены. Убраны два цикла и лишний dup дескриптора.
- В `src/core/compiler.rs` исходные notifications, как и operations, потребляются при компиляции. Catalog хранит нормализованные пороги и каналы и необходимые для очереди исходники. configure и routes закрыты в Core.
- `cargo tree --locked --offline -e features` и поиск импортов. В `Cargo.toml` rustix/fs явно нужен openat, access и renameat_with на обеих платформах (ранее включался через tempfile). termios и poll нужны терминалу, signal и signal-hook группе и сигналам. У тестов term и process для PTY и waitid. serde/derive, serde_json, serde_path_to_error, toml (parse/display), schemars и jsonschema/arbitrary-precision нужны разбору, схемам и точным числам. clap/derive, shlex, unicode-width — CLI, tempfile, sha2, rusqlite/bundled — публикация и журнал. syn/full+visit и proc-macro2 читает architecture. Неиспользуемых прямых зависимостей не найдено.
- В архиве из `tools/release` не было адресатов двух ссылок README и guide (подтверждено tar -tzf). Добавлены архитектура и опубликованные результаты замеров, сверка байтов в `tools/check-install`. Удалено копирование в staging трёх TOML src/development, не входивших в tar. Потребители встроенных графов получают их из CLI.

### Этап 3. Путь команды и карта решений

- `docs/architecture.md` связывает происхождение, порт, порядок, ресурс и приоритет. Описаны решение и цена на каждой границе, передача в Session::commit, восстановление, бюджеты, срок действия фактов, четыре узла ship и проверка H → B, расширение и неизменные модули.
- Проверены оба фрагмента TOML в копии research. `ap run --workflow brief --input 'text=Раз два'`, `ap add --source notes --workflow brief --all`, `ap plan`, `ap run`, `ap inspect J1` и J2 дали 6 слов и 2 строки для monday, 3 и 1 для tuesday. С second.title вместо second.count plan вернул 2 и путь result.inputs.lines. links@1 для «@a #a» вернул 0, для «#b» — 1, Missing #b.
- В копии checks при пустом PATH после `ap add --workflow checks`, `ap run` и подмены work/J1-0 на пустую папку `ap clean --run ID` требовал git worktree list. Теперь `src/app/cleanup.rs` выбирает проверку области, `src/app/materials.rs` проверяет локальные каталоги, `src/git/cleanup.rs` получает только Git-назначение и служебные ссылки. Код 2 с причиной «Подмена каталога задания», сохранение чужого файла проверяет workspaces в `tests/pinned.py`.

### Этап 4. Связи и формат

- README, `docs/guide.md`, `src/cli/guide.txt` и карта AGENTS ведут к архитектуре. Описаны пересоздание состояния в альфе и воспроизведение закреплённой сборкой. Карта соответствует решению 022, старого git/index.rs и записи в ветку владельца нет.
- Сверены `tests/specs/files.md`, `tests/specs/fixtures/README.md` (производитель 8158903, 6cc0f53w), разделы руководства, implement.txt и `src/app/specs.rs`. Парсер не считает критерии и не извлекает доказательства из Markdown. Для a7bc2de3 и r8tm30sv различаются доверенная база, новое назначение, рабочая пара awaiting-owner и внешний кандидат с completed до ответа. owner-3 и no-evidence требуют содержательной проверки.

### Этап 5. Проверяемые границы

- В `tools/architecture.rs` путь импорта проверяется до сокращения до ребра. Учтены псевдонимы, переэкспорты, вложенные пути и use в макросах, прямой доступ к точке сборки, вход в decide, публичная мутация State в подмодулях, выбор конкретного читателя и провайдера, запуск процесса из CLI. Граф строится по файлам src. Учитываются зависимости модулей, разрешение типов и видимость проверяет Rust.
- В `src/development.rs` и `src/main.rs` выбор Assignment передан через общий ProcessRule. `src/app/runs.rs` запрашивает его же для плана и проверки инструментов. Синтетическая фаза Execute для узла без маршрута удалена. resolver читает настройки очереди в `src/core/queue.rs`. Более узкая видимость configure, routes, ever_issued и working_copy. Публичный внутри пакета Provider::program нужен Host в main.
- Проба на копии src — `cargo build --locked --offline --example architecture`, в отдельном каталоге положить копию src, после каждого изменения запускать абсолютный путь target/debug/examples/architecture и возвращать файл из исходной копии. Из первых 26 случаев до правок 12 не получали требуемой диагностики. Примеры для повторения ниже.

| Файл в копии src | Добавление | Требуемый исход |
| --- | --- | --- |
| core/model.rs | `use std::fs::File;` или `fn f(){ let _=crate::providers(); }` | Запрещены среда и выбор реализации |
| core/source.rs | `pub(crate) use crate::git::documents as docs;` | Запрещён реэкспорт |
| core/compiler.rs | `fn f(){ let _=format!("{:?}",crate::development::initial); }` | Запрещена зависимость в макросе |
| core/model.rs | `fn f(){ probe!{use crate::{storage as store, git};} }` | Запрещён сгруппированный импорт в макросе |
| process/provider/codex.rs | `pub(crate) use super::{claude::Claude as Other};` | Запрещена связь между реализациями |
| process/files.rs | `fn f(){ let _=models::codex::Codex; } use super::provider as models;` | Запрещён выбор даже до строки use |
| cli/watch.rs | `fn f(){ let _=std::process::Command::new("git"); }` | Запрещён запуск в обход приложения |
| app/history.rs | `pub(crate) use super::cleanup::Store;` | Цикл history → cleanup → history |
| core/model.rs | `const DOC: &str = "crate::git::check";` и `serde_json::json!({"cli":git,"process":"std::fs","codex":true})` внутри функции с `let git=1;` | Статика принимает данные |

### Этап 6. Адресуемая Simulation

- `src/simulation/scenarios.rs` — SCENARIOS связывает имя с функцией или исходным графом. Общая проверка воспроизведения, отчёт и команда повтора. Удалены NAMES, выбор по префиксу, запасной вызов candidates и диспетчер в agents. `src/main.rs`, `src/cli/help.rs` используют ту же таблицу. Встроенное поле команд watch принимает только изменения и ответы. `tests/simulation.rs` сверяет текст, JSON и фактический запуск, в том числе возврат seed. Повторы сценариев и промежуточных состояний различаются.
- Соответствие `src/simulation/queue.rs` прежнему queue, имена с префиксом queue-. composition и две параллельные выдачи остаются queue. Цикл base/cleanup разделён на base-name и cleanup-name. artifact → artifact, invalid_graphs → invalid-graphs и review-budget, direct_delivery → direct-delivery, project_check → project-check, owner_criteria → owner-criteria, edits → edits, questions → blocking-question, parallel-question и obstacles. У ответов сохранены оба варианта зависимости. Вместо констант 42 и 1 в drive передан входной seed. Связи двух одинаковых отчётов проверяются через публичную схему плана.
- Прежние queue-{jobs,notifications,control,review,delivery,specs,editions,audit,candidate}, documents, сценарии agents и графов сохраняют имена. Сравнение `ap get simulate --json` до и после — 43 из 43 и 12 новых. Тексты `ap get simulate`, `ap help simulate` и `ap simulate --help` совпали. Для всех 55 выполнено `ap simulate --scenario ИМЯ --seed 42 --json`. У foreign-attempt, deadline, missing-response код 1 и команда повтора, у остальных 0. Повтор с 43 — queue, все девять прежних queue-*, documents, engine-state, operator, recovery, parallel-join, nested-failure, missing-response, queue-artifact, queue-owner-criteria, queue-project-check, queue-review-budget и queue-obstacles. Для queue-edits дополнительно 1. Полная прежняя матрица вариантов остаётся в Simulation.

### Этап 7. Проверка расширения

В копии исходников к каждому опыту возвращали исходное src. `cargo build --locked --offline` и `cargo run --locked --offline --example architecture`, отдельный HOME на запуск. Diff получен относительно рабочего дерева 026. Полные патчи и вывод до очистки сборок — `target/026/{source,provider,channel,view}.diff`, `extension.final`. Пробных подключений в поставке нет.

| Проба | Diff, все изменения | Результат |
| --- | --- | --- |
| Процесс | Только новый workflows/brief.toml в копии research, блок из архитектуры | Три узла, одинаковые связи для CLI и файлов. Числа в этапе 3 |
| Источник | src/project/rows.rs +15, src/project.rs +1 mod rows, src/main.rs +6 Adapter с text:string и read | 81 модуль. Сверен опыт fixture 021 с двумя зависимыми записями. В новой пробе rows читает строки из inbox/notes, ключ 2 ссылается на 1. get plan отдаёт поле, available — ссылку. add 2 отклонён, add 2 --with-deps даёт одну редакцию. run и inspect — 2 и 3 слова |
| Провайдер | src/process/provider/trial.rs +23, src/process/provider.rs +1 mod trial, src/main.rs +1 пара trial → Trial | 81 модуль. Повторён маршрут 018. В PATH есть только испытательная программа story-tool для ключа trial. run --workflow story вернул 3. После answer --text ready и resume две попытки, inspect подтвердил trial, story-tool и продолжение thread-1. Проверки PTY штатных провайдеров сохранены |
| Канал | src/notify.rs +4 marker с неблокирующей записью, src/main.rs +1 Channel::Immediate | 80 модулей. В checks с channels=["marker"] после run в status одна квитанция completed, delivered |
| Вид | src/cli.rs +1 строка `text.push_str("[RESULT] ");` в summary | 80 модулей. У того же status отметка есть в тексте, отсутствует в --json, состояние succeeded |

<details>
<summary>Diff четырёх изолированных проб подключения</summary>

Каждый блок применялся отдельно к исходникам 026. В проекте для rows — adapter = "rows", workflow = "brief", строка "Hello one" и строка "After one here" в inbox/notes. Для trial — один agent с instruction = "Tell" и executor = "trial". Программа на --help выводит --story, в первом ходе возвращает session thread-1 и response blocked, во втором принимает --story thread-1 с ответом ready и возвращает completed с пустыми outputs. Для marker и вида используется checks.

**Источник**

```diff
--- a/src/main.rs
+++ b/src/main.rs
@@ -529,6 +529,12 @@
 impl app::sources::Adapter {
     pub const ALL: &[Self] = &[
         Self {
+            name: "rows",
+            protected: None,
+            fields: &[("text", "string")],
+            read: |source, _, _| project::rows::read(source),
+        },
+        Self {
             name: "files",
             protected: None,
             fields: &[("text", "string"), ("file", "artifact"), ("path", "string")],
--- a/src/project/rows.rs
+++ b/src/project/rows.rs
@@ -0,0 +1,15 @@
+use crate::app::{Error, Map, Source, receipt, sources::{Inventory, Record}};
+
+pub(crate) fn read(source: &Source) -> Result<Inventory, Error> {
+    let data = std::fs::read_to_string(format!("{}/notes", source.directory)).map_err(Error::io)?;
+    let mut inventory = Inventory { provenance: format!("project:{}", source.directory), ..Default::default() };
+    for (index, text) in data.lines().enumerate() {
+        let mut item = Record {
+            fields: Map::from([("text".into(), text.into())]),
+            revision: receipt::digest(text.as_bytes()), ..Default::default()
+        };
+        if index > 0 { item.references.insert(index.to_string()); }
+        inventory.items.insert((index + 1).to_string(), item);
+    }
+    Ok(inventory)
+}
--- a/src/project.rs
+++ b/src/project.rs
@@ -1,3 +1,4 @@
+pub(crate) mod rows;
 pub(crate) mod files;

 use std::fs;
```

**Провайдер**

```diff
--- a/src/main.rs
+++ b/src/main.rs
@@ -584,6 +584,7 @@

 fn providers() -> app::Map<process::Provider> {
     app::Map::from([
+        ("trial".into(), &process::provider::trial::Trial as process::Provider),
         (
             "codex".into(),
             &process::provider::codex::Codex as process::Provider,
--- a/src/process/provider/trial.rs
+++ b/src/process/provider/trial.rs
@@ -0,0 +1,23 @@
+use super::{Action, Activity, Adapter, Command, File, Path, Reply, Value, events, io, reply, supports};
+pub(crate) struct Trial;
+impl Adapter for Trial {
+    fn program(&self) -> &'static str { "story-tool" }
+    fn arguments(&self, cmd: &mut Command, _: &Path, a: &Action) -> io::Result<()> {
+        cmd.arg("--story");
+        if let Some(id) = &a.session { cmd.arg(id); }
+        Ok(())
+    }
+    fn probe(&self, program: &str, _: &mut Vec<String>) -> io::Result<()> {
+        supports(self, program, &[], &["--story"]).map(|_| ())
+    }
+    fn parse(&self, file: &File, expected: Option<&str>, exit: i32) -> Result<Reply,String> {
+        if exit != 0 { return Err(format!("exit {exit}")); }
+        let mut data = Value::Null;
+        events(file, |v| { data = v; Ok(()) })?;
+        reply(&data["session"], expected, data["response"].clone())
+    }
+    fn normalize(&self, v: &Value, session: &mut Option<String>, entries: &mut Vec<Activity>) {
+        *session = v["session"].as_str().map(String::from);
+        if let Some(message) = v["response"]["message"].as_str() { entries.push(Activity::Message(message.into())); }
+    }
+}
--- a/src/process/provider.rs
+++ b/src/process/provider.rs
@@ -9,6 +9,7 @@

 use crate::app::activity::{Activity, Batch, Entry};

+pub(crate) mod trial;
 pub(crate) mod claude;
 pub(crate) mod codex;

```

**Канал**

```diff
--- a/src/main.rs
+++ b/src/main.rs
@@ -597,6 +597,7 @@

 fn channels() -> app::Map<app::Channel> {
     let mut channels = app::Map::<app::Channel>::new();
+    channels.insert("marker".into(), app::Channel::Immediate(notify::marker));
     channels.insert("terminal".into(), app::Channel::Immediate(notify::terminal));
     #[cfg(target_os = "macos")]
     channels.insert(
--- a/src/notify.rs
+++ b/src/notify.rs
@@ -71,3 +71,7 @@
         Err(e) => Err(format!("osascript: {e}")),
     })
 }
+
+pub(crate) fn marker(message: &str) -> Result<(), String> {
+    write(&format!("trial-channel {message}\n"))
+}
```

**Вид**

```diff
--- a/src/cli.rs
+++ b/src/cli.rs
@@ -746,6 +746,7 @@
     } else {
         String::new()
     };
+    text.push_str("[RESULT] ");
     text.push_str(&label(&data.progress));
     if data.advice.queue_workspace.is_none() {
         write!(text, "  ·  {}", data.workflow).unwrap();
```

</details>

### Этап 8. Сквозная сверка

- В `src/core/queue.rs` Queue::accepted возвращает непрерывную последовательность принятых выходов. `src/core/engine.rs`, `src/development.rs`, `src/app/delivery.rs` используют одно основание для сверки H, подготовки следующего дерева и сводки серии. Последний выданный кандидат сам по себе не результат. Квитанция проверяется по общему receipt::key. В `src/app/materials.rs` и `src/project/files.rs` общий обход каталога без перехода по ссылкам, отсутствие архивной папки допустимо, отсутствие источника files — ошибка.
- Реальный путь проверен в отдельных временных проектах по examples/developer, generate и drawings с программой из tests/examples.py. В implement назначение 010, проверка пары и accept-criteria по п. 1 до checkTarget, 13 попыток с cleanup. Навыков нет. Для develop удалены каталог spec и все sources, передан prompt=Ready. Те же 12 попыток без checkCriteria, без вопросов. Для generate только командный автор и четыре узла J1/ship. Все три сохранили HEAD, индекс и файлы, оставили один worktree и служебную ссылку на результат. В каждом журнале есть verify, recheck, confirm, checkTarget и cleanup.
- В drawings PATH содержал только python3. После отказа section.pdf и stop владелец подтвердил replace-assignment, исправление J3 сохранило зависимость J1, поколение 1, попыток J1/J2/J3 — 1/1/2, только external. Не требуются Git, провайдер, проверка пары и настройки разработки.
- Контроль сложности. Именованные входы, вложенность, approval и external достаточны для brief, page и собственных проверок. Единственный ProcessRule нужен доставке. TOML сам не подтверждает владение worktree, сохранение объекта до сбоя и право принять H → B. Явный Next нужен для выдачи следующей попытки через тот же Engine. Фазы типизированы в contract, маршруты проверяет development, общего языка плагинов и второго автомата разрешений нет. Факты попыток общие для CLI, TUI и восстановления. У обычного задания нет фаз доставки или ресурсов Git.

### Исправления

- В `docs/architecture.md` указана delivery_chain после переименования в модуле разработки.

- В `tools/architecture.rs` локальные use действуют во всём блоке, набор псевдонимов восстанавливается при выходе. Пять отрицательных проб до правки проходили, теперь отклоняются. Примеры — `fn f() { let _=models::codex::Codex; use super::provider as models; }`, а также `use super::provider as backends; use backends as models;` в process/files.rs. После исправления 35 из 35 проб, включая положительные, верны. Рецензент повторил свои пробы независимо.
- Обнаружено при сверке 1.2. SQLite принимала Plan.version = 1 при действительной контрольной сумме. Временный проект checks, поочерёдное изменение data.version в runs.plan прямого запуска и очереди, data.event.plan.version в history.record первой правки, пересчёт digest штатным SHA-256. До исправления status возвращал 0 во всех трёх случаях. В `src/core/model.rs` версия проверяется на границе десериализации, PLAN_VERSION задаёт оба конструктора и схему. Теперь status возвращает 1 и storage, после возврата исходных байтов 0. Регрессия в workspaces файла `tests/pinned.py`, так как Simulation не открывает SQLite.
- Для правки 022 по сохранности данных в копии generate добавили local.txt в .gitignore, выполнили `ap add --workflow review`, `ap run`, во время вопроса записали private draft в work/J1-0/author/local.txt. До правки после approve и resume уборка сообщала успех и удаляла файл. В `src/contract.rs` и `src/development.rs` действие уборки теперь получает saved_files, только при наличии выходов artifact, с относительным именем дерева, путём и хешем. `src/git.rs` сверяет игнорируемые файлы и сохранённые копии также при восстановлении. Повтор пробы — файл сохранён, clean даёт 2. В `tests/delivery/mod.rs` расширен protected_checkout, так как удаление игнорируемых файлов выполняет настоящий git worktree remove.
- `src/cli/help.rs` уточняет область полей встроенных источников. `tests/specs/README.md` указывает исходный контекст ссылки на setup. В самом фиксированном корпусе нет правок.

- В `src/development.rs` для игнорируемых выходов выбрана наибольшая material.version по одному нормализованному пути в дереве. В `tests/documents.py` второй писатель another идёт после save, оба выдают ./result.bin. Первый выход остаётся в архиве, последний определяет возможность уборки. До правки имя писателя влияло на удаление.
- В отдельной копии generate с edit → another, оба дописывают строку в local.txt и объявляют её artifact, после правки `ap clean --dry-run --run ID` даёт 0. При подмене во время вопроса рецензент независимо подтвердил сохранение файла и отказ кода 2.

## Отступления и находки

- Префикс storage5 в argv[0] сохранён по 025. Это адрес передачи прав между сборками формата 6. Декодера старой БД нет. Отказ формата до установки проверяет tests/pinned.py.
- Одинаковые имена методов Storage::append и Adapter::parse принадлежат реализациям соответствующих контрактов. Поиск по всем модулям дал два метода без явного вызова, expecting и visit_map в core/ports.rs — их вызывает Serde. Формат проверен точными числами и вложенными дублями.
- Проверка по 026 проводится локально на macOS arm64 без реальных моделей. Испытания публичного кандидата на целевых машинах относятся к 028.

## Ревью

- review_026 обнаружил устаревшее имя проверки порядка писателей в карте. Исправлено, delivery_chain вызывается из configure, assignment даёт поручение.
- review_026 воспроизвёл пропуск локального use после обращения и цепочки псевдонимов модулей в архитектурной проверке. Исправлено. Дополнительные пробы описаны выше.
- review_026 подтвердил удаление постороннего игнорируемого файла при уборке worktree с разрешённым кандидатом. Исправлено. Подтверждено на реальном worktree.
- review_026 обнаружил, что get add обещал поля files и specs любому новому источнику. Исправлено, встроенные источники названы явно, поля каждой регистрации доступны в get plan --json.
- При проверке исправления review_026 выявил несовпадение result.bin и ./result.bin в сохранённых путях. Исправлено. Относительные пути приведены к одним компонентам.
- При двух записях в один путь review_026 подтвердил и удаление посторонней редакции при совпадении с первым хешем. Исправлено. В новой пробе обе формы clean отказали при возврате к старой версии и сохранили байты. В контрольной пробе без подмены оба рабочих дерева убраны.
- Заключение независимого рецензента review_026 по diff задачи и серии от 8a1e717 — открытых критических и существенных замечаний нет. Проверены вход через Session::commit, выдача и допуск, сверка и освобождение групп процессов и деревьев, хранение, направление импортов, отсутствие второго графа фактов и модели разрешений. Порядок писателей и правило продолжения у development, основание принятия у Engine. Сводка использует факты попыток. TUI не делает запросов в Git. Повторены оба риска сложности на diff проб и профилях implement, develop, drawings. Снимок не зависит от модели. Проверены все имена, три справки, queue и queue-review с максимальным seed, documents, operator, nested-join и queue-edits с 45.

## Сверка аудита 016

Срез — `git diff 8a1e717 -- src tests tools Cargo.toml Cargo.lock .github examples scenarios docs README.md AGENTS.md skills spec/actual`. Метка «исправлено» относится ко всей серии 017–026. Для сравнения отдельного правила служит `git diff 8a1e717 -- ПУТЬ`. В таблице **S** означает `target/debug/autopilot simulate --scenario ИМЯ --seed 42 --json` после `cargo build --locked --offline`. **I** — `cargo test --locked --offline --test integration`, далее указан исполняемый набор или функция. **T** — `cargo test --locked --offline --test simulation` с именем проверки в tests/simulation.rs. Числа замеров относятся к 025, взяты из docs/measurements/025-revised.jsonl, методика воспроизведения в docs/measurements/README.md. Это данные о выборе реализации, не новый замер 026.

| Пункт | Итог | Владелец и проверка |
| --- | --- | --- |
| 1.1 | проверено и сохранено | installation::pin, process/transfer и storage::check_format. I pinned.py direct, queue, transfer и safety. Исполняет своя сборка по версии и SHA, формат 5 отвергается при чтении и обновлении. Чужой decode не вызывается. |
| 1.2 | исправлено | core/source, core/model, development и main::providers. Вход git.target и неявный executor отсутствуют. Два читателя files и specs. T schemas, queue_guide, I workspaces. У плана версия 2, у очереди после четырёх правок ревизия 4. Проверен отказ версии 1 как в плане, так и в Revise. |
| 1.3 | исправлено | cli/help::page, keys::table и examples. T guide, examples, queue_guide, generated_toml и schemas сверяют команды, примеры, клавиши и карточки. `python3 -I tests/examples.py БИНАРНИК АРХИВ` сверяет содержимое и режимы. |
| 1.4 | исправлено | app/receipt::{key, regular}, app/materials::{copy, source_directory}, control::authorize, main::executor. I safety, damaged_material, protected_checkout, documents.py. Открытие исполняемой сборки с блокировкой, файла состояния с записью и файла по дескриптору каталога требует разных прав. Ошибки git и storage проверены отдельно. |
| 1.5 | исправлено | development::assignment, app/runs::preflight, app/steps::Source::issued. S queue-review, queue-direct-delivery и engine-state сверяют программу, фазу, запрошенные порты и продолжение сессии. Источник показа — сохранённое действие. |
| 1.6 | исправлено | app/specs и development/implement.txt следуют единому формату производителя. S queue-specs. Девять файлов совпали по SHA256SUMS и побайтово по `git -C ../ai-skills show 8158903:skills/spec/ПУТЬ` и cmp. |
| 1.7 | исправлено | storage::SCHEMA создаёт cleanups вместе с runs. I workspaces проверяет пустую таблицу при первом add, interrupted — восстановление после прерывания. Нет has_cleanups или ленивого CREATE. |
| 1.8 | исправлено | development::configure вычисляет исходные связи, core/compiler::reviews проверяет дополненный план. S queue-audit отвергает циклы с новыми проверками и без них. T compilation и review_plans. После reviews в propose нет повторного predecessors. |
| 1.9 | исправлено | tests/common/provider.pl объединяет окружение и ответ --help. I agents, delivery::route и conflicts сохраняют разные протоколы ответов и сценарии отказов. |
| 2.1 | исправлено | app/control сравнивает Plan через PartialEq, без создания пары JSON. S queue-edits и queue-jobs, I workspaces, включая глубокий JSON, точные числа и равенство preview сохранённому плану. |
| 2.2 | проверено и сохранено | view::summary вызывает snapshot без чтения активности. Потребитель main::Client::owner_status для history и clean. I history и interrupted, S queue-direct-delivery, включая отказ неизвестному progress. |
| 2.3 | исправлено | app/view::snapshot сразу собирает типизированную сводку, отдельные подробности в inspection. S operator, queue-control и queue-notifications, I observation::streams проверяют данные показа и отсутствие закрытого содержимого. |
| 2.4 | исправлено | core/engine/state разделяет Context, Revision, Gate, Attempt и журнал. Work относится к фазе действия, модель вынесена в contract, значения формирует development::initial. S engine-state, queue-editions, queue-candidate. Для обычного действия Work отсутствует. |
| 2.5 | исправлено | simulation/scenarios::SCENARIOS. T scenarios и сравнение всех вариантов справки из этапа 6. Незнакомое имя — ошибка запроса, запасного выбора candidates нет. |
| 2.6 | исправлено | main::channels и notify::desktop ограничены macOS, проверка Catalog::check_channels выполняется до запуска. S queue-notifications проверяет наборы доступных каналов. I receivers использует подменённый получатель. |
| 2.7 | исправлено | core/compiler::Catalog потребляет operations и notifications. Исходники нужны queue.catalog для повторной компиляции открытой очереди. I workspaces подменяет TOML на диске и видит исходную программу в плане. |
| 2.8 | исправлено | cli/commands сопоставляет Reply::Plan, Report, Snapshot, Edited, Answer, деталей чтения касается observation. T guide и queue_scope, I quickstart и terminals. Печать не выбирает вид по строке команды. |
| 3.1 | исправлено | process и app::Session::drive передают Stop при INT, HUP и TERM. I controls и pending_cancel, S queue-control. Только stop --abandon приводит к окончательной отмене. |
| 3.2 | снято с доказательством | app/reading::Wait::observe, view::wait. I control проверяет, что wait --for completed продолжает ждать вопрос, --timeout 1s даёт wait_timeout без остановки ведущего, abandon завершает ожидание. Это публичное различие условий. |
| 3.3 | исправлено | app/error::{Error,WriteError}, cli::Failure. T requests и compilation, S recovery, I journal_changes. Неверный запрос и отказ хранения имеют разные коды, диагностике не нужен весь план. |
| 3.4 | исправлено | Action.assignment и process/provider::Adapter. S queue-candidate и queue-review, I conflicts. Разрешение конфликта получает отдельное поручение, verify — команду, снимок — Git, копии плана с подменой нет. |
| 3.5 | исправлено | git::documents и Workspace возвращают факты, app/work::Inspection вызывает specs::validate, development::transition предлагает, Engine принимает. S queue-specs и queue-delivery, I invalid_log и repro. |
| 3.6 | проверено и сохранено | storage::Verified и Database::replay. journal-9999 — status 31,099 мс, проверки БД 2,415, restore 13,471. control-9999 — сверка 6,064 мс, декодирована одна новая запись. Для 100 входов по 8192 байта single-100-import и move — 3 977 606 и 5 509 706 байт истории, batch — 82 383 и 1 614 406. I journal_changes обнаруживает изменение старой строки. |
| 3.7 | проверено и сохранено | app::Session::drive, app/work::wait и process. idle-driver — 10 пробуждений за 1050 мс, stop 67,787 мс. S attempt-timeout и queue-notifications, I timeout и stalled_terminal. Границы опроса для SQLite, готовности и Git описаны в архитектуре. |
| 3.8 | исправлено | app/notifications отправляет после commit, notify владеет получателем, transfer переносит ответ. S queue-notifications, I approval_notifications, recovered_notification, receivers и partial_terminal. При неизвестном подтверждении нет автоматической повторной отправки. |
| 3.9 | проверено и сохранено | main::executor, app/control::authorize и process/command::isolate. I control и tests/update.py под локальным установщиком проверяют запрет для роли. Доверенная программа способна сменить окружение. Граница явно указана в архитектуре, отдельная проверка кандидата предусмотрена 028. |
| 3.10 | снято с доказательством | Счёт unwrap не воспроизводит сбой. На границах работают protocol, ports и типизированное чтение ответа владельца. S protocol, large-decimal, queue-direct-delivery и I invalid_provider проверяют битые ответы и неверные типы. Реальная паника seed исправлена в этапе 1. |
| 4.1 | исправлено | cli/commands и cli/watch вызывают app/control, app/reading. I terminals и controls, S operator и queue-edits. Экран не входит повторно в main::execute. |
| 4.2 | исправлено | app/view::Summary, inspection, events и schema::result. T schemas, S operator, queue-control, queue-direct-delivery и I observation::verdict. JSON-конверсия отделена от решения и представления TUI. |
| 4.3 | исправлено | development, contract, git и git/cleanup. S queue-delivery, queue-direct-delivery, queue-candidate. I repro, retention и conflicts сверяют обе проверки, пары, объекты после gc и прежнюю ветку. Снимку достаточно дерева задания. |
| 4.4 | исправлено | core/engine::State и invalidate — единая смена редакции. S engine-state, queue-editions, parallel-review, review-interruption. Отзываются согласия и потребители версии, независимая ветвь сохраняется. |
| 4.5 | исправлено | app/runs::Scope и Address различают Direct, Local и Git. Option очереди у плана отражает состав графа. I workspaces, concurrent_projects и history проверяют независимые адреса и исходную рабочую папку. |
| 4.6 | исправлено | core::Rejection, app::WriteError, app::Error. S queue-edits и recovery, I concurrent_projects и journal_changes. Отказ сравнения версий распознаётся по варианту результата, тексты внешних ошибок остаются диагностикой. |
| 4.7 | исправлено | app/specs::{read,original,validate,changes}. S queue-specs и I specs.py различают форму, перенос, состояние, зависимости и доказательство. Инструкции проекта не подменяют приёмку. |
| 4.8 | проверено и сохранено | app/receipt отвечает за публикацию квитанций Git и программ, app/materials за проверенные копии, app/runs за поиск программы, app::now за время. I lost_receipt, workspaces и safety. Общий код переиспользован без отдельного инфраструктурного слоя. |
| 4.9 | исправлено | process/provider::Adapter и main::providers. Проба trial → story-tool в этапе 7, I agents и invalid_provider. Исполнитель, программа, ID сессии и нормализованная активность различены. |
| 4.10 | исправлено | simulation/queue, scenarios и tests/simulation. Отдельные команды, seed и матрица из этапа 6. В release проверяется тот же публичный список вне проекта. |
| 4.11 | проверено и сохранено | installation::save, Binary::verify и transfer. В 025 local-first pin 33,052 мс и handoff 153,021 мс, local-again 8,961 и 7,898. У installed-status нет передачи, у local-status-foreign handoff 7,569 мс. I direct, transfer, older_index и safety. Копирование только при отсутствии выпуска, проверка открытого файла защищает возобновление. |

### Дополнительные находки и перепроверка серии

| Как повторить | Что наблюдать |
| --- | --- |
| S queue, queue-jobs, queue-base-name, queue-cleanup-name и queue-delivery | Два ручных отчёта с одинаковым topic имеют независимые ID. У обычной очереди не появляются операции Git. Имя git.snapshot@1 без регистрации [git] обозначает пользовательскую команду. Повторное определение при подключённой доставке отвергается. |
| S queue-specs и I specs.py | Чтение спеки без доставки не требует переноса. Неверный ключ в шапке, неизвестное состояние, неверные пары и цикл отклоняются. Примеры разделителей в теле или коде не влияют на разбор. Переписка не требуется для зачёта и остаётся у запуска. |
| S recovery, engine-state и attempt-timeout. I runtime::boundaries, journal_changes и delivery::{timeout,verify_timeout,lost_receipt} | Отказ INSERT допуска, пауза или stop до допуска не выдают работу. При паузе сохранён резерв. Отказ квитанции, недоступность или обрыв CLI после пробы и неизвестность старта различены. Срок соседней программы действует при занятом Git. Проблема входа адресует порт без значения. |
| S queue-audit, queue-control, queue-edits с 42, documents с 42–45. I workspaces, documents.py и commit_inputs | Посторонний add и смена приоритета не перестраивают начатую интеграцию. Открытая очередь сохраняет TOML. Предпросмотр без фильтров. Покрыты границы 128 КиБ, 8 МиБ и превышение, артефакт большего размера, изменение до записи или после показа. Нельзя заменить выданное задание Git или обойти запрет снятием. В local при сохранении связей меняется поколение. Решение о повторе исключает отзыв и наоборот. |
| S queue-delivery, queue-editions, queue-candidate, queue-review-budget, queue-direct-delivery и queue-owner-criteria | Проверки писателя предшествуют следующему. Возврат получает только последний автор. Через вложение и approval проходят версии. Снимок отзывается при возврате даже по after. Для другого коммита необходима новая проверка. Проверены прямой вариант, конфликт, смена версии, отказ проверки и исчерпание бюджета. Компилятор отклоняет обходы цепочки. |
| I delivery::{retention,crash,repro,conflicts,protected_checkout,swapped} и documents.py | До коммита сохраняется tree. После обрыва сверяются конкретная ссылка и квитанция. При внешней A → C без записи A → B не появляется принятие. После записи сохраняется именно B, включая очистку деревьев и gc. Рабочая папка владельца не меняется. При подмене дерева, ссылки или постороннем файле удаление запрещено. |
| S queue-specs и I specs.py | Для пары r8tm30sv ручной awaiting-owner в actual не закрывает зависимость. Внешний completed в кандидате требует решения по п. 2. В доверенной базе та же пара может быть доказательством до нового назначения. После переноса путь входа прежний. Проверяются режим, байты постановки, своя пара, чужие документы и draft, версия лога предшественника. |
| I examples.py compare, S queue-delivery, queue-audit и I retention | Сравнение H → B и A → результат по записанным версиям и атрибутам. Проверены смена ветки, недоступная статистика и сохранение принятия после ошибки экспорта или остановки. Поле partial сообщает о принятой части при неуспехе, отдельного пути частичного завершения нет. |
| Записи 025 manual-32-import/move и single/batch из строки 3.6 | Сверены 32 ручных входа по 8192 байта из 020. 32 события, 570 357 байт истории. После move — 33 и 602 220. Для 100 входов после 20 move при поштучном вводе проверка БД при повторном открытии 2,639 мс, восстановление 429,873 мс. Для пакетного ввода 0,901 и 108,941 мс. Отказ от проверки старых строк не оправдан. |

Сверены оба конца замен по `rg -n 'autoMerge|auto.merge|--partial|--finish|has_cleanups|queue_view|publish_branch|NAMES|starts_with\("queue"|todo!|unimplemented!|#!?\[(allow|expect)\(' src tests examples tools scenarios skills .github docs README.md AGENTS.md` и `rg -n 'update-ref|refs/heads/|git merge|index.lock' src tests`. autoMerge остался в отказе старому ключу и отрицательной проверке. Запись HEAD касается только своего отсоединённого дерева, прочие update-ref — служебные ссылки. Сохранение и включение коммита в ветку выполняет владелец. Специального вопроса deliver нет. У старого queue нет второго диспетчера. Нет подавления предупреждений и заглушек на рабочем пути. Фиктивные модели, приёмники и сеть существуют только в испытаниях. Исторический аудит, соседние постановки и установленные навыки не менялись.

## Готовность

| Критерий / проверка | Доказательство |
| --- | --- |
| 1. Все 38 пунктов и дополнительные находки | Таблица 016 содержит 29 «исправлено», 7 «проверено и сохранено», 2 «снято с доказательством». Сопоставлены обе стороны замены, отрицательные случаи, пакеты и feature, встроенная и файловая документация, сценарии, шаблоны, активные спеки 027 и 028, состав выпуска. Для перечисленных регрессий приведены результаты до и после. |
| 2. Границы и независимое ревью | `cargo run --locked --offline --example architecture` — 80 модулей. Временная копия, 35 проб — 32 запрета, включая цикл, и 3 разрешённых примера. Контрольные случаи и исправления в этапах 5 и 8 и разделе ревью. |
| 3. Сценарии и матрица отказов | В debug и из архива вне проекта сверены три справки и список JSON. Все 55 имён запущены с 42, повторены представители всех прежних групп с 43, для queue-edits также 1, для queue, queue-review, queue-base-name, queue-edits — 18446744073709551615. Сохранены три демонстрации расхождения с ожидаемой диагностикой. |
| 4. Документация и стоимость изменения | Этапы 3, 4, 7 и 8. Процесс только TOML, четыре независимые пробы с diff, три профиля и отдельный generate. Сверено 124 локальных адреса и якоря, из них адрес шаблона исходного корпуса разрешается в ai-skills по `git -C ../ai-skills cat-file -e 8158903:skills/setup/AGENTS.template.md`. В распакованном архиве — 105 из 105. Схемы проверяют T schemas и сценарии через simulation::public. |
| 5. Финальная сверка | Независимый review_026 и исполнитель сверили выдачу, отказ допуска, действие, квитанцию, отзыв, восстановление, принятие и освобождение. Рецензент перепроверил пробу с чужим файлом и двумя писателями, исправления архитектурных запретов, карту и справку. Открытых замечаний нет. |
| Локальный комплект | Копия итоговых src, Cargo.toml, Cargo.lock, tools, docs, README, LICENSE, tests, scenarios, examples, skills в отдельном каталоге. `./tools/release`, `mkdir dist`, копирование архива в dist, `export GITHUB_REPOSITORY=AlexanderGureev/autopilot RELEASE_TAG=v1.4.0`, `./tools/release-assets prepare macos-arm64`, `./tools/check-install macos-arm64` и `python3 -I tests/examples.py extracted/autopilot dist/autopilot-macos-arm64.tar.gz` после распаковки в extracted прошли локально. SHA-256 архива c7761bfdd5de9f06432d3096fc907325678bf60560e041f5e1ddf308d145f007. 72 файла, в том числе все 52 файла examples, 7 файлов scenarios и 8 файлов docs. Байты и права всех сопутствующих файлов совпали. В архиве отсутствуют исходники, тестовые подключения, рабочие данные и история спек. Ничего не опубликовано. |
| Общая проверка проекта | 2026-12-19, `./tools/check` с изолированными HOME и TMPDIR, CARGO_NET_OFFLINE=true, GIT_CONFIG_NOSYSTEM=1 и чистым окружением с путями к инструментам и локальному кэшу. Код 0. Пройдены fmt, check, Clippy всех целей с -D warnings, Architecture OK (80 modules), Document lifecycle, Specs delivery, Examples, History and cleanup, Pinned runs (0.0.1-nightly.1 и 1.4.0), Workspaces, Notification receivers, Integration OK и Simulation OK (55 scenarios, seeds 0..11, 42..45). Предупреждение Git LF → CRLF ожидаемо на намеренном преобразовании checkout. Ответы вернулись до завершения получателя во всех трёх опытах. Полный вывод до очистки сборок в `target/026/check.log`. |
