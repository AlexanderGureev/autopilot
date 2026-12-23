pub(crate) mod cleanup;
pub(crate) mod commands;
mod examples;
pub(crate) mod help;
pub(crate) use cleanup::confirm;
mod keys;
mod observation;
pub(crate) mod plan;
mod terminal;
pub(crate) mod watch;

pub(crate) const ACTIVE_QUEUE: &str = "В начатой очереди после записи работающий ведущий процесс может сразу выдать новые задачи без отдельного run.";

use crate::app::view::Summary;
use clap::{CommandFactory, Parser, Subcommand};
use observation::{command_line, label, safe, single_line, size};
use serde_json::{Value, json};
use std::fmt::Write;

#[derive(Parser)]
#[command(
    version,
    disable_help_subcommand = true,
    before_help = "Агенту — сначала autopilot get",
    about = "Публичная альфа для локальных проектов. Каждый запускает граф TOML на своей машине.\nИспользуйте доверенные программы и провайдеры. Изоляции чужого кода нет.\nФорматы могут меняться. Условия перехода и сохранения результата — autopilot get."
)]
pub(crate) struct Args {
    /// JSON в stdout, JSONL для events, watch и logs --follow
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Показать запуски всех веток и прямых процессов этой рабочей папки
    #[command(after_help = "ap history --json")]
    History,

    /// Необратимо удалить материалы свободных закрытых запусков в этой папке
    #[command(after_help = "ap clean --dry-run")]
    Clean {
        /// Один runId из ap history. Без --dry-run удаление без вопроса
        #[arg(long)]
        run: Option<String>,
        /// Только показать план. Для общей очистки без этого флага нужен ответ yes в терминале
        #[arg(long)]
        dry_run: bool,
    },

    /// Обновить управляемую установку CLI через сеть или выбрать канал
    #[command(after_help = "ap update stable")]
    Update {
        /// Без аргумента остаётся текущий канал. nightly экспериментальный
        #[arg(value_parser = ["stable", "nightly"])]
        channel: Option<String>,
    },

    /// Показать корневую справку или справку команды
    #[command(after_help = "ap help plan")]
    Help {
        /// Имя команды из ap get commands
        command: Option<String>,
    },

    /// Открыть руководство установленной версии. Примеры доступны без проекта
    #[command(after_help = "ap get examples checks")]
    Get {
        /// commands, имя команды, examples, workflows или operations. Без темы — руководство
        topic: Option<String>,
        /// Только для карточки примера, процесса или операции (имя@версия) из списка
        name: Option<String>,
    },

    /// Показать записи источника, расхождения и препятствия
    #[command(after_help = "ap available --json")]
    Available {
        #[arg(long)]
        source: Option<String>,
    },

    /// Показать задачи очереди, приоритет, связи, барьеры и состояние
    #[command(after_help = "ap queue")]
    Queue,

    /// Добавить задачи в очередь проекта без запуска ведущего процесса
    #[command(after_help = "ap add 010 --workflow implement --dry-run")]
    Add {
        /// Источник из autopilot.toml (обязателен при нескольких)
        #[arg(long, requires = "sources")]
        source: Option<String>,
        /// Ключи из ap available. Иначе --all или --workflow
        #[arg(group = "sources", required_unless_present_any = ["all", "workflow", "input"])]
        keys: Vec<String>,
        /// Процесс из ap get workflows. По умолчанию процесс источника
        #[arg(long)]
        workflow: Option<String>,
        /// имя=значение для --workflow без источника. Можно повторять
        #[arg(long, requires = "workflow", conflicts_with_all = ["keys", "with_deps", "replace"])]
        input: Vec<String>,
        /// Все доступные неназначенные записи вместо списка. Исключает --replace и --input
        #[arg(long, group = "sources", conflicts_with_all = ["keys", "replace", "input"])]
        all: bool,
        /// Добавить недостающие зависимости записей или --all
        #[arg(long, requires = "sources")]
        with_deps: bool,
        /// Заменить назначение одной записи. После выдачи только при отказе files в local
        #[arg(long, requires = "keys")]
        replace: bool,
        /// Дождаться jobId из ap queue. Можно повторять
        #[arg(long)]
        after: Vec<String>,
        /// Проверить изменение и план без записи
        #[arg(long)]
        dry_run: bool,
    },

    /// Изменить приоритет ожидающей задачи, сохранив зависимости и барьеры
    #[command(after_help = "ap move J2 --first")]
    Move {
        /// jobId из ap queue
        id: String,
        /// В начало очереди. Выберите --first или --before
        #[arg(long, required_unless_present = "before", conflicts_with = "before")]
        first: bool,
        /// Перед указанной задачей
        #[arg(long)]
        before: Option<String>,
    },

    /// Снять ожидающую задачу без потребителей
    #[command(after_help = "ap remove J2")]
    Remove {
        /// jobId из ap queue
        id: String,
        /// Разрешить снятие сверенной остановленной задачи без потребителей
        #[arg(long)]
        abandon: bool,
    },

    /// Проверить и показать план без запуска программ
    #[command(after_help = "ap plan --workflow checks --graph")]
    Plan {
        /// Прямой процесс из ap get workflows. Без флага — очередь проекта
        #[arg(long)]
        workflow: Option<String>,
        /// имя=значение для --workflow. Можно повторять
        #[arg(long, requires = "workflow")]
        input: Vec<String>,
        /// Раскрываемая схема Markdown. Исключает --json с полным планом
        #[arg(long, conflicts_with = "json")]
        graph: bool,
    },

    /// Запустить доверенный проект после проверки плана и поручения владельца
    #[command(after_help = "ap run --workflow checks")]
    Run {
        /// Прямой процесс из ap get workflows. Без флага — сохранённая очередь проекта
        #[arg(long)]
        workflow: Option<String>,
        /// имя=значение для --workflow. Можно повторять
        #[arg(long, requires = "workflow")]
        input: Vec<String>,
    },

    #[command(flatten)]
    Saved(Control),

    /// Смоделировать граф без исполнения или проверить встроенный сценарий
    #[command(after_help = "ap simulate --scenario blocked-and-resume --seed 42")]
    Simulate {
        /// Прямой процесс вместо очереди проекта. Исключает --scenario
        #[arg(long, conflicts_with = "scenario")]
        workflow: Option<String>,
        /// имя=значение для --workflow. Можно повторять
        #[arg(long, requires = "workflow", conflicts_with_all = ["scenario", "seed"])]
        input: Vec<String>,
        /// JSON с ответами шагов прямого графа. Формат и примеры — ap get simulate
        #[arg(long, requires = "workflow", conflicts_with_all = ["scenario", "seed"], value_name = "FILE.json")]
        answers: Option<std::path::PathBuf>,
        /// Сценарий из ap get simulate --json с заданными ответами, без проекта
        #[arg(long)]
        scenario: Option<String>,
        /// Число для повтора только с --scenario, по умолчанию 0
        #[arg(long, requires = "scenario", conflicts_with = "workflow")]
        seed: Option<u64>,
    },

    #[command(name = "internal-exec", hide = true, disable_help_flag = true)]
    InternalExec {
        #[arg(long, allow_hyphen_values = true)]
        server_socket: Option<std::path::PathBuf>,
        call: String,
        #[arg(last = true, allow_hyphen_values = true)]
        argv: Vec<String>,
    },

    #[command(name = "internal-guard", hide = true, disable_help_flag = true)]
    InternalGuard {
        #[arg(long, allow_hyphen_values = true)]
        server_socket: Option<std::path::PathBuf>,
        group: i32,
        #[arg(last = true, allow_hyphen_values = true)]
        server: Vec<std::ffi::OsString>,
    },

    #[command(name = "internal-install", hide = true, disable_help_flag = true)]
    InternalInstall { tag: String },

    #[command(name = "internal-transfer", hide = true, disable_help_flag = true)]
    InternalTransfer {
        #[arg(long)]
        handoff: Option<String>,
        destination: String,
        #[arg(last = true, allow_hyphen_values = true)]
        args: Vec<std::ffi::OsString>,
    },
}

#[derive(Subcommand)]
pub(crate) enum Control {
    /// Показать состояние запуска, ведущий процесс и следующие действия
    #[command(after_help = "ap status --workflow checks --json")]
    Status {
        /// Прямой процесс в текущей папке. Исключает --run
        #[arg(long, conflicts_with = "run")]
        workflow: Option<String>,
        /// runId из ap history для чтения из любой папки
        #[arg(long)]
        run: Option<String>,
    },

    /// Наблюдать из второго терминала, в рабочей папке также управлять запуском
    #[command(after_help = "ap watch --workflow checks")]
    Watch {
        /// Прямой процесс в текущей папке. Исключает --run
        #[arg(long, conflicts_with = "run")]
        workflow: Option<String>,
        /// runId из ap history для чтения из любой папки
        #[arg(long)]
        run: Option<String>,
        /// С --json пропустить сводки до указанного cursor включительно
        #[arg(long, requires = "json")]
        since: Option<usize>,
    },

    /// Показать шаг, задачу или попытку и причины ожидания
    #[command(after_help = "ap inspect --run ID --attempt A --json")]
    Inspect {
        /// jobId или путь шага из плана. Обязателен без --attempt
        #[arg(required_unless_present = "attempt", conflicts_with = "attempt")]
        id: Option<String>,
        /// attemptId из status или inspect вместо ID. Требует --run
        #[arg(long, requires = "run")]
        attempt: Option<String>,
        /// runId из ap history
        #[arg(long)]
        run: Option<String>,
    },

    /// Показать видимую активность задачи, шага или одной попытки
    #[command(after_help = "ap logs --run ID --attempt A --tail 0 --follow")]
    Logs {
        /// jobId или путь шага из плана, включая прежние назначения. Обязателен без --attempt
        #[arg(required_unless_present_any = ["attempt", "follow"], conflicts_with_all = ["attempt", "follow"])]
        id: Option<String>,
        /// attemptId из status или inspect вместо ID. Требует --run
        #[arg(long, requires = "run")]
        attempt: Option<String>,
        /// Следить только за --attempt, без перехода на повтор
        #[arg(long, requires = "attempt")]
        follow: bool,
        /// Общий предел записей активности. 0 с --follow показывает только прирост
        #[arg(long, default_value_t = 20)]
        tail: usize,
        /// runId из ap history
        #[arg(long)]
        run: Option<String>,
    },

    /// Прочитать полные события движка в JSONL или хронологию с выводом
    #[command(after_help = "ap events --run ID --timeline --json")]
    Events {
        /// Только записи, затрагивающие attemptId из inspect. Требует --run
        #[arg(long, requires = "run")]
        attempt: Option<String>,
        /// Хронология с видимой активностью. Исключает --since
        #[arg(long, conflicts_with = "since")]
        timeline: bool,
        /// События строго после cursor, по умолчанию 0
        #[arg(long)]
        since: Option<usize>,
        /// runId из ap history
        #[arg(long)]
        run: Option<String>,
    },

    /// Ждать внимания или завершения без срока по умолчанию. До старта очереди ждёт запуска
    #[command(after_help = "ap wait --run ID --for completed --timeout 10m")]
    Wait {
        /// Условия через запятую. Завершение всегда останавливает ожидание
        #[arg(long="for", default_value="attention,completed", value_delimiter=',', value_parser=["attention","completed"])]
        conditions: Vec<String>,
        /// Предел только для этого наблюдателя. Целое время, например 30s, 10m или 1h
        #[arg(long, value_parser=crate::app::reading::Wait::duration)]
        timeout: Option<std::time::Duration>,
        /// runId из ap history
        #[arg(long)]
        run: Option<String>,
    },

    /// Показать все запросы запуска, ожидающие решения владельца
    #[command(after_help = "ap inbox --run ID")]
    Inbox {
        /// runId из ap history
        #[arg(long)]
        run: Option<String>,
    },

    /// Сверить вопрос, предмет и редакцию перед ответом
    #[command(after_help = "ap show Q17 --run ID")]
    Show {
        /// requestId открытого раунда из ap inbox
        request: String,
        /// runId из ap history
        #[arg(long)]
        run: Option<String>,
    },

    /// Записать только ответ владельца по открытому запросу из рабочей папки
    #[command(after_help = "ap answer Q17 --run ID --file - --json")]
    Answer {
        /// requestId из ap inbox. Сначала проверьте ap show
        request: String,
        /// runId из ap history
        #[arg(long)]
        run: Option<String>,
        #[command(flatten)]
        decision: Decision,
    },

    /// Приостановить выдачу новых действий из рабочей папки
    #[command(after_help = "ap pause --run ID")]
    Pause {
        /// runId из ap history
        #[arg(long)]
        run: Option<String>,
    },

    /// Из рабочей папки остановить исполнителей с сохранением истории и эффектов
    #[command(after_help = "ap stop --run ID")]
    Stop {
        /// Окончательно отменить запуск без возможности продолжить. Требует --run
        #[arg(long, requires = "run")]
        abandon: bool,
        /// runId из ap history
        #[arg(long)]
        run: Option<String>,
    },

    /// Из рабочей папки сверить незакрытый запуск, снять паузу и продолжить работу
    #[command(after_help = "ap resume --run ID")]
    Resume {
        /// runId из ap history
        #[arg(long)]
        run: Option<String>,
    },
}

#[derive(clap::Args)]
#[group(multiple = false)]
pub(crate) struct Decision {
    /// Дословный ответ на question. Выберите не более одного способа ответа
    #[arg(long)]
    text: Option<String>,
    /// Ответ из файла или - для stdin до EOF (по умолчанию stdin)
    #[arg(long)]
    file: Option<String>,
    /// Передать явное согласие владельца на approval
    #[arg(long)]
    approve: bool,
    /// Передать отказ владельца по approval
    #[arg(long)]
    reject: bool,
}

impl Decision {
    pub fn read(self) -> Result<crate::app::Answer, crate::app::Error> {
        use crate::app::Answer;
        use std::io::Read;
        if self.approve {
            return Ok(Answer::Approve);
        }
        if self.reject {
            return Ok(Answer::Reject);
        }
        if let Some(text) = self.text {
            return Ok(Answer::Text(text));
        }
        let mut text = String::new();
        if let Some(file) = self.file
            && file != "-"
        {
            text = std::fs::read_to_string(file).map_err(crate::app::Error::io)?;
        } else {
            std::io::stdin()
                .read_to_string(&mut text)
                .map_err(crate::app::Error::io)?;
        }
        Ok(Answer::Text(text))
    }
}

impl Control {
    pub fn address(&self) -> (Option<&str>, Option<&str>) {
        let run = match self {
            Self::Status { run, workflow } | Self::Watch { run, workflow, .. } => {
                return (run.as_deref(), workflow.as_deref());
            }
            Self::Inspect { run, .. }
            | Self::Logs { run, .. }
            | Self::Events { run, .. }
            | Self::Wait { run, .. }
            | Self::Inbox { run }
            | Self::Show { run, .. }
            | Self::Answer { run, .. }
            | Self::Pause { run }
            | Self::Stop { run, .. }
            | Self::Resume { run } => run,
        };
        (run.as_deref(), None)
    }
}

impl Command {
    fn change(self) -> Result<(Option<String>, crate::app::control::Change), Failure> {
        use crate::app::control::Change;
        use crate::app::queue::Add;

        let action = match self {
            Self::Add {
                source,
                keys,
                all,
                replace,
                with_deps,
                after,
                workflow,
                input,
                dry_run,
            } => {
                let count = after.len();
                let after: crate::app::Names = after.into_iter().collect();
                if after.len() != count {
                    return Err(Failure::request("Повтор jobId в --after"));
                }
                Change::Add {
                    add: Add {
                        source,
                        keys,
                        all,
                        confirmation: None,
                        replace,
                        with_deps,
                        workflow,
                        input,
                        after,
                    },
                    preview: dry_run,
                }
            }
            Self::Move { id, before, .. } => Change::Move { key: id, before },
            Self::Remove { id, abandon } => Change::Remove { key: id, abandon },
            Self::Saved(control) => {
                let run = control.address().0.map(str::to_owned);
                let change = match control {
                    Control::Answer {
                        request, decision, ..
                    } => Change::Answer {
                        request,
                        read: Box::new(move || decision.read()),
                    },
                    Control::Pause { .. } => Change::Pause,
                    Control::Resume { .. } => Change::Resume,
                    Control::Stop { abandon: true, .. } => Change::Abandon,
                    Control::Stop { .. } => Change::Stop,
                    _ => return Err(Failure::request("expected a control command")),
                };
                return Ok((run, change));
            }
            _ => return Err(Failure::request("expected a change")),
        };

        Ok((None, action))
    }
}

pub(crate) struct Failure {
    diagnostic: Option<Box<crate::app::ReferenceError>>,
    code: &'static str,
    message: String,
    exit: u8,
}

impl Failure {
    pub fn request(message: impl Into<String>) -> Self {
        Self {
            diagnostic: None,
            code: "invalid_request",
            message: message.into(),
            exit: 2,
        }
    }

    pub fn syntax(command: &str, argv: &[std::ffi::OsString], e: clap::Error) -> Self {
        use clap::error::{ContextKind as Key, ErrorKind};

        let field = |key| e.get(key).map(|v| v.to_string()).unwrap_or_default();
        let arg = field(Key::InvalidArg);
        let mut root = Args::command();
        root.build();

        let Some(cmd) = root
            .find_subcommand_mut(command)
            .filter(|cmd| !cmd.is_hide_set())
        else {
            let invalid = if root.find_subcommand(command).is_some() || arg.is_empty() {
                command
            } else {
                &arg
            };
            return Self::request(format!(
                "Неизвестная команда или параметр {invalid:?}. Откройте ap get commands"
            ));
        };

        let reason = match e.kind() {
            ErrorKind::UnknownArgument if argv.iter().any(|a| a == "--input" || a == "--text") => {
                "Проверьте параметры. Значение с дефисом передайте через знак равенства".into()
            }
            ErrorKind::UnknownArgument => format!("Лишний или неизвестный аргумент {arg}"),
            ErrorKind::ArgumentConflict => {
                format!("Несовместимые аргументы {arg} и {}", field(Key::PriorArg))
            }
            ErrorKind::MissingRequiredArgument => format!("Укажите {arg}"),
            ErrorKind::InvalidValue | ErrorKind::ValueValidation => {
                let choices = field(Key::ValidValue);
                if !choices.is_empty() {
                    return Self::request(format!(
                        "Недопустимое значение для {arg}. Допустимы {choices}"
                    ));
                }
                if arg.contains("--timeout") {
                    format!(
                        "Для {arg} требуется положительное целое время, например 30s, 10m или 1h"
                    )
                } else {
                    format!("Проверьте значение для {arg}")
                }
            }
            _ => format!("Проверьте параметры команды {command}"),
        };
        let usage = e
            .get(Key::Usage)
            .map_or_else(|| cmd.render_usage().to_string(), ToString::to_string);
        // The global presentation flag is irrelevant to the corrected syntax.
        let usage = if arg.contains("--json") {
            usage
        } else {
            usage.replace(" --json", "")
        };
        Self::request(format!("{reason}\n{usage}"))
    }

    pub fn stale() -> Self {
        Self {
            diagnostic: None,
            code: "stale_request",
            message: "Устаревший запрос или другое решение.".into(),
            exit: 2,
        }
    }

    pub fn execution(code: &'static str, message: String) -> Self {
        Self {
            diagnostic: None,
            code,
            message,
            exit: 1,
        }
    }
}

impl From<crate::app::Error> for Failure {
    fn from(error: crate::app::Error) -> Self {
        use crate::app::Error;
        let (code, message) = match error {
            Error::Request(message) => return Self::request(message),
            Error::Stale => return Self::stale(),
            Error::Project(error) => {
                let (message, diagnostic) = match error {
                    crate::app::ProjectError::Message(message) => (message, None),
                    crate::app::ProjectError::Reference(error) => (error.to_string(), Some(error)),
                };
                return Self {
                    diagnostic,
                    code: "invalid_project",
                    message,
                    exit: 2,
                };
            }
            Error::Conflict(message) => {
                return Self {
                    diagnostic: None,
                    code: "version_conflict",
                    message,
                    exit: 2,
                };
            }
            Error::Storage(message) => ("storage", message),
            Error::Io(message) => ("io", message),
            Error::Git(message) => ("git", message),
            Error::WaitTimeout(id) => (
                "wait_timeout",
                format!("Истёк срок ожидания. Проверьте autopilot status --run {id}"),
            ),
            Error::MissingTool(message) => ("missing_tool", message),
            Error::Build(message) => ("build", message),
            Error::Interrupted => ("runtime", "Запуск прерван до начала".into()),
            Error::Runtime(message) => ("runtime", message),
        };
        Self::execution(code, message)
    }
}

pub(crate) fn print_result(
    command: &str,
    machine: bool,
    run_id: Option<String>,
    result: Result<(u8, Value), Failure>,
) -> u8 {
    let mut envelope = json!({"version":crate::app::JSON_VERSION,"command":command});

    if let Some(id) = &run_id {
        envelope["runId"] = json!(id);
    }

    let exit = match result {
        Ok((_, Value::Null)) => return 0,
        Ok((code, mut data)) => {
            if machine {
                crate::app::schema::compact_plans(command, &mut data);
                envelope["data"] = data;
            } else if let Err(e) = print_text(&mut std::io::stdout().lock(), &data, 0)
                && e.kind() != std::io::ErrorKind::BrokenPipe
            {
                crate::app::diagnostic(format_args!("stdout · {e}"));
                return 1;
            }
            code
        }
        Err(e) => {
            let message = e.message.trim_end();
            if !machine {
                crate::app::diagnostic(message);
            }
            envelope["error"] = json!({"code":e.code,"message":message});
            if let Some(diagnostic) = e.diagnostic {
                envelope["error"]["diagnostic"] = json!(diagnostic);
            }
            e.exit
        }
    };

    if machine
        && let Err(e) =
            std::io::Write::write_fmt(&mut std::io::stdout().lock(), format_args!("{envelope}\n"))
        && e.kind() != std::io::ErrorKind::BrokenPipe
    {
        crate::app::diagnostic(format_args!("stdout · {e}"));
        return 1;
    }
    exit
}

pub(crate) fn history(data: &crate::app::history::History) -> String {
    if data.runs.is_empty() {
        return "Сохранённых запусков нет.".into();
    }
    let mut text = String::new();
    for row in &data.runs {
        let what = row
            .workflow
            .as_deref()
            .or(row.branch.as_deref())
            .unwrap_or("local");
        let state = row.state.map_or("состояние неизвестно", |s| s.label());
        let mut line = format!(
            "{}  {}  v{}  {}  {}",
            row.run_id,
            what,
            row.build.version,
            state,
            size(row.size_bytes)
        );
        if let (Some(nodes), Some(attempts)) = (row.nodes, row.attempts) {
            write!(line, " · шагов {nodes}, попыток {attempts}").unwrap();
        }
        if let Some(reason) = &row.reason {
            write!(line, "  ·  {reason}").unwrap();
        }
        writeln!(text, "{}", single_line(&line)).unwrap();
    }
    text
}

pub(crate) fn answer(
    request: &str,
    run: &str,
    result: crate::app::view::AnswerResult,
    watch: bool,
) -> String {
    use crate::app::view::AfterAnswer;

    let mut text = format!("Ответ {request} записан.");
    if !result.replacements.is_empty() {
        let jobs = result
            .replacements
            .into_iter()
            .collect::<Vec<_>>()
            .join(", ");
        write!(text," Одобрены отзывы {jobs}. Повторите add --replace для каждого файла. До замены resume отменит согласие.").unwrap();
    }
    match result.next {
        AfterAnswer::Questions(count) => {
            write!(text, " Осталось вопросов: {count}.").unwrap();
            if watch {
                text.push_str(" Следующий вопрос → ?");
            } else {
                write!(text, "\nДальше → ap inbox --run {run}").unwrap();
            }
        }
        AfterAnswer::Status => write!(
            text,
            "\nСначала проверьте препятствие → ap status --run {run}"
        )
        .unwrap(),
        AfterAnswer::Resume { rejected } => {
            if rejected {
                text.push_str(" Для пересмотра отказа нужен resume. Он может запустить другие разрешённые действия.");
            }
            write!(text, "\nДля продолжения или сверки → ap resume --run {run}").unwrap();
        }
        AfterAnswer::None => {}
    }

    observation::safe(&text)
}

fn append_outputs(
    text: &mut String,
    outputs: &crate::app::Map<crate::app::Material>,
    job: &str,
    run_id: &str,
) {
    let mut shortened = false;
    for (name, material) in outputs {
        let value = material.value.to_string();
        if let Some((end, _)) = value.char_indices().nth(80) {
            writeln!(text, "  {name} = {}…", &value[..end]).unwrap();
            shortened = true;
        } else {
            writeln!(text, "  {name} = {value}").unwrap();
        }
    }

    if shortened {
        writeln!(
            text,
            "Полный результат → autopilot inspect {job} --run {run_id} --json"
        )
        .unwrap();
    }
}

fn summary(data: &Summary, full: bool) -> String {
    let mut text = if full || data.git_result.is_some() {
        observation::header(data)
    } else {
        String::new()
    };
    text.push_str(&label(&data.progress));
    if data.advice.queue_workspace.is_none() {
        write!(text, "  ·  {}", data.workflow).unwrap();
    }
    if let Some(build) = &data.build {
        write!(text, "  ·  v{}", build.version).unwrap();
    }
    let counts = &data.counts;
    write!(
        text,
        "\nЗавершено шагов {} из {}  ·  {}",
        counts.succeeded,
        counts.nodes,
        observation::issued(counts.attempts)
    )
    .unwrap();
    if data.advice.queue_workspace.is_some() {
        for job in data.jobs.iter().chain(&data.audits) {
            write!(
                text,
                "\n{}  {}  {}",
                job.job_id,
                job.workflow,
                label(&job.progress)
            )
            .unwrap();
            if let Some(g) = job.generation {
                write!(text, "  поколение {g}").unwrap();
            }
            if let Some(n) = job.priority {
                write!(text, "  приоритет {n}").unwrap();
            }
            if let Some(id) = &job.spec {
                write!(text, "  spec {id}").unwrap();
            }
            if !job.dependencies.is_empty() {
                write!(
                    text,
                    "  зависимости {}",
                    job.dependencies
                        .iter()
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                )
                .unwrap();
            }
            if let Some(group) = &job.group {
                write!(text, "  аудит {}", group.join(", ")).unwrap();
            }
            if let Some(v) = &job.accepted {
                write!(text, "\n{}", observation::candidate(v, 3, false)).unwrap();
            }
        }
        if !data.order.is_empty() {
            write!(text, "\nПорядок интеграции  {}", data.order.join(" → ")).unwrap();
        }
    }
    if full {
        observation::activity(&mut text, data);
    }
    for artifact in &data.artifacts {
        write!(
            text,
            "\n{}.{} v{} · SHA-256 {}",
            artifact.job_id, artifact.name, artifact.version, artifact.sha256
        )
        .unwrap();
        if let Some(path) = &artifact.path {
            write!(text, "  {path}").unwrap();
        }
        if let Some(run) = &data.run_id {
            write!(text, " → ap inspect {} --run {run}", artifact.job_id).unwrap();
        }
    }
    for item in &data.notifications {
        if !matches!(item.delivery, crate::app::Delivery::Delivered) {
            write!(
                text,
                "\n! notification {} #{} {}",
                item.channel,
                item.cursor,
                json!(item.delivery)
            )
            .unwrap();
        }
    }
    observation::next(&mut text, &data.advice);
    safe(&text)
}

fn print_text(out: &mut impl std::io::Write, data: &Value, depth: usize) -> std::io::Result<()> {
    let indent = "  ".repeat(depth);

    match data {
        Value::Object(fields) => {
            for (name, value) in fields {
                let name = single_line(name);
                if value.is_object() || value.is_array() {
                    writeln!(out, "{indent}{name}")?;
                    print_text(out, value, depth + 1)?;
                } else if let Some(text) = value.as_str() {
                    let separator = if text.contains('\n') { "\n" } else { "  " };
                    writeln!(out, "{indent}{name}{separator}{}", safe(text))?;
                } else {
                    writeln!(out, "{indent}{name}  {value}")?;
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                print_text(out, item, depth)?;
            }
        }
        Value::String(s) if depth == 0 => {
            let text = safe(s);
            if !text.is_empty() {
                write!(
                    out,
                    "{text}{}",
                    if text.ends_with('\n') { "" } else { "\n" }
                )?;
            }
        }
        Value::String(s) => writeln!(out, "{indent}{}", safe(s))?,
        _ => writeln!(out, "{indent}{data}")?,
    }
    Ok(())
}

fn connected(timeout_ms: u16) -> Result<bool, Failure> {
    use nix::poll::{PollFd, PollFlags, poll};
    use std::os::fd::AsFd;
    let out = std::io::stdout();
    let mut fds = [PollFd::new(
        out.as_fd(),
        PollFlags::POLLHUP | PollFlags::POLLERR,
    )];
    poll(&mut fds, timeout_ms)
        .map(|n| n == 0)
        .map_err(|e| Failure::execution("output", e.to_string()))
}

pub(crate) fn stream<T: serde::Serialize>(
    command: &str,
    run: &str,
    machine: bool,
    render: impl Fn(&T) -> String,
    write: impl FnOnce(&mut dyn FnMut(T) -> bool) -> Result<(), Failure>,
) -> Result<(), Failure> {
    use std::io::{self, Write};

    let mut out = io::stdout().lock();
    let mut error = None;
    write(&mut |data| {
        let line = if machine {
            let mut entry = json!({"version":crate::app::JSON_VERSION,"command":command,"runId":run,"data":data});
            crate::app::schema::compact_plans(command, &mut entry["data"]);
            entry.to_string()
        } else {
            render(&data)
        };
        match writeln!(out, "{line}") {
            Ok(()) => true,
            Err(e) => {
                if e.kind() != io::ErrorKind::BrokenPipe {
                    error = Some(Failure::execution("output", e.to_string()));
                }
                false
            }
        }
    })?;
    error.map_or(Ok(()), Err)
}
