#![forbid(unsafe_code)]

mod app;
mod cli;
mod core;
mod process;
mod project;
mod simulation;
mod storage;

use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use clap::Parser;
use serde_json::{Value, json};

use app::{Event, Storage};
use cli::{Args, Command, Control, Failure};

fn execute(args: Args, run_id: &mut Option<String>) -> Result<(u8, Value), Failure> {
    if args.json && matches!(args.command, Command::Plan { graph: true, .. }) {
        return Err(Failure::request(
            "--json and --graph are mutually exclusive",
        ));
    }

    if std::env::var_os("AUTOPILOT_ROLE").is_some()
        && (matches!(args.command, Command::Run { .. })
            || matches!(&args.command,Command::Saved(c) if c.write()))
    {
        return Err(Failure::request("executor cannot control runs"));
    }

    match args.command {
        Command::Saved(cmd) => saved(cmd, run_id),
        Command::Get { topic, name } => {
            let catalog = if matches!(topic.as_deref(), Some("workflows" | "operations")) {
                Some(catalog()?)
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

            let workspace = workspace()?;
            let plan = catalog()?.plan(workspace, name, input.as_deref())?;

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
                    let mut db = storage::Database::open(true).map_err(storage_error)?;
                    if let Some((id, active)) = db
                        .latest(&plan.workspace, Some(name))
                        .map_err(storage_error)?
                        && !active.closed()
                    {
                        return existing(&plan, &id, &active, run_id);
                    }

                    app::preflight(&plan).map_err(|e| Failure::execution("missing_tool", e))?;
                    eprintln!("{}", cli::render(&plan, false));

                    let time = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map_err(|e| Failure::execution("clock", e.to_string()))?;
                    let id = format!("{}-{}", time.as_nanos(), std::process::id());
                    *run_id = Some(id.clone());

                    let lease = storage::driver(&id)
                        .map_err(storage_error)?
                        .ok_or_else(|| Failure::request("driver conflict"))?;
                    let mut session = app::Session::new(plan);

                    if let Err(e) = session.execute(
                        &mut runtime(&id)?,
                        &mut db,
                        &id,
                        Event::Begin { run_id: id.clone() },
                    ) {
                        if e == "version conflict"
                            && let Some((other, active)) = db
                                .latest(&session.plan.workspace, Some(name))
                                .map_err(storage_error)?
                        {
                            return existing(&session.plan, &other, &active, run_id);
                        }
                        return Err(Failure::execution("runtime", e));
                    }

                    drop(lease);
                    Ok(report(&session, &id, false))
                }
                _ => unreachable!(),
            }
        }
    }
}

fn main() -> ExitCode {
    if std::env::args_os()
        .next()
        .is_some_and(|s| s == process::LAUNCHER)
        && std::env::var("AUTOPILOT_ROLE").as_deref() == Ok("executor")
    {
        return process::launch(&providers());
    }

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

fn workspace() -> Result<String, Failure> {
    std::env::current_dir()
        .map_err(|e| Failure::request(e.to_string()))?
        .into_os_string()
        .into_string()
        .map_err(|_| Failure::request("expected UTF-8 workspace"))
}

fn runtime(id: &str) -> Result<process::Processes, Failure> {
    process::Processes::new(
        id.into(),
        storage::directory().map_err(storage_error)?.join(id),
        providers(),
    )
    .map_err(|e| Failure::execution("runtime", e.to_string()))
}

fn storage_error(message: String) -> Failure {
    Failure::execution("storage", message)
}

fn report(session: &app::Session, id: &str, live: bool) -> (u8, Value) {
    let mut data = session.report();
    data["status"] = session.summary(id, live);
    (session.exit_code(), data)
}

fn existing(
    plan: &app::Plan,
    id: &str,
    session: &app::Session,
    run_id: &mut Option<String>,
) -> Result<(u8, Value), Failure> {
    *run_id = Some(id.into());
    if json!(plan) != json!(session.plan) {
        return Err(Failure::request(format!("conflict with active run {id}")));
    }
    Ok(report(
        session,
        id,
        storage::live(id).map_err(storage_error)?,
    ))
}

fn saved(command: Control, run_id: &mut Option<String>) -> Result<(u8, Value), Failure> {
    let (address, workflow) = command.address();
    let mut db = storage::Database::open(command.write()).map_err(storage_error)?;
    let root = workspace()?;
    let (id, mut session) = if let Some(id) = address {
        *run_id = Some(id.into());
        let s = db.load(id).map_err(Failure::request)?;
        if s.plan.workspace != root {
            return Err(Failure::request("run belongs to another project"));
        }
        (id.into(), s)
    } else if let Some(pair) = db.scoped(&root, workflow).map_err(Failure::request)? {
        pair
    } else if matches!(command, Control::Status { .. }) {
        return Ok((
            0,
            json!({"active":false,"state":"absent","attention":[],"cursor":0}),
        ));
    } else {
        return Err(Failure::request("no saved run in project"));
    };

    *run_id = Some(id.clone());
    let live = || storage::live(&id).map_err(storage_error);
    let data = match command {
        Control::Status { .. } => session.summary(&id, live()?),
        Control::Inspect { id, .. } | Control::Why { id, .. } => {
            session.inspect(&id).map_err(Failure::request)?
        }
        Control::Logs { id, tail, .. } => session.logs(&id, tail).map_err(Failure::request)?,
        Control::Events { since, .. } => Value::Array(
            session
                .history
                .iter()
                .enumerate()
                .skip(since)
                .map(|(i, r)| {
                    let mut value = json!(r);
                    value["cursor"] = json!(i + 1);
                    value
                })
                .collect(),
        ),
        Control::Wait { conditions, .. } => loop {
            if let Some(result) =
                session.wait(&id, live()?, conditions.iter().any(|c| c == "attention"))
            {
                return Ok(result);
            }

            std::thread::sleep(std::time::Duration::from_millis(50));
            if db.version(&id).map_err(storage_error)? != session.history.len() {
                session = db.load(&id).map_err(storage_error)?;
            }
        },
        Control::Inbox { .. } => json!(session.state.requests.values().collect::<Vec<_>>()),
        Control::Show { request, .. } => json!(
            session
                .state
                .requests
                .get(&request)
                .ok_or_else(Failure::stale)?
        ),
        Control::Answer {
            request, decision, ..
        } => {
            let answer = decision.read()?;
            session
                .apply(
                    &mut db,
                    &id,
                    Event::Answer {
                        request_id: request.clone(),
                        answer,
                    },
                    0,
                )
                .map_err(|e| {
                    if e == "stale_request" {
                        Failure::stale()
                    } else {
                        Failure::request(e)
                    }
                })?;
            json!({"requestId":request,"accepted":true,"needsResume":!session.closed() && (!live()? || session.state.paused())})
        }
        cmd => {
            let event = match cmd {
                Control::Pause { .. } => Event::Pause,
                Control::Stop { abandon: true, .. } => Event::Cancel,
                Control::Stop { .. } => Event::Stop,
                Control::Resume { .. } => Event::Resume,
                _ => unreachable!(),
            };

            if event == Event::Pause {
                session
                    .apply(&mut db, &id, event, 0)
                    .map_err(storage_error)?;
            } else if let Some(lease) = storage::driver(&id).map_err(storage_error)? {
                session = db.load(&id).map_err(storage_error)?;
                session
                    .execute(&mut runtime(&id)?, &mut db, &id, event.clone())
                    .map_err(|e| Failure::execution("runtime", e))?;
                drop(lease);
                if matches!(event, Event::Resume | Event::Cancel) {
                    return Ok(report(&session, &id, false));
                }
            } else {
                session
                    .apply(&mut db, &id, event.clone(), 0)
                    .map_err(storage_error)?;
                if matches!(event, Event::Stop | Event::Cancel) {
                    while !session.state.finished() && live()? {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                        session = db.load(&id).map_err(storage_error)?;
                    }
                    if event == Event::Cancel {
                        return Ok(report(&session, &id, live()?));
                    }
                }
            }

            session.summary(&id, live()?)
        }
    };
    Ok((0, data))
}

fn providers() -> app::Map<process::Provider> {
    app::Map::from([
        ("codex".into(), process::Provider::Codex),
        ("claude".into(), process::Provider::Claude),
    ])
}

fn catalog() -> Result<app::Catalog, Failure> {
    let catalog = project::load()?;
    let providers = providers();
    for (name, def) in &catalog.definitions {
        if let app::Operation::Agent { executor, .. } = &def.operation
            && !providers.contains_key(executor)
        {
            return Err(Failure::request(format!(
                "autopilot.toml {name}: unknown executor {executor}, choose {:?}",
                providers.keys()
            )));
        }
    }
    Ok(catalog)
}
