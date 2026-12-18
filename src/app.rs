pub(crate) mod activity;
pub(crate) mod cleanup;
pub(crate) mod events;
pub(crate) mod history;
mod notifications;
pub(crate) mod protocol;
pub(crate) mod queue;
pub(crate) mod receipt;
pub(crate) mod runs;
pub(crate) mod specs;
pub(crate) mod steps;
pub(crate) mod view;
pub(crate) mod work;

use crate::core::{Mode, State, decide};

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
    ) -> Result<(), String>;
}

pub(crate) const FORMAT: u32 = 5;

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
    Action, Answer, Archive, Catalog, Diagnostics, Edit, Edition, Event, Fact, InputSchema, Intent,
    Map, Material, Names, Operation, Outcome, Phase, Plan, Project, Queue, Record, Resolved,
    Status, Target, Task as AgentTask, Turn, Work, Workflow, example,
};

pub(crate) trait Recovery {
    fn reconcile(&self, plan: &Plan, action: &Action) -> Result<Option<Event>, String>;
}

pub(crate) enum Poll {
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
    fn now(&self) -> Result<u64, String>;
    fn submit(&mut self, plan: &Plan, intent: &Intent) -> Result<(), String>;
    fn next(&mut self) -> Result<Poll, String>;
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
            session.commit(record.time, record.event.clone(), |_, _, actual, _| {
                if *actual != record {
                    return Err(format!("replay mismatch at {}", record.time));
                }
                Ok(())
            })?;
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

    fn active_delta(&self, now: u64) -> u64 {
        if self.state.paused() || self.state.finished() {
            0
        } else {
            now.saturating_sub(self.time())
        }
    }

    pub(crate) fn durations(&self, now: u64) -> Map<u64> {
        let mut durations = self.active_ms.clone();
        let delta = self.active_delta(now);
        if delta != 0 {
            for (node, status) in &self.state.nodes {
                if matches!(status, Status::Running { .. }) {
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
        save: impl FnOnce(&Plan, usize, &Record, bool) -> Result<(), String>,
    ) -> Result<(), String> {
        if self.history.last().is_some_and(|r| r.time > time) {
            return Err("non-monotonic time".into());
        }

        let (state, mut record) = decide(&self.plan, &self.state, time, event)?;
        let durations = self.durations(time);
        let busy_ms = self.busy_ms + self.active_delta(time);
        record.notifications = self.notices(&state, &record, &durations, busy_ms);

        self.history.try_reserve(1).map_err(|e| e.to_string())?;
        save(&self.plan, self.history.len(), &record, state.closed())?;

        self.active_ms = durations;
        self.busy_ms = busy_ms;
        if let Event::Revise { plan, .. } = &record.event {
            self.plan = *plan.clone();
        }
        self.track_questions(&state, &record);
        self.history.push(record);
        self.state = state;
        Ok(())
    }

    fn dispatch(&self, runtime: &mut impl Runtime, from: usize) -> Result<(), String> {
        for record in &self.history[from..] {
            for intent in &record.actions {
                runtime.submit(&self.plan, intent)?;
            }
        }
        Ok(())
    }

    pub fn replay(&self) -> Result<(), String> {
        let copy = Self::restore(self.plan.clone(), self.history.clone())?;

        if copy.state != self.state {
            return Err("replay state mismatch".into());
        }

        Ok(())
    }

    pub fn report(&self) -> serde_json::Value {
        serde_json::json!({"plan":self.plan,"state":self.state,"history":self.history})
    }

    pub fn exit_code(&self) -> u8 {
        match self.state.result() {
            Status::Succeeded { .. } => 0,
            Status::Cancelled => 4,
            _ if !self.state.requests.is_empty() => 3,
            _ if self
                .state
                .nodes
                .values()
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
    ) -> Result<(), String> {
        loop {
            if self.state.redundant(&event)? || event == Event::Activity && !self.due(now) {
                return Ok(());
            }

            let time = self.time().max(now);
            match self.commit(time, event.clone(), |plan, v, record, closed| {
                db.storage.append(id, plan, v, record, closed)
            }) {
                Err(e)
                    if e == "version conflict"
                        && !self.history.is_empty()
                        && !matches!(event, Event::Revise { .. } | Event::Begin { .. }) =>
                {
                    *self = db.storage.read(id)?
                }
                Ok(()) => {
                    self.deliver(db, id);
                    return Ok(());
                }
                Err(e) => return Err(e),
            }
        }
    }

    fn reconcile(
        &mut self,
        runtime: &impl Recovery,
        db: &mut Journal,
        id: &str,
        attempts: &[String],
    ) -> Result<(), String> {
        // Process receipts may have been persisted in a different order
        // from the node IDs. Credit only confirmed intervals before restart.
        let mut facts = Vec::new();
        for attempt in attempts {
            let action = self
                .state
                .latest
                .values()
                .find(|a| &a.attempt_id == attempt)
                .ok_or("missing action")?;
            let Some(fact) = runtime.reconcile(&self.plan, action)? else {
                continue;
            };
            let Event::Reconciled { diagnostics, .. } = &fact else {
                return Err("expected reconciliation receipt".into());
            };

            let started = self
                .history
                .iter()
                .rev()
                .find(|r| {
                    r.actions
                        .iter()
                        .any(|intent| matches!(intent,Intent::Start(a) if &a.attempt_id == attempt))
                })
                .ok_or("missing issued attempt")?
                .time;
            let confirmed = started
                .checked_add(diagnostics.duration_ms)
                .ok_or("receipt time overflow")?;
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
    ) -> Result<(), String> {
        self.execute_observed(runtime, db, id, command, |_| false)
    }

    fn execute_observed(
        &mut self,
        runtime: &mut (impl Runtime + Recovery),
        db: &mut Journal,
        id: &str,
        command: Event,
        observe: impl FnMut(&Session) -> bool,
    ) -> Result<(), String> {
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
    ) -> Result<(), String> {
        let mut cursor = self.history.len();
        let old: Vec<_> = self.state.running().cloned().collect();
        if !old.is_empty() {
            self.reconcile(runtime, db, id, &old)?;
        }

        if self.closed() {
            return Ok(());
        }
        self.apply(db, id, command.clone(), runtime.now()?)?;

        let mut wake = matches!(command, Event::Resume);
        loop {
            self.collect(db, id, false);
            if db.storage.version(id)? != self.history.len() {
                *self = db.storage.read(id)?;
            }

            wake |= self.history[cursor..].iter().any(|r| {
                matches!(
                    r.event,
                    Event::Answer { .. } | Event::Resume | Event::Revise { .. }
                )
            });
            self.dispatch(runtime, cursor)?;
            cursor = self.history.len();

            let interactive = observe(self);
            if self.closed() {
                return Ok(());
            }
            if wake && !self.state.paused() {
                let pending: Vec<_> = self
                    .state
                    .verify
                    .iter()
                    .map(|node| self.state.unknown[node].clone())
                    .collect();
                self.reconcile(runtime, db, id, &pending)?;
                self.apply(db, id, Event::Wake, runtime.now()?)?;
                wake = false;
                continue;
            }

            let idle = self.state.running().all(|attempt| old.contains(attempt));
            // An attached operator can answer or resume in this session. Keep
            // processing committed commands and cancellation even with no child.
            let listening = interactive
                && (self.state.mode == Mode::Paused
                    || self.state.mode == Mode::Normal && !self.state.requests.is_empty());
            if idle && !listening && db.pending.as_ref().is_none_or(Vec::is_empty) {
                return Ok(());
            }

            // While a channel is finishing, the lease still promises that
            // answers from another terminal will be picked up by this driver.
            let poll = if idle && !listening {
                Poll::Pending
            } else {
                runtime.next()?
            };
            match poll {
                Poll::Ready(event) => self.apply(db, id, *event, runtime.now()?)?,
                Poll::Pending => {
                    let now = runtime.now()?;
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
