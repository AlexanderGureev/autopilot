pub(crate) mod activity;
pub(crate) mod cleanup;
pub(crate) mod control;
pub(crate) mod delivery;
pub(crate) mod demo;
pub(crate) mod environment;
mod error;
pub(crate) mod events;
pub(crate) use error::{Error, WriteError, diagnostic, write_stderr};
pub(crate) mod history;
pub(crate) mod inspection;
pub(crate) mod materials;
mod notifications;
pub(crate) mod packages;
pub(crate) mod protocol;
pub(crate) mod queue;
pub(crate) mod reading;
pub(crate) mod receipt;
mod reuse;
pub(crate) mod runs;
pub(crate) mod schema;
pub(crate) mod sources;
pub(crate) mod specs;
pub(crate) mod steps;
pub(crate) mod view;
pub(crate) mod work;

pub(crate) use crate::core::{
    Mode, Request, RequestKind, Reuse, ReuseDecision, ReuseReason, WaitKind, WaitReason,
};
pub(crate) use crate::core::{ProcessRule, ProjectError, ReferenceError};
use crate::core::{State, decide};
use crate::locale::Locale;
use crate::message::{Message, msg};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) enum WriteCheck<'a> {
    #[default]
    None,
    Interrupt(&'a mut dyn FnMut() -> bool),
    Scope(&'a dyn Fn() -> Result<(), WriteError>),
}

enum Expected {
    Mode(Mode),
    Cursor(usize),
}

// The application owns the material dependencies of a decision. Storage
// receives its expected revision and the facts it must publish atomically.
pub(crate) struct Commit<'a> {
    pub before: &'a Session,
    pub record: &'a Record,
    state: &'a State,
}

impl Commit<'_> {
    pub fn closed(&self) -> bool {
        self.state.closed()
    }
}

pub(crate) type Lookup = Box<dyn FnOnce(&Action) -> Result<Option<Event>, Message> + Send>;

pub(crate) trait Storage {
    fn lookup(&self, _id: &str, _contract: &Contract) -> Result<Option<Lookup>, Message> {
        Ok(None)
    }
    fn read(&self, id: &str) -> Result<Session, Message>;
    fn sync(&self, id: &str, session: &mut Session) -> Result<(), Message>;
    fn receipt(&mut self, run: &str, key: &str, delivery: &Delivery) -> Result<(), Message>;
    fn append(
        &mut self,
        run: &str,
        commit: Commit<'_>,
        check: WriteCheck<'_>,
    ) -> Result<(), WriteError>;
}

pub(crate) const FORMAT: u32 = 8;
pub(crate) const JSON_VERSION: u8 = 2;

// Starting and polling a channel never wait for acknowledgement. Dropping
// an unfinished operation must release its external resources.
pub(crate) type Pending = Box<dyn FnMut() -> Result<bool, String>>;
#[derive(Clone, Copy)]
pub(crate) enum Channel {
    Immediate(fn(&str) -> Result<(), String>),
    Async(fn(&str) -> Result<Pending, String>),
}

pub(crate) struct DeliveryTask {
    cursor: usize,
    channel: String,
    key: String,
    poll: Pending,
    deadline: Option<Instant>,
}

// The embedded controller and the driver are the same client. They share
// only outstanding sends, never a transaction or a second copy of the session.
pub(crate) type Outbox = std::rc::Rc<std::cell::RefCell<Vec<DeliveryTask>>>;

enum Dispatch {
    Wait,
    Driver,
    Answer { deferred: Option<usize> },
    Worker { slots: usize },
}

pub(crate) struct Journal<'a> {
    storage: &'a mut dyn Storage,
    dispatch: Dispatch,
    channels: Map<Channel>,
    // Notices are the only text the application itself hands to a person.
    locale: Locale,
    pending: Outbox,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(tag = "status", rename_all = "camelCase")]
pub(crate) enum Delivery {
    Unknown,
    Delivered,
    Failed { message: String },
}

pub(crate) use crate::core::{
    Action, AgentAssignment, AgentFact, AgentSettings, AgentTuning, Answer, Assignment, Binding,
    Catalog, Condition, Contract, Counts, Diagnostics, Document, Edit, Edition, Event, Fact,
    GitScheme, Import, InputSchema, Intent, Job, Launch, Location, Map, Material, ModelSettings,
    Names, Operation, Origin, Outcome, PackageBinding, PackageInfo, PackageRev, PackageSources,
    Phase, Plan, ProgramStart, Project, Proof, Queue, QueueWorkspace, Record, Resolved, RetryCause,
    RetryPolicy, SessionMode, Site, Source, Sources, Status, Switch, SwitchChange, SwitchScope,
    Target, Task as AgentTask, Turn, Values, Work, Workflow, is_commit_oid, validate_git_url,
};

pub(crate) trait Recovery {
    fn reconcile(
        &mut self,
        plan: &Plan,
        action: &Action,
        site: &Site,
        retry: bool,
    ) -> Result<Option<Event>, Message>;

    fn working(&self) -> bool {
        false
    }
}

impl Site {
    fn refusal(&self) -> Option<(Outcome, Diagnostics)> {
        let Launch::Unavailable { message } = &self.launch else {
            return None;
        };
        Some((
            Outcome::Unstarted {
                message: message.clone(),
                temporary: false,
            },
            Diagnostics {
                workspace: Some(self.workspace.clone()),
                program_start: Some(ProgramStart::NotStarted),
                ..Default::default()
            },
        ))
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Monitor {
    Batch,
    Terminal { output: bool },
    Background,
}

pub(crate) enum Preparation {
    Launch(Site),
    Copied(Box<Event>),
}

pub(crate) enum Poll {
    Prepared {
        attempt_id: String,
        result: Result<Preparation, Error>,
    },
    Gate(String),
    Ready(Box<Event>),
    Pending,
    Yield,
}

pub(crate) fn now() -> Result<u64, Message> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|t| t.as_millis() as u64)
        .map_err(|e| e.to_string().into())
}

pub(crate) trait Runtime {
    fn interrupted(&mut self) -> bool {
        false
    }

    fn now(&self) -> Result<u64, Message>;
    fn monotonic(&self) -> Instant {
        Instant::now()
    }
    // A deferred lookup reports Poll::Prepared. Only the driver can admit it.
    fn site(
        &mut self,
        plan: &Plan,
        action: &Action,
        previous: Option<&str>,
        lookup: Option<Lookup>,
    ) -> Result<Option<Site>, Message>;
    fn available(&self, _: &Action) -> bool {
        true
    }
    fn start(
        &mut self,
        plan: &Plan,
        action: &Action,
        site: &Site,
        admitted: Instant,
        previous: impl FnOnce() -> Option<protocol::TurnAddress>,
    ) -> Result<(), Message>;
    fn release(&mut self, attempt_id: &str) -> Result<(), Message>;
    fn stop(&mut self, attempt_id: &str) -> Result<(), Message>;
    fn next(&mut self, can_wait: bool) -> Result<Poll, Message>;
    fn wait(&mut self, limit: Duration, monitor: Monitor) -> Result<(), Message>;
}

#[derive(Clone)]
pub(crate) struct Question {
    pub id: String,
    pub message: Message,
    pub attempt: Option<String>,
    pub approval: Option<(String, String)>,
    pub edition: Option<u64>,
    pub invalidated: Option<(usize, Message)>,
    pub retry: bool,
    pub opened: u64,
    pub index: usize,
    pub closed: Option<usize>,
    generation: Option<usize>,
}

#[derive(
    Clone,
    Debug,
    Eq,
    PartialEq,
    Ord,
    PartialOrd,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
pub(crate) struct Build {
    pub version: String,
    pub sha256: String,
}

impl Build {
    pub(crate) fn parse_version(text: &str) -> Option<(&'static str, [u64; 3])> {
        let number = |s: &str| s.parse::<u64>().ok().filter(|n| n.to_string() == s);
        if let Some((base, n)) = text.split_once("-nightly.") {
            let n = number(n)?;
            if n == 0 || Self::parse_version(base)?.0 != "stable" {
                return None;
            }
            return Some(("nightly", [n, 0, 0]));
        }

        let mut parts = text.split('.');
        let mut triple = [0; 3];
        for part in &mut triple {
            *part = number(parts.next()?)?;
        }
        if parts.next().is_some() {
            return None;
        }
        Some(("stable", triple))
    }

    pub(crate) fn valid(&self) -> bool {
        Self::parse_version(&self.version).is_some() && receipt::is_digest(&self.sha256)
    }
}

#[derive(Clone)]
pub(crate) struct Session {
    pub build: Option<Build>,
    pub initial: Plan,
    pub pinned: Plan,
    pub plan: Plan,
    pub state: State,
    pub history: Vec<Record>,
    questions: Map<Vec<Question>>,
    active_ms: Map<u64>,
    active_before_attempt: Map<u64>,
    busy_ms: u64,
    pub receipts: Map<Delivery>,
}

impl Session {
    pub fn new(plan: Plan) -> Self {
        Self {
            build: None,
            initial: plan.clone(),
            pinned: plan.clone(),
            plan,
            state: State::default(),
            history: Vec::new(),
            questions: Map::new(),
            active_ms: Map::new(),
            active_before_attempt: Map::new(),
            busy_ms: 0,
            receipts: Map::new(),
        }
    }

    pub fn restore(plan: Plan, records: Vec<Record>) -> Result<Self, Message> {
        let mut session = Self::new(plan);

        session.extend(records)?;
        Ok(session)
    }

    pub fn extend(&mut self, records: Vec<Record>) -> Result<(), Message> {
        for record in records {
            self.commit(record.time, record.event.clone(), |actual| {
                if *actual.record != record {
                    return Err(WriteError::Storage(
                        format!("replay mismatch at {}", record.time).into(),
                    ));
                }
                Ok(())
            })
            .map_err(|e| Message::from(e).within("replay failed"))?;
        }

        Ok(())
    }

    pub fn closed(&self) -> bool {
        self.state.closed()
    }

    pub fn time(&self) -> u64 {
        self.history.last().map_or(0, |r| r.time)
    }

    pub fn observed_time(&self, live: bool, now: u64) -> u64 {
        if !live && !self.state.finished() {
            self.time()
        } else {
            now
        }
    }

    fn executing(&self, status: &Status) -> bool {
        matches!(status, Status::Running {attempt_id} if !self.state.pending(attempt_id))
    }

    fn active_delta(&self, now: u64) -> u64 {
        if self.state.paused()
            || !self
                .state
                .nodes()
                .map(|(_, s)| s)
                .any(|s| self.executing(s))
        {
            0
        } else {
            now.saturating_sub(self.time())
        }
    }

    pub(crate) fn durations(&self, now: u64) -> Map<u64> {
        let mut durations = self.active_ms.clone();
        let delta = self.active_delta(now);
        if delta != 0 {
            for (node, status) in self.state.nodes() {
                if self.executing(status) {
                    *durations.entry(node.clone()).or_default() += delta;
                }
            }
        }
        durations
    }

    pub(crate) fn active_before_attempt(&self, node: &str) -> Option<u64> {
        self.active_before_attempt.get(node).copied()
    }

    fn commit(
        &mut self,
        time: u64,
        event: Event,
        save: impl FnOnce(Commit<'_>) -> Result<(), WriteError>,
    ) -> Result<Instant, Error> {
        if self.history.last().is_some_and(|r| r.time > time) {
            return Err(Error::Runtime("non-monotonic time".into()));
        }

        let (state, mut record) = decide(Self::PROCESS, &self.pinned, &self.state, time, event)?;
        let next_pinned = match &record.event {
            Event::Revise { plan, .. } => plan.as_ref(),
            _ => &self.pinned,
        };
        let next_plan = state.effective_plan(next_pinned);
        let durations = self.durations(time);
        let busy_ms = self.busy_ms + self.active_delta(time);
        record.notifications = self.notices(&next_plan, &state, &record, &durations, busy_ms);

        self.history
            .try_reserve(1)
            .map_err(|e| Error::Runtime(e.to_string().into()))?;
        save(Commit {
            before: self,
            record: &record,
            state: &state,
        })?;
        let committed = Instant::now();

        // A new phase can replace a running attempt in the same record.
        // Use the step's active clock so pauses and pending admission count for neither.
        for (id, status) in &record.changes {
            if matches!(status, Status::Running { .. }) && self.state.latest(id).is_some() {
                self.active_before_attempt
                    .insert(id.clone(), durations.get(id).copied().unwrap_or_default());
            } else {
                self.active_before_attempt.remove(id);
            }
        }

        self.active_ms = durations;
        self.busy_ms = busy_ms;
        if let Event::Revise { plan, .. } = &record.event {
            self.pinned = *plan.clone();
        }
        self.plan = next_plan;
        self.track_questions(&state, &record);
        self.history.push(record);
        self.state = state;
        Ok(committed)
    }

    fn dispatch_stops(&self, runtime: &mut impl Runtime, from: usize) -> Result<(), Error> {
        for record in &self.history[from..] {
            for intent in &record.actions {
                if let Intent::Stop { attempt_id } = intent {
                    runtime.stop(attempt_id).map_err(Error::Runtime)?;
                }
            }
        }
        Ok(())
    }

    // Recheck both the signal and the journal between any two submissions,
    // even when they came from the same decision. A lost CAS grants nothing.
    fn dispatch_one(
        &mut self,
        runtime: &mut impl Runtime,
        db: &mut Journal,
        id: &str,
    ) -> Result<bool, Error> {
        if runtime.interrupted() {
            self.apply(db, id, Event::Stop, runtime.now().map_err(Error::Runtime)?)?;
            return Ok(true);
        }

        let Some(action) = self.state.reservations().find(|a| {
            self.state.withdrawn(&a.attempt_id) || self.state.can_admit(a) && runtime.available(a)
        }) else {
            return Ok(false);
        };
        let attempt_id = action.attempt_id.clone();
        if self.state.withdrawn(&attempt_id) {
            self.release_reservation(db, id, attempt_id, runtime.now().map_err(Error::Runtime)?)?;
            return Ok(true);
        }
        if !self.state.can_admit(action) {
            return Ok(false);
        }

        let lookup = if action.can_reuse() {
            let contract = &self.plan.definitions[&action.assignment.uses].contract;
            db.storage.lookup(id, contract).map_err(Error::Storage)?
        } else {
            None
        };
        let previous = self.previous_workspace(action);
        if let Some(site) = runtime
            .site(&self.plan, action, previous, lookup)
            .map_err(Error::Runtime)?
        {
            self.settle(runtime, db, id, attempt_id, Preparation::Launch(site))?;
        }
        Ok(true)
    }

    fn settle(
        &mut self,
        runtime: &mut impl Runtime,
        db: &mut Journal,
        id: &str,
        attempt_id: String,
        preparation: Preparation,
    ) -> Result<(), Error> {
        let now = runtime.now().map_err(Error::Runtime)?;
        let (event, launch) = match preparation {
            Preparation::Launch(site) => (
                Event::Admit {
                    attempt_id: attempt_id.clone(),
                    site: site.clone(),
                },
                Some(site),
            ),
            Preparation::Copied(event) => (*event, None),
        };
        // A pause or withdrawal wins even after the last byte was copied.
        match self.apply_checked(
            db,
            id,
            event,
            now,
            WriteCheck::Interrupt(&mut || runtime.interrupted()),
            Some(Expected::Cursor(self.history.len())),
        ) {
            Err(Error::Interrupted) => self.apply(db, id, Event::Stop, now)?,

            Ok(admitted) => {
                let Some(site) = launch else { return Ok(()) };
                if let Some((outcome, diagnostics)) = site.refusal() {
                    self.apply(
                        db,
                        id,
                        Event::Finished {
                            attempt_id,
                            outcome,
                            diagnostics,
                        },
                        now,
                    )?;
                } else {
                    let action = self.state.assigned(&attempt_id).unwrap();
                    runtime
                        .start(&self.plan, action, &site, admitted, || {
                            self.previous_turn(id, action)
                        })
                        .map_err(Error::Runtime)?;
                }
            }
            Err(Error::Conflict(_)) => db.storage.sync(id, self).map_err(Error::Storage)?,
            Err(error) => return Err(error),
        }
        Ok(())
    }

    fn release_reservation(
        &mut self,
        db: &mut Journal,
        id: &str,
        attempt_id: String,
        now: u64,
    ) -> Result<(), Error> {
        let (outcome, diagnostics) = Outcome::withdrawn_reservation();
        let fact = Event::Reconciled {
            attempt_id,
            outcome,
            diagnostics,
        };
        self.apply(db, id, fact, now)
    }

    pub fn replay(&self) -> Result<(), Message> {
        let copy = Self::restore(self.initial.clone(), self.history.clone())?;

        if copy.state != self.state || copy.plan != self.plan || copy.pinned != self.pinned {
            return Err("replay state mismatch".into());
        }

        Ok(())
    }

    pub fn exit_code(&self) -> u8 {
        match self.state.result() {
            Status::Succeeded { .. } => 0,
            Status::Cancelled => 4,
            _ if !self.state.requests().is_empty() => 3,
            _ if self
                .state
                .nodes()
                .map(|(_, s)| s)
                .any(|s| matches!(s, Status::Failed { .. })) =>
            {
                1
            }
            Status::Blocked { .. } | Status::Active => 3,
            _ => 1,
        }
    }
}

impl Session {
    pub fn apply(
        &mut self,
        db: &mut Journal,
        id: &str,
        event: Event,
        now: u64,
    ) -> Result<(), Error> {
        self.apply_checked(db, id, event, now, WriteCheck::None, None)
            .map(|_| ())
    }

    fn apply_checked(
        &mut self,
        db: &mut Journal,
        id: &str,
        event: Event,
        now: u64,
        mut check: WriteCheck<'_>,
        expected: Option<Expected>,
    ) -> Result<Instant, Error> {
        loop {
            if matches!(expected, Some(Expected::Cursor(n)) if n != self.history.len()) {
                return Err(Error::Conflict(msg!(
                    "The version of the selected run has changed"
                )));
            }
            if matches!(expected, Some(Expected::Mode(mode)) if self.state.mode() != mode || self.closed())
            {
                return Err(Error::Conflict(msg!(
                    "The run mode has changed. Check the current status."
                )));
            }
            if self.state.redundant(&event)?
                || event == Event::Activity && !self.reminder(now).is_zero()
            {
                return Ok(Instant::now());
            }

            let time = self.time().max(now);
            match self.commit(time, event.clone(), |commit| {
                db.storage.append(id, commit, std::mem::take(&mut check))
            }) {
                Err(error @ Error::Storage(_)) if let Event::Retry { cursor, .. } = &event => {
                    // A lost append reply is ambiguous. Read back the exact
                    // consent slot, never resubmit the authorization.
                    // data_version does not track a connection's own writes.
                    *self = db.storage.read(id).map_err(Error::Storage)?;
                    if self.history.get(*cursor).is_some_and(|r| r.event == event) {
                        return Ok(Instant::now());
                    }
                    return Err(error);
                }
                Err(Error::Conflict(_))
                    if !matches!(expected, Some(Expected::Cursor(_)))
                        && !self.history.is_empty()
                        && !matches!(
                            event,
                            Event::Retry { .. }
                                | Event::Switch { .. }
                                | Event::Revise { .. }
                                | Event::ReviewReplacement { .. }
                                | Event::Begin { .. }
                                | Event::Admit { .. }
                        ) =>
                {
                    db.storage.sync(id, self).map_err(Error::Storage)?
                }
                Ok(committed) => {
                    self.deliver(db, id);
                    return Ok(committed);
                }
                Err(e) => return Err(e),
            }
        }
    }

    fn admission(&self, attempt: &str) -> Option<(u64, &Site)> {
        self.history.iter().rev().find_map(|r| match &r.event {
            Event::Admit { attempt_id, site } if attempt_id == attempt => Some((r.time, site)),
            _ => None,
        })
    }

    fn admitted_at(&self, attempt: &str) -> Option<u64> {
        self.admission(attempt).map(|(time, _)| time)
    }

    fn reconcile(
        &mut self,
        runtime: &mut impl Recovery,
        db: &mut Journal,
        id: &str,
        attempts: &[String],
    ) -> Result<(), Error> {
        // Process receipts may have been persisted in a different order
        // from the node IDs. Credit only confirmed intervals before restart.
        let mut facts = Vec::new();
        for attempt in attempts {
            let action = self
                .state
                .assigned(attempt)
                .ok_or_else(|| Error::Runtime("missing action".into()))?;
            let (started, site) = self
                .admission(attempt)
                .ok_or_else(|| Error::Runtime("missing admission".into()))?;
            if let Some((outcome, diagnostics)) = site.refusal() {
                facts.push((
                    started,
                    Event::Reconciled {
                        attempt_id: attempt.clone(),
                        outcome,
                        diagnostics,
                    },
                ));
                continue;
            }
            let Some(fact) = runtime
                .reconcile(
                    &self.plan,
                    action,
                    site,
                    self.state.verifying(&action.node_id),
                )
                .map_err(Error::Runtime)?
            else {
                continue;
            };
            let Event::Reconciled { diagnostics, .. } = &fact else {
                return Err(Error::Runtime("expected reconciliation receipt".into()));
            };

            let confirmed = started
                .checked_add(diagnostics.duration_ms)
                .ok_or_else(|| Error::Runtime("receipt time overflow".into()))?;
            facts.push((confirmed, fact));
        }

        facts.sort_by_key(|(time, _)| *time);
        for (time, fact) in facts {
            self.apply(db, id, fact, time)?;
        }
        Ok(())
    }

    pub fn execute(
        &mut self,
        runtime: &mut (impl Runtime + Recovery),
        db: &mut Journal,
        id: &str,
        command: Event,
    ) -> Result<(), Error> {
        self.execute_observed(runtime, db, id, command, None, |_| Monitor::Batch)
    }

    fn check_continuation(&self, cursor: usize) -> Result<(), Error> {
        if self.history.len() == cursor
            && self.answerable()
            && self.state.mode() == Mode::Stopped
            && self.state.requests().is_empty()
            && self.state.withdrawals().is_empty()
            && let Some(Event::Answer {
                request_id,
                answer: Answer::Approve,
            }) = self.history.last().map(|r| &r.event)
            && self
                .question(request_id)
                .is_some_and(|(node, q)| q.retry && self.state.verifying(node))
        {
            return Ok(());
        }
        Err(Error::Conflict(msg!(
            "The version of the selected run has changed"
        )))
    }

    fn execute_observed(
        &mut self,
        runtime: &mut (impl Runtime + Recovery),
        db: &mut Journal,
        id: &str,
        command: Event,
        after: Option<usize>,
        observe: impl FnMut(&Session) -> Monitor,
    ) -> Result<(), Error> {
        db.dispatch = Dispatch::Driver;
        let result = self.drive(runtime, db, id, command, after, observe);
        db.dispatch = Dispatch::Wait;
        if result.is_err() {
            db.pending.borrow_mut().clear();
        }
        result
    }

    fn drive(
        &mut self,
        runtime: &mut (impl Runtime + Recovery),
        db: &mut Journal,
        id: &str,
        command: Event,
        after: Option<usize>,
        mut observe: impl FnMut(&Session) -> Monitor,
    ) -> Result<(), Error> {
        let mut cursor = self.history.len();
        let old = self.state.recovery();
        if !old.is_empty() {
            self.reconcile(runtime, db, id, &old)?;
        }
        if let Some(cursor) = after {
            self.check_continuation(cursor)?;
        }

        // A crash before admission is proof of non-execution. Only a
        // deliberately paused reservation survives for the next driver.
        if matches!(command, Event::Resume | Event::Retry { .. } | Event::Wake)
            && self.state.mode() == Mode::Normal
        {
            while let Some(action) = self.state.reservation() {
                self.release_reservation(
                    db,
                    id,
                    action.attempt_id.clone(),
                    runtime.now().map_err(Error::Runtime)?,
                )?;
            }
        }

        // Reconciliation can close the last node. Skip the command in that
        // case, but still drain its notifications through the normal loop.
        if let Event::Retry {
            cursor: confirmed, ..
        } = &command
            && *confirmed != self.history.len()
        {
            return Err(Error::Conflict(msg!(
                "Reconciliation changed the version. Check the step again with retry"
            )));
        }
        let mut wake = matches!(command, Event::Resume | Event::Retry { .. });
        // Once due, a contender waits for the usual resource or dependency
        // changes. Do not journal another wake on each terminal refresh.
        let mut checked_until = None;
        if !self.closed() {
            let initial = if runtime.interrupted()
                && matches!(
                    command,
                    Event::Begin { .. } | Event::Resume | Event::Retry { .. }
                ) {
                if !self.state.begun() {
                    return Err(Error::Interrupted);
                }
                Event::Stop
            } else {
                command
            };
            let now = runtime.now().map_err(Error::Runtime)?;
            if matches!(initial, Event::Begin { .. }) || after.is_some() {
                self.apply_checked(
                    db,
                    id,
                    initial,
                    now,
                    WriteCheck::Interrupt(&mut || runtime.interrupted()),
                    after.map(Expected::Cursor),
                )?;
            } else {
                self.apply(db, id, initial, now)?;
            }
        }

        loop {
            self.collect(db, id, runtime.monotonic());
            db.storage.sync(id, self).map_err(Error::Storage)?;

            wake |= self.history[cursor..].iter().any(|r| {
                matches!(
                    r.event,
                    Event::Answer { .. }
                        | Event::Reconciled {
                            outcome: Outcome::Unstarted { .. },
                            ..
                        }
                        | Event::Resume
                        | Event::Retry { .. }
                        | Event::Switch { .. }
                        | Event::Revise { .. }
                )
            });
            self.dispatch_stops(runtime, cursor)?;
            cursor = self.history.len();

            let monitor = observe(self);
            if self.closed() {
                let Some(limit) = db.delivery_wait(runtime.monotonic()) else {
                    return Ok(());
                };
                if runtime.interrupted() {
                    db.pending.borrow_mut().clear();
                    return Ok(());
                }
                runtime
                    .wait(limit, Monitor::Batch)
                    .map_err(Error::Runtime)?;
                continue;
            }
            let idle = !runtime.working()
                && self
                    .state
                    .running()
                    .all(|a| old.contains(a) || self.state.pending(a));
            let deadline = self
                .state
                .retry_deadlines()
                .filter(|due| !self.state.paused() && checked_until.is_none_or(|time| *due > time))
                .min();
            // After detach a peer can still answer or unpause the same
            // driver. Batch clients continue to return at a decision.
            let listening = deadline.is_some()
                || monitor != Monitor::Batch
                    && (self.state.mode() == Mode::Paused
                        || self.state.mode() == Mode::Normal
                            && (!self.state.requests().is_empty()
                                || matches!(monitor, Monitor::Terminal { .. })
                                    && self.state.nodes().any(|(id, status)| {
                                        matches!(status, Status::Failed { .. })
                                            && self.state.retryable(&self.plan, id).is_ok()
                                    })));
            // Service completions and deadlines between admissions, including
            // when a decision reserved many actions at once.
            let immediate = wake && !self.state.paused()
                || self
                    .state
                    .reservations()
                    .any(|a| self.state.can_admit(a) || self.state.withdrawn(&a.attempt_id));
            let poll = if idle && !listening {
                Poll::Pending
            } else {
                runtime.next(!immediate).map_err(Error::Runtime)?
            };
            if matches!(poll, Poll::Pending) {
                if self.dispatch_one(runtime, db, id)? {
                    continue;
                }
                if let Some(due) = deadline {
                    wake |= due <= runtime.now().map_err(Error::Runtime)?.max(self.time());
                }
                if wake && !self.state.paused() {
                    let pending: Vec<_> = self.state.verifications().cloned().collect();
                    self.reconcile(runtime, db, id, &pending)?;
                    self.apply(db, id, Event::Wake, runtime.now().map_err(Error::Runtime)?)?;
                    checked_until = Some(self.time());
                    wake = false;
                    continue;
                }

                if idle && !listening && db.pending.borrow().is_empty() {
                    return Ok(());
                }
            }

            match poll {
                Poll::Prepared { attempt_id, result } => {
                    wake |= self.state.verifications().next().is_some();
                    if self.state.can_admit_attempt(&attempt_id)
                        && self.state.pending(&attempt_id)
                        && !self.state.withdrawn(&attempt_id)
                    {
                        self.settle(runtime, db, id, attempt_id, result?)?;
                    }
                }
                Poll::Gate(attempt) => {
                    // Admit permits preparation. A completed probe cannot itself
                    // release the program, even if it finished while paused.
                    db.storage.sync(id, self).map_err(Error::Storage)?;
                    if runtime.interrupted() {
                        self.apply(db, id, Event::Stop, runtime.now().map_err(Error::Runtime)?)?;
                    } else if !self.state.withdrawn(&attempt) && cursor == self.history.len() {
                        runtime.release(&attempt).map_err(Error::Runtime)?;
                    }
                }
                Poll::Ready(event) => {
                    // A verified retry may now enter scheduling. Other Git
                    // verifications were queued behind this worker.
                    wake |= matches!(*event, Event::Reconciled { .. })
                        || self.state.verifications().next().is_some()
                            && matches!(*event, Event::Finished { .. });
                    self.apply(db, id, *event, runtime.now().map_err(Error::Runtime)?)?
                }
                Poll::Pending => {
                    let now = runtime.now().map_err(Error::Runtime)?;
                    let mut reminder = self.reminder(now);
                    if let Some(due) = deadline {
                        if due <= now {
                            wake = true;
                            continue;
                        }
                        reminder = reminder.min(Duration::from_millis(due - now));
                    }
                    if reminder.is_zero() {
                        self.apply(db, id, Event::Activity, now)?;
                    } else {
                        runtime
                            .wait(
                                db.delivery_wait(runtime.monotonic())
                                    .map_or(reminder, |d| reminder.min(d)),
                                monitor,
                            )
                            .map_err(Error::Runtime)?;
                    }
                }
                Poll::Yield => return Ok(()),
            }
        }
    }
}

// The owner may link the standard directories elsewhere or move them with XDG
// variables. Inside our own hierarchy a link is never followed.
pub(crate) fn local(relative: &str) -> std::io::Result<std::path::PathBuf> {
    use std::io::{Error, ErrorKind};
    use std::path::PathBuf;

    let home = std::env::var_os("HOME").ok_or_else(|| Error::other("HOME required"))?;
    let home = PathBuf::from(home);
    if !home.is_absolute() {
        return Err(Error::other("expected absolute HOME"));
    }

    let (base, own) = relative.split_once('/').unwrap_or((relative, ""));
    let usual = home.canonicalize()?.join(".local").join(base);
    let moved = match base {
        "state" => std::env::var_os("XDG_STATE_HOME"),
        "share" => std::env::var_os("XDG_DATA_HOME"),
        _ => None,
    };
    // Runs and builds made before the variable was set stay where they are.
    let present = |dir: &std::path::Path| match dir.join("autopilot").symlink_metadata() {
        Ok(_) => true,
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        Err(_) => true,
    };
    let chosen = moved
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .filter(|dir| present(dir) || !present(&usual))
        .unwrap_or(usual);

    // Resolve what exists already. The rest is still to be created.
    let mut missing = Vec::new();
    let mut existing = chosen.as_path();
    let mut path = loop {
        match existing.canonicalize() {
            Ok(path) => break path,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let (Some(parent), Some(name)) = (existing.parent(), existing.file_name()) else {
                    return Err(e);
                };
                missing.push(name);
                existing = parent;
            }
            Err(e) => return Err(e),
        }
    };
    path.extend(missing.into_iter().rev());

    for name in own.split('/').filter(|name| !name.is_empty()) {
        path.push(name);
        if path.is_symlink() {
            return Err(Error::other(format!(
                "unexpected symlink {}",
                path.display()
            )));
        }
    }
    Ok(path)
}
