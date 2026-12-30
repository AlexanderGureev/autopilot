use std::time::{SystemTime, UNIX_EPOCH};

use super::{Mode, QueueWorkspace, Record, Status, delivery::GitResult, view::Summary};
use crate::core::{Job, Replacement, Request as Question};
use crate::message::{Message, msg};
use schemars::JsonSchema;
use serde::Serialize;

use super::runs::{self, Destination, Entry, Route, Selection, Use};
use super::{
    Answer, Build, Catalog, Edit, Error, Event, Journal, Map, Monitor, Plan, Queue, Recovery,
    Runtime, Session, Storage, Target,
    activity::Open,
    queue::Add,
    sources::{Basis, Inventory, Reading, Snapshot},
    view::AnswerResult,
};

pub(crate) trait Registry: Storage {
    type Access;
    type Election;
    type Driver;

    fn index(&self) -> Result<Vec<Entry>, Message>;

    fn catalog(&self) -> Result<Vec<Entry>, Message>;

    fn bind(&mut self, entry: &Entry) -> Result<&Self::Access, Message>;

    fn recover_creation(&self, entry: &Entry) -> Result<(), Message>;

    fn create(
        &mut self,
        id: &str,
        plan: &Plan,
        build: Build,
        previous: Option<String>,
    ) -> Result<(), Message>;

    fn election(&self, id: &str) -> Result<Self::Election, Message>;

    fn driver(&self, id: &str) -> Result<Option<Self::Driver>, Message>;

    fn live(&self, id: &str) -> Result<bool, Message>;

    fn refresh(&self, id: &str, session: &mut Session) -> Result<bool, Message>;

    fn packages_dir(&self, _id: &str) -> Result<Option<std::path::PathBuf>, Message> {
        Ok(None)
    }
}

pub(crate) trait Host {
    type Database: Registry;
    type Transfer;

    fn database(&self, usage: Use) -> Result<Self::Database, Message>;

    fn reopen(&self, db: &Self::Database, entry: &Entry) -> Result<(), Message>;

    fn retained(&self, id: &str, session: &Session) -> Result<(), Message>;

    fn workspace(&self) -> Result<String, Error>;

    fn executor(&self) -> bool;
    // Tell the person at the terminal without changing the reply.
    fn warn(&self, message: &Message);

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
    ) -> Result<(), Message>;
    fn collect_answers(&self) {}

    fn output(&self) -> Open;

    fn catalog(&self) -> Result<Catalog, Error>;

    fn agents(&self) -> Result<super::Project, Error>;

    fn check_program(&self, workspace: &str, agent: &super::AgentAssignment) -> Result<(), Error> {
        let program = self
            .program(&agent.executor)
            .ok_or_else(|| Error::MissingTool(agent.executor.clone().into()))?;
        runs::executable(workspace, &agent.name, program)
            .map_err(|e| Error::MissingTool(e.into()))?;
        Ok(())
    }

    fn queue_workspace(&self) -> Result<super::QueueWorkspace, Error>;

    fn sources(&self) -> Result<super::Sources, Error>;

    fn ensure_base(
        &self,
        id: &str,
        root: &str,
        target: &Target,
        restore: bool,
    ) -> Result<(), Error>;

    fn scope(&self, root: &str) -> Result<Target, Error>;

    // Begin to read a source. Nothing of the queue is open meanwhile.
    fn read_source(&self, basis: &Basis) -> Result<Reading, Error>;
}

pub(crate) fn authorize(executor: bool) -> Result<(), Error> {
    if executor {
        return Err(Error::Request(msg!(
            "The executor AUTOPILOT_ROLE cannot control Autopilot"
        )));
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
        .map_err(|e| Error::Runtime(e.to_string().into()))?;
    Ok(format!("{}-{}", time.as_nanos(), std::process::id()))
}

#[derive(Clone, PartialEq)]
pub(crate) struct Approval {
    pub request: String,
    pub revision: String,
    pub resume: Option<usize>,
}

impl Session {
    pub fn approval(&self, request: &str, live: bool) -> Option<Approval> {
        let q = self
            .state
            .requests()
            .get(request)
            .filter(|_| self.answerable())?;
        let super::RequestKind::Approval { revision, .. } = &q.kind else {
            return None;
        };
        Some(Approval {
            request: request.into(),
            revision: revision.clone(),
            resume: self.retry_and_resume(live).map(|_| self.history.len()),
        })
    }
}

mod switch;
use super::{AgentAssignment, ModelSettings, RetryPolicy, SessionMode, Switch, SwitchScope};

#[derive(Clone, Default)]
pub(crate) struct SwitchRequest {
    pub scope: SwitchScope,
    pub agent: Option<String>,
    pub settings: ModelSettings,
    pub reset: bool,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Switched {
    #[serde(flatten)]
    pub rule: Switch,
    pub recorded: bool,
    pub steps: Vec<SwitchedStep>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_step: Option<Vec<String>>,
    #[serde(skip)]
    pub confirmation: String,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SwitchedStep {
    pub node_id: String,
    pub before: AgentAssignment,
    pub after: AgentAssignment,
    pub active: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub continuation_revoked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_attempt_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_step: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_retry: Option<RetryPolicy>,
    #[serde(skip)]
    pub retry: Option<RetryPolicy>,
}

pub(crate) enum Change {
    Switch {
        request: Box<SwitchRequest>,
        preview: bool,
        confirmation: Option<String>,
    },
    // Read from the terminal or file only after routing to the selected owner.
    Answer {
        request: String,
        read: Box<dyn FnOnce() -> Result<Answer, Error>>,
    },
    Decide {
        shown: Approval,
        approve: bool,
    },
    ResumeAfter(usize),
    Pause,
    Resume,
    Retry {
        step: String,
        confirmation: Option<String>,
    },
    Stop,
    Cancel {
        clean: bool,
    },
    Add {
        add: Add,
        preview: bool,
    },
    // The same addition with its records on the way or already here.
    Import(Box<Intake>),
    Move {
        key: String,
        before: Option<String>,
    },
    Remove {
        key: String,
        abandon: bool,
    },
}

// An addition between the choice of its source and the change of the queue.
// Dropping it cancels the reading. Nothing has been written by then.
pub(crate) struct Intake {
    pub add: Add,
    pub preview: bool,
    source: Option<(Basis, Reading)>,
}

impl Intake {
    pub fn source(&self) -> &str {
        self.source.as_ref().map_or("", |(basis, _)| &basis.name)
    }

    pub fn poll(&mut self) -> Result<bool, Error> {
        self.source
            .as_mut()
            .map_or(Ok(true), |(_, reading)| reading.poll())
    }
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
    Add {
        add: Add,
        preview: bool,
        snapshot: Option<Box<Snapshot>>,
    },
    Edit(Change),
}

#[derive(Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SessionChoice {
    pub mode: SessionMode,
    #[schemars(length(min = 1))]
    pub confirmation: String,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RetryProposal {
    pub node_id: String,
    pub attempt_id: String,
    pub cursor: usize,
    pub mode: Mode,
    pub agent: String,
    pub executor: String,
    pub next_agent: super::AgentAssignment,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_retry: Option<super::RetryPolicy>,
    #[serde(skip)]
    pub retry: Option<super::RetryPolicy>,
    pub reason: Message,
    pub versions: Map<u64>,
    pub resolution: Message,
    pub next_read: Vec<String>,
    #[schemars(length(min = 1, max = 2))]
    pub session_choices: Vec<SessionChoice>,
    #[schemars(length(min = 1))]
    pub confirmation: String,
}

impl RetryProposal {
    pub fn confirm(&self, selected: usize) -> Change {
        Change::Retry {
            step: self.node_id.clone(),
            confirmation: Some(self.session_choices[selected].confirmation.clone()),
        }
    }

    pub fn event(&self, selected: usize) -> Event {
        Event::Retry {
            node_id: self.node_id.clone(),
            attempt_id: self.attempt_id.clone(),
            session_mode: self.session_choices[selected].mode,
            cursor: self.cursor,
            resume: self.mode != Mode::Normal,
        }
    }
}

impl Session {
    pub fn retry_proposal(&self, run: &str, step: &str) -> Result<RetryProposal, Error> {
        let target = self
            .state
            .retryable(&self.plan, step)
            .map_err(Error::Request)?;
        let a = target.action;
        let mode = self.state.mode();
        let cursor = self.history.len();
        let session_choices = target
            .modes()
            .map(|choice| {
                let session = match choice {
                    SessionMode::Continue => target.session,
                    SessionMode::New => None,
                };
                let token = serde_json::to_vec(&(
                    run,
                    super::steps::generation(&self.plan, step),
                    cursor,
                    mode,
                    a,
                    &target.agent,
                    choice,
                    session,
                ))
                .map_err(|e| Error::Runtime(e.to_string().into()))?;
                Ok(SessionChoice {
                    mode: choice,
                    confirmation: super::receipt::digest(&token),
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let primary = &session_choices[0];
        let session = match primary.mode {
            SessionMode::Continue => msg!(
                "The default is to continue the session if the provider still has it. A new session needs separate confirmation."
            ),
            SessionMode::New => {
                msg!("Start a new session. There is no confirmed session for the next agent.")
            }
        };
        let (outcome, d) = self.state.receipt(&a.attempt_id).unwrap();
        let mut reason = vec![match outcome {
            super::Outcome::Unstarted { .. } => msg!("Refused before the start"),
            super::Outcome::Lost { .. } => msg!("The session is unavailable"),
            super::Outcome::Completed { .. } => msg!("The agent outputs failed the check"),
            _ => d.agent_failure(),
        }];
        if let Some(tool) = &d.missing_tool {
            reason.push(msg!("program {tool} not found", tool));
        }
        if let Some(code) = d.exit_code {
            reason.push(format!("exit {code}").into());
        }
        let operation = if self.state.paused() {
            msg!("Resume the run and retry the step. Other permitted work may start too.")
        } else {
            msg!("Retry the step once.")
        };
        let super::Operation::Agent {
            agent, executor, ..
        } = &a.assignment.operation
        else {
            unreachable!("only an agent attempt can be retried manually")
        };
        Ok(RetryProposal {
            node_id: step.into(),
            attempt_id: a.attempt_id.clone(),
            cursor,
            mode,
            agent: agent.clone(),
            executor: executor.clone(),
            next_agent: target.agent,
            next_retry: self.plan.nodes[step].next_retry.clone(),
            retry: self.plan.nodes[step].retry.clone(),
            reason: Message::joined(" · ", reason),
            versions: a
                .inputs
                .iter()
                .map(|(name, m)| (name.clone(), m.version))
                .collect(),
            resolution: Message::sentences([
                operation,
                session,
                msg!(
                    "Costs and external effects may repeat. The task and working copy stay the same. Check the next agent before confirming."
                ),
            ]),
            next_read: super::view::attempt_args(run, &a.attempt_id),
            confirmation: primary.confirmation.clone(),
            session_choices,
        })
    }
}

pub(crate) enum Reply {
    Plan(Box<Plan>),
    Answer(String, AnswerResult),
    Continue { request: String, cursor: usize },
    Edited(Box<Revision>),
    Report(u8, Box<Report>),
    Snapshot(Box<Summary>),
    Retry(Box<RetryProposal>),
    Switched(Box<Switched>),
    Question(Box<super::view::QuestionView>),
    Queue(Box<super::view::QueueReading>),
    Available(super::sources::Available),
    // Only for a control inside a driver or an observer, which has to poll.
    Reading(Box<Intake>),
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct Revision {
    pub started: bool,
    #[serde(skip)]
    pub paused: bool,
    pub change: Delta,
    #[serde(flatten)]
    pub result: RevisionResult,
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum RevisionResult {
    Preview {
        plan: Box<Plan>,
        #[serde(skip)]
        confirmation: String,
    },
    // A committed edit returns only the listing. The text needs the queue.
    Applied {
        queue: Box<Listing>,
        #[serde(skip)]
        after: Box<Queue>,
        #[serde(flatten)]
        withdrawal: Option<Box<Withdrawal>>,
    },
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Withdrawal {
    pub request: Question,
    pub request_created: bool,
}

impl Revision {
    pub fn after(&self) -> &Queue {
        match &self.result {
            RevisionResult::Preview { plan, .. } => plan.queue.as_ref().expect("queue preview"),
            RevisionResult::Applied { after, .. } => after,
        }
    }

    pub fn confirmation(&self) -> Option<&str> {
        match &self.result {
            RevisionResult::Preview { confirmation, .. } => Some(confirmation),
            RevisionResult::Applied { .. } => None,
        }
    }
}

#[derive(PartialEq, Serialize, JsonSchema)]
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
    pub excluded: Map<Message>,
    pub before: Listing,
    #[serde(flatten)]
    pub selection: Subject,
    #[serde(skip)]
    pub executable_change: Option<bool>,
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum Subject {
    Add {
        reused: Vec<String>,
    },
    Job {
        #[serde(rename = "jobId")]
        job_id: String,
    },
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
    pub waits: Map<Message>,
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
    fn new(q: &Queue, order: Vec<String>) -> Self {
        Self {
            jobs: q.jobs.clone(),
            order,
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
    definitions_changed: bool,
}

// An open queue or the draft of a new one, with the definitions it uses.
struct Place<D> {
    db: D,
    id: String,
    session: Session,
    catalog: Catalog,
    definitions_changed: bool,
    previous: Option<String>,
    root: String,
    target: Option<Target>,
}

impl<D> Place<D> {
    fn basis(&self, name: &str) -> Option<Basis> {
        let q = self.session.plan.queue.as_ref()?;
        let saved = !self.session.history.is_empty();
        Some(Basis {
            name: name.into(),
            source: self.catalog.config.sources.get(name)?.clone(),
            target: q.target.clone(),
            queue: saved.then(|| (self.id.clone(), q.revision)),
        })
    }
}

fn moved() -> Error {
    Error::Conflict(msg!(
        "The queue, the source or its base has changed during the reading"
    ))
}

fn refused(error: Error, confirming: bool) -> Error {
    match error {
        Error::Request(_) | Error::Project(_) | Error::Io(_) if confirming => Error::Conflict(
            msg!("The inputs have changed. Check the queue and repeat the preview."),
        ),
        Error::Conflict(reason) => Error::Conflict(msg!(
            "{reason}. Check the queue and the proposed change again.",
            reason
        )),
        other => other,
    }
}

pub(crate) struct Reader<D> {
    pub(super) db: D,
    pub id: String,
    pub session: Session,
}

impl<H: Host> Operator<'_, H> {
    fn check_workspace(&self, workspace: &str) -> Result<(), Error> {
        if self.host.workspace()? != workspace {
            return Err(Error::Request(msg!(
                "Read only outside the project directory"
            )));
        }
        Ok(())
    }

    pub fn writable(&self, session: &Session) -> bool {
        authorize(self.host.executor()).is_ok()
            && self.check_workspace(&session.plan.workspace).is_ok()
    }

    fn journal<'a>(&self, db: &'a mut H::Database) -> Journal<'a> {
        self.host.journal(db).with_driver(self.outbox)
    }

    // Embedded controls return to their own driver loop. A separate
    // command must finish its deliveries before it can exit.
    fn peer_journal<'a>(&self, db: &'a mut H::Database) -> Journal<'a> {
        if self.observed.is_some() {
            self.journal(db)
        } else {
            self.host.journal(db)
        }
    }

    fn open(&self, usage: Use) -> Result<(H::Database, Option<Destination>), Error> {
        let mut db = self.host.database(usage).map_err(Error::Storage)?;
        if self.observed.is_some() {
            return Ok((db, None));
        }

        // Complete the transfer before any child probe runs.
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
        read: Option<&Basis>,
    ) -> Result<Selected, Error> {
        let transferred = incoming.is_some();
        let by_id = matches!(request, Selection::Id(_));
        let route = match incoming {
            Some(target) => target
                .confirm(&request, usage)
                .map_err(|e| Error::Conflict(e.into())),
            None => {
                let entries = if usage == Use::Read {
                    db.catalog()
                } else {
                    db.index()
                };
                runs::select(&entries.map_err(Error::Storage)?, &request, usage)
                    .map_err(|e| Error::Request(e.into()))
            }
        }?;

        let entry = match route {
            Route::Saved(entry) => entry,
            Route::Vacant { previous } => {
                if self.observed.is_some() {
                    return Err(Error::Conflict(msg!("The queue has been replaced")));
                }
                if usage == Use::Create && self.host.build().is_none() {
                    return Err(self.host.pin(request, previous));
                }
                return Ok(Selected {
                    current: None,
                    previous,
                    definitions_changed: false,
                });
            }
        };

        let a = &entry.address;
        if self.observed.is_some_and(|(id, _)| id != a.id) {
            return Err(Error::Conflict(msg!("The selected run has changed")));
        }
        // A finished reading belongs to one queue. Never look for another
        // owner now, it would start the program of the source again.
        if read.is_some_and(|b| b.queue.as_ref().is_none_or(|(id, _)| id != &a.id)) {
            return Err(moved());
        }
        *self.run_id = Some(a.id.clone());
        if !matches!(usage, Use::Read | Use::Preview) {
            self.check_workspace(&a.workspace)?;
        }

        if !transferred {
            if !matches!(
                usage,
                Use::Preview | Use::RetryPreview | Use::Switch { preview: true }
            ) {
                db.recover_creation(&entry).map_err(Error::Storage)?;
            }
            if usage == Use::Read {
                self.host.reopen(db, &entry).map_err(Error::Storage)?;
            }
            let access = db.bind(&entry).map_err(Error::Storage)?;
            if self.host.build() != Some(&a.build) {
                if self.observed.is_some() {
                    return Err(Error::Conflict(msg!("The build of the run has changed")));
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
        if let Use::Cancel { clean } = usage
            && session.closed()
        {
            if session.state.result() != &Status::Cancelled {
                return Err(Error::Request(msg!(
                    "Run {id} succeeded. Nothing was cancelled or removed.",
                    id = &a.id
                )));
            }
            if clean && entry.closed {
                return Err(Error::Request(msg!(
                    "Run {id} was already cancelled. Use ap clean --run {id}",
                    id = &a.id
                )));
            }
        }
        let mut definitions_changed = false;
        if !matches!(usage, Use::Switch { .. })
            && (!by_id || usage == Use::Control)
            && !session.closed()
            && read.is_none()
            && let Some(q) = &session.plan.queue
        {
            definitions_changed = match self.host.sources() {
                Ok(current) => session.definitions_changed(&q.catalog, &current, |name| {
                    let command = if name.starts_with('-') {
                        format!("ap switch --from={name} -- {name}")
                    } else {
                        format!("ap switch {name} --from {name}")
                    };
                    self.host.warn(&msg!(
                        "Agent {name} has changed. To use its current declaration run {command}",
                        name,
                        command
                    ));
                }),
                Err(e) => {
                    self.host.warn(&e.into());
                    true
                }
            };
            if definitions_changed {
                self.host.warn(&msg!(
                    "Queue {id} uses the saved autopilot.toml and workflows. For new definitions use ap cancel --run {id}, then add the jobs again.",
                    id = &a.id
                ));
            }
        }

        if !matches!(usage, Use::Read | Use::Preview)
            && !(session.closed() && matches!(usage, Use::Cancel { .. }))
            && let runs::Scope::Git(target) = &a.scope
        {
            self.host.ensure_base(
                &a.id,
                &a.workspace,
                target,
                !matches!(usage, Use::RetryPreview | Use::Switch { preview: true }),
            )?;
        }
        if matches!(usage, Use::Edit | Use::Create)
            && let Some((_, revision)) = self.observed
            && session
                .plan
                .queue
                .as_ref()
                .is_none_or(|q| q.revision != revision)
        {
            return Err(Error::Conflict(msg!(
                "The queue has changed, check the current jobs"
            )));
        }

        Ok(Selected {
            current: Some((a.id.clone(), session)),
            previous: None,
            definitions_changed,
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
        self.target_for(root, self.host.queue_workspace()?)
    }

    fn target_for(&self, root: &str, workspace: QueueWorkspace) -> Result<Option<Target>, Error> {
        match workspace {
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
        self.saved_in(usage, run, workflow, None)
    }

    fn saved_in(
        &mut self,
        usage: Use,
        run: Option<String>,
        workflow: Option<String>,
        workspace: Option<QueueWorkspace>,
    ) -> Result<Option<Reader<H::Database>>, Error> {
        self.run_id.clone_from(&run);
        let (mut db, incoming) = self.open(usage)?;
        if let Some(Destination::Saved(entry)) = &incoming {
            *self.run_id = Some(entry.address.id.clone());
        }
        let request = if let Some(id) = run {
            Selection::Id(id)
        } else {
            let root = self.host.workspace()?;
            if let Some(name) = workflow {
                Selection::Direct(root, name)
            } else {
                let git = match workspace {
                    Some(mode) => self.target_for(&root, mode)?,
                    None => self.target(&root)?,
                };
                Selection::Project(root, git)
            }
        };
        let selected = self.route(&mut db, incoming, request, usage, None)?;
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

    fn report(&self, session: Session, id: &str, live: bool) -> Result<Reply, Error> {
        let status = session.observed_summary(id, live, self.host.output())?;
        Ok(Reply::Report(
            session.exit_code(),
            Box::new(Report {
                git_result: status.git_result.clone(),
                state: session.run_details(),
                status,
                plan: session.plan,
                history: session.history,
            }),
        ))
    }

    fn change(
        &mut self,
        run: Option<String>,
        change: Change,
        mut observe: impl FnMut(&str, &Session) -> Monitor,
        notify: impl FnOnce(),
    ) -> Result<Reply, Error> {
        let mut after = None;
        let event = match change {
            Change::Switch {
                request,
                preview,
                confirmation,
            } => {
                return self.switch(run, *request, preview, confirmation);
            }
            Change::Pause => Event::Pause,
            Change::Resume => Event::Resume,
            Change::ResumeAfter(cursor) => {
                after = Some(cursor);
                Event::Resume
            }
            Change::Retry {
                step,
                confirmation: None,
            } => {
                let reader = self
                    .saved(Use::RetryPreview, run, None)?
                    .ok_or_else(|| Error::Request("no saved run in project".into()))?;
                let s = reader.session;
                s.plan.check_retry_path(&step).map_err(Error::Request)?;
                if let Some(q) = s.step_question(&step)
                    && let Some(question) = s.show(&q.request_id)
                {
                    return Ok(Reply::Question(Box::new(question)));
                }
                return Ok(Reply::Retry(Box::new(s.retry_proposal(&reader.id, &step)?)));
            }
            Change::Retry {
                step,
                confirmation: Some(token),
            } => {
                let run =
                    run.ok_or_else(|| Error::Request(msg!("retry --confirm requires --run ID")))?;
                let reader = self.control(Some(run))?;
                // An old proposal may name a step removed by a revision.
                // A job or a path that was never executable is a request error.
                if let Err(reason) = reader.session.plan.check_retry_path(&step)
                    && !reader.session.issues().any(|(_, _, a)| a.node_id == step)
                {
                    return Err(Error::Request(reason));
                }
                let conflict = || {
                    Error::Conflict(msg!(
                        "The version has changed. Check the step again with status and retry"
                    ))
                };
                let proposal =
                    reader
                        .session
                        .retry_proposal(&reader.id, &step)
                        .map_err(|e| match e {
                            Error::Request(_) => conflict(),
                            other => other,
                        })?;
                let selected = proposal
                    .session_choices
                    .iter()
                    .position(|c| c.confirmation == token)
                    .ok_or_else(conflict)?;
                return self.confirm_retry(reader, proposal.event(selected), observe);
            }
            Change::Stop => Event::Stop,
            Change::Cancel { .. } => Event::Cancel,
            Change::Answer { request, read } => {
                let reader = self.control(run)?;
                return self.answer(reader, request, read()?, None);
            }
            Change::Decide { shown, approve } => {
                let reader = self.control(run)?;
                let answer = if approve {
                    Answer::Approve
                } else {
                    Answer::Reject
                };
                return self.answer(reader, shown.request.clone(), answer, Some(shown));
            }
            Change::Add { add, preview } => {
                let mut intake = self.begin(add, preview)?;
                // An embedded control returns to the driver's own loop.
                if self.observed.is_some() && !intake.poll()? {
                    return Ok(Reply::Reading(Box::new(intake)));
                }
                return self.import(intake, notify);
            }
            Change::Import(intake) => return self.import(*intake, notify),
            edit @ (Change::Move { .. } | Change::Remove { .. }) => {
                return self
                    .queue(Task::Edit(edit), |_, _| Monitor::Batch, notify)
                    .map_err(|e| refused(e, false));
            }
        };

        let Reader {
            mut db,
            id,
            mut session,
        } = if let Change::Cancel { clean } = change {
            self.saved(Use::Cancel { clean }, run, None)?
                .ok_or_else(|| Error::Request(msg!("No open run in this project")))?
        } else {
            self.control(run)?
        };
        let lease = if self.observed.is_none() {
            db.driver(&id).map_err(Error::Storage)?
        } else if db.live(&id).map_err(Error::Storage)? {
            None
        } else if event == Event::Stop {
            let live = db.refresh(&id, &mut session).map_err(Error::Storage)?;
            return Ok(Reply::Snapshot(Box::new(session.observed_summary(
                &id,
                live,
                self.host.output(),
            )?)));
        } else {
            return Err(Error::Request(msg!(
                "The driver has disconnected. Use ap resume."
            )));
        };

        if let Some(lease) = lease {
            db.sync(&id, &mut session).map_err(Error::Storage)?;
            if let Some(cursor) = after {
                session.check_continuation(cursor)?;
            }
            let mut runtime = self.host.runtime(&id)?;
            if matches!(event, Event::Resume) {
                session.execute_observed(
                    &mut runtime,
                    &mut self.journal(&mut db),
                    &id,
                    event.clone(),
                    after,
                    |s| observe(&id, s),
                )?;
            } else {
                session.execute(&mut runtime, &mut self.journal(&mut db), &id, event.clone())?;
            }
            drop(runtime);
            drop(lease);
            if event == Event::Resume {
                return self.report(session, &id, false);
            }
        } else {
            if after.is_some() {
                return Err(Error::Conflict(msg!("Another driver holds the run")));
            }
            let mut journal = self.peer_journal(&mut db);
            // A screen toggle is valid only in the displayed mode, including
            // after a concurrent append forces the journal to resynchronize.
            let expected = self.observed.and(match event {
                Event::Resume => Some(Mode::Paused),
                Event::Pause => Some(Mode::Normal),
                _ => None,
            });
            session.apply_checked(
                &mut journal,
                &id,
                event.clone(),
                super::now().map_err(Error::Runtime)?,
                super::WriteCheck::None,
                expected.map(super::Expected::Mode),
            )?;
            drop(journal);
            // An embedded control is a part of the driver it would wait for.
            if self.observed.is_none() && matches!(event, Event::Stop | Event::Cancel) {
                while db.refresh(&id, &mut session).map_err(Error::Storage)?
                    && (event == Event::Cancel || !session.state.finished())
                {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
            }
        }

        let live = db.refresh(&id, &mut session).map_err(Error::Storage)?;
        if event == Event::Cancel && (self.observed.is_none() || session.closed()) {
            match session.state.result() {
                Status::Cancelled => {}
                Status::Succeeded { .. } => {
                    return Err(Error::Request(msg!(
                        "Run {id} succeeded. Nothing was cancelled or removed.",
                        id
                    )));
                }
                _ => {
                    return Err(Error::Runtime(msg!(
                        "Release is unconfirmed. Check the executors and reconcile with ap cancel --run {id}",
                        id
                    )));
                }
            }
        }
        Ok(Reply::Snapshot(Box::new(session.observed_summary(
            &id,
            live,
            self.host.output(),
        )?)))
    }

    fn answer(
        &self,
        reader: Reader<H::Database>,
        request: String,
        answer: Answer,
        shown: Option<Approval>,
    ) -> Result<Reply, Error> {
        let Reader {
            mut db,
            id,
            mut session,
        } = reader;
        let resume =
            answer == Answer::Approve && shown.as_ref().is_some_and(|a| a.resume.is_some());
        // Keep the election open through the append without advertising a
        // driver. A competing resume must still be able to become the driver.
        let election = resume
            .then(|| db.election(&id))
            .transpose()
            .map_err(Error::Storage)?;
        let live = db.refresh(&id, &mut session).map_err(Error::Storage)?;
        // The screen may still have the old frame when Enter arrives.
        // An ordinary decision must stay ordinary at the write, too.
        let mut expected = None;
        if let Some(shown) = shown {
            if session.approval(&request, live) != Some(shown) {
                return Err(Error::Stale);
            }
            if matches!(
                session.state.requests()[&request].kind,
                super::RequestKind::Approval { retry: true, .. }
            ) {
                expected = Some(session.history.len());
            }
        }
        let now = session.observed_time(live, super::now().map_err(Error::Runtime)?);
        let submitted = session.submit_answer(
            self.journal(&mut db),
            &id,
            request.clone(),
            answer,
            now,
            expected,
        );
        drop(election);
        if resume
            && let Some(cursor) = expected
            && let Err(Error::Storage(error)) = &submitted
        {
            // Even a matching answer may belong to another client.
            let saved = db.read(&id).map_err(|read| {
                Error::Storage(msg!(
                    "Could not verify the answer ({error}). Check ap events --run {id} before answering again. {read}",
                    error, id, read
                ))
            })?;
            if matches!(saved.history.get(cursor).map(|r| &r.event), Some(Event::Answer { request_id, answer: Answer::Approve }) if request_id == &request)
            {
                return Err(Error::Storage(msg!(
                    "Approval is recorded. Automatic resume skipped ({error}). Check ap watch --run {id}",
                    error,
                    id
                )));
            }
        }
        if let Some(seq) = submitted?
            && let Err(e) = self.host.deliver_answer(
                &db,
                &id,
                seq,
                session.history[seq - 1].notifications.len(),
            )
        {
            session.delivery_failed(&mut self.journal(&mut db), &id, seq, e.english());
        }
        if resume {
            return Ok(Reply::Continue {
                request,
                cursor: session.history.len(),
            });
        }
        let live = db.refresh(&id, &mut session).map_err(Error::Storage)?;
        let result = session.answer_result(live, &request);
        Ok(Reply::Answer(request, result))
    }

    fn confirm_retry(
        &self,
        reader: Reader<H::Database>,
        event: Event,
        mut observe: impl FnMut(&str, &Session) -> Monitor,
    ) -> Result<Reply, Error> {
        let Reader {
            mut db,
            id,
            mut session,
        } = reader;
        let mut lease = db.driver(&id).map_err(Error::Storage)?;
        let mut command = event;
        if lease.is_none() {
            let cursor = session.history.len();
            session.apply(
                &mut self.peer_journal(&mut db),
                &id,
                command,
                super::now().map_err(Error::Runtime)?,
            )?;
            // An embedded control returns to the driver's own loop. A peer
            // waits for the scheduler to notice the decision or the lease to
            // fall vacant (including a driver exiting from an idle snapshot).
            loop {
                let live = db.refresh(&id, &mut session).map_err(Error::Storage)?;
                if self.observed.is_some()
                    || session.closed()
                    || session.state.paused()
                    || live
                        && session.history[cursor + 1..]
                            .iter()
                            .any(|r| matches!(r.event, Event::Wake))
                {
                    return Ok(Reply::Snapshot(Box::new(session.observed_summary(
                        &id,
                        live,
                        self.host.output(),
                    )?)));
                }
                if !live {
                    lease = db.driver(&id).map_err(Error::Storage)?;
                    if lease.is_some() {
                        command = Event::Wake;
                        break;
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }

        db.sync(&id, &mut session).map_err(Error::Storage)?;
        let mut runtime = self.host.runtime(&id)?;
        session.execute_observed(
            &mut runtime,
            &mut self.journal(&mut db),
            &id,
            command,
            None,
            |s| observe(&id, s),
        )?;
        drop(runtime);
        drop(lease);
        self.report(session, &id, false)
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
        mut observe: impl FnMut(&str, &Session) -> Monitor,
    ) -> Result<Reply, Error> {
        session.plan.check_begin()?;
        let Some(_driver) = db.driver(id).map_err(Error::Storage)? else {
            if session.history.is_empty() {
                return Err(Error::Conflict(msg!("Another driver holds the run")));
            }
            db.sync(id, &mut session).map_err(Error::Storage)?;
            return self.report(session, id, true);
        };

        let mut runtime = self.host.runtime(id)?;
        let (packages_root, run_id) = if session.history.is_empty() {
            (None, None)
        } else {
            (db.packages_dir(id).map_err(Error::Storage)?, Some(id))
        };
        runs::preflight(
            &session.plan,
            &session,
            packages_root.as_deref(),
            run_id,
            |key| self.host.program(key),
        )?;
        observe(id, &session);

        let started = session.execute_observed(
            &mut runtime,
            &mut self.journal(db),
            id,
            Event::Begin { run_id: id.into() },
            None,
            |s| observe(id, s),
        );
        if !session.history.is_empty() {
            *self.run_id = Some(id.into());
        }
        started?;
        self.report(session, id, false)
    }

    pub fn execute(
        &mut self,
        request: Request,
        observe: impl FnMut(&str, &Session) -> Monitor,
        notify: impl FnOnce(),
    ) -> Result<Reply, Error> {
        if matches!(request, Request::Run { .. } | Request::Change { .. }) {
            authorize(self.host.executor())?;
        }

        let (name, input, start) = match request {
            Request::Change { run, change } => return self.change(run, change, observe, notify),
            Request::Queue => return self.queue(Task::Queue, observe, notify),
            Request::Available(source) => {
                let every = Add {
                    source,
                    all: true,
                    ..Default::default()
                };
                return self.available(&every);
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
        let compile = |root| {
            let catalog = self.host.catalog()?;
            let mut plan = catalog.plan(root, &name, &input)?;
            plan.pin_programs(None, None)?;
            catalog
                .check_assignments(&plan)
                .map_err(|e| Error::project(e.into()))?;
            plan.inspect_inputs()
        };
        if !start {
            return Ok(Reply::Plan(Box::new(compile(root)?)));
        }

        let (mut db, incoming) = self.open(Use::Create)?;
        let selected = self.route(
            &mut db,
            incoming,
            Selection::Direct(root.clone(), name.clone()),
            Use::Create,
            None,
        )?;
        let plan = compile(root)?;
        if let Some((id, mut session)) = selected.current {
            if plan != session.pinned {
                return Err(Error::Request(
                    format!("conflict with active run {id}").into(),
                ));
            }
            let live = db.refresh(&id, &mut session).map_err(Error::Storage)?;
            return self.report(session, &id, live);
        }

        let id = new_id()?;
        let mut session = Session::new(plan);
        self.create(&mut db, &id, &mut session, selected.previous)?;
        self.start(&mut db, &id, session, observe)
    }

    // Everything that needs no records is checked here. The access to the
    // queue ends before the source is read, so a slow one blocks nobody.
    fn basis(&mut self, add: &Add, usage: Use) -> Result<(Basis, Session, Catalog), Error> {
        let place = self.enter(usage, None)?;
        let (name, ..) = place.catalog.selection(add).map_err(Error::Request)?;
        let basis = place.basis(name).expect("selected source");
        Ok((basis, place.session, place.catalog))
    }

    // A listing writes nothing. It compares the records with the queue as it
    // was when the reading began, a later edit is no reason to refuse it.
    fn available(&mut self, every: &Add) -> Result<Reply, Error> {
        let (basis, session, catalog) = self.basis(every, Use::Preview)?;
        let mut items = self.host.read_source(&basis)?.finish()?;
        let q = session.plan.queue.as_ref().unwrap();
        items
            .diagnose(q, &basis.name, &catalog, &basis.source.workflow)
            .map_err(Error::Request)?;
        Ok(Reply::Available(items.summary(&basis.name, q)))
    }

    fn begin(&mut self, add: Add, preview: bool) -> Result<Intake, Error> {
        if add.replace && add.keys.len() != 1 {
            return Err(Error::Request(msg!(
                "--replace takes exactly one key. Use ap add KEY --replace"
            )));
        }
        let confirming = add.confirmation.is_some();
        let source = if add.manual() {
            None
        } else {
            let usage = if preview { Use::Preview } else { Use::Create };
            let (basis, ..) = self
                .basis(&add, usage)
                .map_err(|e| refused(e, confirming))?;
            let reading = self.host.read_source(&basis).map_err(|e| match e {
                Error::Request(_) => refused(e, confirming),
                other => other,
            })?;
            Some((basis, reading))
        };
        Ok(Intake {
            add,
            preview,
            source,
        })
    }

    fn import(&mut self, intake: Intake, notify: impl FnOnce()) -> Result<Reply, Error> {
        let Intake {
            add,
            preview,
            source,
        } = intake;
        let confirming = add.confirmation.is_some();
        let snapshot = match source {
            Some((basis, reading)) => Some(Box::new(Snapshot {
                basis,
                items: reading.finish()?,
            })),
            None => None,
        };
        let task = Task::Add {
            add,
            preview,
            snapshot,
        };
        self.queue(task, |_, _| Monitor::Batch, notify)
            .map_err(|e| refused(e, confirming))
    }

    fn enter(&mut self, usage: Use, read: Option<&Basis>) -> Result<Place<H::Database>, Error> {
        let root = self.host.workspace()?;
        let (mut db, incoming) = self.open(usage)?;
        let target = self.target(&root)?;
        let request = Selection::Queue(root.clone(), target.clone());
        let selected = self.route(&mut db, incoming, request, usage, read)?;
        let (id, session, catalog) = if let Some((id, s)) = selected.current {
            let frozen = &s.plan.queue.as_ref().unwrap().catalog;
            let catalog = Catalog::read_sources(frozen).map_err(|e| Error::Storage(e.into()))?;
            (id, s, catalog)
        } else {
            let current = self.host.catalog()?;
            let s = Session::new(Plan::empty(root.clone(), target.clone(), &current));
            (new_id()?, s, current)
        };
        let place = Place {
            db,
            id,
            session,
            catalog,
            definitions_changed: selected.definitions_changed,
            previous: selected.previous,
            root,
            target,
        };
        if let Some(basis) = read
            && place.basis(&basis.name).as_ref() != Some(basis)
        {
            return Err(moved());
        }
        Ok(place)
    }

    fn queue(
        &mut self,
        task: Task,
        observe: impl FnMut(&str, &Session) -> Monitor,
        notify: impl FnOnce(),
    ) -> Result<Reply, Error> {
        let usage = match task {
            Task::Run => Use::Start,
            Task::Add { preview: true, .. } | Task::Plan => Use::Preview,
            Task::Add { .. } => Use::Create,
            Task::Edit(_) => Use::Edit,
            Task::Queue => Use::Read,
        };
        let read = match &task {
            Task::Add { snapshot, .. } => snapshot.as_ref().map(|s| &s.basis),
            _ => None,
        };
        let Place {
            mut db,
            id,
            mut session,
            catalog,
            definitions_changed,
            previous,
            root,
            target,
        } = self.enter(usage, read)?;

        let q = session.plan.queue.as_ref().unwrap();
        let adding = matches!(task, Task::Add { .. });
        let mut excluded = Map::new();
        let mut confirmation = None;
        let mut inventory_version = None;
        let (edit, mut selection) = match task {
            Task::Queue => {
                let live = !session.history.is_empty()
                    && db.refresh(&id, &mut session).map_err(Error::Storage)?;
                let snapshot = session.summary(&id, live, super::now().map_err(Error::Runtime)?);
                let queue = snapshot.into_queue();
                return Ok(Reply::Queue(Box::new(
                    queue.reading(&catalog, definitions_changed),
                )));
            }
            Task::Plan => {
                let plan = session.state.project(session.pinned);
                catalog
                    .check_assignments(&plan)
                    .map_err(|e| Error::project(e.into()))?;
                return Ok(Reply::Plan(Box::new(plan)));
            }
            Task::Run => {
                if session.state.begun() {
                    let live = db.refresh(&id, &mut session).map_err(Error::Storage)?;
                    return self.report(session, &id, live);
                }
                return self.start(&mut db, &id, session, observe);
            }
            Task::Add {
                mut add, snapshot, ..
            } => {
                confirmation = add.confirmation.take();
                let (name, mut items) = snapshot.map_or_else(
                    || (String::new(), Inventory::default()),
                    |s| (s.basis.name, s.items),
                );
                let listing = add.all.then_some(name.as_str());
                let selected = session
                    .select(&catalog, &mut items, add)
                    .map_err(Error::Request)?;
                if let Some(name) = listing {
                    if usage == Use::Preview || confirmation.is_some() {
                        // The plan holds the order of the new records. That of
                        // the others is not a part of the proposal.
                        let mut version = items.summary(name, q);
                        version.items.sort_by(|a, b| a.key.cmp(&b.key));
                        inventory_version = Some(version);
                    }
                    excluded = items
                        .listed(name, q)
                        .into_iter()
                        .filter_map(|(k, _)| {
                            items.excluded(q, name, k).map(|reason| (k.clone(), reason))
                        })
                        .collect();
                }
                (
                    selected.edit,
                    Subject::Add {
                        reused: selected.assigned,
                    },
                )
            }
            Task::Edit(Change::Move { key, before }) => (
                Edit::Move {
                    key: key.clone(),
                    before,
                },
                Subject::Job { job_id: key },
            ),
            Task::Edit(Change::Remove { key, abandon }) => (
                Edit::Remove {
                    key: key.clone(),
                    abandon,
                },
                Subject::Job { job_id: key },
            ),
            Task::Edit(_) => unreachable!(),
        };
        let mut proposal = session
            .pinned
            .propose(&session.state, &catalog, edit)
            .map_err(|reason| match Error::from(reason) {
                Error::Request(reason) if adding => Error::Request(Message::sentences([
                    msg!("The change was rejected, nothing was written."),
                    reason,
                ])),
                other => other,
            })?;
        let (packages_root, pinned_run) = if session.history.is_empty() {
            (None, None)
        } else {
            (
                db.packages_dir(&id).map_err(Error::Storage)?,
                Some(id.as_str()),
            )
        };
        proposal
            .plan
            .pin_programs(packages_root.as_deref(), pinned_run)?;
        proposal.plan = proposal.plan.inspect_inputs()?;
        let projected = session.state.project(proposal.plan.clone());
        let plan = &projected;
        let after = plan.queue.as_ref().unwrap();
        let started = session.state.begun();
        let paused = session.state.paused();
        let preview = usage == Use::Preview;
        let review = &proposal.review;
        let mut executable_change = None;
        if let Subject::Add { reused } = &mut selection {
            reused.retain(|id| {
                let previous = q.jobs.iter().find(|j| &j.job_id == id).unwrap();
                let next = after.jobs.iter().find(|j| &j.job_id == id).unwrap();
                if previous.generation == next.generation {
                    return true;
                }
                executable_change = q
                    .editions
                    .get(id)
                    .zip(after.editions.get(id))
                    .filter(|(old, new)| old.executable != new.executable)
                    .map(|(_, new)| new.executable);
                false
            });
        }
        let delta = Delta {
            replacement: review.clone(),
            excluded,
            before: Listing::new(q, session.accepted()),
            selection,
            executable_change,
        };
        let definitions = if self.observed.is_some() {
            Some(self.host.sources()?)
        } else {
            None
        };
        let token = || {
            serde_json::to_vec(&(&id, &target, plan, &definitions, &inventory_version, review))
                .map(|bytes| super::receipt::digest(&bytes))
                .map_err(|e| Error::Runtime(e.to_string().into()))
        };
        if let Some(expected) = confirmation
            && expected != token()?
        {
            return Err(Error::Conflict(msg!(
                "The inputs or the queue have changed"
            )));
        }
        if preview {
            let confirmation = token()?;
            return Ok(Reply::Edited(Box::new(Revision {
                started,
                paused,
                change: delta,
                result: RevisionResult::Preview {
                    plan: Box::new(projected),
                    confirmation,
                },
            })));
        }

        let cursor = session.history.len();
        let changed = after.revision != q.revision;
        if adding && started && changed && review.is_none() {
            runs::preflight(
                plan,
                &session,
                packages_root.as_deref(),
                pinned_run,
                |key| self.host.program(key),
            )?;
            if !paused {
                notify();
            }
        }
        if changed {
            if session.history.is_empty() {
                self.create(&mut db, &id, &mut session, previous)?;
            }

            // Keep the version used to compile the proposal until the CAS.
            let live = started && db.live(&id).map_err(Error::Storage)?;
            let now = session.observed_time(live, super::now().map_err(Error::Runtime)?);
            let creating = session.history.is_empty();
            session.revise(&mut self.journal(&mut db), &id, proposal, now, || {
                let conflict = |e: Error| super::WriteError::Conflict(e.into());
                if self.target(&root).map_err(conflict)? != target
                    || (creating || definitions.is_some())
                        && &self.host.sources().map_err(conflict)?
                            != definitions.as_ref().unwrap_or(&catalog.sources)
                {
                    return Err(super::WriteError::Conflict(msg!(
                        "The queue address, base or definitions have changed"
                    )));
                }
                Ok(())
            })?;
            *self.run_id = Some(id.clone());
            if creating && let Some(git) = &target {
                self.host.ensure_base(&id, &root, git, true)?;
            }
        }

        let request = delta.replacement.as_ref().and_then(|r| {
            session
                .state
                .requests()
                .values()
                .find(|q| q.replacement.as_ref() == Some(r))
        });
        let order = session.accepted();
        let applied = session.plan.queue.unwrap();
        Ok(Reply::Edited(Box::new(Revision {
            started,
            paused,
            change: delta,
            result: RevisionResult::Applied {
                queue: Box::new(Listing::new(&applied, order)),
                after: Box::new(applied),
                withdrawal: request.map(|request| {
                    Box::new(Withdrawal {
                        request: request.clone(),
                        request_created: session.history.len() != cursor,
                    })
                }),
            },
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
