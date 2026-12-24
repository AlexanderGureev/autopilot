use std::fmt::Write;

use schemars::schema_for;
use serde_json::{Value, json};

use crate::app::{Catalog, InputSchema, Map, Operation, Plan, Project, Workflow, protocol};

const GUIDE: &str = include_str!("guide.txt");

const CHECKS: &str = r#"{"format":1,"nodes":{"format":[{"exit":0}],"test":[{"exit":0}]}}"#;
const ARTICLE: &str = r#"{"format":1,"nodes":{
  "left":[{"response":{"status":"completed","message":"OK","outputs":{"notes":"История"}}}],
  "right":[{"response":{"status":"completed","message":"OK","outputs":{"notes":"Применение"}}}],
  "article/write":[
    {"response":{"status":"completed","message":"Черновик","outputs":{"draft":"article.txt"}}},
    {"response":{"status":"completed","message":"Исправлено","outputs":{"draft":"article.txt"}}}],
  "facts":[
    {"response":{"status":"completed","message":"OK","outputs":{"accepted":true}}},
    {"response":{"status":"completed","message":"OK","outputs":{"accepted":true}}}],
  "review":[
    {"response":{"status":"completed","message":"Добавьте дату","outputs":{"accepted":false}}},
    {"response":{"status":"completed","message":"OK","outputs":{"accepted":true}}}],
  "recheck":[{"response":{"status":"completed","message":"Дата есть","outputs":{"accepted":true}}}],
  "approve":[{"answer":"approve"}],
  "export":[{"response":{"status":"completed","message":"Экспорт"}}]
}}"#;

const BUILD: &str = "Справка описывает установленный CLI. Сборку запуска смотрите в data.build через ap status --run ID --json. Старые сборки могут показывать stderr агента в журнале.";

const MODE: &str = "mode управляет выдачей действий. Обычный режим normal возможен и до старта, и при работе, ожидании или успехе. Другие режимы — paused, stopped, abandon.";

const EDIT_WARNING: &str = "Ограничения\nПри version_conflict сверьте ap queue и предложение заново. При окончательной отмене правки запрещены. data.started отмечает старт даже без ведущего. После записи работающий ведущий может сразу выдать разрешённые задачи. На паузе и после stop выдача ждёт явного продолжения.";

const EXITS: &str = "0 успех, 1 ошибка исполнения или несовпадение сценария, 2 запрос или конфигурация, 3 нужно решение или продолжение, 4 окончательная отмена запуска либо отказ от очистки";

// Clap owns the argument grammar, command descriptions and examples.
// Keep the extra reference fields in the JSON contract, outside the parser.
fn notes(topic: &str) -> Value {
    match topic {
        "history" => json!({
            "result":"Из корня проекта покажет прямые графы и очереди local и git этой рабочей папки, от новых к старым. ID, workflow, local или ветка, версия CLI, состояние из status и байты материалов без перехода по ссылкам.",
            "read":"Скопируйте ID для status, watch, inspect, logs или events с --run ID. При недоступной сборке см. get update. Неизвестные state и sizeBytes в JSON равны null, причину показывает reason.",
            "cleanup":"Для предварительной проверки удаления используйте autopilot clean --run ID --dry-run."
        }),
        "clean" => json!({
            "preview":"Начните с autopilot history и autopilot clean --dry-run из корня проекта. План охватывает только эту рабочую папку. Список artifacts покажет, какие выходы будут утрачены. Размер материалов в байтах не гарантирует прироста свободного места.",
            "result":"Необратимо удаляет историю и материалы свободных закрытых запусков. С --run ID удаление без вопроса. Для общего плана в терминале введите yes, по умолчанию отказ. Вне терминала используйте --dry-run или --run ID.",
            "protection":"remove снимает задачу. Даже пустая открытая очередь защищена от clean. stop --abandon --run ID окончательно отменяет запуск и сохраняет историю. Закройте watch, проверьте git worktree list и оставленные изменения. Очистка закрытой очереди git удаляет служебные ссылки. До удаления выполните git branch ИМЯ ИТОГОВЫЙ_SHA.",
            "recovery":"После сбоя повторите просмотр. При сохранённой записи проверьте status --run ID. Для остатков с recovery=true повторите clean --run ID. Освобождаются только свободные сборки без ссылок во всех проектах. Повторная проверка сборок — ap update."
        }),
        "update" => json!({
            "install":"Первую установку выполните по README через официальный install.sh. Нужен управляемый ~/.local/bin/autopilot или его ссылка ap. Cargo, отдельная копия и исполнитель AUTOPILOT_ROLE не могут обновлять установку.",
            "channel":"Без аргумента сохраняется канал установленной версии. Явный stable выбирает Latest, nightly — экспериментальную сборку. Оба канала относятся к публичной альфе. Сверьте autopilot --version и SHA-256.",
            "runs":"Первая запись run или add закрепляет сборку. Пауза, ответы, повторный run и чтение закрытой истории работают с ней без сети. Обновление убирает свободные сборки без ссылок.",
            "recovery":"Для указанной в ошибке версии проверьте архив платформы по SHA256SUMS или возьмите оригинал локальной сборки. Сверьте SHA-256 самого бинарника и восстановите его как ~/.local/share/autopilot/versions/<версия>-<sha256>/autopilot. Не переключайте текущую ссылку. Подробности и переход с формата 5 в docs/guide.md.",
            "result":"channel, previousVersion, version и changed. Только переключение этой командой даёт changed=true."
        }),
        "available" => json!({
            "selection":"Выбор записи\nap available --source ИМЯ читает записи для вычисления SHA-256. Сначала проверьте препятствия и изменения, затем назначения. Для add нужен ключ первого столбца. Для move, remove и --after возьмите jobId из ap queue.",
            "preview":"Проверка пакета\nap add --source ИМЯ --dry-run -- '-файл с пробелом'. Доступность в источнике не гарантирует успешный план или замену. Для зависимостей может понадобиться --with-deps или совместимое назначение.",
            "result":"Ревизии\nap available --json показывает source, target, provenance и items без тела документа. У записи есть key и references. При проблеме смотрите problem. Если хеш неизвестен, нет revision и для назначенной записи нет changed. Иначе changed отмечает расхождение. Смотрите jobId, workflow и generation при назначении."
        }),
        "add" => json!({
            "options":"Выбор\nИспользуйте ключи ap available. При нескольких источниках нужен --source. Перед ключом с дефисом поставьте --. Для --after нужен jobId из ap queue, параметр можно повторять. --with-deps применяет выбранный процесс ко всему замыканию. --all пропускает недоступные записи. Явная ошибка отклоняет весь пакет.",
            "preview":"Предпросмотр\nap add 004 --with-deps --dry-run проверяет пакет без записи. Для полного плана добавьте --json. Сравните data.change.before с data.plan.queue, область указана в data.plan.execution.queueWorkspace. Отдельный add заново проверяет очередь, состав и ревизии записей. В CLI нет токена подтверждения. Экран watch проверяет показанное предложение.",
            "record":"Запись\nУберите --dry-run для записи. Первый сохраняющий add закрепляет сборку, определения и рабочую среду. Для непустой очереди до старта нужен ap run. Для ручной задачи укажите --workflow и по одному --input имя=значение на вход. При потере ответа сверьте ap queue. Повтор ручного add создаст ещё одно задание.",
            "replacement":"Замена\nap add КЛЮЧ --replace --dry-run показывает новое поколение того же jobId. После выдачи можно заменить только отказавший файл local после stop и сверки. При data.request откройте ap show Q --run ID. requestCreated отличает новый вопрос от уже открытого. Согласие касается только отзыва старого поколения. Повторите add --replace после согласия до resume. Новые входы проверятся заново.",
            "result":"Сверка\nВ --json сравните data.change.before и data.queue по jobId и generation. Позиция в jobs с единицы задаёт приоритет, order — интеграцию. Равные revision означают прежний состав. В change.reused перечислены явные повторные назначения, в change.excluded — пропуски --all с причинами. При change.replacement требуется отзыв.",
            "source":"Настройка источника\nВ [sources.ИМЯ] задайте adapter, directory, workflow и inputs. Поля files и specs — text (UTF-8), file (artifact) и path. Для files path совпадает с ключом, для specs это путь от корня проекта. В local используйте text или file для доступа к содержимому. Для поставки в Git передайте path из закреплённой базы в обязательный шаг подготовки. См. ap get plan --json и ap get examples documents.",
            "specs":"Спеки\nМежду строками +++ задайте format = 1, depends = [] (полные ID) и ownerCriteria = [] (номера проверок владельца). В логе нужны format = 1 и state. При внешней сдаче перенесите неизменную спеку и лог со state = \"completed\" в соседний archive. См. ap get examples publish. Нужный автору навык укажите в инструкциях. Пример отдельной проверки — ap get examples page.",
            "warning":format!("Начатая очередь\n{}\ndata.started указывает на начало работы даже без ведущего. При окончательной отмене add и --dry-run возвращают invalid_request. После закрытия add создаст другую очередь. При version_conflict заново сверьте очередь и предложение.", super::ACTIVE_QUEUE)
        }),
        "move" => json!({
            "options":"Приоритет\nВозьмите jobId из ap queue. ap move J2 --first или ap move J2 --before J1 меняет приоритет подготовки. Зависимости и барьеры сохраняются. После старта порядок интеграции закреплён. Новые поставки добавляются в конец.",
            "result":"Сверка\nВ --json найдите data.change.jobId в data.change.before.jobs и data.queue.jobs. Позиции считаются с единицы. Сравните order отдельно. При равных revision перемещения нет.",
            "warning":EDIT_WARNING
        }),
        "remove" => json!({
            "options":"Снятие\nВозьмите jobId из ap queue. ap remove J2 снимает ожидающее задание без потребителей. Для выданной задачи нужны остановка, сверка эффектов и --abandon. Снятие сохраняет историю и не отменяет внешние эффекты.",
            "result":"Сверка\nВ --json найдите data.change.jobId в data.change.before.jobs. Сравните revision и order с data.queue. Снятие последнего задания сохраняет очередь и сборку. Пополните её через add. До старта состояние queued, после старта attention, на паузе или после stop — paused. После пополнения без ведущего начатой очереди нужен resume --run ID.",
            "warning":EDIT_WARNING
        }),
        "queue" => json!({
            "result":"Состав текущей очереди по приоритету подготовки. revision нумерует изменения очереди, generation — назначения задания. dependencies задаёт обязательные связи, audits показывает группы, order — порядок интеграции Git. В progress каждой строки есть адрес и доступное пояснение.",
            "read":"Для общей диагностики используйте status --run ID из nextRead. До первой записи ID нет. Начатая очередь без задач ждёт add или stop --abandon --run ID."
        }),
        "watch" => json!({
            "keys":super::keys::table(),
            "screen":"Очередь → граф задачи → сессия шага. Enter открывает, Esc возвращает, ? показывает вопрос. На экране только ход работы. План — ap plan, коммиты и каталоги — ap status и ap inspect.",
            "session":"За пределами корня проекта watch --run ID работает только для чтения. В сессии видны выдачи текущего назначения, вопросы и подтверждённые итоги, в том числе после завершения. Между сообщениями агента показана сводка видимых действий и ошибок. Enter раскрывает сообщения, команды и результаты в пределах ленты. Лента ограничена, возможны пропуски. ?? означает неизвестное время. Команды и вывод могут содержать секреты. Для диагностики всей задачи используйте logs.",
            "owner":"При отзыве карточка сохраняет прежнюю редакцию. Когда появится новый вопрос этого шага, нажмите ? и заново сверьте версию. На графе R открывает вопрос или предложение повтора. После подтверждения повтора вы ведёте запуск. Теперь q оставляет работу в фоне, Ctrl+C выполняет stop. Проверьте предмет, версию и оставшиеся вопросы. После записи ответа проверьте, требуется ли resume.",
            "queue":format!("Аргументы с пробелами берите в кавычки. При version_conflict проверьте обновлённый состав перед повтором. {}",super::ACTIVE_QUEUE),
            "stream":"Вне TTY — текст. --json всегда выдаёт JSONL со сводками status без ввода. Первый снимок и изменения до выхода ведущего. --since N пропускает уже виденные события. Поздняя квитанция и выход ведущего могут обновить снимок с тем же cursor. Все промежуточные события доступны через get events.",
            "notifications":"В autopilot.toml укажите [notifications]\nchannels = [\"terminal\"]\nlongRunningAfter = \"45m\"\nПорог необязателен, целое число s, m или h. Только на macOS доступен второй канал desktop. Текст называет событие, задачу и проект. Вопросы, ответы и результаты в него не попадают, их показывает inbox. В status смотрите delivered, failed или unknown. Повторной отправки нет."
        }),
        "events" => {
            json!({
                "timeline":"Конечный срез решений, вопросов и вывода до границы чтения. Свяжите opened и answered или withdrawn по requestId. Если согласие утратило силу, в последующей записи смотрите changes шага и reason. Краткий текст или JSONL с --json. Только у записей движка есть cursor. Время Unix в мс. gap означает пропуск, clockSkew — расхождение часов. У параллельных ветвей порядок показа не доказывает зависимость.",
                "sensitive":"Обычный events включает полные записи, в том числе входы и stderr агентов. Не публикуйте без проверки. В --timeline служебная диагностика агента скрыта, но команды и пользовательские сообщения могут содержать секреты.",
                "cursor":"JSONL, один документ версии 2 на запись. data.cursor строго больше N, первый курсор 1. Сохраните последний cursor. По умолчанию N = 0.",
                "history":"Упорядоченные записи time (мс), event, changes по полному пути и actions. notifications содержит зафиксированные сигналы, status показывает доставку.",
                "event.type":{"reviewReplacement":"сверка и открытие запроса replace-assignment для поколения задания","activity":"достигнут порог активного времени","revise":"неизменяемая ревизия плана","begin":"старт","admit":"допуск одной попытки после проверки версии, site с каталогом и выбранной программой","attempt_timeout":"достигнут предел timeoutMs от допуска, остановка только указанной попытки","cancel":"окончательная отмена","pause":"запрет новых выдач",
                    "stop":"прерывание с сохранением","resume":"снять паузу и рассмотреть отказы","retry":"согласие на повтор nodeId после attemptId по версии cursor, resume=true разрешает продолжение",
                    "wake":"выбор после команды или по сроку повтора","answer":"решение владельца","reconciled":"сверенный исход","finished":"attemptId, outcome, diagnostics"},
                "actions.type":{"start":"Назначение до допуска. nodeId, attemptId, inputs с источником и версией, assignment с программой и выходами, session, timeoutMs при наличии, reason. У повтора retry.attemptId предыдущей выдачи. Для решения владельца retry.kind=manual. У automatic указаны cause, number, limit и dueAt","stop":"attemptId"},
                "outcome.status":["fact","completed","failed","blocked","cancelled","unstarted","unknown","lost"],
                "state":"nodes, waits и result. Успех содержит outputs, отказ содержит reason.",
                "status":{"waiting":"ожидание","active":"открытый граф","running":"получена попытка",
                    "held":"запрет предшественника","skipped":"условие ложно","succeeded":"принято",
                    "blocked":"решение владельца","failed":"ошибка","cancelled":"отмена"}
            })
        }
        "get" => json!({
            "errors":"Список → карточка с именем из списка\n  ap get workflows → ap get workflows implement\n  ap get operations → ap get operations spec.author@1\n  ap get examples → ap get examples checks\nВ карточке графа nodes связывает локальный ID с uses, а uses перечисляет вызовы самого графа. Карточки показывают проект на диске. Очередь может использовать закреплённые определения. Сохраните autopilot.toml в текущей папке и все упомянутые вложенные процессы. Проверяются все workflows/*.toml. До создания проекта доступны руководство, команды и встроенные примеры. Чистый TOML — ap get examples implement --json | jq -erj '.data.files[\"autopilot.toml\"]'."
        }),
        "plan" => json!({
            "retry":{
                "project":r#"В [execution] задайте retry = { limit = 2, delay = "30s", on = ["unstarted", "transient"] }. По умолчанию повторов нет. Шаг наследует поддерживаемые причины, общий лимит и интервал."#,
                "node":r#"В [[nodes]] с программой retry полностью заменяет правило, { limit = 0 } отключает его. Например, retry = { limit = 3, delay = "10s", on = ["transient", "invalidResponse"] }. Положительная длительность с s, m или h переходит в delayMs."#,
                "unstarted":"Временный отказ до старта программы. Только с одной этой причиной можно опустить delay. Единственная причина для command, external и служебных программ Git (serviceRetry).",
                "transient":"Только Claude Code. Числовой api_error_status 429, 502, 503 или 504 в единственном корневом result с is_error=true.",
                "invalidResponse":"У всех агентов завершённый ход с кодом 0 и отсутствующим или неверным ответом либо выходами. Отказ в доступе и повреждённый поток исключают повтор.",
                "risk":"После старта возможны повторные внешние эффекты и затраты."
            },
            "checks":r#"На check = true вход array с inputs.issues = { rejections = ["review", "facts"] } получает прежние отказы указанных проверок того же выхода. Условие when = { nonEmpty = "issues" } пропускает сверку при пустом списке. У пропущенного шага нет выходов. Пример — report-recheck в ap get examples report."#,
            "result":"Проверяет проект версии 2 и показывает план версии 2 без запуска программ. В local Git не нужен. Аргументы агента (args) и ограничения — ap get. Для --workflow передайте по одному --input имя=значение на порт. На [[nodes]] с программой допустим timeout = \"10m\". В плане timeoutMs ограничивает каждую указанную фазу timedPhases отдельно. longRunningAfter только уведомляет. wait --timeout ограничивает наблюдателя. Для автоповторов см. data.retry в --json. После старта возможны повторные эффекты и расходы. invalid_request относится к запросу и --input, invalid_project к TOML, схеме и связям.",
            "errors":"При неизвестной ссылке в --json смотрите error.diagnostic. Найдите file, node и field (индексы с нуля), сверьте received с available. Для words.coutn выберите words.count и повторите plan. Если имя операции неизвестно, проверьте [operations] в autopilot.toml или сохранённый список встроенных операций. Для Markdown добавьте --graph.",
        }),
        "status" => {
            json!({"storageVersion":crate::app::FORMAT,"build":"У сохранённого запуска version и sha256 закреплённого CLI. Показан и после закрытия.",
            "result":format!("{MODE} Из любого каталога по --run ID. Результат смотрите в state, при успехе state=succeeded и active=false. В workspace и target указана область управления. Последнее сообщение доступно в inspect --attempt, в сводке видны его тип и время. Для Git gitResult показывает базу и последний принятый коммит, complete и команду diff. У каждого jobs[].accepted своя пара SHA. executors содержит выданные попытки, live означает присутствие ведущего процесса. Код 0 подтверждает чтение даже при ошибке запуска. В полном отчёте run сводка находится в data.status. Скопируйте attemptId для inspect, logs и events --timeline. Если после старта снято последнее задание, состояние attention, на паузе и после stop — paused."),
            "progress":"До срока повтора в waits указан retryDelay и dueAt в мс Unix. В counts.retries учитываются только автоматические выдачи этого хода. Готово counts.steps.succeeded + skipped из total. Вызовы workflow исключены. counts.nodes и counts.succeeded охватывают весь план. counts.attempts считает выдачи, включая служебные фазы, counts.active — действующие выдачи, counts.waiting — пути в waits. Выдача не подтверждает старт программы.",
            "read":"Просмотрите весь attention и waits по waitOrder. kind — состояние шага, outcome — ответ исполнителя, exitCode — код процесса. Если сработал repairLimit, откройте inspect шага и проверьте замечания. rejectedAttemptId относится к отклонённой редакции. nextRead ведёт к inspect, show или inbox. У каждого сбоя есть адрес inspect. Для повтора одного агента откройте retry из nextRead шага. Сверьте resolution. Выполняйте nextStep только по поручению владельца."
            })
        }
        "inspect" => {
            json!({
            "selection":"inspect JOB возвращает result задания или корня запуска. inspect STEP возвращает nodeId и result только выбранного шага с полными outputs. В nodes остаются версии материалов. При совпадении имени шага с корнем inspect 1 возвращает оба результата, включая nodes[1].state. Последняя выдача — последний ID в attemptIds. Фактические входы и доступные потоки читайте через --attempt.",
            "review":"В review.verdicts поле accepted содержит true, false, pending или skipped. У пропущенной проверки есть причина в status, выходов нет. Для выданной сверки inspect --attempt показывает inputs и при условии when.nonEmpty также matched=true.",
            "artifacts":"В Git сверяйте delivery.baseSha и candidateSha. Команду diff выполняют в repository. Для успешных выходов inspect JOB --run ID показывает name, path, sizeBytes и sha256. Скопируйте результат до явной очистки запуска.",
            "result":"План, ожидания, attemptIds текущего назначения и следующий шаг. Исполнитель относится к последней выдаче. В ap inspect --run ID --attempt A сопоставьте phase, executor и reason. При attempt_timeout проверьте timeoutMs, stopReason, resultKnown и nextRead. Смотрите site.workspace, site.program, requestedOutputs и requestedSession. У исходной попытки проверяйте retryCause и retryBlock, у новой retry.kind (manual или automatic) и retry.attemptId предыдущей попытки. diagnostics.programStart — confirmed, notStarted или unknown. groupStopped сообщает об остановке группы. Снимок Git — отдельный шаг после подготовки. У повтора своя причина. Старые назначения доступны по ID выдачи. По attemptId доступны задание, входы, outcome исполнителя и decision движка. При failed сверяйте сообщение адаптера и код выхода. При отказе смотрите также outcome.fact.defect, вердикт accepted, turn.repair и предел maxRepairs. Для имени с дефисом используйте inspect --run ID --json -- --help.",})
        }
        "logs" => json!({
            "result":"Команда — stdout и stderr, external — stderr, агент — сообщения, инструменты и результаты. У Git нет потока. В data массив, при --follow JSONL. kind=notice поясняет, gap отмечает пропуск. Они не расходуют --tail и сохраняют место среди попыток. historical отмечает прошлые попытки, attemptIds перечисляет объединённые фазы Git.",
            "follow":"Ctrl+C и закрытие трубы прекращают только просмотр. Подписка завершается с попыткой или потерей ведущего процесса. При accepted=false текст замечания есть в последнем message этой попытки или в notice со статусом rejected. Для позднего подтверждения Git прочитайте logs заново.",
            "storage":"При утрате файлов доступна часть диагностики без точного времени. Команды и сообщения могут содержать секреты. Причина в ap inspect --run ID --attempt A --json. Полные события могут содержать чувствительные данные и соседние действия.",
            "build":BUILD
        }),
        "wait" => json!({
            "result":"До начала очереди ждёт запуска. После старта внимание включает запрос, отказ, паузу и отсутствие ведущего. После снятия последней задачи wait возвращает 3, а --for completed ждёт закрытия. Любой терминальный исход завершает ожидание. --for completed продолжает ждать после исправимого отказа, паузы или потери ведущего, в том числе до следующего resume.",
            "timeout":"По умолчанию без ограничения. --timeout 10m ограничивает только клиента, Ctrl+C прекращает только ожидание. При истечении код 1, wait_timeout, runId и подсказка status --run ID. Запуск продолжается."}),
        "inbox" | "show" | "answer" => {
            json!({
            "privacy":"Ответ виден назначенному исполнителю и сохраняется в частных материалах запуска. Не передавайте секреты. clean удаляет локальную историю. Доверенная программа может записать произвольный текст вне неё, Autopilot его не фильтрует.",
            "replacement":"Согласие на replace-assignment разрешает отозвать старое назначение. До resume повторите add с тем же ключом и --replace. В ответе replaceAssignment указывает jobId.",
            "decision":"При stale_request сверьте inbox и откройте действующий ID через show. Повтор обязательной проверки отзывает согласование. Даже при прежней revision нужен новый requestId. Повтор того же ответа не создаёт второй записи. question — дословный текст до EOF. approval — только явное решение человека по subject и revision. accepted означает запись ответа. Команда не ждёт подтверждения desktop. Доставку можно сверить в status. Если есть remainingRequests, сначала откройте ap inbox --run ID из nextRead, даже при needsResume=true. Без вопросов устраните препятствия из ap status --run ID. При needsResume=true по поручению выполните ap resume --run ID для продолжения или сверки. Отказ оставляет зависимые шаги остановленными. resume позволяет пересмотреть отказ и может запустить другие разрешённые действия. accept-criteria подтверждает критерии конкретного кандидата. Подтверждение recheck-snapshot разрешает повторный снимок исправленного дерева."})
        }
        "pause" => {
            json!({"result":"Приостанавливает выдачу и допуск до resume или явного продолжения в retry. Уже допущенные действия могут завершиться."})
        }
        "stop" => {
            json!({"result":"Обычный stop останавливает исполнителей и оставляет незакрытый запуск в mode=stopped, state=paused. Окончательная отмена только через stop --abandon --run ID. До старта можно закрыть даже пустую очередь после remove без выдачи задач. Обычный stop допускает правки очереди. С записи окончательной отмены состав зафиксирован, вопросы и согласия на отзыв закрыты. История и неизвестные исходы сохраняются. Код отмены 4 после освобождения всех резервов."})
        }
        "retry" => json!({
            "result":"В корне проекта выберите полный путь из status и inspect. Для пути с дефисом используйте ap retry --run ID --json -- -step. Без --run запуск выбирается как для resume. Без --confirm с --json или вне терминала код 3 означает предложение или открытый вопрос из show. Ответ на вопрос передайте через answer.",
            "owner":"Сверьте причину, версию и последствия. Проверьте попытку из nextRead. По явному решению владельца выполните ap retry STEP --run ID --confirm TOKEN с confirmation этого предложения. При version_conflict снова откройте предложение. Запись согласия разрешает одну выдачу. Результат смотрите в сводке или отчёте ведущего.",
            "terminal":"На графе нажмите R, затем Enter для подтверждения или Esc для отмены (код 4 в отдельной команде). После паузы или stop подтверждение продолжает запуск и может выдать другую разрешённую работу. При открытом отзыве сначала завершите замену или отмените её общим resume.",
            "keys":super::keys::table(),
        }),
        "resume" => json!({
            "keys":super::keys::table(),
            "result":"Закреплённая сборка сверяет исполнителей, материалы и результаты. Ctrl+C, SIGHUP и SIGTERM в ведущем процессе выполняют stop. Закрытый запуск возобновить нельзя. Самостоятельный resume для начатой пустой очереди возвращает 3. Пополните её через add или выполните stop --abandon --run ID. При нескольких запросах проверьте весь список через ap inbox --run ID и каждый предмет через ap show Q --run ID. Если ошибка в фиксированных данных графа, изучите status и исправьте план для нового запуска. При unknown эффект не установлен. Проверьте его, затем передайте решение владельца через answer.",
            "replacement":"Продолжение без замены отменит запросы и согласия на отзыв. После одобрения replace-assignment сначала повторите add --replace.",
            "approval":"Одно одобрение повтора даёт ровно один повтор на тех же входах после сверки остановки либо одну доработку с перепроверкой. Возможен повтор эффекта. Отказ сохраняет остановку. Оператор не принимает решение за владельца."}),
        "run" => json!({
            "result":"В терминале открывает очередь с прогрессом всех задач или граф одной задачи. Вне TTY выводит текст. С --json пишет план в stderr и один итоговый документ в stdout. Успех виден по data.status.state=succeeded, active=false и data.state.result.status=succeeded. В обоих объектах mode=normal означает обычную выдачу. Старый запуск обслуживает закреплённая за ним сборка. См. ap get status.",
            "queue":"Без --workflow запускает очередь на сборке первого сохраняющего add. Повторный run показывает состояние начатой очереди даже после снятия последней задачи. Для продолжения после пополнения без ведущего выполните resume --run ID. Для нового прямого графа используется текущая версия. Для просмотра до запуска используйте autopilot plan.",
            "keys":super::keys::table(),
            "errors":"Доверенные программы работают с правами пользователя и должны оставаться в своей группе. Проверьте PATH и права запуска. timeout узла включает проверку CLI и паузу выдачи. longRunningAfter только уведомляет. При остановке откройте запрос через show или причину через inspect. Для продолжения см. autopilot get resume. При работающем ведущем resume возвращает сводку. После stop --abandon или самостоятельного resume итог и сводка приходят в полном отчёте.",
        }),
        "simulate" => json!({
            "answers":format!("Сохраните TOML из ap get examples checks и рядом checks.json\n{CHECKS}\n  ap simulate --workflow checks --answers checks.json --json\n\nВ другой папке сохраните TOML из ap get examples report и рядом article.json\n{ARTICLE}\n  ap simulate --workflow report-recheck --answers article.json --json\nreview вернёт статью автору. Обе проверки повторятся, recheck получит прошлый отказ, approve разрешит условный экспорт второй редакции."),
            "file":r#"Один файл UTF-8 только для --workflow. В nodes укажите полные пути шагов из plan и массив записей для каждого по порядку. Пропуск не расходует запись. Для command нужен целый exit и возможен строковый stdout. Для external и agent нужен response по схеме ap get run --json. После blocked добавьте {"answer":{"text":"Вариант Б"}} и следующий результат. Для согласования укажите {"answer":"approve"} или {"answer":"reject"}.
Без файла симуляция ждёт первый результат. При коде 3 дополните массив для шага из data.waitingFor.action.nodeId записью из expected, заполните outputs по схеме порта. Если waitingFor равен null, проверьте data.state.requests. Вопросы обрабатываются по путям. Повторите команду с начала. При отказе экспорт закрыт. Лишние записи при успехе дают код 2.
К exit или response можно добавить delayMs (целые мс от 0). При таймауте уменьшите delayMs до срока шага или ниже и повторите пробу. Согласовать служебный повтор в файле нельзя. Предел виртуального времени 60000 мс."#,
            "result":format!("Программы не запускаются. В отчёте preview видны входы и ответы, итог — data.state.result.status. Входные файлы читаются как в plan. У выходных файлов синтетические версии. Симуляция не проверяет байты и качество результата, не сохраняет запуск или согласие. {MODE}\n\
                Встроенный сценарий работает без проекта. Пример перебора порядков событий\n  autopilot simulate --scenario model-check-admission --seed 42 --json\n\
                Для model-check-* код 0 подтверждает полный обход в заданных границах. Seed его не сокращает. В data.history одна ветвь. Границы и команды — docs/invariants.md."),
            "errors":"В --json поле waitingFor описывает ожидаемый ответ. Для сценария код 0 означает совпадение с ожиданиями. Для повтора укажите тот же seed (по умолчанию 0).",

        }),
        _ => json!({}),
    }
}

fn page(cmd: clap::Command, scenarios: &[&str]) -> clap::Command {
    if cmd.is_hide_set() {
        return cmd;
    }
    let topic = cmd.get_name();
    let mut text = format!("Пример  {}\n", cmd.get_after_help().unwrap());
    let notes = notes(topic);

    for (field, value) in notes.as_object().unwrap() {
        if matches!(topic, "run" | "resume" | "retry") && field == "keys" {
            writeln!(
                text,
                "В интерактивном терминале ведущий открывает экран. {} выполняет stop, {} оставляет работу в фоне и освобождает терминал. Клавиши — ap get watch.",
                super::keys::STOP.0,
                super::keys::DETACH.0
            )
            .unwrap();
        } else if let Some(note) = value.as_str() {
            if matches!(topic, "available" | "add" | "move" | "remove") {
                text.push('\n');
            }
            writeln!(text, "{note}").unwrap();
        }
    }

    if topic == "simulate" && !scenarios.is_empty() {
        writeln!(text, "Сценарии (--scenario)").unwrap();
        for row in scenarios.chunks(3) {
            writeln!(text, "  {}", row.join("  ")).unwrap();
        }
    }
    write!(text, "Подробнее — autopilot get {topic} --json").unwrap();

    cmd.help_template("{about}\n{usage-heading} {usage}\n{all-args}{after-help}")
        .after_help(text)
}

pub(crate) fn parse(
    argv: &mut [std::ffi::OsString],
    scenarios: &[&str],
) -> Result<super::Args, clap::Error> {
    use clap::{CommandFactory, FromArgMatches};

    // Clap checks subcommand constraints before propagating global flags.
    if argv.len() > 2 && argv[1] == "--json" && !argv[2].to_string_lossy().starts_with('-') {
        argv.swap(1, 2);
    }
    let mut matches = super::Args::command()
        .mut_subcommands(|cmd| page(cmd, scenarios))
        .try_get_matches_from(argv.iter())?;
    super::Args::from_arg_matches_mut(&mut matches)
}

pub(crate) fn local(name: Option<&str>, scenarios: &[&str]) -> Result<String, String> {
    use clap::CommandFactory;

    let mut root = super::Args::command().mut_subcommands(|cmd| page(cmd, scenarios));
    root.build();
    let cmd = match name {
        None => &mut root,
        Some(name) => root
            .find_subcommand_mut(name)
            .filter(|cmd| !cmd.is_hide_set())
            .ok_or_else(|| format!("Неизвестная команда {name}. Откройте ap get commands"))?,
    };
    Ok(cmd.render_help().to_string().trim_end().to_owned())
}

pub(crate) fn get(
    topic: Option<&str>,
    name: Option<&str>,
    catalog: Option<&Catalog>,
    scenarios: &[&str],
    answers_schema: fn() -> Value,
    machine: bool,
) -> Result<Value, String> {
    use clap::CommandFactory;

    let Some(topic) = topic else {
        return Ok(json!(format!(
            "Autopilot {}\n{GUIDE}Коды выхода — {EXITS}.\n{BUILD}",
            env!("CARGO_PKG_VERSION")
        )));
    };

    if let Some(suggest) = match topic {
        "workflow" => Some("workflows"),
        "operation" => Some("operations"),
        _ => None,
    } {
        let fix = name.map_or_else(|| format!("ap get {suggest}"), |key| lookup(suggest, key));
        return Err(format!("Неизвестная тема {topic}. Используйте {fix}"));
    }

    let mut root = super::Args::command();
    if let Some(extra) = name
        && !matches!(topic, "workflows" | "operations" | "examples")
    {
        if topic == "commands"
            || root
                .find_subcommand(topic)
                .is_some_and(|cmd| !cmd.is_hide_set())
        {
            return Err(format!("Лишнее имя {extra:?}. Используйте ap get {topic}"));
        }
        return Err(format!(
            "Неизвестная тема {topic}. Откройте ap get commands"
        ));
    }

    match topic {
        "commands" => {
            let commands: Value = root
                .get_subcommands()
                .filter(|cmd| !cmd.is_hide_set())
                .map(|cmd| {
                    (
                        cmd.get_name().to_owned(),
                        json!(cmd.get_about().unwrap().to_string()),
                    )
                })
                .collect();
            return Ok(commands);
        }
        "examples" => return super::examples::examples(name, machine),
        "workflows" | "operations" => {
            let project = catalog.ok_or("Откройте проект с autopilot.toml")?;
            if machine || name.is_some() {
                return if topic == "workflows" {
                    workflows(project, name)
                } else {
                    operations(project, name, machine)
                };
            }
            let mut text = String::new();
            let first = if topic == "workflows" {
                for (name, g) in &project.graphs {
                    writeln!(
                        text,
                        "{name}  {}",
                        g.source.description.as_deref().unwrap_or_default()
                    )
                    .unwrap();
                }
                project.graphs.keys().next()
            } else {
                for (uses, def) in &project.definitions {
                    writeln!(
                        text,
                        "{uses}  {}",
                        def.description
                            .as_deref()
                            .unwrap_or_else(|| kind(&def.operation))
                    )
                    .unwrap();
                }
                project.definitions.keys().next()
            };
            if let Some(first) = first {
                write!(text, "Карточка → {}", lookup(topic, first)).unwrap();
            } else {
                text.push_str("Каталог пуст.");
            }
            return Ok(json!(text));
        }
        _ => {}
    }

    let mut data = notes(topic);
    let cmd = root
        .find_subcommand_mut(topic)
        .filter(|cmd| !cmd.is_hide_set())
        .ok_or_else(|| format!("Неизвестная тема {topic}. Откройте ap get commands"))?;
    data["example"] = json!(cmd.get_after_help().unwrap().to_string());
    let text = local(Some(topic), scenarios)?;
    if !machine {
        return Ok(json!(text));
    }

    root.build();
    let usage = root
        .find_subcommand_mut(topic)
        .unwrap()
        .render_usage()
        .to_string();
    data["usage"] = json!(usage.trim_start_matches("Usage: "));
    data["help"] = json!(text);
    data["exitCodes"] = json!(EXITS);
    if let Some(schema) = crate::app::schema::result(topic) {
        data["resultSchema"] = schema;
    }
    match topic {
        "plan" => {
            let adapters = crate::app::sources::Adapter::ALL;
            let mut project = json!(schema_for!(Project));
            project["$defs"]["Source"]["properties"]["adapter"]["enum"] =
                json!(adapters.iter().map(|a| a.name).collect::<Vec<_>>());
            project["$defs"]["Source"]["allOf"] = json!(adapters.iter().map(|a| {
                let fields=a.fields.iter().map(|(key,_)|*key).collect::<Vec<_>>();
                json!({"if":{"properties":{"adapter":{"const":a.name}}},
                    "then":{"properties":{"inputs":{"additionalProperties":{"properties":{"from":{"enum":fields}}}}}}})
            }).collect::<Vec<_>>());
            data["sourceAdapters"]=json!(adapters.iter().map(|a| (a.name,json!({"fields":a.fields.iter().copied().collect::<std::collections::BTreeMap<_,_>>(),"requiresGit":false}))).collect::<std::collections::BTreeMap<_,_>>());
            data["schemas"] = json!({"version":crate::app::JSON_VERSION,"project":project,"workflow":schema_for!(Workflow),"plan":schema_for!(Plan)})
        }
        "run" => {
            data["continuation"] = json!(
                r#"Фрагменты разных запросов к исполнителю. Имена выходов и пути условны. У external эти поля в корне JSON в stdin. В общем пакете агента они находятся внутри request рядом с request.inputs. Пакет также содержит assignment, outputs (схемы), work, recovery и protocol. Способ передачи через stdin выбирает адаптер CLI. Например, agy получает одну строку JSON с событием user и текстом всего пакета в message.content.
Первый ход  {"inputs":{"topic":"Тема"}}
Доработка  {"inputs":{"topic":"Тема"},"repair":[{"attemptId":"1:author:1","output":"draft","nodeId":"review","message":"Добавьте пример"}],"previousOutputs":{"draft":{"revision":4,"value":".autopilot-copy-previous-abc"}}}
Повтор без предыдущего выхода при дефекте сдачи  {"inputs":{"spec":"spec/actual/010-page.md"},"repair":[{"attemptId":"J1:J1/author:2","output":"J1/ship/snapshot.tree","nodeId":"J1/ship/snapshot","message":"Отсутствует лог"}],"previousOutputs":{}}
Ответ на blocked  {"inputs":{"topic":"Тема"},"requestId":"Q1-run","answer":"С примерами"}
Для specs исходный inputs.spec сохраняется. Если 010-page.md уже перенесена, найдите по полному ID 010 единственную пару spec/archive/010-page.md и spec/archive/010-page-log.md, продолжайте там. Не создавайте копию в actual.
В repair указан attemptId автора проверенной редакции. Текущий attemptId новый. Для артефакта previousOutputs.draft.value — относительный путь к выданной копии. Ответ и доработка не совмещаются."#
            );
            data["response"] = json!(
                r#"external завершает процесс с кодом 0 и пишет один JSON в stdout. Пример для проверки с единственным выходом accepted — {"status":"completed","message":"Проверка пройдена","outputs":{"accepted":true}}. Другие статусы — blocked с вопросом и failed с причиной, без outputs. approval — отдельный узел. Если согласование идёт параллельно с проверкой D, её отказ может отменить основание согласия уже после допуска программы. Программа не перезапускается. Для просмотра после D задайте after = ["D"] у согласования. Агент отвечает по схеме провайдера в поле response. Верните ровно объявленные выходы, без дублей ключей. У встроенного автора outputs пуст, дерево фиксирует Git."#
            );
            data["schemas"] = json!({"version":1,"request":schema_for!(protocol::Request),"response":schema_for!(protocol::Response)})
        }
        "simulate" => {
            data["scenarios"] = json!(scenarios);
            data["schemas"] = json!({"answers":answers_schema()});
            data["examples"] = json!({
                "checks":serde_json::from_str::<Value>(CHECKS).unwrap(),
                "report-recheck":serde_json::from_str::<Value>(ARTICLE).unwrap(),
            });
        }
        _ => {}
    }

    Ok(data)
}

fn lookup(topic: &str, name: &str) -> String {
    let separator = if name.starts_with('-') { "-- " } else { "" };
    format!(
        "ap get {topic} {separator}{}",
        shlex::try_quote(name).unwrap()
    )
}

fn example_value(schema: &Value) -> Value {
    if let Some(v) = schema
        .get("const")
        .or_else(|| schema["enum"].get(0))
        .or_else(|| schema.get("default"))
    {
        return v.clone();
    }

    if let Some(parts) = schema["allOf"].as_array() {
        for part in parts {
            let candidate = example_value(part);

            if InputSchema::Single(schema.clone())
                .validate(&candidate)
                .is_ok()
            {
                return candidate;
            }
        }
    }

    let target = schema["$ref"]
        .as_str()
        .and_then(|s| s.strip_prefix('#'))
        .and_then(|pointer| schema.pointer(pointer))
        .unwrap_or(schema);

    if let Some(pattern) = target["pattern"].as_str() {
        return json!(pattern.trim_start_matches('^').trim_end_matches('$'));
    }

    match schema["type"].as_str() {
        Some("object") => {
            let mut object = json!({});

            if let Some(required) = schema["required"].as_array() {
                for key in required.iter().filter_map(Value::as_str) {
                    object[key] = example_value(&schema["properties"][key]);
                }
            }
            object
        }
        Some("array") => json!([]),
        Some("integer" | "number") => json!(0),
        Some("boolean") => json!(false),
        Some("null") => Value::Null,
        _ => json!("example"),
    }
}

fn sample(port: &InputSchema) -> Option<Value> {
    port.schemas()
        .iter()
        .map(example_value)
        .find(|v| port.validate(v).is_ok())
}

fn node(uses: &str, inputs: &Map<InputSchema>) -> String {
    let mut text = format!("[[nodes]]\nid = \"step\"\nuses = {uses:?}\n");

    for (key, schema) in inputs {
        if !schema.artifact()
            && let Some(value) = sample(schema)
            && let Ok(literal) = toml::Value::try_from(&value)
        {
            writeln!(text, "inputs.{key:?} = {{ value = {literal} }}").unwrap();
        } else {
            writeln!(
                text,
                "# Шаблон. Замените source.port ссылкой на подходящий выход."
            )
            .unwrap();
            writeln!(text, r#"inputs.{key:?} = {{ from = "source.port" }}"#).unwrap();
        }
    }

    text
}

fn workflows(catalog: &Catalog, name: Option<&str>) -> Result<Value, String> {
    let Some(name) = name else {
        return Ok(Value::Array(catalog.graphs.iter().map(|(name,g)|{
            json!({"name":name,"description":g.source.description,"inputs":g.source.inputs,"version":g.source.version})
        }).collect()));
    };

    let g = catalog.workflow(name)?;
    let mut entry = json!({"name":name,"version":g.source.version,"inputs":g.contract.inputs,"outputs":g.contract.outputs,
        "permissions":"План не запускает исполнителей. Перед запуском проверьте действия, ресурсы и права программ в плане."});

    if let Some(desc) = &g.source.description {
        entry["description"] = json!(desc);
    }

    let uses: Vec<_> = catalog
        .definitions
        .iter()
        .filter_map(|(key, def)| {
            matches!(&def.operation,Operation::Workflow{workflow} if workflow==name).then_some(key)
        })
        .collect();

    entry["uses"] = json!(uses);
    entry["nodes"] = g
        .source
        .nodes
        .iter()
        .map(|node| (node.id.clone(), json!(node.uses)))
        .collect();

    let mut input = String::new();
    for (name, schema) in &g.contract.inputs {
        let value = match sample(schema) {
            Some(Value::String(s)) if !schema.artifact() => s,
            Some(value) if !schema.artifact() => value.to_string(),
            _ => {
                entry["template"] = json!(
                    "Подставьте значение по схеме inputs, для artifact укажите относительный путь к файлу."
                );
                if schema.artifact() {
                    "file.txt".into()
                } else {
                    "<значение>".into()
                }
            }
        };
        write!(
            input,
            " --input='{name}={}'",
            value.replace('\'', "'\"'\"'")
        )
        .unwrap();
    }
    if catalog.requires_assignment(name) {
        entry["direct"] = json!(false);
        entry["permissions"] =
            json!("Только из очереди Git. Приёмка в журнал запуска без обновления ветки.");
        entry["assignment"] = json!("Базу и рабочую папку предоставляет очередь Git.");
        let source = catalog
            .config
            .sources
            .iter()
            .find(|(_, src)| catalog.check_bindings(src, name).is_ok());
        if let Some((key, src)) = source {
            let option = if catalog.config.sources.len() > 1 {
                format!(" --source {key}")
            } else {
                String::new()
            };
            let item = if crate::app::sources::Adapter::get(&src.adapter)?
                .protected
                .is_some()
            {
                "СПЕКА"
            } else {
                "КЛЮЧ"
            };
            entry["example"] = json!(format!(
                "autopilot add{option} {item} --workflow {name} --dry-run"
            ));
        } else {
            entry["example"] = json!(format!("autopilot add --workflow {name}{input} --dry-run"));
        }
        entry["template"] = json!("Проверьте назначение, входы и связи в плане очереди.");
        return Ok(entry);
    }
    if catalog.config.milestones.iter().any(|m| m.workflow == name) {
        entry["assignment"] = json!(
            "base — SHA перед первой доставкой, head — после последней. Проверьте полную группу milestones в плане очереди."
        );
    }

    entry["direct"] = json!(true);
    let separator = if name.starts_with('-') { "=" } else { " " };
    entry["example"] = json!(format!("autopilot plan --workflow{separator}{name}{input}"));

    Ok(entry)
}

fn kind(op: &Operation) -> &'static str {
    match op {
        Operation::Command { .. } => "command",
        Operation::External { .. } => "external",
        Operation::Agent { .. } => "agent",
        Operation::Approval => "approval",
        Operation::Local => "local",
        Operation::Workflow { .. } => "workflow",
    }
}

fn operations(catalog: &Catalog, name: Option<&str>, machine: bool) -> Result<Value, String> {
    let Some(uses) = name else {
        return Ok(Value::Array(catalog.definitions.iter().map(|(uses,def)|{
            json!({"uses":uses,"description":def.description,"kind":kind(&def.operation)})
        }).collect()));
    };

    let def = catalog.definitions.get(uses).ok_or_else(|| {
        format!("unknown operation or version {uses}. See autopilot get operations")
    })?;
    let mut entry = json!({"uses":uses,"kind":kind(&def.operation),"inputs":def.contract.inputs,
        "outputs":def.contract.outputs,"example":node(uses,&def.contract.inputs)});

    if let Some(desc) = &def.description {
        entry["description"] = json!(desc);
    }

    entry["usage"] = json!(
        "Все порты обязательны. Связи и лимиты — ap plan --workflow ИМЯ или ap plan для очереди."
    );
    if def.can_check() {
        entry["checks"] = json!(
            r#"check = true проверяет inputs.subject = { from = "source.port" }. При outputs.accepted = false автор получает message и дорабатывает версию в пределах maxRepairs. Группа проверяет её заново.
Для сверки добавьте порт array. inputs.issues = { rejections = ["review", "facts"] } собирает прежние отказы этих проверок того же выхода. С when = { nonEmpty = "issues" } пустой список даёт skipped без вердикта и выходов. Пример — ap get examples report."#
        );
    }

    if matches!(
        def.operation,
        Operation::External { .. } | Operation::Agent { .. }
    ) {
        entry["continuation"] = json!(
            r#"Фрагменты запроса (у агента внутри request, входы в request.inputs)
Первый ход  {"inputs":{"topic":"Тема"}}
Ответ на blocked  {"requestId":"Q1","answer":"С примером"}
Доработка  {"repair":[{"attemptId":"1:write:1","output":"draft","nodeId":"review","message":"Добавьте пример"}],"previousOutputs":{"draft":{"revision":4,"value":"copy.txt"}}}
previousOutputs.draft.value — путь к копии артефакта. Полный протокол — ap get run --json."#
        );
        entry["response"] = json!(if matches!(def.operation, Operation::External { .. }) {
            "Один JSON в stdout и код 0. При completed верните все outputs, при blocked или failed только status и message."
        } else {
            "В response верните status, message и при completed все outputs."
        });
    }

    if def.role.is_some() {
        let node = catalog.graphs["git-delivery"]
            .source
            .nodes
            .iter()
            .find(|n| n.uses == uses)
            .unwrap();
        let bindings = format!(
            "[[nodes]]\n{}",
            toml::to_string(node).map_err(|e| e.to_string())?
        );
        entry["permissions"] = json!(def.description);
        entry["usage"] = json!(
            "example — узел из git-delivery. Для своей очереди смотрите связи, выходы и пределы возврата в ap plan."
        );
        entry["example"] = json!(bindings);
        return Ok(entry);
    }
    if let Some(argv) = def.operation.argv() {
        entry["executor"] = json!(argv[0]);
        entry["permissions"] = json!(
            "Фиксированный argv в выданной рабочей папке, права текущего пользователя. Все объявленные порты обязательны."
        );
    } else if matches!(def.operation, Operation::Approval) {
        entry["example"] = json!(format!(
            "[[nodes]]\nid='approve'\nuses='{uses}'\ninputs.subject={{from='write.draft'}}\ninputs.question={{value='Разрешить экспорт?'}}"
        ));
        entry["permissions"] =
            json!("Согласие владельца на конкретную версию. subject сохраняет исходный тип.");
    } else if let Operation::Agent {
        executor, settings, ..
    } = &def.operation
    {
        entry["executor"] = json!(executor);
        if let Some(model) = &settings.model {
            entry["model"] = json!(model);
        }
        if let Some(effort) = &settings.effort {
            entry["effort"] = json!(effort);
        }
        if let Some(args) = &settings.args {
            entry["args"] = if machine {
                json!(args)
            } else {
                json!(super::plan::agent_args(args))
            };
        }
        entry["permissions"] = json!(
            "Ключ executor выбирает адаптер и программу. Отдельная сессия в выданной рабочей папке, права текущего пользователя. Обычный агент получает instruction или skill из проекта."
        );
    } else if let Operation::Workflow { workflow } = &def.operation {
        entry["workflow"] = json!(workflow);
        entry["permissions"] =
            json!("Только действия вложенного графа. Выходы доступны после его успеха.");
    }

    Ok(entry)
}
