#![forbid(unsafe_code)]

mod app;
mod cli;
mod contract;
mod core;
mod development;
mod git;
mod installation;
mod locale;
mod message;
mod notify;
mod process;
mod project;
mod simulation;
mod storage;

use serde_json::Value;
use std::process::ExitCode;

use app::Error;
use app::control::{self, Host, Registry, workspace};
use app::runs::{Destination, Entry, Selection, Use};
use app::sources::{Adapter, Basis, Reader, Reading};
use cli::{Args, Command, Failure};
use installation::Invocation;

use crate::locale::{Locale, tr};
use crate::message::{Message, msg};

// Execution, replay and Simulation all enter through Session::commit.
impl app::Session {
    pub(crate) const PROCESS: app::ProcessRule = app::ProcessRule {
        initial: development::initial,
        transition: development::transition,
        reject: development::reject,
        assignment: development::assignment,
    };
}

impl app::Catalog {
    pub(crate) fn read(project: &str, files: &app::Map<String>) -> Result<Self, app::ProjectError> {
        Self::read_sources(&app::Sources {
            project: project.into(),
            workflows: files.clone(),
            packages: app::Map::new(),
        })
    }

    pub(crate) fn read_sources(sources: &app::Sources) -> Result<Self, app::ProjectError> {
        let providers = providers();
        let mut catalog = Self::compile(
            sources,
            providers
                .iter()
                .map(|(key, p)| (key.clone(), p.retry_causes().to_vec()))
                .collect(),
            |key, settings| check_agent(&providers, key, settings),
            development::register,
            development::configure,
            Self::check_assignments,
            development::routes,
        )?;
        catalog.check_sources()?;
        Ok(catalog)
    }

    pub(crate) fn check_assignments(&self, plan: &app::Plan) -> Result<(), String> {
        let providers = providers();
        self.check_calls(plan, |key, settings| {
            check_assignment(&providers, key, settings)
        })
    }
}

struct Client {
    invocation: Invocation,
    // Notices and warnings are for a person even when the reply is JSON.
    locale: Locale,
    transferred: std::cell::Cell<Option<Destination>>,
    handoff: std::cell::Cell<Option<String>>,
    foreground: std::cell::Cell<Option<process::foreground::Detach>>,
    notifications: std::cell::RefCell<Vec<(std::process::Child, usize)>>,
}

impl Client {
    fn new(
        invocation: Invocation,
        locale: Locale,
        transferred: Option<(Destination, Option<String>)>,
    ) -> Self {
        let (transferred, handoff) = match transferred {
            Some((target, handoff)) => {
                let owned = matches!(
                    &target,
                    Destination::New { build, .. }
                        if invocation.binary().is_some_and(|b| &b.build == build)
                );
                (Some(target), handoff.filter(|_| owned))
            }
            None => (None, None),
        };
        Self {
            invocation,
            locale,
            transferred: std::cell::Cell::new(transferred),
            handoff: std::cell::Cell::new(handoff),
            foreground: Default::default(),
            notifications: Default::default(),
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Some(handoff) = self.handoff.get_mut().take() {
            installation::release_handoff(&handoff);
        }
    }
}

fn execute(
    locale: &Locale,
    args: Args,
    run_id: &mut Option<String>,
    host: &Client,
) -> Result<(u8, Value), Failure> {
    match args.command {
        Command::Clean { run, dry_run } => {
            run_id.clone_from(&run);
            clean_run(locale, host, run.as_deref(), dry_run, args.json)
        }
        Command::History => {
            let workspace = workspace()?;
            let mut db = storage::Database::open(Use::Read).map_err(Error::Storage)?;
            let entries = db.catalog().map_err(Error::Storage)?;
            let data = app::history::list(&workspace, &entries, |entry| {
                let id = &entry.address.id;
                let status = host.owner_status(&mut db, entry);
                let size = db.size(id);
                db.release();
                app::history::Reading { status, size }
            });

            Ok((
                0,
                if args.json {
                    serde_json::json!(data)
                } else {
                    Value::String(cli::history(locale, &data))
                },
            ))
        }
        Command::Sync { dry_run } => {
            control::authorize(executor())?;
            let own = match &host.invocation {
                Invocation::Managed(binary) => {
                    binary.executable().map_err(Error::build)?.to_owned()
                }
                Invocation::Local(_) => std::env::current_exe().map_err(Error::io)?,
                Invocation::Damaged(reason) => return Err(Error::Build(reason.clone()).into()),
            };
            let data = app::packages::sync(
                std::path::Path::new("."),
                project::raw_sources,
                |name, url, target, dest| {
                    git::packages::fetch(name, url, target, dest, &|cmd, out, deadline| {
                        process::capture::run_guarded(&own, cmd, out, deadline)
                    })
                },
                |sources| validate_catalog(sources).map(|_| ()),
                dry_run,
            )?;
            Ok((
                0,
                if args.json {
                    serde_json::json!(data)
                } else {
                    Value::String(cli::sync(locale, &data))
                },
            ))
        }
        Command::Demo { name } => {
            control::authorize(executor())?;
            cli::examples::demo(locale, host, name.as_deref(), args.json, run_id)
        }
        Command::Help { .. } | Command::Get { .. } => unreachable!(),
        Command::Simulate {
            scenario: Some(name),
            seed,
            ..
        } => {
            let seed = seed.unwrap_or(0);
            let result = simulation::scenarios::named(&name, seed).ok_or_else(|| {
                Failure::request(format!(
                    "unknown scenario {name}. See autopilot get simulate"
                ))
            })?;
            *run_id = Some(format!("{name}-{seed}"));
            let result = result.map_err(|e| Failure::execution("scenario_mismatch", e))?;
            Ok((
                0,
                if args.json {
                    result
                } else {
                    Value::String(tr!(
                        locale,
                        "✓ Scenario {name} passed  ·  seed {seed}",
                        name,
                        seed
                    ))
                },
            ))
        }
        command => {
            let cancel_clean = matches!(
                command,
                Command::Saved(cli::Control::Cancel { clean: true, .. })
            );
            let mut terminal = cli::commands::Foreground {
                cleanup: false,
                detach: &|id| {
                    let pipe = host
                        .foreground
                        .take()
                        .ok_or_else(|| msg!("no link to the terminal"))?;
                    process::foreground::detach(pipe, id)
                },
                resume_after: if matches!(command, Command::Saved(cli::Control::Resume { .. })) {
                    process::foreground::resume_after().map_err(Error::io)?
                } else {
                    None
                },
                takeover: &|args, after| {
                    use process::foreground::Launch;
                    match process::foreground::start(args, after)? {
                        Launch::Exited(code) => Ok(Some(code)),
                        Launch::Detached(id) => {
                            cli::commands::detached(locale, &id);
                            Ok(None)
                        }
                        Launch::Driver(_) => unreachable!(),
                    }
                },
            };
            let (code, mut data) = cli::commands::execute(
                locale,
                Args { command, ..args },
                run_id,
                host,
                simulation::preview,
                &mut terminal,
            )?;
            if !cancel_clean && !terminal.cleanup {
                return Ok((code, data));
            }

            // Both the driver lease and the screen's reader have gone away.
            let id = run_id.clone().expect("selected cancellation");
            let (clean_code, cleanup) = clean_run(locale, host, Some(&id), false, args.json)
                .map_err(|e| e.after_cancel(&id))?;
            if args.json {
                data["cleanup"] = cleanup;
            } else {
                data = Value::String(format!(
                    "{}\n{}",
                    tr!(locale, "Run {id} cancelled. External effects remain.", id),
                    cleanup.as_str().unwrap()
                ));
            }
            Ok((if clean_code == 0 { code } else { clean_code }, data))
        }
    }
}

fn clean_run(
    locale: &Locale,
    host: &Client,
    run: Option<&str>,
    dry_run: bool,
    machine: bool,
) -> Result<(u8, Value), Failure> {
    use app::cleanup::{Request, clean};
    if !dry_run {
        control::authorize(executor())?;
    }
    let usage = if dry_run { Use::Read } else { Use::Control };
    let mut db = storage::Database::open(usage).map_err(Error::Storage)?;
    let request = Request {
        workspace: &workspace()?,
        run,
        dry_run,
    };
    clean(
        &mut db,
        request,
        |db, entry| {
            let result = host.owner_status(db, entry);
            db.release();
            result
        },
        app::cleanup::Git {
            check: git::cleanup::check,
            dispose: git::cleanup::dispose,
            release: git::cleanup::release,
        },
        |preview| collect(&host.locale, preview),
        |plan, trees| cli::confirm(locale, plan, trees, machine),
    )
    .map(|(code, data)| {
        (
            code,
            if machine {
                serde_json::json!(data)
            } else if code == 4 {
                Value::String(tr!(locale, "Cleaning was cancelled."))
            } else {
                Value::String(cli::cleanup::render(locale, &data, dry_run))
            },
        )
    })
    .map_err(|e| match e {
        app::cleanup::Error::Request(message) => Failure::request(message),
        app::cleanup::Error::Storage(message) => Error::Storage(message).into(),
    })
}

fn update(locale: &Locale, channel: Option<String>, machine: bool) -> Result<(u8, Value), Failure> {
    control::authorize(executor())?;
    storage::check_environment().map_err(Error::Storage)?;
    let current = installation::managed().map_err(Failure::request)?;
    let data = installation::update(current, channel.as_deref())
        .map_err(|e| Failure::execution("update", e))?;
    collect(locale, None);
    if machine {
        return Ok((0, serde_json::json!(data)));
    }
    let version = data.version;
    let text = if data.changed {
        format!("Autopilot {} → {version}", data.previous_version)
    } else {
        tr!(
            locale,
            "Autopilot {version} is already installed. There are no updates.",
            version
        )
    };
    Ok((0, Value::String(text)))
}

fn collect(locale: &Locale, preview: Option<&[&str]>) -> Vec<app::Build> {
    let warn = |message: &Message| app::diagnostic(locale.text(message));
    installation::collect(preview.is_some(), warn, || {
        let entries = storage::Database::open(Use::Read)?.index()?;
        Ok(entries
            .into_iter()
            .filter(|e| !preview.is_some_and(|ids| ids.contains(&e.address.id.as_str())))
            .map(|e| e.address.build)
            .collect())
    })
    .unwrap_or_else(|e| {
        warn(&msg!(
            "Builds were not cleaned: {error}. Repeat ap update",
            error = Message::from(e)
        ));
        Vec::new()
    })
}

fn executor() -> bool {
    std::env::var_os("AUTOPILOT_ROLE").is_some()
}

fn json_requested(argv: &[std::ffi::OsString]) -> bool {
    argv[1..]
        .iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| arg == "--json")
}

fn main() -> ExitCode {
    let mut argv: Vec<_> = std::env::args_os().collect();
    let scenarios = simulation::scenarios::names();
    let mut transferred = None;

    let language = std::env::var_os("AUTOPILOT_LANG").map(|s| s.to_string_lossy().into_owned());
    let locale = match Locale::select(language.as_deref()) {
        Ok(locale) => locale,
        Err(e) => {
            app::diagnostic(e.english());
            return ExitCode::from(2);
        }
    };

    // JSON is a contract and does not depend on the language.
    let english = Locale::ENGLISH;
    let spoken = |json_mode| if json_mode { &english } else { &locale };

    let parse = |argv: &mut Vec<_>| {
        let locale = spoken(json_requested(argv));
        cli::help::parse(locale, argv, &scenarios)
    };
    let parsed = match parse(&mut argv) {
        Ok(Args {
            command:
                Command::InternalExec {
                    server_socket,
                    call,
                    argv,
                },
            ..
        }) => {
            if std::env::var("AUTOPILOT_ROLE").as_deref() != Ok("executor") {
                app::diagnostic("launch: forbidden outside executor");
                return ExitCode::FAILURE;
            }
            return process::launch(&providers(), server_socket, &call, argv);
        }
        Ok(Args {
            command:
                Command::InternalGuard {
                    server_socket,
                    group,
                    server,
                },
            ..
        }) => {
            if std::env::var("AUTOPILOT_ROLE").as_deref() != Ok("executor") {
                app::diagnostic("guard: forbidden outside executor");
                return ExitCode::FAILURE;
            }
            return process::server::guard(group, server_socket, server);
        }
        Ok(Args {
            command: Command::InternalInstall { tag },
            ..
        }) => {
            return match control::authorize(executor())
                .map_err(|_| std::io::Error::from(msg!("Invalid installation request")))
                .and_then(|()| Ok(storage::check_environment()?))
                .and_then(|()| installation::bootstrap(&tag))
            {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    app::diagnostic(locale.text(&e.into()));
                    ExitCode::FAILURE
                }
            };
        }
        Ok(Args {
            command:
                Command::InternalTransfer {
                    handoff,
                    destination,
                    args,
                },
            ..
        }) => {
            let target = match process::transfer::decode(&destination) {
                Ok(target) => target,
                Err(e) => {
                    app::diagnostic(e);
                    return ExitCode::FAILURE;
                }
            };
            if matches!(target, Destination::Notify { .. }) && args.is_empty() {
                return match notify_answer(locale.clone(), target) {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(e) => {
                        app::diagnostic(locale.text(&e));
                        ExitCode::FAILURE
                    }
                };
            }
            let program = argv.into_iter().next().unwrap();
            argv = std::iter::once(program).chain(args).collect();
            transferred = Some((target, handoff));
            parse(&mut argv)
        }
        other => other,
    };

    let json_mode = json_requested(&argv);
    let spoken = spoken(json_mode);
    let command = argv[1..]
        .iter()
        .find(|s| !s.to_string_lossy().starts_with('-'))
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "autopilot".into());
    let mut run_id = None;

    let result = match parsed {
        Ok(Args {
            command:
                Command::InternalExec { .. }
                | Command::InternalGuard { .. }
                | Command::InternalInstall { .. }
                | Command::InternalTransfer { .. },
            ..
        }) => Err(Failure::request(msg!("Invalid internal call"))),
        Ok(Args {
            command: Command::Update { channel },
            ..
        }) => update(spoken, channel, json_mode),
        Ok(Args {
            command: Command::Help { command },
            ..
        }) => cli::help::local(spoken, command.as_deref(), &scenarios)
            .map(|text| (0, Value::String(text)))
            .map_err(Failure::request),
        Ok(Args {
            command:
                Command::Get {
                    topic: Some(topic),
                    name,
                },
            json,
        }) if topic == "agents" => project::agents()
            .and_then(app::Project::checked_agents)
            .map_err(Failure::from)
            .and_then(|project| {
                cli::help::agents(spoken, &project, name.as_deref(), json)
                    .map(|data| (0, data))
                    .map_err(Failure::request)
            }),
        Ok(Args {
            command: Command::Get { topic, name },
            json,
        }) => {
            let loaded = if matches!(topic.as_deref(), Some("workflows" | "operations")) {
                catalog().map(Some)
            } else {
                Ok(None)
            };
            loaded.map_err(Failure::from).and_then(|catalog| {
                cli::help::get(
                    spoken,
                    topic.as_deref(),
                    name.as_deref(),
                    catalog.as_ref(),
                    &scenarios,
                    simulation::answers_schema,
                    json,
                )
                .map(|data| (0, data))
                .map_err(Failure::request)
            })
        }
        Ok(args) => installation::running()
            .map_err(|e| Failure::from(Error::build(e)))
            .and_then(|invocation| {
                let client = Client::new(invocation, locale.clone(), transferred);
                if !executor() && cli::commands::interactive_driver(&args) {
                    use process::foreground::Launch;
                    match process::foreground::launch().map_err(Error::io)? {
                        Launch::Driver(detach) => client.foreground.set(Some(detach)),
                        Launch::Exited(code) => return Ok((code, Value::String(String::new()))),
                        Launch::Detached(id) => {
                            cli::commands::detached(spoken, &id);
                            return Ok((0, Value::Null));
                        }
                    }
                }
                execute(spoken, args, &mut run_id, &client)
            }),
        // Clap already terminates the version line.
        Err(e) if !json_mode && e.kind() == clap::error::ErrorKind::DisplayVersion => {
            Ok((0, Value::String(e.to_string().trim_end().into())))
        }
        Err(e) if e.exit_code() == 0 => Ok((0, Value::String(e.to_string().trim_end().into()))),
        Err(e) => Err(Failure::syntax(&command, &argv, e)),
    };

    cli::print_result(spoken, &command, json_mode, run_id, result).into()
}

fn notify_answer(locale: Locale, target: Destination) -> Result<(), Message> {
    control::authorize(executor())?;
    let Destination::Notify { entry, slots } = target else {
        return Err("expected saved answer".into());
    };
    let host = Client::new(installation::running()?, locale, None);
    if host.build() != Some(&entry.address.build) || workspace()? != entry.address.workspace {
        return Err("wrong notification owner".into());
    }
    let mut db = storage::Database::open(Use::Control)?;
    let _access = db.bind(&entry)?;
    let id = &entry.address.id;
    let mut session = db.load(id)?;
    session.deliver_answer(&mut host.journal(&mut db), id, entry.version, slots)
}

fn owner_error(id: &str, build: &app::Build, e: std::io::Error) -> std::io::Error {
    msg!(
        "Run {id} needs Autopilot {version} SHA-256 {sha}. Restore the exact binary from a verified release archive or from the original of the local build as described in get update. {error}",
        id,
        version = &build.version,
        sha = &build.sha256,
        error = Message::from(e)
    )
    .into()
}

impl Client {
    fn owner_status(
        &self,
        db: &mut storage::Database,
        entry: &app::runs::Entry,
    ) -> Result<app::history::Facts, Message> {
        let a = &entry.address;
        let access = db.bind(entry)?;
        if self.invocation.binary().is_some_and(|b| b.build == a.build) {
            let session = db
                .load(&a.id)
                .map_err(|_| msg!("The owner could not restore the history"))?;
            if session.closed() {
                self.retained(&a.id, &session)?;
            }
            return app::history::Facts::from_summary(session.summary(
                &a.id,
                db.live(&a.id)?,
                app::now()?,
            ));
        }

        let binary = installation::open(&a.build).map_err(|e| owner_error(&a.id, &a.build, e))?;
        let _ = access;
        process::transfer::status(binary.executable()?, entry)
    }
}

impl Host for Client {
    fn agents(&self) -> Result<app::Project, Error> {
        project::agents()
    }

    type Database = storage::Database;
    type Transfer = ();

    fn build(&self) -> Option<&app::Build> {
        self.invocation.binary().map(|b| &b.build)
    }

    fn receive(&self) -> Result<Option<(Destination, Self::Transfer)>, Error> {
        Ok(self.transferred.take().map(|target| (target, ())))
    }

    fn accept(&self, (): (), _: Option<&std::fs::File>) -> Result<(), Error> {
        if let Some(handoff) = self.handoff.take() {
            installation::release_handoff(&handoff);
        }
        Ok(())
    }

    fn pin(&self, request: Selection, previous: Option<String>) -> Error {
        let file = match &self.invocation {
            Invocation::Local(file) => file,
            Invocation::Damaged(reason) => return Error::Build(reason.clone()),
            Invocation::Managed(_) => unreachable!(),
        };
        let (copy, handoff) = match installation::pin(file) {
            Ok(pinned) => pinned,
            Err(e) => return Error::build(e),
        };
        let target = Destination::New {
            previous,
            build: copy.build,
            request,
        };
        let error = process::transfer::send(
            &copy.path,
            target,
            Some(&handoff),
            std::env::args_os().skip(1).collect(),
        );
        installation::release_handoff(&handoff);
        Error::build(error)
    }

    fn forward(&self, entry: &Entry, _: &std::fs::File) -> Error {
        let a = &entry.address;
        let error = match installation::open(&a.build) {
            Ok(binary) => process::transfer::send(
                &binary.path,
                Destination::Saved(entry.clone()),
                None,
                cli::addressed(std::env::args_os().skip(1).collect(), &a.id),
            ),
            Err(e) => e,
        };
        Error::build(owner_error(&a.id, &a.build, error))
    }

    fn program(&self, executor: &str) -> Option<&'static str> {
        Some(providers().get(executor)?.program())
    }

    fn journal<'a>(&self, db: &'a mut Self::Database) -> app::Journal<'a> {
        app::Journal::new(db, channels(), self.locale.clone())
    }

    fn collect_answers(&self) {
        self.notifications
            .borrow_mut()
            .retain_mut(|(child, _)| match child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        app::diagnostic(format_args!("notification worker: {status}"));
                    }
                    false
                }
                Ok(None) => true,
                Err(e) => {
                    app::diagnostic(format_args!("notification: {e}"));
                    false
                }
            });
    }

    fn deliver_answer(
        &self,
        db: &Self::Database,
        id: &str,
        seq: usize,
        count: usize,
    ) -> Result<(), Message> {
        self.collect_answers();
        // Every configured asynchronous channel receives the same group.
        // Reserve its slots until this worker has finished the whole group.
        let used: usize = self.notifications.borrow().iter().map(|(_, n)| n).sum();
        let slots = app::Journal::reserve(used, count)?;
        let (entry, _access) = db.committed(id, seq)?;
        let binary = self.invocation.binary().ok_or("missing owner")?;
        let path = binary.executable().map_err(|e| e.to_string())?;
        let child = process::transfer::notify(path, entry, slots).map_err(|e| e.to_string())?;
        self.notifications.borrow_mut().push((child, slots));
        Ok(())
    }

    fn output(&self) -> app::activity::Open {
        read_output
    }

    fn catalog(&self) -> Result<app::Catalog, Error> {
        catalog()
    }

    fn ensure_base(
        &self,
        id: &str,
        root: &str,
        target: &app::Target,
        restore: bool,
    ) -> Result<(), Error> {
        git::ensure_base(id, root, target, restore)
    }

    fn queue_workspace(&self) -> Result<app::QueueWorkspace, Error> {
        project::queue_workspace()
    }

    fn sources(&self) -> Result<app::Sources, Error> {
        project::sources()
    }

    fn scope(&self, root: &str) -> Result<app::Target, Error> {
        git::scope(root)
    }

    fn database(&self, usage: Use) -> Result<Self::Database, Message> {
        storage::Database::open(usage)
    }

    fn retained(&self, id: &str, session: &app::Session) -> Result<(), Message> {
        let root = storage::directory()?.join(id);
        session.retained(|job, generation, attempt, commit| {
            git::cleanup::retained(&root, job, generation, attempt, commit)
        })
    }

    fn reopen(&self, db: &Self::Database, entry: &Entry) -> Result<(), Message> {
        app::cleanup::reopen(db, entry, git::cleanup::check)
    }

    fn workspace(&self) -> Result<String, Error> {
        workspace()
    }

    fn executor(&self) -> bool {
        executor()
    }

    fn warn(&self, message: &Message) {
        app::diagnostic(self.locale.text(message));
    }

    fn runtime<'a>(&'a self, id: &'a str) -> Result<impl app::Runtime + app::Recovery + 'a, Error> {
        let root = storage::directory().map_err(Error::Storage)?.join(id);
        let binary = self
            .invocation
            .binary()
            .ok_or_else(|| Error::Build("missing pinned CLI".into()))?;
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
        .map_err(|e| Error::Runtime(e.into()))?;
        Ok(app::work::Environment::new(
            processes,
            id.into(),
            root.clone(),
            git::Git {
                run: id.into(),
                root,
            },
        ))
    }

    fn read_source(&self, basis: &Basis) -> Result<Reading, Error> {
        let adapter = Adapter::get(&basis.source.adapter).map_err(|e| Error::project(e.into()))?;
        match (&adapter.reader, &basis.source.location) {
            (Reader::Directory { read, .. }, app::Location::Directory(dir)) => {
                read(dir, basis).map(Reading::Ready)
            }
            (Reader::Program(read), app::Location::Argv(argv)) => {
                read(&basis.name, argv, &|program, args| {
                    // The guardian of the program is this very build.
                    let own = match &self.invocation {
                        Invocation::Managed(binary) => binary.executable()?.to_owned(),
                        Invocation::Local(_) => std::env::current_exe()?,
                        Invocation::Damaged(reason) => {
                            return Err(std::io::Error::from(reason.clone()));
                        }
                    };
                    let capture = process::capture::Capture::start(&own, program, args)?;
                    Ok(Box::new(capture))
                })
            }
            (_, location) => Err(Error::project(
                format!("unexpected {}", location.field()).into(),
            )),
        }
    }
}

impl Adapter {
    pub const ALL: &[Self] = &[
        Self {
            name: "files",
            fields: &[("text", "string"), ("file", "artifact"), ("path", "string")],
            reader: Reader::Directory {
                protected: None,
                read: |dir, basis| {
                    let store = storage::directory().map_err(Error::Storage)?;
                    project::files::read(dir, &basis.source, &store)
                },
            },
        },
        Self {
            name: "specs",
            fields: &[("text", "string"), ("file", "artifact"), ("path", "string")],
            reader: Reader::Directory {
                protected: Some(app::specs::folders),
                read: |dir, basis| {
                    let [_, archive, _] = app::specs::folders(dir);
                    let dirs = [dir, archive.as_str()];
                    let root = std::path::Path::new(".");
                    let mut dirty = app::Names::new();
                    let docs = if let Some(target) = &basis.target {
                        let docs = git::documents(root, &target.base, &dirs).map_err(Error::Git)?;
                        if basis.queue.is_none() {
                            dirty = git::uncommitted(root, &docs, &dirs).map_err(Error::Git)?;
                        }
                        docs.content
                    } else {
                        let store = storage::directory().map_err(Error::Storage)?;
                        app::materials::documents(root, &dirs, Some(&store), |_| true)
                            .map_err(|e| Error::Request(e.into()))?
                    };
                    let base = basis.target.as_ref().map(|t| t.base.as_str());
                    Ok(app::specs::read(dir, &docs, &dirty, base))
                },
            },
        },
        Self {
            name: "external",
            fields: &[("key", "string"), ("text", "string")],
            reader: Reader::Program(project::external::read),
        },
    ];
}

fn read_output(
    run: &str,
    attempt: &app::steps::Attempt,
    range: app::activity::Range,
) -> Result<app::activity::Read, Message> {
    process::output::reader(
        &storage::directory()?.join(run),
        &attempt.action.attempt_id,
        attempt.source,
        &providers(),
        range,
    )
}

fn providers() -> app::Map<process::Provider> {
    app::Map::from([
        (
            "opencode2".into(),
            &process::provider::opencode2::OpenCode as process::Provider,
        ),
        (
            "agy".into(),
            &process::provider::agy::Agy as process::Provider,
        ),
        (
            "codex".into(),
            &process::provider::codex::Codex as process::Provider,
        ),
        (
            "claude".into(),
            &process::provider::claude::Claude as process::Provider,
        ),
    ])
}

fn channels() -> app::Map<app::Channel> {
    let mut channels = app::Map::<app::Channel>::new();
    channels.insert("terminal".into(), app::Channel::Immediate(notify::terminal));
    channels.insert(
        "desktop".into(),
        app::Channel::Async(|message| {
            notify::desktop(message).map(|poll| Box::new(poll) as app::Pending)
        }),
    );
    channels
}

impl app::Project {
    pub(crate) fn checked_agents(self) -> Result<Self, Error> {
        let providers = providers();
        self.check_agents("autopilot.toml", &|key, settings| {
            check_agent(&providers, key, settings)
        })
        .map_err(|e| Error::project(e.into()))?;
        Ok(self)
    }
}

impl app::AgentAssignment {
    pub(crate) fn check(&self) -> Result<(), String> {
        check_assignment(&providers(), &self.executor, &self.settings)
    }
}

fn check_assignment(
    providers: &app::Map<process::Provider>,
    key: &str,
    settings: &app::AgentSettings,
) -> Result<(), String> {
    check_agent(providers, key, settings)?;
    providers[key].assignment(settings)
}

fn check_agent(
    providers: &app::Map<process::Provider>,
    key: &str,
    settings: &app::AgentSettings,
) -> Result<(), String> {
    providers
        .get(key)
        .ok_or_else(|| format!("unknown executor {key}, choose {:?}", providers.keys()))?
        .declaration(settings)
}

fn validate_catalog(sources: &app::Sources) -> Result<app::Catalog, Error> {
    let catalog = app::Catalog::read_sources(sources).map_err(Error::Project)?;
    project::check_paths(&catalog.protected)?;
    catalog
        .check_channels(&channels())
        .map_err(Error::project)?;
    Ok(catalog)
}

fn catalog() -> Result<app::Catalog, Error> {
    validate_catalog(&project::sources()?)
}

impl app::demo::Host for Client {
    fn build_id(&self) -> Result<app::Build, Error> {
        self.invocation.identity().map_err(Error::build)
    }

    fn catalog_entries(&self) -> Result<Vec<Entry>, Error> {
        storage::Database::open(Use::Read)
            .and_then(|db| db.catalog())
            .map_err(Error::Storage)
    }

    fn create(&self, root: &std::path::Path, files: &[(&str, &str)]) -> std::io::Result<()> {
        project::create(root, files)
    }

    fn check_git(&self) -> Result<(), Error> {
        git::check_supported()
    }

    fn init_git(&self, root: &std::path::Path, repo: &app::demo::Repository) -> Result<(), Error> {
        git::init_repository(
            root,
            repo.branch,
            (repo.author_name, repo.author_email),
            repo.message,
        )
    }

    fn verify_git(
        &self,
        root: &std::path::Path,
        repo: &app::demo::Repository,
        files: &[(&str, &str)],
    ) -> Result<(), Error> {
        git::verify_repository(
            root,
            repo.branch,
            (repo.author_name, repo.author_email),
            files,
        )
    }

    fn invoke(
        &self,
        root: &std::path::Path,
        owner: Option<&Entry>,
        args: &[&str],
        env: &[(std::ffi::OsString, std::ffi::OsString)],
        io: app::demo::Io<'_>,
    ) -> Result<(u8, String), Error> {
        use app::demo::Io;

        let binary;
        let current;
        let path = if let Some(entry) = owner {
            let a = &entry.address;
            binary = installation::open(&a.build)
                .map_err(|e| Error::build(owner_error(&a.id, &a.build, e)))?;
            &binary.path
        } else {
            current = std::env::current_exe().map_err(Error::io)?;
            &current
        };
        let mut command =
            process::transfer::client(path, root, args, owner.filter(|_| io.transfer()), env)
                .map_err(Error::io)?;
        match io {
            Io::Terminal | Io::Start(_) => {
                let observe = if let Io::Start(check) = io {
                    check
                } else {
                    None
                };
                process::foreground::attached(command, observe)
                    .map(|code| (code, String::new()))
                    .map_err(Error::io)
            }
            Io::Capture | Io::SavedReport => {
                let out = command.output().map_err(Error::io)?;
                let code = out.status.code().ok_or(Error::Interrupted)? as u8;
                let bytes = if !out.status.success() && out.stdout.is_empty() {
                    out.stderr
                } else {
                    out.stdout
                };
                Ok((
                    code,
                    String::from_utf8(bytes).map_err(|e| Error::Runtime(e.to_string().into()))?,
                ))
            }
        }
    }
}
