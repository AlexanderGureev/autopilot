#![forbid(unsafe_code)]

mod app;
mod cli;
mod core;
mod git;
mod installation;
mod notify;
mod process;
mod project;
mod simulation;
mod storage;

use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use app::runs::{Destination, Route, Selection, Use};
use app::{Event, Storage};
use cli::{Args, Command, Control, Failure};
use installation::{Binary, Invocation};

fn execute(
    args: Args,
    run_id: &mut Option<String>,
    context: &Context,
) -> Result<(u8, Value), Failure> {
    if let Command::Add {
        specs,
        replace: true,
        ..
    } = &args.command
        && specs.len() != 1
    {
        return Err(Failure::request(
            "--replace требует ровно одну спеку. Используйте ap add СПЕКА --replace",
        ));
    }

    if let Command::Clean { run, .. } = &args.command {
        run_id.clone_from(run);
    }

    if std::env::var_os("AUTOPILOT_ROLE").is_some()
        && (matches!(
            args.command,
            Command::Run { .. }
                | Command::Clean { dry_run: false, .. }
                | Command::Add { .. }
                | Command::Move { .. }
                | Command::Remove { .. }
        ) || matches!(&args.command,Command::Saved(c) if c.write()))
    {
        return Err(Failure::request("executor cannot control runs"));
    }

    match args.command {
        Command::Clean { run, dry_run } => {
            use app::cleanup::{Error, Request, clean};
            let usage = if dry_run { Use::Read } else { Use::Control };
            let mut db = storage::Database::open(usage).map_err(storage_error)?;
            let request = Request {
                workspace: &workspace()?,
                run: run.as_deref(),
                dry_run,
            };
            clean(
                &mut db,
                request,
                |db, entry| {
                    let result = context.owner_status(db, entry);
                    db.release();
                    result
                },
                git::cleanup::check,
                collect,
                cli::confirm,
            )
            .map_err(|e| match e {
                Error::Request(message) => Failure::request(message),
                Error::Storage(message) => storage_error(message),
            })
        }
        Command::History => {
            let workspace = workspace()?;
            let mut db = storage::Database::open(Use::Read).map_err(storage_error)?;
            let entries = db.catalog().map_err(storage_error)?;
            let data = app::history::list(&workspace, &entries, |entry| {
                let id = &entry.address.id;
                let status = context.owner_status(&mut db, entry);
                let size = db.size(id);
                app::history::Reading { status, size }
            });

            Ok((0, data))
        }
        Command::Help { command } => {
            let text = cli::help::local(command.as_deref()).map_err(Failure::request)?;
            Ok((0, Value::String(text)))
        }
        Command::Saved(cmd) => saved(cmd, args.json, run_id, context),
        Command::Get { topic, name } => {
            let catalog = if matches!(topic.as_deref(), Some("workflows" | "operations")) {
                Some(catalog()?)
            } else {
                None
            };

            let data = cli::help::get(
                topic.as_deref(),
                name.as_deref(),
                catalog.as_ref(),
                simulation::scenarios::NAMES,
                args.json,
            )
            .map_err(Failure::request)?;

            Ok((0, data))
        }
        Command::Simulate {
            scenario: Some(name),
            seed,
            ..
        } => {
            if !simulation::scenarios::NAMES.contains(&name.as_str()) {
                return Err(Failure::request(format!(
                    "unknown scenario {name}. See autopilot get simulate --json"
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
                _ => return queue(command, args.json, run_id, context),
            };

            let workspace = workspace()?;
            if matches!(command, Command::Run { .. }) {
                let (mut db, incoming) = context.open(Use::Create)?;
                let selected = context.route(
                    &mut db,
                    incoming,
                    Selection::Direct(workspace.clone(), name.clone()),
                    Use::Create,
                    run_id,
                )?;
                let plan = direct(workspace, name, input.as_deref())?;
                if let Some((id, active)) = selected.current {
                    return existing(&plan, &id, &active, run_id);
                }

                let id = new_id()?;
                let mut session = app::Session::new(plan);
                context.create(&mut db, &id, &mut session, selected.previous)?;

                let lease = db
                    .driver(&id)
                    .map_err(storage_error)?
                    .ok_or_else(|| Failure::request("driver conflict"))?;
                let started = context.start(&mut session, &mut db, &id, args.json);
                if !session.history.is_empty() {
                    *run_id = Some(id.clone());
                }
                started?;
                drop(lease);
                return report(&session, &id, false);
            }

            let plan = direct(workspace, name, input.as_deref())?;

            match command {
                Command::Plan { graph, .. } => {
                    if args.json {
                        Ok((0, json!(plan)))
                    } else {
                        Ok((0, Value::String(cli::plan::render(&plan, graph))))
                    }
                }
                Command::Simulate { .. } => {
                    *run_id = Some("preview".into());
                    simulation::preview(plan, "preview".into())
                        .map_err(|e| Failure::execution("simulation", e))
                }
                _ => unreachable!(),
            }
        }
    }
}

fn direct(workspace: String, name: &str, input: Option<&str>) -> Result<app::Plan, Failure> {
    let catalog = catalog()?;
    cli::help::workflow(&catalog, name)?;
    Ok(catalog.plan(workspace, name, input)?)
}

fn update(channel: Option<String>) -> Result<(u8, Value), Failure> {
    let current = installation::managed().map_err(Failure::request)?;
    let data = installation::update(current, channel.as_deref())
        .map_err(|e| Failure::execution("update", e.to_string()))?;
    collect(None);
    Ok((0, data))
}

fn collect(preview: Option<&[&str]>) -> Vec<app::Build> {
    installation::collect(preview.is_some(), || {
        let entries = storage::Database::open(Use::Read)?.index()?;
        Ok(entries
            .into_iter()
            .filter(|e| !preview.is_some_and(|ids| ids.contains(&e.address.id.as_str())))
            .map(|e| e.address.build)
            .collect())
    })
    .unwrap_or_else(|e| {
        eprintln!("Очистка сборок пропущена: {e}. Повторите ap update");
        Vec::new()
    })
}

fn main() -> ExitCode {
    if std::env::args_os()
        .next()
        .is_some_and(|s| s == process::LAUNCHER)
        && std::env::var("AUTOPILOT_ROLE").as_deref() == Ok("executor")
    {
        return process::launch(&providers());
    }

    if std::env::args_os().len() == 1
        && let Ok(tag) = std::env::var("AUTOPILOT_INSTALL")
    {
        return match installation::bootstrap(&tag) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }

    let argv: Vec<_> = std::env::args_os().collect();
    let json_mode = argv[1..]
        .iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| arg == "--json");
    let command = argv[1..]
        .iter()
        .find(|s| !s.to_string_lossy().starts_with('-'))
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "autopilot".into());
    let mut run_id = None;

    let result = match cli::help::parse(argv) {
        Ok(Args {
            command: Command::Update { channel },
            ..
        }) => update(channel),
        Ok(args) => installation::running()
            .map_err(build_error)
            .and_then(|invocation| {
                execute(
                    args,
                    &mut run_id,
                    &Context {
                        invocation: &invocation,
                        watched: None,
                    },
                )
            }),
        // Clap and print_human both terminate the version line.
        Err(e) if !json_mode && e.kind() == clap::error::ErrorKind::DisplayVersion => {
            Ok((0, Value::String(e.to_string().trim_end().into())))
        }
        Err(e) if e.exit_code() == 0 => Ok((0, Value::String(e.to_string().trim_end().into()))),
        Err(e) => Err(Failure::syntax(&command, e)),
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

fn build_error(e: std::io::Error) -> Failure {
    Failure::execution("build", e.to_string())
}

fn owner_error(id: &str, build: &app::Build, e: std::io::Error) -> std::io::Error {
    std::io::Error::other(format!(
        "Запуск {id} требует Autopilot {} SHA-256 {}. Восстановите точный бинарник из проверенного архива выпуска или оригинала локальной сборки по инструкции get update. {e}",
        build.version, build.sha256
    ))
}

struct Context<'a> {
    invocation: &'a Invocation,
    watched: Option<(&'a str, usize)>,
}

struct Selected {
    current: Option<(String, app::Session)>,
    previous: Option<String>,
}

impl Context<'_> {
    fn owner_status(
        &self,
        db: &mut storage::Database,
        entry: &app::runs::Entry,
    ) -> Result<Value, String> {
        let a = &entry.address;
        let access = db.bind(entry)?;
        if self.invocation.binary().is_some_and(|b| b.build == a.build) {
            let session = db
                .load(&a.id)
                .map_err(|_| "Владелец не смог восстановить историю")?;
            return Ok(session.summary(&a.id, storage::live(&a.id)?, app::now()?));
        }

        let binary = installation::open(&a.build)
            .map_err(|e| owner_error(&a.id, &a.build, e).to_string())?;
        process::transfer::status(
            binary.executable().map_err(|e| e.to_string())?,
            entry,
            access,
        )
    }

    // Acquire the replacement lease and close the inherited descriptor
    // before spawning Git for scope discovery.
    fn open(&self, usage: Use) -> Result<(storage::Database, Option<Destination>), Failure> {
        let mut db = storage::Database::open(usage).map_err(storage_error)?;
        if self.watched.is_some() {
            return Ok((db, None));
        }
        let Some((target, fd)) = process::transfer::receive().map_err(build_error)? else {
            return Ok((db, None));
        };

        let binary = self.pinned()?;
        let (build, lease) = match &target {
            Destination::New { build, .. } => (build, &binary.file),
            Destination::Saved(entry) => {
                (&entry.address.build, db.bind(entry).map_err(storage_error)?)
            }
        };
        if build != &binary.build {
            return Err(Failure::request("wrong owner after transfer"));
        }
        process::transfer::accept(fd, lease).map_err(build_error)?;

        Ok((db, Some(target)))
    }

    fn route(
        &self,
        db: &mut storage::Database,
        incoming: Option<Destination>,
        request: Selection,
        usage: Use,
        run_id: &mut Option<String>,
    ) -> Result<Selected, Failure> {
        let transferred = incoming.is_some();
        let route = match incoming {
            Some(target) => target.confirm(&request, usage),
            None => {
                let entries = if usage == Use::Read {
                    db.catalog()
                } else {
                    db.index()
                };
                app::runs::select(&entries.map_err(storage_error)?, &request, usage)
            }
        }
        .map_err(Failure::request)?;

        match route {
            Route::Vacant { previous } => {
                if self.watched.is_some() {
                    return Err(Failure::request("version conflict: queue changed"));
                }
                if usage == Use::Create
                    && let Invocation::Local(file) = self.invocation
                {
                    let copy = installation::pin(file).map_err(build_error)?;
                    let target = Destination::New {
                        previous,
                        build: copy.build,
                        request,
                    };
                    return Err(build_error(process::transfer::send(
                        &copy.path, target, &copy.file,
                    )));
                }
                Ok(Selected {
                    current: None,
                    previous,
                })
            }
            Route::Saved(entry) => {
                let a = &entry.address;
                if self.watched.is_some_and(|(id, _)| id != a.id) {
                    return Err(Failure::request("version conflict: queue changed"));
                }
                *run_id = Some(a.id.clone());
                if !matches!(usage, Use::Read | Use::Preview) && workspace()? != a.workspace {
                    return Err(Failure::request("run belongs to another project"));
                }

                if !transferred {
                    if usage != Use::Preview {
                        db.recover_creation(&entry).map_err(storage_error)?;
                    }
                    if usage == Use::Read {
                        app::cleanup::reopen(db, &entry, git::cleanup::check)
                            .map_err(storage_error)?;
                    }
                    let access = db.bind(&entry).map_err(storage_error)?;
                    if self.invocation.binary().is_none_or(|b| b.build != a.build) {
                        let failure = |e| build_error(owner_error(&a.id, &a.build, e));
                        let binary = installation::open(&a.build).map_err(failure)?;
                        let target = Destination::Saved(entry.clone());
                        return Err(failure(process::transfer::send(
                            &binary.path,
                            target,
                            access,
                        )));
                    }
                }

                let session = db.load(&a.id).map_err(storage_error)?;
                entry.validate(usage, &session).map_err(Failure::request)?;
                Ok(Selected {
                    current: Some((a.id.clone(), session)),
                    previous: None,
                })
            }
        }
    }

    fn pinned(&self) -> Result<&Binary, Failure> {
        self.invocation
            .binary()
            .ok_or_else(|| Failure::execution("build", "missing pinned CLI".into()))
    }

    fn create(
        &self,
        db: &mut storage::Database,
        id: &str,
        session: &mut app::Session,
        previous: Option<String>,
    ) -> Result<(), Failure> {
        let build = self.pinned()?.build.clone();
        db.create(id, &session.plan, build.clone(), previous)
            .map_err(storage_error)?;
        session.build = Some(build);
        Ok(())
    }

    fn runtime<'a>(
        &'a self,
        id: &'a str,
    ) -> Result<app::work::Environment<process::Processes<'a>, git::Git>, Failure> {
        let root = storage::directory().map_err(storage_error)?.join(id);
        let binary = self.pinned()?;
        let processes = process::Processes::new(
            id.into(),
            root.clone(),
            move || {
                binary
                    .executable()
                    .map_err(|e| owner_error(id, &binary.build, e))
            },
            providers(),
        )
        .map_err(|e| Failure::execution("runtime", e.to_string()))?;
        Ok(app::work::Environment::new(
            processes,
            git::Git {
                run: id.into(),
                root,
            },
        ))
    }
}

fn storage_error(message: String) -> Failure {
    Failure::execution("storage", message)
}

impl Context<'_> {
    fn start(
        &self,
        session: &mut app::Session,
        db: &mut storage::Database,
        id: &str,
        machine: bool,
    ) -> Result<(), Failure> {
        session.start(
            &mut self.runtime(id)?,
            &mut journal(db),
            id,
            cli::watch::launch(id, machine, self.controls(id), read_output),
        )?;
        Ok(())
    }

    fn controls<'a>(
        &'a self,
        id: &'a str,
    ) -> impl FnMut(Command, usize) -> Result<Value, Failure> + 'a {
        move |command, revision| {
            let args = Args {
                command,
                json: true,
            };
            let context = Context {
                invocation: self.invocation,
                watched: Some((id, revision)),
            };
            execute(args, &mut None, &context).map(|(_, data)| data)
        }
    }
}

fn report(session: &app::Session, id: &str, live: bool) -> Result<(u8, Value), Failure> {
    let mut data = session.report();
    data["status"] = session.snapshot(id, live, app::now()?, Some(read_output));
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
    context: &Context,
) -> Result<(u8, Value), Failure> {
    let (address, workflow) = command.address();
    *run_id = address.map(str::to_owned);
    let usage = if command.write() {
        Use::Control
    } else {
        Use::Read
    };
    let (mut db, incoming) = context.open(usage)?;
    let request = if let Some(id) = address {
        Selection::Id(id.into())
    } else {
        let root = workspace()?;
        if let Some(name) = workflow {
            Selection::Direct(root, name.into())
        } else {
            let git = git::discover(&root)
                .map_err(|e| Failure::request(format!("{e}. Select --run ID")))?;
            Selection::Project(root, git)
        }
    };

    let selected = context.route(&mut db, incoming, request, usage, run_id)?;
    let (id, mut session) = if let Some(pair) = selected.current {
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
            let writable = workspace().is_ok_and(|root| root == session.plan.workspace);
            let mut apply = context.controls(&id);
            cli::watch::watch(
                &id,
                &mut session,
                machine,
                since,
                |s| db.refresh(&id, s).map_err(storage_error),
                |command, revision| {
                    if !writable {
                        return Err(Failure::request("Только чтение вне каталога проекта"));
                    }
                    apply(command, revision)
                },
                read_output,
            )?;
            Value::Null
        }
        Control::Status { .. } => {
            let active = db.refresh(&id, &mut session).map_err(storage_error)?;
            session.snapshot(&id, active, app::now()?, Some(read_output))
        }
        Control::Inspect {
            id: node, attempt, ..
        } => {
            let live = db.refresh(&id, &mut session).map_err(storage_error)?;
            if let Some(key) = attempt {
                let a = session.attempt(&key).map_err(Failure::request)?;
                let mut data = session.inspect_attempt(&a, &id, live, app::now()?);
                a.observe(&id, live, read_output, &mut data);
                data
            } else {
                session
                    .inspect(node.as_deref().unwrap(), &id, live)
                    .map_err(Failure::request)?
            }
        }
        Control::Logs {
            id: node,
            attempt,
            tail,
            follow,
            ..
        } => {
            let mut live = db.refresh(&id, &mut session).map_err(storage_error)?;
            if let Some(key) = attempt {
                let a = session.attempt(&key).map_err(Failure::request)?;
                if follow && tail == 0 && a.output_done(live) {
                    return Ok((0, Value::Null));
                }

                let mut reader = app::activity::Output::new(
                    &id,
                    &a,
                    app::activity::Range::Tail(tail),
                    read_output,
                );
                let rows = reader.tail(&a, live, tail);
                if !follow {
                    return Ok((0, Value::Array(rows)));
                }
                let mut done = a.output_done(live);
                cli::stream("logs", &id, machine, |emit| {
                    for row in rows {
                        if !emit(row) {
                            return Ok(());
                        }
                    }
                    while !done {
                        if !reader.more && !cli::connected()? {
                            break;
                        }
                        live = db.refresh(&id, &mut session).map_err(storage_error)?;
                        let a = session.attempt(&key).map_err(storage_error)?;
                        for row in reader.batch(&a, live) {
                            if !emit(row) {
                                return Ok(());
                            }
                        }
                        done = !reader.more && a.output_done(live);
                    }
                    Ok(())
                })?;
                Value::Null
            } else {
                let timeline = app::events::Timeline {
                    run: &id,
                    live,
                    open: read_output,
                };
                Value::Array(
                    session
                        .logs(node.as_deref().unwrap(), tail, timeline)
                        .map_err(Failure::request)?,
                )
            }
        }
        Control::Events {
            since,
            attempt,
            timeline,
            ..
        } => {
            let live = db.refresh(&id, &mut session).map_err(storage_error)?;
            if let Some(key) = &attempt {
                session.attempt(key).map_err(Failure::request)?;
            }
            let cut = timeline.then_some(app::events::Timeline {
                run: &id,
                live,
                open: read_output,
            });
            cli::stream("events", &id, machine || !timeline, |emit| {
                session.events(attempt.as_deref(), since.unwrap_or_default(), cut, emit);
                Ok(())
            })?;
            Value::Null
        }
        Control::Wait { conditions, .. } => loop {
            let active = db.refresh(&id, &mut session).map_err(storage_error)?;

            if let Some(result) = session.wait(
                &id,
                active,
                conditions.iter().any(|c| c == "attention"),
                app::now()?,
                Some(read_output),
            ) {
                return Ok(result);
            }

            std::thread::sleep(std::time::Duration::from_millis(50));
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
            let mut response = json!({"requestId":request,"accepted":true,"needsResume":!session.closed() && (!live()? || session.state.paused())});
            if session.answerable() && !session.state.requests.is_empty() {
                response["remainingRequests"] = json!(session.state.requests.len());
                response["nextRead"] = json!(["inbox", "--run", id]);
            }
            response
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
            } else if let Some(lease) = db.driver(&id).map_err(storage_error)? {
                if context.watched.is_some() {
                    return Err(Failure::request(
                        "Исполнитель отключился. Используйте ap resume.",
                    ));
                }
                session = db.load(&id).map_err(storage_error)?;
                session
                    .execute(
                        &mut context.runtime(&id)?,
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
                    while db.refresh(&id, &mut session).map_err(storage_error)?
                        && !session.state.finished()
                    {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }

                    if event == Event::Cancel {
                        return report(&session, &id, live()?);
                    }
                }
            }

            session.snapshot(&id, live()?, app::now()?, Some(read_output))
        }
    };
    Ok((0, data))
}

fn read_output(
    run: &str,
    attempt: &app::steps::Attempt,
    range: app::activity::Range,
) -> Result<app::activity::Read, String> {
    process::output::reader(
        &storage::directory()?.join(run),
        attempt,
        &providers(),
        range,
    )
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

fn catalog() -> Result<app::Catalog, String> {
    let catalog = project::load()?;
    let registered = channels();
    for channel in &catalog.notifications.channels {
        if !registered.contains_key(channel) {
            return Err(format!(
                "autopilot.toml notifications: unknown channel {channel}"
            ));
        }
    }
    let providers = providers();
    for (name, def) in &catalog.definitions {
        if let app::Operation::Agent { executor, .. } = &def.operation
            && !providers.contains_key(executor)
        {
            return Err(format!(
                "autopilot.toml {name}: unknown executor {executor}, choose {:?}",
                providers.keys()
            ));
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
    let files = git::documents(root, &target.branch, &dirs)?.files;
    let dirty = git::changed(root, &target.branch, &dirs)?;
    Ok(app::specs::Inventory::read(dir, &files, &dirty))
}

fn queue(
    command: Command,
    json: bool,
    run_id: &mut Option<String>,
    context: &Context,
) -> Result<(u8, Value), Failure> {
    let root = workspace()?;
    let usage = match command {
        Command::Run { .. } => Use::Start,
        Command::Add { dry_run: false, .. } => Use::Create,
        Command::Move { .. } | Command::Remove { .. } => Use::Edit,
        Command::Queue => Use::Read,
        _ => Use::Preview,
    };
    let write = !matches!(usage, Use::Read | Use::Preview);
    let (mut db, incoming) = context.open(usage)?;
    let target = match git::scope(&root) {
        Ok(target) => target,
        Err(reason) => {
            if let Command::Add {
                workflow: Some(name),
                ..
            } = &command
            {
                cli::help::workflow(&catalog()?, name)?;
            }
            return Err(reason.into());
        }
    };
    let selected = context.route(
        &mut db,
        incoming,
        Selection::Queue(root.clone(), target.clone()),
        usage,
        run_id,
    )?;
    let current = selected.current;
    app::queue::check_revision(current.as_ref(), context.watched).map_err(Failure::request)?;

    let (id, mut session, catalog) = if let Some((id, s)) = current {
        *run_id = Some(id.clone());
        let check = !matches!(
            command,
            Command::Remove { .. } | Command::Queue | Command::Available
        );
        let selected = s.queue_catalog(check, catalog)?;
        (id, s, selected)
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
            return Ok((
                0,
                session.snapshot(&id, live, app::now()?, Some(read_output)),
            ));
        }
        Command::Plan { graph, .. } => {
            return Ok((
                0,
                if json {
                    json!(session.plan)
                } else {
                    json!(cli::plan::render(&session.plan, graph))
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
            let Some(_lease) = db.driver(&id).map_err(storage_error)? else {
                return report(&db.load(&id).map_err(storage_error)?, &id, true);
            };
            // Begin must commit against the revision selected before reading
            // the catalog. A concurrent edit or cancellation invalidates it.
            context.start(&mut session, &mut db, &id, json)?;
            return report(&session, &id, false);
        }
        _ => {}
    }

    let adding = matches!(command, Command::Add { .. });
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
            if let Some(name) = &workflow {
                cli::help::workflow(&catalog, name)?;
            }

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
    let plan = session
        .plan
        .propose(&session.state, &catalog, edit)
        .map_err(|reason| {
            if adding {
                format!("Изменение отклонено, ничего не записано. {reason}")
            } else {
                reason
            }
        })?;
    let after = plan.queue.as_ref().unwrap();
    let started = session.state.begun();
    let summary = (adding && !json).then(|| cli::plan::addition(q, after, !write, started));
    let delta = if summary.is_none() {
        json!({"before":session.queue_view(),"jobs":after.jobs,"order":after.order,"revision":after.revision,"target":target})
    } else {
        Value::Null
    };
    if adding && started && json && context.watched.is_none() {
        eprintln!("{}", cli::ACTIVE_QUEUE);
    }

    if write {
        if adding && started && plan != session.plan {
            app::runs::preflight(&plan).map_err(|e| Failure::execution("missing_tool", e))?;
        }

        if session.history.is_empty() {
            context.create(&mut db, &id, &mut session, selected.previous)?;
        }
        let active = !session.history.is_empty() && storage::live(&id).map_err(storage_error)?;
        let now = session.observed_time(active, app::now()?);
        session
            .revise(&mut journal(&mut db), &id, plan, now)
            .map_err(storage_error)?;
        *run_id = Some(id);
        if let Some(text) = summary {
            return Ok((0, Value::String(text)));
        }
        Ok((0, json!({"change":delta,"queue":session.queue_view()})))
    } else if let Some(text) = summary {
        Ok((0, Value::String(text)))
    } else {
        Ok((0, json!({"change":delta,"plan":plan})))
    }
}
