use std::fmt::Write;

use schemars::schema_for;
use serde_json::{Value, json};

use crate::app::{Catalog, InputSchema, Map, Operation, Plan, Project, Workflow, protocol};

const GUIDE: &str = r#"В папке с autopilot.toml команда autopilot get workflows покажет доступные процессы.

Первый запуск в examples/checks из архива выпуска или репозитория
  autopilot plan --workflow checks     Показать команды без запуска
  autopilot run --workflow checks      Выполнить format, затем test
  autopilot status --workflow checks   Посмотреть итог ещё раз
Оба шага просто печатают свои имена. ✓ Completed означает успешное завершение.

Свой процесс
  autopilot get operations                Доступные операции проекта
  autopilot get examples conditions       Условия when и порядок after
  autopilot get examples report           Вложенный процесс и согласование
  autopilot get examples implement        Минимальный autopilot.toml для разработки по спекам
  autopilot get examples implement-heavy  Рецензии и аудит
Для проверки без запуска программ откройте autopilot get simulate.
Для очереди в ветке Git начните с autopilot available и autopilot get add.
Проверьте autopilot queue и autopilot plan. Очередь запускает autopilot run.

Запускайте доверенные команды только по поручению владельца.
В терминале run открывает очередь или граф одной задачи. Клавиши — autopilot get watch. Список команд — autopilot get commands.
Справка — autopilot get ИМЯ_КОМАНДЫ. Для машинного ответа добавьте --json.

Найдите ID в autopilot history или возьмите runId из autopilot status --workflow checks --json.
Из любого каталога с тем же хранилищем выполните autopilot status --run ID.
Для конкретной выдачи скопируйте attemptId вместо A.
  autopilot inspect --run ID --attempt A
  autopilot logs --run ID --attempt A --follow
  autopilot events --run ID --timeline
Дождитесь события через autopilot wait --run ID.
Причины покажет inspect, запрос — show. Через answer передайте дословный ответ владельца.
Оператор сам согласия не даёт. При needsResume выполните autopilot resume --run ID."#;

const EXITS: &str = "0 успех, 1 ошибка исполнения или несовпадение сценария, 2 запрос или конфигурация, 3 нужен ответ, 4 отмена";

pub(crate) fn get(
    topic: Option<&str>,
    name: Option<&str>,
    catalog: Option<&Catalog>,
    scenarios: &[&str],
    machine: bool,
) -> Result<Value, String> {
    if name.is_some() && !matches!(topic, Some("workflows" | "operations" | "examples")) {
        return Err("unexpected detail name. See autopilot get commands".into());
    }

    let Some(topic) = topic else {
        return Ok(json!(format!(
            "Autopilot {}\n{GUIDE}",
            env!("CARGO_PKG_VERSION")
        )));
    };

    let mut data = match topic {
        "commands" => {
            return Ok(json!({
                "available":"источник ветки","queue":"задачи текущей ветки","add":"поставить без запуска","move":"изменить приоритет","remove":"снять задачу",
                "get":"руководство и каталог","update":"обновить CLI или выбрать канал","plan":"проверить и показать план",
                "simulate":"проверить сценарий или дойти до первого ответа","run":"исполнить в текущем проекте",
                "history":"все запуски этой рабочей папки","clean":"просмотр и необратимое удаление закрытых запусков",
                "status":"сводка","watch":"наблюдение и управление","inspect":"детали задачи, шага или попытки и причины ожидания",
                "wait":"дождаться события","events":"журнал решений и --timeline с активностью","logs":"хвост диагностики или вывод попытки с --follow",
                "pause":"пауза","stop":"остановка","resume":"сверка и продолжение",
                "inbox":"ожидающие запросы","show":"раунд","answer":"ответ владельца"
            }));
        }
        "history" => json!({
            "usage":"autopilot history [--json]",
            "result":"Из корня проекта покажет прямые графы и очереди всех веток этой рабочей папки, от новых к старым. ID, workflow или ветка, версия CLI, состояние из status и байты материалов без перехода по ссылкам.",
            "read":"Скопируйте ID для status, watch, inspect, logs или events с --run ID. При недоступной сборке см. get update. Неизвестные state и sizeBytes в JSON равны null, причину показывает reason.",
            "cleanup":"Для предварительной проверки удаления используйте autopilot clean --run ID --dry-run."
        }),
        "clean" => json!({
            "usage":"autopilot clean [--run ID] [--dry-run] [--json]",
            "preview":"Начните с autopilot history и autopilot clean --dry-run из корня проекта. План охватывает только эту рабочую папку. Размер материалов в байтах не гарантирует прироста свободного места.",
            "result":"Необратимо удаляет историю и материалы свободных закрытых запусков. С --run ID удаление без вопроса. Для общего плана в терминале введите yes, по умолчанию отказ. Вне терминала используйте --dry-run или --run ID.",
            "protection":"remove снимает задачу. stop --abandon --run ID окончательно отменяет запуск и сохраняет историю. Закройте watch, проверьте git worktree list и оставленные изменения. Очистка сама не меняет Git и не закрывает запуски.",
            "recovery":"После сбоя повторите просмотр. При сохранённой записи проверьте status --run ID. Для остатков с recovery=true повторите clean --run ID. Освобождаются только свободные сборки без ссылок во всех проектах. Повторная проверка сборок — ap update."
        }),
        "update" => json!({
            "usage":"autopilot update [stable | nightly] [--json]",
            "install":"Первую установку выполните по README через официальный install.sh. Нужен управляемый ~/.local/bin/autopilot или его ссылка ap. Cargo, отдельная копия и исполнитель AUTOPILOT_ROLE не могут обновлять установку.",
            "channel":"Без аргумента сохраняется канал установленной версии. Nightly экспериментальна. Явный stable возвращает на стабильный канал. Проверить выбор для новых запусков можно через autopilot --version.",
            "runs":"Первая запись run или add закрепляет сборку. Пауза, ответы, повторный run и чтение закрытой истории работают с ней без сети. Обновление убирает свободные сборки без ссылок.",
            "recovery":"Для указанной в ошибке версии проверьте архив платформы по SHA256SUMS или возьмите оригинал локальной сборки. Сверьте SHA-256 самого бинарника и восстановите его как ~/.local/share/autopilot/versions/<версия>-<sha256>/autopilot. Не переключайте текущую ссылку. Подробности и переход с формата 4 в docs/guide.md.",
            "result":"channel, previousVersion, version и changed. Только переключение этой командой даёт changed=true."
        }),
        "available" | "queue" => {
            json!({"usage":format!("autopilot {topic} [--json]"),"result":"available показывает спеки, расхождения, препятствия и ручную работу. queue показывает задачи, приоритет, связи, барьеры и состояние."})
        }
        "add" => {
            json!({"usage":"autopilot add <спеки...> [--workflow ИМЯ] [--with-deps] | add --all | add <спека> --replace | add --workflow ИМЯ [--input СТРОКА]","options":"--after jobId можно повторять. --dry-run проверяет изменение плана без записи. Первый сохраняющий add закрепляет сборку за очередью, для запуска используйте отдельный run.","example":"autopilot add <спека> --workflow implement --dry-run"})
        }
        "move" => {
            json!({"usage":"autopilot move jobId (--first | --before jobId)","result":"Меняет приоритет ожидающей задачи с сохранением зависимостей и барьеров."})
        }
        "remove" => {
            json!({"usage":"autopilot remove jobId [--abandon]","result":"Снять ожидающую задачу или сверенную остановленную задачу без потребителей. Снятие последней до старта сохраняет очередь и её сборку для add. Окончательная отмена всей очереди — stop --abandon --run ID."})
        }
        "examples" => return examples(name),
        "watch" => json!({
            "usage":"autopilot watch [--workflow ИМЯ | --run ID] [--json [--since N]]",
            "keys":"В заголовке видна версия закреплённого CLI. В run и watch несколько задач открываются списком, одна — графом. ↑↓ или j/k выбирают задачу, шаг или прокручивают текст. Enter открывает граф задачи, сворачивает или раскрывает группу, на шаге открывает сессию. [ и ] выбирают попытку. Прокрутка вверх фиксирует место. G возвращает к концу ленты последнего процесса, до его выдачи — последней операции. ←→ переключают вкладки по кругу. Esc назад, o очередь или сводка прямого запуска, g граф и слежение, f полный план, d детали, ? вопросы, p пауза или продолжение, h помощь. В watch клавиши q и Ctrl+C закрывают просмотр.",
            "session":"За пределами корня проекта watch --run ID работает только для чтения. Сессия шага доступна для просмотра. Видны выдачи текущего назначения, вопросы и подтверждённые итоги, в том числе после завершения. Лента ограничена, возможны пропуски. ?? означает неизвестное время. Команды и вывод могут содержать секреты. Для диагностики всей задачи используйте logs.",
            "owner":"Откройте запрос через ?. Для текста нажмите t и введите ответ дословно. Для файла введите :answer ID --file ПУТЬ. Для решения владельца a подставляет :answer ID --approve, r подставляет :answer ID --reject. Enter передаёт команду, Esc отменяет ввод. При needsResume см. autopilot get resume.",
            "queue":"В очереди введите :add 010, :move J2 --first или :remove J2. Аргументы с пробелами берите в кавычки. При конфликте проверьте обновлённый состав перед повтором.",
            "stream":"Вне TTY — текст. --json всегда выдаёт JSONL со сводками status без ввода. Первое чтение и изменения cursor до закрытия или выхода обслуживающего процесса. --since N пропускает курсоры до N включительно. Все промежуточные события доступны через get events.",
            "notifications":"В autopilot.toml укажите [notifications]\nchannels = [\"terminal\", \"desktop\"]\nlongRunningAfter = \"45m\"\nПорог необязателен, целое число s, m или h. Доставка и диагностика в status."
        }),
        "events" => {
            return Ok(json!({
                "usage":"autopilot events [--run ID [--attempt A]] [--since N | --timeline] [--json]",
                "timeline":"Конечный срез решений, вопросов и вывода до границы чтения. Краткий текст или JSONL с --json. Только у записей движка есть cursor. Время Unix в мс. gap означает пропуск, clockSkew — расхождение часов. У параллельных ветвей порядок показа не доказывает зависимость.",
                "sensitive":"Обычный events включает полные записи, в том числе входы и stderr агентов. Не публикуйте без проверки. В --timeline служебная диагностика агента скрыта, но команды и пользовательские сообщения могут содержать секреты.",
                "example":"autopilot events --run r42 --since 2 --json | jq -c '.data | [.cursor,.event.type]'",
                "cursor":"JSONL, один документ версии 1 на запись. data.cursor строго больше N, первый курсор 1. Сохраните последний cursor. По умолчанию N = 0.",
                "history":"Упорядоченные записи time (мс), event, changes по полному пути и actions. notifications содержит зафиксированные сигналы, status показывает доставку.",
                "event.type":{"activity":"достигнут порог активного времени","revise":"неизменяемая ревизия плана","begin":"старт","cancel":"окончательная отмена","pause":"запрет новых выдач",
                    "stop":"прерывание с сохранением","resume":"снять паузу и рассмотреть отказы",
                    "wake":"выбор после команды","answer":"решение владельца","reconciled":"сверенный исход","finished":"attemptId, outcome, diagnostics"},
                "actions.type":{"start":"nodeId, attemptId, inputs с источником и версией, reason","stop":"attemptId"},
                "outcome.status":["fact","completed","failed","blocked","cancelled","unstarted","unknown","lost"],
                "state":"nodes, waits и result. Успех содержит outputs, отказ содержит reason.",
                "status":{"waiting":"ожидание","active":"открытый граф","running":"получена попытка",
                    "held":"запрет предшественника","skipped":"условие ложно","succeeded":"принято",
                    "blocked":"решение владельца","failed":"ошибка","cancelled":"отмена"}
            }));
        }
        "workflows" => return workflows(catalog.unwrap(), name),
        "operations" => return operations(catalog.unwrap(), name),
        "get" => json!({
            "usage":"autopilot get [commands|get|history|clean|update|plan|simulate|run|watch|events|examples [имя]|operations [uses]|workflows [имя]] [--json]",
            "example":"autopilot get workflows checks",
            "errors":"Проверьте точное имя через get operations или get workflows. Каталог требует корректный TOML."
        }),
        "plan" => json!({
            "usage":"autopilot plan [--workflow ИМЯ [--input СТРОКА]] [--graph | --json]",
            "result":"Проверяет проект и показывает команды и связи без запуска программ.",
            "example":"autopilot plan --workflow checks --graph",
            "errors":"При ошибке проверьте имена и версии через autopilot get operations. Для просмотра вложенных шагов в Markdown добавьте --graph.",
            "schemas":{"version":1,"project":schema_for!(Project),"workflow":schema_for!(Workflow),"plan":schema_for!(Plan)}
        }),
        "status" => {
            json!({"usage":"autopilot status [--workflow ИМЯ | --run ID] [--json]","storageVersion":crate::app::FORMAT,"build":"У сохранённого запуска version и sha256 закреплённого CLI. Показан и после закрытия.",
            "result":"Из любого каталога по --run ID. В workspace и target указана область управления. executors содержит выданные попытки, live означает присутствие ведущего процесса. Причины в waits, действия в attention, resolution, nextRead и nextStep. Скопируйте attemptId для inspect, logs и events --timeline."})
        }
        "inspect" => {
            json!({"usage":"autopilot inspect ШАГ_ИЛИ_ЗАДАЧА [--run ID] [--json] или autopilot inspect --run ID --attempt A [--json]",
            "result":"План, ожидания, attemptIds и следующий шаг. По attemptId доступны задание, входы, исход исполнителя и решение движка. Для имени с дефисом используйте inspect --run ID --json -- --help.",
            "example":"autopilot inspect --run r42 --attempt 1:left:1"})
        }
        "logs" => {
            json!({"usage":"autopilot logs ШАГ_ИЛИ_ЗАДАЧА [--run ID] или autopilot logs --run ID --attempt A [--follow] [--tail N] [--json]",
            "result":"Последние N записей, по умолчанию 20. Без --attempt это подтверждённая диагностика всех назначений, включая чувствительные данные. С --attempt доступны оба потока команды, stderr external или видимые события агента. Для Git потока нет.",
            "follow":"Только выбранная попытка. --tail 0 начинает с прироста. Выход после дочитывания при завершении или потере ведущего процесса. Ctrl+C и закрытие трубы прекращают просмотр. С --json возвращается массив в data или JSONL при --follow.",
            "storage":"Метки activity хранятся со stdout и stderr до удаления материалов. После удаления возможна потеря текста, времени и порядка. Команды и сообщения могут содержать секреты."})
        }
        "wait" => json!({"usage":"autopilot wait --for attention,completed [--run ID] [--json]",
            "result":"Запрос, отказ или пауза при attention, любой терминальный исход при любом выборе."}),
        "inbox" | "show" | "answer" => {
            json!({"usage":"autopilot inbox [--run ID] • autopilot show Q17 [--run ID] • autopilot answer Q17 [--run ID] [--text ТЕКСТ | --file - | --approve | --reject] [--json]",
            "decision":"question — дословный текст до EOF. approval — только явное решение человека по subject и revision. accepted означает запись ответа. При needsResume выполните resume. accept-criteria подтверждает критерии конкретного кандидата. deliver отдельно разрешает перемещение ветки."})
        }
        "pause" => {
            json!({"usage":"autopilot pause --run ID","result":"Запрет выдачи. Уже начатые действия могут завершиться."})
        }
        "stop" => {
            json!({"usage":"autopilot stop [--run ID] | autopilot stop --abandon --run ID","result":"Обычный stop останавливает исполнителей. Для окончательной отмены обязателен ID. До старта можно закрыть даже пустую очередь после remove без выдачи задач. После старта выполняется сверка. История и состоявшиеся эффекты сохраняются. Код отмены 4."})
        }
        "resume" => json!({"usage":"autopilot resume --run ID [--json]",
            "result":"Закреплённая сборка сверяет исполнителей, материалы и результаты. Закрытый запуск возобновить нельзя. Снять паузу. Для повторяемого отказа открыть запрос в inbox. Если ошибка в фиксированных данных графа, изучите status и исправьте план для нового запуска. При unknown эффект не установлен. Проверьте его, затем передайте решение владельца через answer.",
            "approval":"Одно одобрение даёт ровно один повтор на тех же входах после сверки остановки либо одну доработку с перепроверкой. Возможен повтор эффекта. Отказ сохраняет остановку. Оператор не принимает решение за владельца."}),
        "run" => json!({
            "usage":"autopilot run [--workflow ИМЯ [--input СТРОКА]] [--json]",
            "result":"В терминале открывает очередь с прогрессом всех задач или граф одной задачи. Вне TTY выводит текст. С --json пишет план в stderr и один итоговый документ в stdout.",
            "queue":"Без --workflow запускает очередь на сборке первого сохраняющего add. Для нового прямого графа используется текущая версия. Для просмотра до запуска используйте autopilot plan.",
            "keys":"↑↓ выбор, Enter открывает граф задачи или сессию шага, на группе меняет раскрытие. [ и ] выбирают попытку, G следит за последним процессом или операцией, d детали, ←→ переключить вкладку, Esc назад, o очередь или сводка, h помощь, ? вопросы, p пауза или продолжение, Ctrl+C отмена запуска. q скрывает экран, команда остаётся на переднем плане до завершения или ожидания ввода. Подробнее — autopilot get watch.",
            "example":"autopilot run --workflow checks",
            "errors":"Проверьте PATH и права запуска. При остановке откройте запрос через show или причину через inspect. Для продолжения см. autopilot get resume.",
            "schemas":{"version":1,"request":schema_for!(protocol::Request),"response":schema_for!(protocol::Response)}
        }),
        "simulate" => json!({
            "usage":"autopilot simulate [--workflow ИМЯ [--input СТРОКА] | --scenario ИМЯ [--seed N]] [--json]",
            "result":"Без запуска программ показывает, какой ответ нужен для продолжения. Код 3 означает ожидание ответа.",
            "example":"autopilot simulate --scenario parallel-join --seed 42 --json",
            "errors":"В --json поле waitingFor описывает ожидаемый ответ. Для сценария код 0 означает совпадение с ожиданиями. Для повтора укажите тот же seed (по умолчанию 0).",
            "scenarios":scenarios
        }),
        _ => return Err(format!("unknown topic {topic}. See autopilot get commands")),
    };

    data["exitCodes"] = json!(EXITS);

    if !machine && matches!(topic, "plan" | "run" | "simulate") {
        let details = if topic == "simulate" {
            "Список сценариев"
        } else {
            "Схемы JSON"
        };

        let mut text = format!(
            "{}\n{}\n\n  {}\n\n",
            data["usage"].as_str().unwrap(),
            data["result"].as_str().unwrap(),
            data["example"].as_str().unwrap()
        );
        for field in ["queue", "keys"] {
            if let Some(line) = data[field].as_str() {
                writeln!(text, "{line}").unwrap();
            }
        }

        writeln!(text, "{}", data["errors"].as_str().unwrap()).unwrap();
        writeln!(text, "Коды выхода — {EXITS}").unwrap();
        write!(text, "{details} — autopilot get {topic} --json").unwrap();
        return Ok(Value::String(text));
    }

    Ok(data)
}

fn examples(name: Option<&str>) -> Result<Value, String> {
    match name {
        None => Ok(json!([
            "report",
            "implement",
            "implement-heavy",
            "conditions"
        ])),
        Some("report") => Ok(json!({
            "purpose":"Вне Git. У project.collect@1 inputs.topic определяет тип, у left и right тот же порт получает литерал. Ссылки на notes ведут к двум входам submission. Выход draft вложенного автора получают обе проверки. Один возврат всех замечаний автору. Только согласие владельца открывает экспорт.",
            "preview":"autopilot plan --workflow report",
            "files":{
                "autopilot.toml":include_str!("../../examples/article/autopilot.toml"),
                "workflows/report.toml":include_str!("../../examples/article/workflows/report.toml"),
                "workflows/submission.toml":include_str!("../../examples/article/workflows/submission.toml")
            }
        })),
        Some("implement") => Ok(json!({
            "purpose":"Для встроенного implement достаточно одного autopilot.toml в корне Git-репозитория. Укажите в verify команду проверки проекта. Зафиксируйте готовую спеку из spec/actual в Git и выберите её ID через autopilot available. Для запуска нужен Codex с навыком impl и независимым ревью. Обновление текущей ветки требует подтверждения.",
            "preview":"autopilot add <спека> --dry-run",
            "files":{
                "autopilot.toml":include_str!("../../examples/implement/autopilot.toml")
            }
        })),
        Some("implement-heavy") => Ok(json!({
            "purpose":"В локальной ветке. Две рецензии impl.tree, один общий возврат автору, затем verification того же дерева. Аудит читает candidate.commit. У git.candidate нет права менять цель, у git.deliver есть. Настройте prepare, verify и autoMerge своего проекта перед запуском.",
            "preview":"autopilot add <спека> --workflow implement-heavy --dry-run",
            "files":{
                "autopilot.toml":include_str!("../../examples/development/autopilot.toml"),
                "workflows/implement-heavy.toml":include_str!("../../examples/development/workflows/implement-heavy.toml"),
                "workflows/audit.toml":include_str!("../../examples/development/workflows/audit.toml")
            }
        })),
        Some("conditions") => Ok(json!({
            "purpose":"Условие when проверяет выход gate.text. При пропуске A условие защищает чтение A.text в B. Узел C ждёт B через after без передачи данных.",
            "preview":"autopilot plan --workflow conditions",
            "files":{
                "autopilot.toml":include_str!("../../scenarios/autopilot.toml"),
                "workflows/conditions.toml":include_str!("../../scenarios/workflows/conditions.toml"),
                "workflows/review.toml":include_str!("../../scenarios/workflows/review.toml"),
                "workflows/pair.toml":include_str!("../../scenarios/workflows/pair.toml")
            }
        })),
        Some(name) => Err(format!(
            "unknown example {name}. See autopilot get examples"
        )),
    }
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

    let g = catalog
        .graphs
        .get(name)
        .ok_or_else(|| format!("unknown workflow {name}. See autopilot get workflows"))?;
    let mut entry = json!({"name":name,"version":g.source.version,"inputs":g.contract.inputs,"outputs":g.contract.outputs});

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

    if g.contract.inputs.contains_key("spec") && g.contract.inputs.contains_key("base") {
        entry["direct"] = json!(false);
        entry["assignment"] = json!(
            "Очередь передаёт относительный путь spec и SHA базы base после приёмки зависимостей."
        );
        entry["example"] = json!(format!("autopilot add <спека> --workflow {name} --dry-run"));
        return Ok(entry);
    }
    if catalog.config.milestones.iter().any(|m| m.workflow == name) {
        entry["direct"] = json!(false);
        entry["assignment"] = json!(
            "base — SHA перед первой доставкой, head — после последней. Проверьте полную группу milestones в плане очереди."
        );
        entry["example"] = json!("autopilot plan");
        return Ok(entry);
    }
    match g.direct() {
        Ok(port) => {
            let input = port.map_or_else(String::new, |p| {
                let schema = &g.contract.inputs[p];
                if let Some(Value::String(s)) = sample(schema) {
                    format!(" --input='{}'", s.replace('\'', "'\"'\"'"))
                } else {
                    entry["template"] = json!("Подставьте строку по схеме inputs");
                    " --input='<значение>'".into()
                }
            });
            entry["direct"] = json!(true);
            let separator = if name.starts_with('-') { "=" } else { " " };
            entry["example"] = json!(format!("autopilot plan --workflow{separator}{name}{input}"));
        }
        Err(reason) => {
            entry["direct"] = json!(false);
            entry["reason"] = json!(reason);
            let key = uses.first().map_or_else(
                || {
                    (1..)
                        .map(|v| format!("project.{name}@{v}"))
                        .find(|key| !catalog.definitions.contains_key(key))
                        .unwrap()
                },
                |s| s.to_string(),
            );
            let caller = std::iter::once("caller".to_owned())
                .chain((2..).map(|n| format!("caller{n}")))
                .find(|s| !catalog.graphs.contains_key(s))
                .unwrap();

            if uses.is_empty() {
                entry["autopilot.toml"] = json!(format!(
                    "[operations.\"{key}\"]\nkind = \"workflow\"\nworkflow = \"{name}\""
                ));
            }

            entry[format!("workflows/{caller}.toml")] =
                json!(format!("version = 1\n{}", node(&key, &g.contract.inputs)));
            entry["example"] = json!(format!("autopilot plan --workflow {caller}"));
        }
    }

    Ok(entry)
}

fn operations(catalog: &Catalog, name: Option<&str>) -> Result<Value, String> {
    let Some(uses) = name else {
        return Ok(Value::Array(catalog.definitions.iter().map(|(uses,def)|{
            json!({"uses":uses,"description":def.description,"kind":json!(def.operation)["kind"]})
        }).collect()));
    };

    let def = catalog.definitions.get(uses).ok_or_else(|| {
        format!("unknown operation or version {uses}. See autopilot get operations")
    })?;
    let mut entry = json!({"uses":uses,"kind":json!(def.operation)["kind"],"inputs":def.contract.inputs,
        "outputs":def.contract.outputs,"example":node(uses,&def.contract.inputs)});

    if let Some(desc) = &def.description {
        entry["description"] = json!(desc);
    }

    if matches!(
        def.operation,
        Operation::External { .. } | Operation::Agent { .. }
    ) {
        entry["checks"] = json!(
            "На авторе maxRepairs = 1 для одного возврата сразу всех замечаний. Дождитесь всех check этой версии, даже при первом отрицательном вердикте. На каждом рецензенте check = true, inputs.subject = { from = \"write.draft\" } и булев выход accepted. Вердикты обязательны, согласие человека даёт только approval."
        );
    }

    if matches!(def.operation, Operation::External { .. }) {
        entry["continuation"] = json!(
            "Автор обязан принимать previousOutputs и непустой repair рядом с inputs. Ответ человеку использует отдельную пару requestId и answer."
        );
    }

    if let Some((id, inputs)) = crate::app::example(uses) {
        let mut bindings = format!("[[nodes]]\nid = {id:?}\nuses = {uses:?}\n");
        for (port, from) in inputs {
            writeln!(bindings, "inputs.{port} = {{ from = {from:?} }}").unwrap();
        }
        entry["permissions"] = json!(def.description);
        entry["example"] = json!(bindings);
        return Ok(entry);
    }
    if let Some(argv) = def.operation.argv() {
        entry["executor"] = json!(argv[0]);
        entry["permissions"] = json!(
            "Фиксированный argv в корне проекта, права текущего пользователя. Все объявленные порты обязательны."
        );
    } else if matches!(def.operation, Operation::Approval) {
        entry["example"] = json!(format!(
            "[[nodes]]\nid='approve'\nuses='{uses}'\ninputs.subject={{from='write.draft'}}\ninputs.question={{value='Разрешить экспорт?'}}"
        ));
        entry["permissions"] =
            json!("Согласие владельца на конкретную версию. subject сохраняет исходный тип.");
    } else if let Operation::Agent { executor, .. } = &def.operation {
        entry["executor"] = json!(executor);
        entry["permissions"] = json!("Отдельная сессия в папке проекта с защитой выбранного CLI.");
    } else if let Operation::Workflow { workflow } = &def.operation {
        entry["workflow"] = json!(workflow);
        entry["permissions"] =
            json!("Только действия вложенного графа. Выходы доступны после его успеха.");
    }

    Ok(entry)
}
