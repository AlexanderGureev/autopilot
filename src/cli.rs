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
    /// Проверить описание и вывести план
    Plan {
        #[arg(long)]
        workflow: String,
        #[arg(long)]
        input: Option<String>,
        #[arg(long)]
        graph: bool,
    },
    /// Выполнить доверенные команды проекта
    Run {
        #[arg(long)]
        workflow: String,
        #[arg(long)]
        input: Option<String>,
    },
    /// Остановиться перед ответом или проверить сценарий
    Simulate {
        #[arg(
            long,
            required_unless_present = "scenario",
            conflicts_with = "scenario"
        )]
        workflow: Option<String>,
        #[arg(long, conflicts_with = "scenario")]
        input: Option<String>,
        #[arg(long)]
        scenario: Option<String>,
        #[arg(long, conflicts_with = "workflow")]
        seed: Option<u64>,
    },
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

    render_group(&mut text, plan, None, graph);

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
        let group = def.operation.argv().is_none();
        let label = format!("{id}  [{}]", step.uses);

        if graph && group {
            writeln!(text, "\n<details><summary>{label}</summary>\n").unwrap();
        } else {
            writeln!(text, "\n{label}").unwrap();
        }

        let mut lines = String::new();
        writeln!(lines, "  {}", json!(def.operation)).unwrap();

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
