mod help;
pub(crate) use help::get;

use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use std::fmt::Write;

use crate::app::{Plan, Resolved};

#[derive(Parser)]
#[command(
    version,
    before_help = "Агенту — сначала autopilot get",
    about = "Локальное исполнение графов TOML"
)]
pub(crate) struct Args {
    /// Один машинный документ в stdout
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Руководство, справка и каталог
    Get {
        topic: Option<String>,
        name: Option<String>,
    },
    /// Доступные назначения в текущей ветке
    Available,
    /// Показать очередь
    Queue,
    /// Включить поручения в план без запуска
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
    /// Выполнить доверенные команды проекта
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
    Inspect {
        #[arg(allow_hyphen_values = true)]
        id: String,
        #[arg(long)]
        run: Option<String>,
    },
    Why {
        #[arg(allow_hyphen_values = true)]
        id: String,
        #[arg(long)]
        run: Option<String>,
    },
    Logs {
        #[arg(allow_hyphen_values = true)]
        id: String,
        #[arg(long, default_value_t = 20)]
        tail: usize,
        #[arg(long)]
        run: Option<String>,
    },
    Events {
        #[arg(long, default_value_t = 0)]
        since: usize,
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
            Self::Status { run, workflow } => return (run.as_deref(), workflow.as_deref()),
            Self::Inspect { run, .. }
            | Self::Why { run, .. }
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

    if let Some(id) = run_id {
        envelope["runId"] = json!(id);
    }

    if command == "events"
        && let Ok((code, Value::Array(records))) = &result
    {
        for record in records {
            envelope["data"] = record.clone();
            println!("{envelope}");
        }
        return *code;
    }

    let exit = match result {
        Ok((code, data)) => {
            if !machine {
                if let Some(text) = data.as_str() {
                    println!("{text}");
                } else {
                    print_text(&data, 0);
                }
            }

            envelope["data"] = data;
            code
        }
        Err(e) => {
            eprintln!("{}", e.message);
            envelope["error"] = json!({"code":e.code,"message":e.message});
            e.exit
        }
    };

    if machine {
        println!("{envelope}");
    }
    exit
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
                    println!("{indent}{name}  {text}");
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

pub(crate) fn render(plan: &Plan, graph: bool) -> String {
    let mut text = format!(
        "{}  •  {}@{}  •  job {}\nmaxParallel = {}   resources = {:?}\n",
        plan.workspace,
        plan.workflow,
        plan.version,
        plan.job_id,
        plan.execution.max_parallel,
        plan.resources
    );

    writeln!(text, "inputs = {}", json!(plan.inputs)).unwrap();
    text.push_str(
        "Программы могут изменять файлы проекта и обращаться к доступным системе ресурсам.\n",
    );

    if let Some(q) = &plan.queue {
        writeln!(text,"target = {}  revision = {}  autoMerge = {}  order = {:?}\naudits = {}  implementation = {}  resolve = {:?}",q.target.branch,q.revision,q.auto_merge,q.order,json!(q.audits),json!(q.implementation),q.resolve).unwrap();
    }
    render_group(&mut text, plan, None, graph);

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

    text
}

fn render_group(text: &mut String, plan: &Plan, parent: Option<&str>, graph: bool) {
    for (id, step) in &plan.nodes {
        if step.parent.as_deref() != parent {
            continue;
        }

        let def = &plan.definitions[&step.uses];
        let group = matches!(def.operation, crate::app::Operation::Workflow { .. });
        let label = format!("{id}  [{}]", step.uses);

        if graph && group {
            writeln!(text, "\n<details><summary>{label}</summary>\n").unwrap();
        } else {
            writeln!(text, "\n{label}").unwrap();
        }

        let mut lines = String::new();
        writeln!(lines, "  {}", json!(def.operation)).unwrap();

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
            writeln!(lines, "  {after} → {id} (after)").unwrap();
        }
        if let Some(w) = &step.when {
            writeln!(lines, "  {} → {id} (when == {})", w.from, w.eq).unwrap();
        }
        if !step.needs.is_empty() {
            writeln!(lines, "  waits for {:?}", step.needs).unwrap();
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
            render_group(text, plan, Some(id), graph);
            if graph {
                text.push_str("\n</details>\n");
            }
        }
    }
}
