#![forbid(unsafe_code)]

mod app;
mod cli;
mod core;
mod process;
mod project;
mod simulation;

use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use clap::Parser;
use serde_json::{Value, json};

use cli::{Args, Command, Failure};

fn execute(args: Args, run_id: &mut Option<String>) -> Result<(u8, Value), Failure> {
    if args.json && matches!(args.command, Command::Plan { graph: true, .. }) {
        return Err(Failure::request(
            "--json and --graph are mutually exclusive",
        ));
    }

    match args.command {
        Command::Get { topic, name } => {
            let catalog = if matches!(topic.as_deref(), Some("workflows" | "operations")) {
                Some(project::load()?)
            } else {
                None
            };

            let data = cli::get(
                topic.as_deref(),
                name.as_deref(),
                catalog.as_ref(),
                simulation::scenarios::NAMES,
            )?;

            Ok((0, data))
        }
        Command::Simulate {
            scenario: Some(name),
            seed,
            ..
        } => {
            if !simulation::scenarios::NAMES.contains(&name.as_str()) {
                return Err(Failure::request(format!(
                    "unknown scenario {name}. See autopilot get simulate"
                )));
            }

            let seed = seed.unwrap_or(0);
            *run_id = Some(format!("{name}-{seed}"));

            let result = simulation::scenarios::named(&name, seed)
                .map_err(|e| Failure::execution("scenario_mismatch", e))?;
            Ok((0, result))
        }
        command => {
            let (name, input) = match &command {
                Command::Plan {
                    workflow, input, ..
                }
                | Command::Run { workflow, input }
                | Command::Simulate {
                    workflow: Some(workflow),
                    input,
                    ..
                } => (workflow, input),
                _ => return Err(Failure::request("expected --workflow or --scenario")),
            };

            let workspace = std::env::current_dir()
                .map_err(|e| Failure::request(e.to_string()))?
                .into_os_string()
                .into_string()
                .map_err(|_| Failure::request("expected UTF-8 workspace"))?;
            let plan = project::load()?.plan(workspace, name, input.as_deref())?;

            match command {
                Command::Plan { graph, .. } => {
                    if args.json {
                        Ok((0, json!(plan)))
                    } else {
                        Ok((0, Value::String(cli::render(&plan, graph))))
                    }
                }
                Command::Simulate { .. } => {
                    *run_id = Some("preview".into());
                    simulation::preview(plan, "preview".into())
                        .map_err(|e| Failure::execution("simulation", e))
                }
                Command::Run { .. } => {
                    app::preflight(&plan).map_err(|e| Failure::execution("missing_tool", e))?;
                    eprintln!("{}", cli::render(&plan, false));

                    let time = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map_err(|e| Failure::execution("clock", e.to_string()))?;
                    let id = format!("{}-{}", time.as_nanos(), std::process::id());
                    *run_id = Some(id.clone());

                    let mut processes = process::Processes::new(id)
                        .map_err(|e| Failure::execution("runtime", e.to_string()))?;
                    let mut session = app::Session::new(plan);
                    session
                        .drive(&mut processes)
                        .map_err(|e| Failure::execution("runtime", e))?;

                    Ok((session.exit_code(), session.report()))
                }
                _ => unreachable!(),
            }
        }
    }
}

fn main() -> ExitCode {
    let argv: Vec<_> = std::env::args_os().skip(1).collect();
    let json_mode = argv.iter().any(|arg| arg == "--json");
    let command = argv
        .iter()
        .find(|s| !s.to_string_lossy().starts_with('-'))
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "autopilot".into());
    let mut run_id = None;

    let result = match Args::try_parse() {
        Ok(args) => execute(args, &mut run_id),
        Err(e) if e.exit_code() == 0 => Ok((0, Value::String(e.to_string()))),
        Err(e) => Err(Failure::request(e.to_string())),
    };

    cli::print_result(&command, json_mode, run_id, result).into()
}
