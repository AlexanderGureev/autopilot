mod cleanup;
mod help;
pub(crate) use cleanup::confirm;
mod observation;
mod terminal;
pub(crate) mod watch;
pub(crate) use help::get;

use clap::{CommandFactory, Parser, Subcommand};
use observation::{label, single_line, size};
use serde_json::{Value, json};
use std::fmt::Write;

use crate::app::{Operation, Plan, Resolved};

#[derive(Parser)]
#[command(
    version,
    before_help = "Агенту — сначала autopilot get",
    about = "Локальное исполнение графов TOML"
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
    /// Показать все сохранённые запуски этой рабочей папки
    History,
    /// Удалить закрытый запуск или подтвердить очистку рабочей папки
    Clean {
        #[arg(long)]
        run: Option<String>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Обновить установленный CLI или выбрать канал
    Update {
        #[arg(value_parser = ["stable", "nightly"])]
        channel: Option<String>,
    },
    /// Руководство, справка и каталог
    Get {
        topic: Option<String>,
        name: Option<String>,
    },
    /// Показать доступные спеки текущей ветки
    Available,
    /// Показать очередь
    Queue,
    /// Добавить задачи в очередь без запуска
    Add {
        specs: Vec<String>,
        #[arg(long)]
        workflow: Option<String>,
        #[arg(long)]
        input: Option<String>,
        #[arg(long, conflicts_with_all=["specs","replace","input"])]
        all: bool,
        #[arg(long)]
        with_deps: bool,
        #[arg(long)]
        replace: bool,
        #[arg(long)]
        after: Vec<String>,
        #[arg(long)]
        dry_run: bool,
    },
    Move {
        id: String,
        #[arg(long, required_unless_present = "before", conflicts_with = "before")]
        first: bool,
        #[arg(long)]
        before: Option<String>,
    },
    Remove {
        id: String,
        #[arg(long)]
        abandon: bool,
    },
    /// Проверить описание и вывести план
    Plan {
        #[arg(long)]
        workflow: Option<String>,
        #[arg(long)]
        input: Option<String>,
        #[arg(long)]
        graph: bool,
    },
    /// Запустить задачи и открыть очередь или граф в терминале
    Run {
        #[arg(long)]
        workflow: Option<String>,
        #[arg(long)]
        input: Option<String>,
    },
    #[command(flatten)]
    Saved(Control),
    /// Остановиться перед ответом или проверить сценарий
    Simulate {
        #[arg(long, conflicts_with = "scenario")]
        workflow: Option<String>,
        #[arg(long, conflicts_with = "scenario")]
        input: Option<String>,
        #[arg(long)]
        scenario: Option<String>,
        #[arg(long, conflicts_with = "workflow")]
        seed: Option<u64>,
    },
}

#[derive(Subcommand)]
pub(crate) enum Control {
    Status {
        #[arg(long, conflicts_with = "run")]
        workflow: Option<String>,
        #[arg(long)]
        run: Option<String>,
    },
    /// Наблюдать за очередью и графом задачи из второго терминала
    Watch {
        #[arg(long, conflicts_with = "run")]
        workflow: Option<String>,
        #[arg(long)]
        run: Option<String>,
        #[arg(long, requires = "json")]
        since: Option<usize>,
    },
    /// Показать шаг, задачу или попытку и причины ожидания
    Inspect {
        #[arg(required_unless_present = "attempt", conflicts_with = "attempt")]
        id: Option<String>,
        #[arg(long, requires = "run")]
        attempt: Option<String>,
        #[arg(long)]
        run: Option<String>,
    },
    /// Хвост диагностики или вывод конкретной попытки
    Logs {
        #[arg(required_unless_present = "attempt", conflicts_with = "attempt")]
        id: Option<String>,
        #[arg(long, requires = "run")]
        attempt: Option<String>,
        #[arg(long, requires = "attempt")]
        follow: bool,
        #[arg(long, default_value_t = 20)]
        tail: usize,
        #[arg(long)]
        run: Option<String>,
    },
    /// Журнал движка или хронология с выводом исполнителей
    Events {
        #[arg(long, requires = "run")]
        attempt: Option<String>,
        #[arg(long, conflicts_with = "since")]
        timeline: bool,
        #[arg(long)]
        since: Option<usize>,
        #[arg(long)]
        run: Option<String>,
    },
    Wait {
        #[arg(long="for",default_value="attention,completed",value_delimiter=',',value_parser=["attention","completed"])]
        conditions: Vec<String>,
        #[arg(long)]
        run: Option<String>,
    },
    Inbox {
        #[arg(long)]
        run: Option<String>,
    },
    Show {
        request: String,
        #[arg(long)]
        run: Option<String>,
    },
    Answer {
        request: String,
        #[arg(long)]
        run: Option<String>,
        #[command(flatten)]
        decision: Decision,
    },
    Pause {
        #[arg(long)]
        run: Option<String>,
    },
    Stop {
        #[arg(long, requires = "run")]
        abandon: bool,
        #[arg(long)]
        run: Option<String>,
    },
    Resume {
        #[arg(long)]
        run: Option<String>,
    },
}

#[derive(clap::Args)]
#[group(multiple = false)]
pub(crate) struct Decision {
    #[arg(long)]
    text: Option<String>,
    #[arg(long)]
    file: Option<String>,
    #[arg(long)]
    approve: bool,
    #[arg(long)]
    reject: bool,
}

impl Decision {
    pub fn read(self) -> Result<crate::app::Answer, Failure> {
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
            text = std::fs::read_to_string(file).map_err(|e| Failure::request(e.to_string()))?;
        } else {
            std::io::stdin()
                .read_to_string(&mut text)
                .map_err(|e| Failure::request(e.to_string()))?;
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

    pub fn write(&self) -> bool {
        matches!(
            self,
            Self::Answer { .. } | Self::Pause { .. } | Self::Stop { .. } | Self::Resume { .. }
        )
    }
}

pub(crate) struct Failure {
    code: &'static str,
    message: String,
    exit: u8,
}

impl Failure {
    pub fn request(message: impl Into<String>) -> Self {
        Self {
            code: "invalid_request",
            message: message.into(),
            exit: 2,
        }
    }

    pub fn stale() -> Self {
        Self {
            code: "stale_request",
            message: "Устаревший запрос или другое решение.".into(),
            exit: 2,
        }
    }

    pub fn execution(code: &'static str, message: String) -> Self {
        Self {
            code,
            message,
            exit: 1,
        }
    }
}

impl From<crate::app::runs::StartError> for Failure {
    fn from(error: crate::app::runs::StartError) -> Self {
        use crate::app::runs::StartError;
        match error {
            StartError::EmptyQueue => Failure::request("empty queue, use add"),
            StartError::MissingTool(message) => Failure::execution("missing_tool", message),
            StartError::Execution(message) => Failure::execution("runtime", message),
        }
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            code: "invalid_project",
            message,
            exit: 2,
        }
    }
}

pub(crate) fn print_result(
    command: &str,
    machine: bool,
    run_id: Option<String>,
    result: Result<(u8, Value), Failure>,
) -> u8 {
    let mut envelope = json!({"version":1,"command":command});

    if let Some(id) = &run_id {
        envelope["runId"] = json!(id);
    }

    if matches!(command, "watch" | "events" | "logs") && matches!(result, Ok((_, Value::Null))) {
        return 0;
    }

    let exit = match result {
        Ok((code, data)) => {
            if !machine {
                if command == "clean" && code == 4 {
                    println!("Очистка отменена.");
                } else {
                    print_human(command, &data, run_id.as_deref());
                }
            }

            envelope["data"] = data;
            code
        }
        Err(e) => {
            let topic = if command != "get" && Args::command().find_subcommand(command).is_some() {
                command
            } else {
                "commands"
            };
            let message = format!("{}\nСправка — autopilot get {topic}", e.message.trim_end());
            eprintln!("{message}");
            envelope["error"] = json!({"code":e.code,"message":message});
            e.exit
        }
    };

    if machine {
        println!("{envelope}");
    }
    exit
}

fn print_human(command: &str, data: &Value, run_id: Option<&str>) {
    if let Some(text) = data.as_str() {
        println!("{text}");
        return;
    }

    match command {
        "clean" => print!("{}", cleanup::render(data, data["dryRun"] == true)),
        "history" => {
            let runs = data["runs"].as_array().unwrap();
            if runs.is_empty() {
                println!("Сохранённых запусков нет.");
            }
            for row in runs {
                let what = row["workflow"].as_str().or(row["branch"].as_str()).unwrap();
                let state = row["state"].as_str().unwrap_or("состояние неизвестно");
                let mut line = format!(
                    "{}  {}  v{}  {}  {}",
                    row["runId"].as_str().unwrap(),
                    what,
                    row["build"]["version"].as_str().unwrap(),
                    state,
                    size(row)
                );
                if let Some(reason) = row["reason"].as_str() {
                    write!(line, "  ·  {reason}").unwrap();
                }
                println!("{}", single_line(&line));
            }
        }
        "update" => {
            let version = data["version"].as_str().unwrap();
            if data["changed"] == true {
                println!(
                    "Autopilot {} → {version}",
                    data["previousVersion"].as_str().unwrap()
                );
            } else {
                println!("Autopilot {version} уже установлен. Обновлений нет.");
            }
        }
        "status" if data["state"] == "absent" => println!("Сохранённых запусков нет."),
        "run" | "resume" | "stop" | "status" | "queue" | "wait" | "pause" => {
            let status = data.get("status").unwrap_or(data);
            let mut text = format!(
                "{}\n",
                summary(status, matches!(command, "status" | "queue" | "wait"))
            );

            if let Some(id) = run_id
                && let Some(outputs) = data["state"]["result"]["outputs"].as_object()
            {
                let job = data["plan"]["jobId"].as_str().unwrap();
                append_outputs(&mut text, outputs, job, id);
            }
            if command == "run" && terminal::interactive(false) {
                text.retain(|c| c == '\n' || !c.is_control());
                terminal::report(&text);
            } else {
                print!("{text}");
            }
        }
        "logs" if data[0]["kind"].is_string() => {
            for row in data.as_array().unwrap() {
                println!("{}", observation::line(row));
            }
        }
        "inspect" => println!("{}", observation::inspect(data)),
        "simulate" => print_simulation(data),
        _ => print_text(data, 0),
    }
}

fn append_outputs(
    text: &mut String,
    outputs: &serde_json::Map<String, Value>,
    job: &str,
    run_id: &str,
) {
    let mut shortened = false;
    for (name, material) in outputs {
        let value = material["value"].to_string();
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

fn print_simulation(data: &Value) {
    if let Some(name) = data["scenario"].as_str() {
        println!("✓ Сценарий {name} пройден  ·  seed {}", data["seed"]);
        return;
    }

    println!(
        "Симуляция {}  ·  программы не запускались",
        data["plan"]["workflow"].as_str().unwrap()
    );

    let waiting = &data["waitingFor"];
    if let Some(node) = waiting["action"]["nodeId"].as_str() {
        println!(
            "Шаг {node} ждёт результата программы ({})",
            waiting["expected"].as_str().unwrap()
        );
    } else {
        let result = &data["state"]["result"];
        let outcome = result["reason"]
            .as_str()
            .or_else(|| result["status"].as_str());
        println!("{}", outcome.unwrap());
    }
}

fn summary_title(data: &Value) -> String {
    let mut title = label(&data["progress"]);
    let counts = &data["counts"];

    if data["target"].is_null() {
        write!(title, "  ·  {}", data["workflow"].as_str().unwrap()).unwrap();
        if data["progress"]["kind"] == "completed" {
            return format!(
                "{title}  ·  выполнено шагов {} из {}",
                counts["succeeded"], counts["nodes"]
            );
        }
    }

    format!("{title}  ·  исполнителей {}", counts["active"])
}

fn summary(data: &Value, full: bool) -> String {
    let mut text = if full {
        observation::header(data)
    } else {
        String::new()
    };
    text.push_str(&summary_title(data));
    if let Some(version) = data["build"]["version"].as_str() {
        write!(text, "  ·  v{version}").unwrap();
    }

    if !data["target"].is_null() {
        for job in ["jobs", "audits"]
            .into_iter()
            .flat_map(|key| data[key].as_array().into_iter().flatten())
        {
            write!(
                text,
                "\n{}  {}  {}",
                job["jobId"].as_str().unwrap(),
                job["workflow"].as_str().unwrap(),
                label(&job["progress"])
            )
            .unwrap();
            for field in ["priority", "spec", "dependencies", "group"] {
                if job[field].is_null()
                    || job[field].as_array().is_some_and(Vec::is_empty)
                    || field == "priority"
                        && data["jobs"].as_array().is_some_and(|jobs| jobs.len() == 1)
                {
                    continue;
                }
                write!(text, "  {field}={}", job[field]).unwrap();
            }
        }
    }

    if full {
        observation::activity(&mut text, data);
    }

    for item in data["notifications"].as_array().into_iter().flatten() {
        if item["delivery"]["status"] != "delivered" {
            write!(
                text,
                "\n! notification {} #{} {}",
                item["channel"], item["cursor"], item["delivery"]
            )
            .unwrap();
        }
    }

    observation::next(&mut text, data);
    observation::safe(&text)
}

fn print_text(data: &Value, depth: usize) {
    let indent = "  ".repeat(depth);

    match data {
        Value::Object(fields) => {
            for (name, value) in fields {
                if value.is_object() || value.is_array() {
                    println!("{indent}{name}");
                    print_text(value, depth + 1);
                } else if let Some(text) = value.as_str() {
                    let separator = if text.contains('\n') { "\n" } else { "  " };
                    println!("{indent}{name}{separator}{}", observation::safe(text));
                } else {
                    println!("{indent}{name}  {value}");
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                print_text(item, depth);
            }
        }
        Value::String(s) => println!("{indent}{s}"),
        _ => println!("{indent}{data}"),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum PlanView {
    Text,
    Graph,
    Launch,
}

pub(crate) fn render(plan: &Plan, graph: bool) -> String {
    render_plan(
        plan,
        if graph {
            PlanView::Graph
        } else {
            PlanView::Text
        },
    )
}

pub(crate) fn launch_plan(plan: &Plan) -> String {
    render_plan(plan, PlanView::Launch)
}

fn render_plan(plan: &Plan, view: PlanView) -> String {
    let mut text = if view == PlanView::Launch {
        format!("Запуск {}\n", plan.workflow)
    } else {
        let title = match &plan.queue {
            Some(q) => format!("План очереди  ·  задач {}", q.jobs.len() + q.audits.len()),
            None => format!(
                "План {}@{}  ·  задача {}",
                plan.workflow, plan.version, plan.job_id
            ),
        };
        format!(
            "{title}  ·  лимит параллельных шагов {}\nКаталог  {}\n",
            plan.execution.max_parallel, plan.workspace
        )
    };

    if !plan.resources.is_empty() {
        writeln!(text, "resources = {:?}", plan.resources).unwrap();
    }
    if !plan.inputs.is_empty() {
        writeln!(text, "inputs = {}", json!(plan.inputs)).unwrap();
    }

    if let Some(q) = &plan.queue {
        writeln!(text,"target = {}  revision = {}  autoMerge = {}  order = {:?}\naudits = {}  implementation = {}  resolve = {:?}",q.target.branch,q.revision,q.auto_merge,q.order,json!(q.audits),json!(q.implementation),q.resolve).unwrap();
    }
    render_group(&mut text, plan, None, view);

    for (author, review) in &plan.reviews {
        writeln!(
            text,
            "review {author} maxRepairs={} groups={} repeat={:?}",
            review.max_repairs,
            json!(review.groups),
            review.repeat
        )
        .unwrap();
    }

    for (port, source) in &plan.outputs {
        writeln!(text, "{source} → outputs.{port}").unwrap();
    }

    text.push_str("Программы могут изменять файлы проекта и использовать ресурсы системы.\n");

    text
}

fn command_line(argv: &[String]) -> String {
    if argv.iter().any(|arg| arg.contains(char::is_control)) {
        return format!("{argv:?}");
    }

    shlex::try_join(argv.iter().map(String::as_str)).unwrap()
}

fn render_group(text: &mut String, plan: &Plan, parent: Option<&str>, view: PlanView) {
    let graph = view == PlanView::Graph;
    let steps = plan
        .nodes
        .iter()
        .filter(|(_, step)| step.parent.as_deref() == parent);
    let width = steps
        .clone()
        .map(|(id, _)| id.len())
        .max()
        .unwrap_or(0)
        .min(24);

    for (id, step) in steps {
        let def = &plan.definitions[&step.uses];
        let group = matches!(def.operation, Operation::Workflow { .. });
        let mut lines = String::new();

        if graph {
            let label = format!("{id}  [{}]", step.uses);
            if group {
                writeln!(text, "\n<details><summary>{label}</summary>\n").unwrap();
            } else {
                writeln!(text, "\n{label}").unwrap();
            }
            writeln!(lines, "  {}", json!(def.operation)).unwrap();
        } else {
            let action = match &def.operation {
                Operation::Command { argv } => command_line(argv),
                Operation::External { argv } => format!("external  {}", command_line(argv)),
                Operation::Approval => "согласование".into(),
                Operation::Workflow { workflow } => format!("процесс {workflow}"),
                Operation::Local | Operation::Agent { .. } => json!(def.operation).to_string(),
            };

            write!(text, "  {id:width$}  {action}").unwrap();
            if view == PlanView::Text || def.operation.argv().is_none() {
                write!(text, "  [{}]", step.uses).unwrap();
            }
            text.push('\n');
        }

        if let Some(q) = &plan.queue
            && let Some(route) = q.routes.get(id)
        {
            writeln!(
                lines,
                "  actions {}  maxRepairs={}",
                json!(route),
                step.max_repairs
            )
            .unwrap();
            if let Some(desc) = &def.description {
                writeln!(lines, "  {desc}").unwrap();
            }
        }
        if !step.resources.is_empty() {
            writeln!(lines, "  resources {:?}", step.resources).unwrap();
        }

        for (port, binding) in &step.inputs {
            let value = match binding {
                Resolved::From { from } => from.clone(),
                Resolved::Literal { value, .. } => value.to_string(),
            };

            writeln!(lines, "  {value} → {id}.{port}").unwrap();
        }

        for after in &step.after {
            if view == PlanView::Launch {
                writeln!(lines, "  Порядок  {after} → {id}").unwrap();
            } else {
                writeln!(lines, "  {after} → {id} (after)").unwrap();
            }
        }
        if let Some(w) = &step.when {
            writeln!(lines, "  {} → {id} (when == {})", w.from, w.eq).unwrap();
        }
        for required in step.needs.difference(&step.after) {
            writeln!(lines, "  {id} ждёт {required}").unwrap();
        }

        for (port, source) in &step.exports {
            writeln!(lines, "  {source} → {id}.{port}").unwrap();
        }

        if graph {
            writeln!(
                text,
                "<pre>{}</pre>",
                lines
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;")
            )
            .unwrap();
        } else {
            text.push_str(&lines);
        }

        if group {
            render_group(text, plan, Some(id), view);
            if graph {
                text.push_str("\n</details>\n");
            }
        }
    }
}

pub(crate) fn connected() -> Result<bool, Failure> {
    use nix::poll::{PollFd, PollFlags, poll};
    use std::os::fd::AsFd;
    let out = std::io::stdout();
    let mut fds = [PollFd::new(
        out.as_fd(),
        PollFlags::POLLHUP | PollFlags::POLLERR,
    )];
    poll(&mut fds, 50u16)
        .map(|n| n == 0)
        .map_err(|e| Failure::execution("output", e.to_string()))
}

pub(crate) fn stream(
    command: &str,
    run: &str,
    machine: bool,
    write: impl FnOnce(&mut dyn FnMut(Value) -> bool) -> Result<(), Failure>,
) -> Result<(), Failure> {
    use std::io::{self, Write};

    let mut out = io::stdout().lock();
    let mut error = None;
    write(&mut |data| {
        let line = if machine {
            json!({"version":1,"command":command,"runId":run,"data":data}).to_string()
        } else {
            observation::line(&data)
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
