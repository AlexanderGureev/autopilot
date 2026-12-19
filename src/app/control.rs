use std::time::{SystemTime, UNIX_EPOCH};

use super::{Mode, QueueWorkspace, Record, Status, delivery::GitResult, view::Summary};
use crate::core::{Job, Replacement, Request as Question};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

use super::runs::{self, Destination, Entry, Route, Selection, Use};
use super::{
    Answer, Build, Catalog, Edit, Error, Event, Journal, Map, Plan, Queue, Recovery, Runtime,
    Session, Storage, Target, activity::Open, queue::Add, sources::Inventory, view::AnswerResult,
};

pub(crate) trait Registry: Storage {
    type Access;
    type Driver;

    fn index(&self) -> Result<Vec<Entry>, String>;

    fn catalog(&self) -> Result<Vec<Entry>, String>;

    fn bind(&mut self, entry: &Entry) -> Result<&Self::Access, String>;

    fn recover_creation(&self, entry: &Entry) -> Result<(), String>;

    fn create(
        &mut self,
        id: &str,
        plan: &Plan,
        build: Build,
        previous: Option<String>,
    ) -> Result<(), String>;

    fn driver(&self, id: &str) -> Result<Option<Self::Driver>, String>;

    fn refresh(&self, id: &str, session: &mut Session) -> Result<bool, String>;
}

pub(crate) trait Host {
    type Database: Registry;
    type Transfer;

    fn database(&self, usage: Use) -> Result<Self::Database, String>;

    fn reopen(&self, db: &Self::Database, entry: &Entry) -> Result<(), String>;

    fn retained(&self, id: &str, session: &Session) -> Result<(), String>;

    fn workspace(&self) -> Result<String, Error>;

    fn executor(&self) -> bool;

    fn build(&self) -> Option<&Build>;

    fn receive(&self) -> Result<Option<(Destination, Self::Transfer)>, Error>;

    fn accept(
        &self,
        token: Self::Transfer,
        access: Option<&<Self::Database as Registry>::Access>,
    ) -> Result<(), Error>;

    fn pin(&self, request: Selection, previous: Option<String>) -> Error;

    fn forward(&self, entry: &Entry, access: &<Self::Database as Registry>::Access) -> Error;

    fn runtime<'a>(&'a self, id: &'a str) -> Result<impl Runtime + Recovery + 'a, Error>;

    fn program(&self, executor: &str) -> Option<&'static str>;

    fn journal<'a>(&self, db: &'a mut Self::Database) -> Journal<'a>;
    fn deliver_answer(
        &self,
        db: &Self::Database,
        id: &str,
        seq: usize,
        count: usize,
    ) -> Result<(), String>;
    fn collect_answers(&self) {}

    fn output(&self) -> Open;

    fn catalog(&self) -> Result<Catalog, Error>;

    fn queue_workspace(&self) -> Result<super::QueueWorkspace, Error>;

    fn sources(&self) -> Result<super::Sources, Error>;

    fn ensure_base(&self, id: &str, root: &str, target: &Target) -> Result<(), Error>;

    fn scope(&self, root: &str) -> Result<Target, Error>;

    fn inventory(
        &self,
        source: &super::Source,
        target: Option<&Target>,
        first: bool,
    ) -> Result<Inventory, Error>;
}

pub(crate) fn authorize(executor: bool) -> Result<(), Error> {
    if executor {
        return Err(Error::Request(
            "Исполнитель AUTOPILOT_ROLE не может управлять Autopilot".into(),
        ));
    }
    Ok(())
}

pub(crate) fn workspace() -> Result<String, Error> {
    std::env::current_dir()
        .map_err(Error::io)?
        .into_os_string()
        .into_string()
        .map_err(|_| Error::Request("expected UTF-8 workspace".into()))
}

fn new_id() -> Result<String, Error> {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| Error::Runtime(e.to_string()))?;
    Ok(format!("{}-{}", time.as_nanos(), std::process::id()))
}

pub(crate) enum Change {
    // Read from the terminal or file only after routing to the selected owner.
    Answer {
        request: String,
        read: Box<dyn FnOnce() -> Result<Answer, Error>>,
    },
    Pause,
    Resume,
    Stop,
    Abandon,
    Add {
        add: Add,
        preview: bool,
    },
    Move {
        key: String,
        before: Option<String>,
    },
    Remove {
        key: String,
        abandon: bool,
    },
}

pub(crate) enum Request {
    Plan {
        workflow: Option<String>,
        input: Vec<String>,
    },
    Run {
        workflow: Option<String>,
        input: Vec<String>,
    },
    Queue,
    Available(Option<String>),
    Change {
        run: Option<String>,
        change: Change,
    },
}

enum Task {
    Plan,
    Run,
    Queue,
    Available(Option<String>),
    Change(Change),
}

pub(crate) enum Reply {
    Plan(Box<Plan>),
    Answer(String, AnswerResult),
    Edited(Box<Revision>),
    Report(u8, Box<Report>),
    Snapshot(Box<Summary>),
    Available(Value),
}

pub(crate) struct Revision {
    pub before: Queue,
    pub after: Queue,
    pub started: bool,
    pub preview: bool,
    pub data: RevisionData,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Listing {
    pub jobs: Vec<Job>,
    pub order: Vec<String>,
    pub revision: usize,
    pub target: Option<Target>,
    pub queue_workspace: QueueWorkspace,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Delta {
    pub replacement: Option<Replacement>,
    pub excluded: Map<String>,
    pub before: Listing,
    #[serde(flatten)]
    pub after: Listing,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RevisionData {
    pub change: Delta,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<Plan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirmation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue: Option<Listing>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request: Option<Question>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RunDetails {
    pub nodes: Map<Status>,
    pub mode: Mode,
    pub result: Status,
    pub attempts: Map<usize>,
    pub repairs: Map<usize>,
    pub retries: Map<usize>,
    pub unknown: Map<String>,
    pub requests: Map<Question>,
    pub waits: Map<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Report {
    pub plan: Plan,
    pub history: Vec<Record>,
    pub state: RunDetails,
    pub status: Summary,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_result: Option<GitResult>,
}

impl Listing {
    fn new(q: &Queue) -> Self {
        Self {
            jobs: q.jobs.clone(),
            order: q.order.clone(),
            revision: q.revision,
            target: q.target.clone(),
            queue_workspace: if q.target.is_some() {
                QueueWorkspace::Git
            } else {
                QueueWorkspace::Local
            },
        }
    }
}

pub(crate) struct Operator<'a, H> {
    pub host: &'a H,
    pub run_id: &'a mut Option<String>,
    pub observed: Option<(&'a str, usize)>,
    pub outbox: Option<&'a super::Outbox>,
}

struct Selected {
    current: Option<(String, Session)>,
    previous: Option<String>,
}

pub(crate) struct Reader<D> {
    pub(super) db: D,
    pub id: String,
    pub session: Session,
}

impl<H: Host> Operator<'_, H> {
    fn journal<'a>(&self, db: &'a mut H::Database) -> Journal<'a> {
        self.host.journal(db).with_driver(self.outbox)
    }

    fn open(&self, usage: Use) -> Result<(H::Database, Option<Destination>), Error> {
        let mut db = self.host.database(usage).map_err(Error::Storage)?;
        if self.observed.is_some() {
            return Ok((db, None));
        }

        // Replace the inherited lease before a Git probe can inherit it.
        let Some((target, token)) = self.host.receive()? else {
            return Ok((db, None));
        };

        let (build, access) = match &target {
            Destination::New { build, .. } => (build, None),
            Destination::Notify { .. } => {
                return Err(Error::Build("unexpected notification transfer".into()));
            }
            Destination::Saved(entry) => (
                &entry.address.build,
                Some(db.bind(entry).map_err(Error::Storage)?),
            ),
        };
        if self.host.build() != Some(build) {
            return Err(Error::Build("wrong owner after transfer".into()));
        }
        self.host.accept(token, access)?;

        Ok((db, Some(target)))
    }

    fn route(
        &mut self,
        db: &mut H::Database,
        incoming: Option<Destination>,
        request: Selection,
        usage: Use,
    ) -> Result<Selected, Error> {
        let transferred = incoming.is_some();
        let by_id = matches!(request, Selection::Id(_));
        let route = match incoming {
            Some(target) => target.confirm(&request, usage).map_err(Error::Conflict),
            None => {
                let entries = if usage == Use::Read {
                    db.catalog()
                } else {
                    db.index()
                };
                runs::select(&entries.map_err(Error::Storage)?, &request, usage)
                    .map_err(Error::Request)
            }
        }?;

        let entry = match route {
            Route::Saved(entry) => entry,
            Route::Vacant { previous } => {
                if self.observed.is_some() {
                    return Err(Error::Conflict("Очередь сменилась".into()));
                }
                if usage == Use::Create && self.host.build().is_none() {
                    return Err(self.host.pin(request, previous));
                }
                return Ok(Selected {
                    current: None,
                    previous,
                });
            }
        };

        let a = &entry.address;
        if self.observed.is_some_and(|(id, _)| id != a.id) {
            return Err(Error::Conflict("Изменился выбранный запуск".into()));
        }
        *self.run_id = Some(a.id.clone());
        if !matches!(usage, Use::Read | Use::Preview) && self.host.workspace()? != a.workspace {
            return Err(Error::Request("Только чтение вне каталога проекта".into()));
        }

        if !transferred {
            if usage != Use::Preview {
                db.recover_creation(&entry).map_err(Error::Storage)?;
            }
            if usage == Use::Read {
                self.host.reopen(db, &entry).map_err(Error::Storage)?;
            }
            let access = db.bind(&entry).map_err(Error::Storage)?;
            if self.host.build() != Some(&a.build) {
                if self.observed.is_some() {
                    return Err(Error::Conflict("Сменилась сборка запуска".into()));
                }
                return Err(self.host.forward(&entry, access));
            }
        }

        let session = db.read(&a.id).map_err(Error::Storage)?;
        entry.validate(usage, &session)?;
        if session.closed() {
            self.host
                .retained(&a.id, &session)
                .map_err(Error::Storage)?;
        }
        if !by_id && let Some(q) = &session.plan.queue {
            let changed = match self.host.sources() {
                Ok(current) => current != q.catalog,
                Err(e) => {
                    eprintln!("{}", String::from(e));
                    true
                }
            };
            if changed {
                eprintln!(
                    "Очередь {} использует сохранённые autopilot.toml и workflows. Для новых определений создайте новую очередь.",
                    a.id
                );
            }
        }

        if !matches!(usage, Use::Read | Use::Preview)
            && let runs::Scope::Git(target) = &a.scope
        {
            self.host.ensure_base(&a.id, &a.workspace, target)?;
        }
        if matches!(usage, Use::Edit | Use::Create)
            && let Some((_, revision)) = self.observed
            && session
                .plan
                .queue
                .as_ref()
                .is_none_or(|q| q.revision != revision)
        {
            return Err(Error::Conflict(
                "Очередь изменилась, проверьте текущие задачи".into(),
            ));
        }

        Ok(Selected {
            current: Some((a.id.clone(), session)),
            previous: None,
        })
    }

    fn create(
        &self,
        db: &mut H::Database,
        id: &str,
        session: &mut Session,
        previous: Option<String>,
    ) -> Result<(), Error> {
        let build = self
            .host
            .build()
            .ok_or_else(|| Error::Build("missing pinned CLI".into()))?
            .clone();
        db.create(id, &session.plan, build.clone(), previous)
            .map_err(Error::Storage)?;
        session.build = Some(build);
        Ok(())
    }

    fn target(&self, root: &str) -> Result<Option<Target>, Error> {
        match self.host.queue_workspace()? {
            super::QueueWorkspace::Local => Ok(None),
            super::QueueWorkspace::Git => self.host.scope(root).map(Some),
        }
    }

    fn saved(
        &mut self,
        usage: Use,
        run: Option<String>,
        workflow: Option<String>,
    ) -> Result<Option<Reader<H::Database>>, Error> {
        self.run_id.clone_from(&run);
        let (mut db, incoming) = self.open(usage)?;
        let request = if let Some(id) = run {
            Selection::Id(id)
        } else {
            let root = self.host.workspace()?;
            if let Some(name) = workflow {
                Selection::Direct(root, name)
            } else {
                let git = self.target(&root)?;
                Selection::Project(root, git)
            }
        };
        let selected = self.route(&mut db, incoming, request, usage)?;
        Ok(selected
            .current
            .map(|(id, session)| Reader { db, id, session }))
    }

    pub fn read(
        &mut self,
        run: Option<String>,
        workflow: Option<String>,
    ) -> Result<Option<Reader<H::Database>>, Error> {
        self.saved(Use::Read, run, workflow)
    }

    fn report(&self, session: &Session, id: &str, live: bool) -> Result<Reply, Error> {
        let status = session
            .snapshot(
                id,
                live,
                super::now().map_err(Error::Runtime)?,
                Some(self.host.output()),
            )
            .located()?;
        Ok(Reply::Report(
            session.exit_code(),
            Box::new(Report {
                git_result: status.git_result.clone(),
                state: session.run_details(),
                status,
                plan: session.plan.clone(),
                history: session.history.clone(),
            }),
        ))
    }

    fn change(
        &mut self,
        run: Option<String>,
        change: Change,
        notify: impl FnOnce(),
    ) -> Result<Reply, Error> {
        let event = match change {
            Change::Pause => Event::Pause,
            Change::Resume => Event::Resume,
            Change::Stop => Event::Stop,
            Change::Abandon if run.is_some() => Event::Cancel,
            Change::Abandon => {
                return Err(Error::Request("stop --abandon требует --run ID".into()));
            }
            Change::Answer { request, read } => {
                let Reader {
                    mut db,
                    id,
                    mut session,
                } = self.control(run)?;
                let answer = read()?;
                let live = db.refresh(&id, &mut session).map_err(Error::Storage)?;
                let now = session.observed_time(live, super::now().map_err(Error::Runtime)?);
                if let Some(seq) = session.submit_answer(
                    self.journal(&mut db),
                    &id,
                    request.clone(),
                    answer,
                    now,
                )? && let Err(e) = self.host.deliver_answer(
                    &db,
                    &id,
                    seq,
                    session.history[seq - 1].notifications.len(),
                ) {
                    session.delivery_failed(&mut self.journal(&mut db), &id, seq, e);
                }
                let live = db.refresh(&id, &mut session).map_err(Error::Storage)?;
                let result = session.answer_result(live, &request);
                return Ok(Reply::Answer(request, result));
            }
            edit => {
                let confirming = matches!(&edit, Change::Add{add,..} if add.confirmation.is_some());
                return self
                    .queue(Task::Change(edit), |_, _| false, notify)
                    .map_err(|e| match e {
                        Error::Request(_) | Error::Project(_) | Error::Io(_) if confirming => {
                            Error::Conflict("Изменились входы, повторите предпросмотр".into())
                        }
                        other => other,
                    });
            }
        };

        let Reader {
            mut db,
            id,
            mut session,
        } = self.control(run)?;
        let lease = db.driver(&id).map_err(Error::Storage)?;
        if let Some(lease) = lease {
            if self.observed.is_some() {
                return Err(Error::Request(
                    "Исполнитель отключился. Используйте ap resume.".into(),
                ));
            }
            db.sync(&id, &mut session).map_err(Error::Storage)?;
            session.execute(
                &mut self.host.runtime(&id)?,
                &mut self.journal(&mut db),
                &id,
                event.clone(),
            )?;
            drop(lease);
            if matches!(event, Event::Resume | Event::Cancel) {
                return self.report(&session, &id, false);
            }
        } else {
            session.apply(
                &mut self.journal(&mut db),
                &id,
                event.clone(),
                super::now().map_err(Error::Runtime)?,
            )?;
            if matches!(event, Event::Stop | Event::Cancel) {
                while db.refresh(&id, &mut session).map_err(Error::Storage)?
                    && !session.state.finished()
                {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                if event == Event::Cancel {
                    let live = db.refresh(&id, &mut session).map_err(Error::Storage)?;
                    return self.report(&session, &id, live);
                }
            }
        }

        let live = db.refresh(&id, &mut session).map_err(Error::Storage)?;
        Ok(Reply::Snapshot(Box::new(
            session
                .snapshot(
                    &id,
                    live,
                    super::now().map_err(Error::Runtime)?,
                    Some(self.host.output()),
                )
                .located()?,
        )))
    }

    fn control(&mut self, run: Option<String>) -> Result<Reader<H::Database>, Error> {
        self.saved(Use::Control, run, None)?
            .ok_or_else(|| Error::Request("no saved run in project".into()))
    }

    fn start(
        &mut self,
        db: &mut H::Database,
        id: &str,
        mut session: Session,
        mut observe: impl FnMut(&str, &Session) -> bool,
    ) -> Result<Reply, Error> {
        session.plan.check_begin()?;
        let Some(_driver) = db.driver(id).map_err(Error::Storage)? else {
            if session.history.is_empty() {
                return Err(Error::Conflict("Право ведения занято".into()));
            }
            db.sync(id, &mut session).map_err(Error::Storage)?;
            return self.report(&session, id, true);
        };

        let mut runtime = self.host.runtime(id)?;
        runs::preflight(&session.plan, |key| self.host.program(key)).map_err(Error::MissingTool)?;
        observe(id, &session);

        let started = session.execute_observed(
            &mut runtime,
            &mut self.journal(db),
            id,
            Event::Begin { run_id: id.into() },
            |s| observe(id, s),
        );
        if !session.history.is_empty() {
            *self.run_id = Some(id.into());
        }
        started?;
        self.report(&session, id, false)
    }

    pub fn execute(
        &mut self,
        request: Request,
        observe: impl FnMut(&str, &Session) -> bool,
        notify: impl FnOnce(),
    ) -> Result<Reply, Error> {
        if matches!(request, Request::Run { .. } | Request::Change { .. }) {
            authorize(self.host.executor())?;
        }

        let (name, input, start) = match request {
            Request::Change { run, change } => return self.change(run, change, notify),
            Request::Queue => return self.queue(Task::Queue, observe, notify),
            Request::Available(source) => {
                return self.queue(Task::Available(source), observe, notify);
            }
            Request::Run { workflow: None, .. } => return self.queue(Task::Run, observe, notify),
            Request::Plan { workflow: None, .. } => return self.queue(Task::Plan, observe, notify),
            Request::Run {
                workflow: Some(name),
                input,
            } => (name, input, true),
            Request::Plan {
                workflow: Some(name),
                input,
            } => (name, input, false),
        };

        let root = self.host.workspace()?;
        if !start {
            return Ok(Reply::Plan(Box::new(
                self.host
                    .catalog()?
                    .plan(root, &name, &input)?
                    .inspect_inputs()?,
            )));
        }

        let (mut db, incoming) = self.open(Use::Create)?;
        let selected = self.route(
            &mut db,
            incoming,
            Selection::Direct(root.clone(), name.clone()),
            Use::Create,
        )?;
        let plan = self
            .host
            .catalog()?
            .plan(root, &name, &input)?
            .inspect_inputs()?;
        if let Some((id, mut session)) = selected.current {
            if plan != session.plan {
                return Err(Error::Request(format!("conflict with active run {id}")));
            }
            let live = db.refresh(&id, &mut session).map_err(Error::Storage)?;
            return self.report(&session, &id, live);
        }

        let id = new_id()?;
        let mut session = Session::new(plan);
        self.create(&mut db, &id, &mut session, selected.previous)?;
        self.start(&mut db, &id, session, observe)
    }

    fn queue(
        &mut self,
        task: Task,
        observe: impl FnMut(&str, &Session) -> bool,
        notify: impl FnOnce(),
    ) -> Result<Reply, Error> {
        if let Task::Change(Change::Add { add, .. }) = &task
            && add.replace
            && add.keys.len() != 1
        {
            return Err(Error::Request(
                "--replace требует ровно один ключ. Используйте ap add КЛЮЧ --replace".into(),
            ));
        }
        let usage = match task {
            Task::Run => Use::Start,
            Task::Change(Change::Add { preview: true, .. }) | Task::Plan | Task::Available(_) => {
                Use::Preview
            }
            Task::Change(Change::Add { .. }) => Use::Create,
            Task::Change(_) => Use::Edit,
            Task::Queue => Use::Read,
        };
        let root = self.host.workspace()?;
        let (mut db, incoming) = self.open(usage)?;
        let target = self.target(&root)?;
        let selected = self.route(
            &mut db,
            incoming,
            Selection::Queue(root.clone(), target.clone()),
            usage,
        )?;
        let (id, mut session, catalog) = if let Some((id, s)) = selected.current {
            let frozen = &s.plan.queue.as_ref().unwrap().catalog;
            let catalog =
                Catalog::read(&frozen.project, &frozen.workflows).map_err(Error::Storage)?;
            (id, s, catalog)
        } else {
            let current = self.host.catalog()?;
            let s = Session::new(Plan::empty(root.clone(), target.clone(), &current));
            (new_id()?, s, current)
        };

        let q = session.plan.queue.as_ref().unwrap();
        let inventory = |name: Option<&str>, workflow: Option<&str>| {
            let (name, source) = catalog.source(name).map_err(Error::Request)?;
            let mut items =
                self.host
                    .inventory(source, q.target.as_ref(), session.history.is_empty())?;
            let workflow = workflow.unwrap_or(&source.workflow);
            catalog.workflow(workflow).map_err(Error::Request)?;
            items.diagnose(q, name, &catalog, workflow);
            Ok::<_, Error>((name, items))
        };
        let change = match task {
            Task::Available(source) => {
                let (name, items) = inventory(source.as_deref(), None)?;
                items
                    .validate(&catalog.config.sources[name], q.target.as_ref())
                    .map_err(Error::Request)?;
                return Ok(Reply::Available(items.summary(name, q)));
            }
            Task::Queue => {
                let live = !session.history.is_empty()
                    && db.refresh(&id, &mut session).map_err(Error::Storage)?;
                return Ok(Reply::Snapshot(Box::new(
                    session
                        .snapshot(
                            &id,
                            live,
                            super::now().map_err(Error::Runtime)?,
                            Some(self.host.output()),
                        )
                        .located()?,
                )));
            }
            Task::Plan => return Ok(Reply::Plan(Box::new(session.plan))),
            Task::Run => {
                if session.state.begun() {
                    let live = db.refresh(&id, &mut session).map_err(Error::Storage)?;
                    return self.report(&session, &id, live);
                }
                return self.start(&mut db, &id, session, observe);
            }
            Task::Change(change) => change,
        };

        let adding = matches!(change, Change::Add { .. });
        let mut excluded = Map::new();
        let mut confirmation = None;
        let mut inventory_version = Value::Null;
        let edit = match change {
            Change::Add { mut add, .. } => {
                confirmation = add.confirmation.take();
                let items = if add.keys.is_empty() && !add.all {
                    Inventory::default()
                } else {
                    let (name, items) = inventory(add.source.as_deref(), add.workflow.as_deref())?;
                    if add.all {
                        inventory_version = items.summary(name, q);
                        excluded = items
                            .items
                            .keys()
                            .filter_map(|k| {
                                items.excluded(q, name, k).map(|reason| (k.clone(), reason))
                            })
                            .collect();
                    }
                    items
                };
                session
                    .select(&catalog, &items, add)
                    .map_err(Error::Request)?
            }
            Change::Move { key, before } => Edit::Move { key, before },
            Change::Remove { key, abandon } => Edit::Remove { key, abandon },
            _ => unreachable!(),
        };
        let plan = session
            .plan
            .propose(&session.state, &catalog, edit)
            .map_err(|reason| match Error::from(reason) {
                Error::Request(reason) if adding => {
                    Error::Request(format!("Изменение отклонено, ничего не записано. {reason}"))
                }
                other => other,
            })?;
        let plan = plan.inspect_inputs()?;
        let after = plan.queue.as_ref().unwrap();
        let started = session.state.begun();
        let preview = usage == Use::Preview;
        let before = q.clone();
        let review = session
            .state
            .replacement(&session.plan, &plan)
            .map_err(Error::Request)?;
        let mut delta = Delta {
            replacement: review.clone(),
            excluded,
            before: Listing::new(q),
            after: Listing::new(after),
        };
        let definitions = if self.observed.is_some() {
            Some(self.host.sources()?)
        } else {
            None
        };
        let token = super::receipt::digest(
            &serde_json::to_vec(&(
                &id,
                &target,
                &plan,
                &definitions,
                &inventory_version,
                &review,
            ))
            .map_err(|e| Error::Runtime(e.to_string()))?,
        );
        if confirmation.is_some_and(|expected| expected != token) {
            return Err(Error::Conflict(
                "Изменились входы или очередь, повторите предпросмотр".into(),
            ));
        }
        if adding && started && !preview && !session.state.paused() {
            notify();
        }

        let (after, data) = if preview {
            let after = after.clone();
            let data = RevisionData {
                change: delta,
                plan: Some(plan),
                confirmation: Some(token),
                queue: None,
                request: None,
            };
            (after, data)
        } else {
            if adding && started && plan != session.plan && review.is_none() {
                runs::preflight(&plan, |key| self.host.program(key)).map_err(Error::MissingTool)?;
            }
            if session.history.is_empty() && plan == session.plan {
                return Ok(Reply::Edited(Box::new(Revision {
                    before,
                    after: after.clone(),
                    started,
                    preview,
                    data: RevisionData {
                        change: delta,
                        plan: None,
                        confirmation: None,
                        queue: Some(Listing::new(after)),
                        request: None,
                    },
                })));
            }
            if session.history.is_empty() {
                self.create(&mut db, &id, &mut session, selected.previous)?;
            }

            // Keep the version used to compile the proposal until the CAS.
            let live = started && db.driver(&id).map_err(Error::Storage)?.is_none();
            let now = session.observed_time(live, super::now().map_err(Error::Runtime)?);
            let creating = session.history.is_empty();
            session.revise(&mut self.journal(&mut db), &id, plan, now, || {
                let conflict = |e: Error| super::WriteError::Conflict(String::from(e));
                if (creating || definitions.is_some())
                    && &self.host.sources().map_err(conflict)?
                        != definitions.as_ref().unwrap_or(&catalog.sources)
                    || self.target(&root).map_err(conflict)? != target
                {
                    return Err(super::WriteError::Conflict(
                        "Изменились адрес очереди, база или определения".into(),
                    ));
                }
                Ok(())
            })?;
            *self.run_id = Some(id.clone());
            if creating && let Some(git) = &target {
                self.host.ensure_base(&id, &root, git)?;
            }
            let request = review.as_ref().and_then(|r| {
                session
                    .state
                    .requests()
                    .values()
                    .find(|q| q.replacement.as_ref() == Some(r))
            });
            if request.is_some() {
                delta.after = Listing::new(&before);
            }
            let data = RevisionData {
                change: delta,
                plan: None,
                confirmation: None,
                queue: Some(Listing::new(session.plan.queue.as_ref().unwrap())),
                request: request.cloned(),
            };
            (session.plan.queue.unwrap(), data)
        };

        Ok(Reply::Edited(Box::new(Revision {
            before,
            after,
            started,
            preview,
            data,
        })))
    }
}

impl Session {
    fn run_details(&self) -> RunDetails {
        let state = &self.state;
        RunDetails {
            nodes: state.nodes().map(|(k, s)| (k.clone(), s.clone())).collect(),
            mode: state.mode(),
            result: state.result().clone(),
            attempts: state.attempts(),
            repairs: state.repairs(),
            retries: state.retries(),
            unknown: state.unknown(),
            requests: state.requests().clone(),
            waits: self.wait_reasons(),
        }
    }
    pub fn report(&self) -> serde_json::Value {
        serde_json::json!({"plan":self.plan,"history":self.history,"state":self.run_details()})
    }
}
