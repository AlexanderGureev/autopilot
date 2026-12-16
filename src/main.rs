#![forbid(unsafe_code)]

mod app;
mod cli;
mod core;
mod git;
mod notify;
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

fn execute(
    args: Args,
    run_id: &mut Option<String>,
    watched: Option<(&str, usize)>,
) -> Result<(u8, Value), Failure> {
    if args.json && matches!(args.command, Command::Plan { graph: true, .. }) {
        return Err(Failure::request(
            "--json and --graph are mutually exclusive",
        ));
    }

    if std::env::var_os("AUTOPILOT_ROLE").is_some()
        && (matches!(
            args.command,
            Command::Run { .. }
                | Command::Add { .. }
                | Command::Move { .. }
                | Command::Remove { .. }
        ) || matches!(&args.command,Command::Saved(c) if c.write()))
    {
        return Err(Failure::request("executor cannot control runs"));
    }

    match args.command {
        Command::Saved(cmd) => saved(cmd, args.json, run_id),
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
                    workflow: Some(workflow),
                    input,
                    ..
                }
                | Command::Run {
                    workflow: Some(workflow),
                    input,
                }
                | Command::Simulate {
                    workflow: Some(workflow),
                    input,
                    ..
                } => (workflow, input),
                _ => return queue(command, args.json, run_id, watched),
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

                    let id = new_id()?;
                    *run_id = Some(id.clone());

                    let lease = storage::driver(&id)
                        .map_err(storage_error)?
                        .ok_or_else(|| Failure::request("driver conflict"))?;
                    let mut session = app::Session::new(plan);

                    if let Err(e) = session.execute(
                        &mut runtime(&id)?,
                        &mut journal(&mut db),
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
                    report(&session, &id, false)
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
        Ok(args) => execute(args, &mut run_id, None),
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

fn runtime(id: &str) -> Result<app::work::Environment<process::Processes, git::Git>, Failure> {
    let root = storage::directory().map_err(storage_error)?.join(id);
    let processes = process::Processes::new(id.into(), root.clone(), providers())
        .map_err(|e| Failure::execution("runtime", e.to_string()))?;
    Ok(app::work::Environment::new(
        processes,
        git::Git {
            run: id.into(),
            root,
        },
    ))
}

fn storage_error(message: String) -> Failure {
    Failure::execution("storage", message)
}

fn report(session: &app::Session, id: &str, live: bool) -> Result<(u8, Value), Failure> {
    let mut data = session.report();
    data["status"] = session.summary(id, live, app::now()?);
    Ok((session.exit_code(), data))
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
    report(session, id, storage::live(id).map_err(storage_error)?)
}

fn saved(
    command: Control,
    machine: bool,
    run_id: &mut Option<String>,
) -> Result<(u8, Value), Failure> {
    let (address, workflow) = command.address();
    let mut db = storage::Database::open(command.write()).map_err(storage_error)?;
    let root = workspace()?;
    let target = if address.is_none() && workflow.is_none() {
        git::scope(&root).ok()
    } else {
        None
    };
    let (scope, key) = target.as_ref().map_or((root.as_str(), workflow), |t| {
        (t.repository.as_str(), Some(t.branch.as_str()))
    });
    let (id, mut session) = if let Some(id) = address {
        *run_id = Some(id.into());
        let s = db.load(id).map_err(Failure::request)?;
        if s.plan.workspace != root {
            return Err(Failure::request("run belongs to another project"));
        }
        (id.into(), s)
    } else if let Some(pair) = db.scoped(scope, key).map_err(Failure::request)? {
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
        Control::Watch { since, .. } => {
            cli::watch::watch(
                &id,
                &mut session,
                machine,
                since,
                |s| {
                    let active = live()?;
                    db.refresh(&id, s).map_err(storage_error)?;
                    Ok(active)
                },
                |command, revision| {
                    let args = Args {
                        command,
                        json: true,
                    };
                    execute(args, &mut None, Some((&id, revision))).map(|(_, data)| data)
                },
            )?;
            Value::Null
        }
        Control::Status { .. } => session.summary(&id, live()?, app::now()?),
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
                    if r.event == Event::Cancel {
                        value["reason"] = json!("run abandoned");
                    }
                    value
                })
                .collect(),
        ),
        Control::Wait { conditions, .. } => loop {
            if let Some(result) = session.wait(
                &id,
                live()?,
                conditions.iter().any(|c| c == "attention"),
                app::now()?,
            ) {
                return Ok(result);
            }

            std::thread::sleep(std::time::Duration::from_millis(50));
            db.refresh(&id, &mut session).map_err(storage_error)?;
        },
        Control::Inbox { .. } => json!(
            session
                .state
                .requests
                .keys()
                .filter_map(|k| session.show(k))
                .collect::<Vec<_>>()
        ),
        Control::Show { request, .. } => session.show(&request).ok_or_else(Failure::stale)?,
        Control::Answer {
            request, decision, ..
        } => {
            let answer = decision.read()?;
            session
                .apply(
                    &mut journal(&mut db),
                    &id,
                    Event::Answer {
                        request_id: request.clone(),
                        answer,
                    },
                    session.observed_time(live()?, app::now()?),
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

            if event == Event::Pause && session.state.finished() {
                session
                    .apply(&mut journal(&mut db), &id, event, app::now()?)
                    .map_err(Failure::request)?;
            } else if let Some(lease) = storage::driver(&id).map_err(storage_error)? {
                session = db.load(&id).map_err(storage_error)?;
                session
                    .execute(
                        &mut runtime(&id)?,
                        &mut journal(&mut db),
                        &id,
                        event.clone(),
                    )
                    .map_err(|e| Failure::execution("runtime", e))?;
                drop(lease);
                if matches!(event, Event::Resume | Event::Cancel) {
                    return report(&session, &id, false);
                }
            } else {
                session
                    .apply(&mut journal(&mut db), &id, event.clone(), app::now()?)
                    .map_err(storage_error)?;
                if matches!(event, Event::Stop | Event::Cancel) {
                    while !session.state.finished() && live()? {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                        session = db.load(&id).map_err(storage_error)?;
                    }
                    if event == Event::Cancel {
                        return report(&session, &id, live()?);
                    }
                }
            }

            session.summary(&id, live()?, app::now()?)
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

fn channels() -> app::Map<app::Channel> {
    app::Map::from([
        ("terminal".into(), notify::terminal as app::Channel),
        ("desktop".into(), notify::desktop as app::Channel),
    ])
}

fn journal(db: &mut impl Storage) -> app::Journal<'_> {
    app::Journal::new(db, channels())
}

fn catalog() -> Result<app::Catalog, Failure> {
    let catalog = project::load()?;
    let registered = channels();
    for channel in &catalog.notifications.channels {
        if !registered.contains_key(channel) {
            return Err(Failure::request(format!(
                "autopilot.toml notifications: unknown channel {channel}"
            )));
        }
    }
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

fn new_id() -> Result<String, Failure> {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| Failure::execution("clock", e.to_string()))?;
    let id = format!("{}-{}", time.as_nanos(), std::process::id());
    Ok(id)
}

fn inventory(
    catalog: &app::Catalog,
    target: &app::Target,
) -> Result<app::specs::Inventory, String> {
    let source = catalog
        .config
        .source
        .as_ref()
        .ok_or("configure [source] adapter = specs")?;
    let dir = &source.directory;
    let archived = app::specs::archive(dir);
    let root = std::path::Path::new(".");
    let dirs = [dir.as_str(), archived.as_str()];
    let files = git::documents(root, &target.branch, &dirs)?;
    let dirty = git::changed(root, &target.branch, &dirs)?;
    Ok(app::specs::Inventory::read(dir, &files, &dirty))
}

fn queue(
    command: Command,
    json: bool,
    run_id: &mut Option<String>,
    watched: Option<(&str, usize)>,
) -> Result<(u8, Value), Failure> {
    let root = workspace()?;
    let target = git::scope(&root)?;
    let write = matches!(
        command,
        Command::Run { .. }
            | Command::Move { .. }
            | Command::Remove { .. }
            | Command::Add { dry_run: false, .. }
    );
    let mut db = storage::Database::open(write).map_err(storage_error)?;
    let current = db
        .latest(&target.repository, Some(&target.branch))
        .map_err(storage_error)?
        .filter(|(_, s)| !s.closed() || matches!(command, Command::Queue));
    if let Some((expected, revision)) = watched
        && !current.as_ref().is_some_and(|(id, session)| {
            id == expected
                && session
                    .plan
                    .queue
                    .as_ref()
                    .is_some_and(|q| q.revision == revision)
        })
    {
        return Err(Failure::request(
            "version conflict: queue changed, check current jobs",
        ));
    }

    let (id, mut session, catalog) = if let Some((id, s)) = current {
        *run_id = Some(id.clone());
        let frozen = app::Catalog::frozen(&s.plan)?;
        if !s.state.begun()
            && !matches!(
                command,
                Command::Remove { .. } | Command::Queue | Command::Available
            )
            && !s.plan.queue.as_ref().unwrap().jobs.is_empty()
        {
            let fresh = catalog().map_err(|_| {
                Failure::request("queued definitions missing or invalid, remove jobs and add again")
            })?;
            if fresh.sources != frozen.sources {
                let changed: Vec<_> = fresh
                    .sources
                    .workflows
                    .keys()
                    .chain(frozen.sources.workflows.keys())
                    .filter(|name| {
                        fresh.sources.workflows.get(*name) != frozen.sources.workflows.get(*name)
                    })
                    .collect();
                return Err(Failure::request(format!(
                    "queued definitions changed (autopilot.toml={}, workflows={changed:?}), remove and add again",
                    fresh.sources.project != frozen.sources.project
                )));
            }
        }
        let actual = if s.plan.queue.as_ref().unwrap().jobs.is_empty() && !s.state.begun() {
            catalog()?
        } else {
            frozen
        };
        (id, s, actual)
    } else {
        let c = catalog()?;
        let s = app::Session::new(app::Plan::empty(root, target.clone(), &c));
        (new_id()?, s, c)
    };
    let q = session.plan.queue.as_ref().unwrap();
    match command {
        Command::Available => {
            let inventory = inventory(&catalog, &target)?;
            let items: Vec<_> = inventory
                .items
                .values()
                .map(|s| {
                    let assigned = q.jobs.iter().find(|j| j.spec_id() == Some(&s.id));
                    let mut data = json!(s);
                    data["jobId"] = json!(assigned.map(|j| &j.job_id));
                    data["changed"] =
                        json!(assigned.is_some_and(|j| j.spec.as_ref() != Some(&s.edition)));
                    data
                })
                .collect();
            return Ok((0, json!({"target":target,"specs":items})));
        }
        Command::Queue => {
            let live = !session.history.is_empty() && storage::live(&id).map_err(storage_error)?;
            return Ok((0, session.summary(&id, live, app::now()?)));
        }
        Command::Plan { input: Some(_), .. }
        | Command::Run { input: Some(_), .. }
        | Command::Simulate { input: Some(_), .. } => {
            return Err(Failure::request("--input requires --workflow"));
        }
        Command::Plan { graph, .. } => {
            return Ok((
                0,
                if json {
                    json!(session.plan)
                } else {
                    json!(cli::render(&session.plan, graph))
                },
            ));
        }
        Command::Simulate { .. } => {
            return simulation::preview(session.plan, "preview".into())
                .map_err(|e| Failure::execution("simulation", e));
        }
        Command::Run { .. } => {
            if q.jobs.is_empty() {
                return Err(Failure::request("empty queue, use add"));
            }
            *run_id = Some(id.clone());
            if session.state.begun() {
                return report(&session, &id, storage::live(&id).map_err(storage_error)?);
            }
            let Some(_lease) = storage::driver(&id).map_err(storage_error)? else {
                return report(&db.load(&id).map_err(storage_error)?, &id, true);
            };
            session = db.load(&id).map_err(storage_error)?;
            if !session.state.begun() {
                eprintln!("{}", cli::render(&session.plan, false));
                session
                    .execute(
                        &mut runtime(&id)?,
                        &mut journal(&mut db),
                        &id,
                        Event::Begin { run_id: id.clone() },
                    )
                    .map_err(|e| Failure::execution("runtime", e))?;
            }
            return report(&session, &id, false);
        }
        _ => {}
    }

    let edit = match command {
        Command::Add {
            specs,
            all,
            replace,
            with_deps,
            after,
            workflow,
            input,
            ..
        } => {
            let items = if specs.is_empty() && !all {
                app::specs::Inventory::default()
            } else {
                inventory(&catalog, &target)?
            };
            session.select(
                &items,
                app::queue::Add {
                    specs,
                    all,
                    replace,
                    with_deps,
                    workflow,
                    input,
                    after: after.into_iter().collect(),
                },
            )?
        }
        Command::Move { id, before, .. } => app::Edit::Move { key: id, before },
        Command::Remove { id, abandon } => app::Edit::Remove { key: id, abandon },
        _ => return Err(Failure::request("expected queue command")),
    };
    let plan = session.plan.propose(&session.state, &catalog, edit)?;
    let before = session.queue_view();
    let after = plan.queue.as_ref().unwrap();
    let delta = json!({"before":before,"jobs":after.jobs,"order":after.order,"revision":after.revision,"target":target});
    if write {
        let now = session.observed_time(storage::live(&id).map_err(storage_error)?, app::now()?);
        session.revise(&mut journal(&mut db), &id, plan, now)?;
        *run_id = Some(id);
        Ok((0, json!({"change":delta,"queue":session.queue_view()})))
    } else if json {
        Ok((0, json!({"change":delta,"plan":plan})))
    } else {
        Ok((0, json!(format!("{delta}\n{}", cli::render(&plan, false)))))
    }
}
