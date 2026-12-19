pub(crate) mod activity;
pub(crate) mod cleanup;
pub(crate) mod control;
mod error;
pub(crate) mod events;
pub(crate) use error::{Error, WriteError};
pub(crate) mod history;
pub(crate) mod materials;
mod notifications;
pub(crate) mod protocol;
pub(crate) mod queue;
pub(crate) mod reading;
pub(crate) mod receipt;
pub(crate) mod runs;
pub(crate) mod sources;
pub(crate) mod specs;
pub(crate) mod steps;
pub(crate) mod view;
pub(crate) mod work;

use crate::core::{Mode, State, decide};
pub(crate) use crate::core::{ProcessRule, transition};
use std::time::Instant;

#[derive(Default)]
pub(crate) enum WriteCheck<'a> {
    #[default]
    None,
    Interrupt(&'a mut dyn FnMut() -> bool),
    Scope(&'a dyn Fn() -> Result<(), WriteError>),
}

pub(crate) trait Storage {
    fn read(&self, id: &str) -> Result<Session, String>;
    fn version(&self, id: &str) -> Result<usize, String>;
    fn receipt(&mut self, run: &str, key: &str, delivery: &Delivery) -> Result<(), String>;
    fn append(
        &mut self,
        run: &str,
        plan: &Plan,
        version: usize,
        record: &Record,
        closed: bool,
        check: WriteCheck<'_>,
    ) -> Result<(), WriteError>;
}

pub(crate) const FORMAT: u32 = 6;
pub(crate) const JSON_VERSION: u8 = 2;

pub(crate) type Channel = fn(&str) -> Result<(), String>;

type Task = (String, std::thread::JoinHandle<Result<(), String>>);

pub(crate) struct Journal<'a> {
    storage: &'a mut dyn Storage,
    channels: Map<Channel>,
    pending: Option<Vec<Task>>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub(crate) enum Delivery {
    Unknown,
    Delivered,
    Failed { message: String },
}

pub(crate) use crate::core::{
    Action, Answer, Archive, Assignment, Binding, Catalog, Diagnostics, Document, Edit, Edition,
    Event, Fact, Import, InputSchema, Intent, Launch, Map, Material, Names, Operation, Origin,
    Outcome, Phase, Plan, ProgramStart, Project, Queue, QueueWorkspace, Record, Resolved, Site,
    Source, Sources, Status, Target, Task as AgentTask, Turn, Values, Work, Workflow, example,
};

pub(crate) trait Recovery {
    fn reconcile(
        &mut self,
        plan: &Plan,
        action: &Action,
        site: &Site,
        retry: bool,
    ) -> Result<Option<Event>, String>;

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

pub(crate) enum Poll {
    Gate(String),
    Ready(Box<Event>),
    Pending,
    Yield,
}

pub(crate) fn now() -> Result<u64, String> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|t| t.as_millis() as u64)
        .map_err(|e| e.to_string())
}

pub(crate) trait Runtime {
    fn interrupted(&mut self) -> bool {
        false
    }

    fn now(&self) -> Result<u64, String>;
    fn site(&self, plan: &Plan, action: &Action, previous: Option<&str>) -> Result<Site, String>;
    fn available(&self, _: &Action) -> bool {
        true
    }
    fn start(
        &mut self,
        plan: &Plan,
        action: &Action,
        site: &Site,
        admitted: Instant,
    ) -> Result<(), String>;
    fn release(&mut self, attempt_id: &str) -> Result<(), String>;
    fn stop(&mut self, attempt_id: &str) -> Result<(), String>;
    // Simulation may advance its clock only after all immediate work.
    fn next(&mut self, can_wait: bool) -> Result<Poll, String>;
}

pub(crate) struct Question {
    pub id: String,
    pub message: String,
    pub attempt: Option<String>,
    pub approval: Option<(String, String)>,
    pub retry: bool,
    pub opened: u64,
    pub index: usize,
    pub closed: Option<usize>,
    generation: Option<usize>,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, serde::Serialize, serde::Deserialize)]
pub(crate) struct Build {
    pub version: String,
    pub sha256: String,
}

pub(crate) struct Session {
    pub build: Option<Build>,
    pub plan: Plan,
    pub state: State,
    pub history: Vec<Record>,
    questions: Map<Vec<Question>>,
    active_ms: Map<u64>,
    busy_ms: u64,
    pub receipts: Map<Delivery>,
}

impl Session {
    pub fn new(plan: Plan) -> Self {
        Self {
            build: None,
            plan,
            state: State::default(),
            history: Vec::new(),
            questions: Map::new(),
            active_ms: Map::new(),
            busy_ms: 0,
            receipts: Map::new(),
        }
    }

    pub fn restore(plan: Plan, records: Vec<Record>) -> Result<Self, String> {
        let mut session = Self::new(plan);

        for record in records {
            session
                .commit(record.time, record.event.clone(), |_, _, actual, _| {
                    if *actual != record {
                        return Err(WriteError::Storage(format!(
                            "replay mismatch at {}",
                            record.time
                        )));
                    }
                    Ok(())
                })
                .map_err(|e| format!("replay failed: {}", String::from(e)))?;
        }

        Ok(session)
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

    fn commit(
        &mut self,
        time: u64,
        event: Event,
        save: impl FnOnce(&Plan, usize, &Record, bool) -> Result<(), WriteError>,
    ) -> Result<Instant, Error> {
        if self.history.last().is_some_and(|r| r.time > time) {
            return Err(Error::Runtime("non-monotonic time".into()));
        }

        let (state, mut record) = decide(Self::PROCESS, &self.plan, &self.state, time, event)?;
        let durations = self.durations(time);
        let busy_ms = self.busy_ms + self.active_delta(time);
        record.notifications = self.notices(&state, &record, &durations, busy_ms);

        self.history
            .try_reserve(1)
            .map_err(|e| Error::Runtime(e.to_string()))?;
        save(&self.plan, self.history.len(), &record, state.closed())?;
        let committed = Instant::now();

        self.active_ms = durations;
        self.busy_ms = busy_ms;
        if let Event::Revise { plan, .. } = &record.event {
            self.plan = *plan.clone();
        }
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

        let Some(action) = self
            .state
            .reservations()
            .find(|a| self.state.withdrawn(&a.attempt_id) || runtime.available(a))
        else {
            return Ok(false);
        };
        let attempt_id = action.attempt_id.clone();
        if self.state.withdrawn(&attempt_id) {
            self.release_reservation(db, id, attempt_id, runtime.now().map_err(Error::Runtime)?)?;
            return Ok(true);
        }
        if self.state.paused() {
            return Ok(false);
        }

        let action = action.clone();
        let previous = if self.plan.queue.is_some() && action.work.is_none() {
            self.current_attempts().find_map(|a| match &a.site?.launch {
                Launch::Program { identity, .. } if a.action.job_id == action.job_id => {
                    Some(identity.as_str())
                }
                _ => None,
            })
        } else {
            None
        };
        let site = runtime
            .site(&self.plan, &action, previous)
            .map_err(Error::Runtime)?;
        let now = runtime.now().map_err(Error::Runtime)?;
        match self.apply_checked(
            db,
            id,
            Event::Admit {
                attempt_id,
                site: site.clone(),
            },
            now,
            WriteCheck::Interrupt(&mut || runtime.interrupted()),
        ) {
            Err(Error::Interrupted) => self.apply(db, id, Event::Stop, now)?,

            Ok(admitted) => {
                if let Some((outcome, diagnostics)) = site.refusal() {
                    self.apply(
                        db,
                        id,
                        Event::Finished {
                            attempt_id: action.attempt_id,
                            outcome,
                            diagnostics,
                        },
                        now,
                    )?;
                } else {
                    runtime
                        .start(&self.plan, &action, &site, admitted)
                        .map_err(Error::Runtime)?;
                }
            }
            Err(Error::Conflict(_)) => *self = db.storage.read(id).map_err(Error::Storage)?,
            Err(error) => return Err(error),
        }
        Ok(true)
    }

    fn release_reservation(
        &mut self,
        db: &mut Journal,
        id: &str,
        attempt_id: String,
        now: u64,
    ) -> Result<(), Error> {
        let fact = Event::Reconciled {
            attempt_id,
            outcome: Outcome::Unstarted {
                message: "Отозвано до допуска".into(),
                temporary: false,
            },
            diagnostics: Diagnostics {
                program_start: Some(ProgramStart::NotStarted),
                ..Default::default()
            },
        };
        self.apply(db, id, fact, now)
    }

    pub fn replay(&self) -> Result<(), String> {
        let copy = Self::restore(self.plan.clone(), self.history.clone())?;

        if copy.state != self.state {
            return Err("replay state mismatch".into());
        }

        Ok(())
    }

    pub fn report(&self) -> serde_json::Value {
        let state = &self.state;
        serde_json::json!({"plan":self.plan,"history":self.history,"state":{
            "nodes":state.statuses(),"mode":state.mode(),"result":state.result(),
            "attempts":state.attempts(),"repairs":state.repairs(),"retries":state.retries(),
            "unknown":state.unknown(),"requests":state.requests(),"waits":self.wait_reasons()
        }})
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
        self.apply_checked(db, id, event, now, WriteCheck::None)
            .map(|_| ())
    }

    fn apply_checked(
        &mut self,
        db: &mut Journal,
        id: &str,
        event: Event,
        now: u64,
        mut check: WriteCheck<'_>,
    ) -> Result<Instant, Error> {
        loop {
            if self.state.redundant(&event)? || event == Event::Activity && !self.due(now) {
                return Ok(Instant::now());
            }

            let time = self.time().max(now);
            match self.commit(time, event.clone(), |plan, v, record, closed| {
                db.storage
                    .append(id, plan, v, record, closed, std::mem::take(&mut check))
            }) {
                Err(Error::Conflict(_))
                    if !self.history.is_empty()
                        && !matches!(
                            event,
                            Event::Revise { .. }
                                | Event::ReviewReplacement { .. }
                                | Event::Begin { .. }
                                | Event::Admit { .. }
                        ) =>
                {
                    *self = db.storage.read(id).map_err(Error::Storage)?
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
        self.execute_observed(runtime, db, id, command, |_| false)
    }

    fn execute_observed(
        &mut self,
        runtime: &mut (impl Runtime + Recovery),
        db: &mut Journal,
        id: &str,
        command: Event,
        observe: impl FnMut(&Session) -> bool,
    ) -> Result<(), Error> {
        db.pending = Some(Vec::new());
        let result = self.drive(runtime, db, id, command, observe);
        self.collect(db, id, true);
        result
    }

    fn drive(
        &mut self,
        runtime: &mut (impl Runtime + Recovery),
        db: &mut Journal,
        id: &str,
        command: Event,
        mut observe: impl FnMut(&Session) -> bool,
    ) -> Result<(), Error> {
        let mut cursor = self.history.len();
        let old = self.state.recovery();
        if !old.is_empty() {
            self.reconcile(runtime, db, id, &old)?;
        }

        // A crash before admission is proof of non-execution. Only a
        // deliberately paused reservation survives for the next driver.
        if command == Event::Resume && self.state.mode() == Mode::Normal {
            while let Some(action) = self.state.reservation() {
                self.release_reservation(
                    db,
                    id,
                    action.attempt_id.clone(),
                    runtime.now().map_err(Error::Runtime)?,
                )?;
            }
        }

        if self.closed() {
            return Ok(());
        }
        let command =
            if runtime.interrupted() && matches!(command, Event::Begin { .. } | Event::Resume) {
                if !self.state.begun() {
                    return Err(Error::Interrupted);
                }
                Event::Stop
            } else {
                command
            };
        let now = runtime.now().map_err(Error::Runtime)?;
        if matches!(command, Event::Begin { .. }) {
            self.apply_checked(
                db,
                id,
                command.clone(),
                now,
                WriteCheck::Interrupt(&mut || runtime.interrupted()),
            )?;
        } else {
            self.apply(db, id, command.clone(), now)?;
        }

        let mut wake = matches!(command, Event::Resume);
        loop {
            self.collect(db, id, false);
            if db.storage.version(id).map_err(Error::Storage)? != self.history.len() {
                *self = db.storage.read(id).map_err(Error::Storage)?;
            }

            wake |= self.history[cursor..].iter().any(|r| {
                matches!(
                    r.event,
                    Event::Answer { .. } | Event::Resume | Event::Revise { .. }
                )
            });
            self.dispatch_stops(runtime, cursor)?;
            cursor = self.history.len();

            let interactive = observe(self);
            if self.closed() {
                return Ok(());
            }
            let idle = !runtime.working()
                && self
                    .state
                    .running()
                    .all(|a| old.contains(a) || self.state.pending(a));
            // An attached operator can answer or resume in this session. Keep
            // processing committed commands and cancellation even with no child.
            let listening = interactive
                && (self.state.mode() == Mode::Paused
                    || self.state.mode() == Mode::Normal && !self.state.requests().is_empty());
            // Service completions and deadlines between admissions, including
            // when a decision reserved many actions at once.
            let immediate = wake && !self.state.paused() || self.state.reservation().is_some();
            let poll = if idle && !listening {
                Poll::Pending
            } else {
                runtime.next(!immediate).map_err(Error::Runtime)?
            };
            if matches!(poll, Poll::Pending) {
                if self.dispatch_one(runtime, db, id)? {
                    continue;
                }
                if wake && !self.state.paused() {
                    let pending: Vec<_> = self.state.verifications().cloned().collect();
                    self.reconcile(runtime, db, id, &pending)?;
                    self.apply(db, id, Event::Wake, runtime.now().map_err(Error::Runtime)?)?;
                    wake = false;
                    continue;
                }

                if idle && !listening && db.pending.as_ref().is_none_or(Vec::is_empty) {
                    return Ok(());
                }
            }

            match poll {
                Poll::Gate(attempt) => {
                    // Admit permits preparation. A completed probe cannot itself
                    // release the program, even if it finished while paused.
                    if runtime.interrupted() {
                        self.apply(db, id, Event::Stop, runtime.now().map_err(Error::Runtime)?)?;
                    } else if !self.state.withdrawn(&attempt)
                        && db.storage.version(id).map_err(Error::Storage)? == self.history.len()
                    {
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
                    if self.due(now) {
                        self.apply(db, id, Event::Activity, now)?;
                    } else {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                }
                Poll::Yield => return Ok(()),
            }
        }
    }
}

// All persistent paths are below HOME. Never follow a link introduced in
// the local state or version hierarchy.
pub(crate) fn local(relative: &str) -> std::io::Result<std::path::PathBuf> {
    use std::io::Error;
    let home = std::env::var_os("HOME").ok_or_else(|| Error::other("HOME required"))?;
    let home = std::path::PathBuf::from(home);
    if !home.is_absolute() {
        return Err(Error::other("expected absolute HOME"));
    }

    let mut path = home.canonicalize()?;
    for name in std::iter::once(".local").chain(relative.split('/')) {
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
