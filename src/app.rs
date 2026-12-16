pub(crate) mod protocol;
pub(crate) mod queue;
pub(crate) mod specs;
mod view;
pub(crate) mod work;

use crate::core::{State, decide};

pub(crate) trait Storage {
    fn read(&self, id: &str) -> Result<Session, String>;
    fn version(&self, id: &str) -> Result<usize, String>;
    fn append(
        &mut self,
        run: &str,
        plan: &Plan,
        version: usize,
        record: &Record,
    ) -> Result<(), String>;
}

pub(crate) const FORMAT: u32 = 2;

pub(crate) use crate::core::{
    Action, Answer, Archive, Catalog, Diagnostics, Edit, Edition, Event, Fact, InputSchema, Intent,
    Map, Material, Names, Operation, Outcome, Phase, Plan, Project, Queue, Record, Resolved,
    Status, Target, Turn, Work, Workflow, example,
};

pub(crate) trait Recovery {
    fn reconcile(&self, plan: &Plan, action: &Action) -> Result<Option<Event>, String>;
}

pub(crate) enum Poll {
    Ready(u64, Box<Event>),
    Pending,
    Yield,
}

pub(crate) trait Runtime {
    fn submit(&mut self, plan: &Plan, intent: &Intent) -> Result<(), String>;
    fn next(&mut self) -> Result<Poll, String>;
}

pub(crate) struct Session {
    pub plan: Plan,
    pub state: State,
    pub history: Vec<Record>,
}

impl Session {
    pub fn new(plan: Plan) -> Self {
        Self {
            plan,
            state: State::default(),
            history: Vec::new(),
        }
    }

    pub fn restore(plan: Plan, records: Vec<Record>) -> Result<Self, String> {
        let mut session = Self::new(plan);

        for record in records {
            session.commit(record.time, record.event.clone(), |_, _, actual| {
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

    fn commit(
        &mut self,
        time: u64,
        event: Event,
        save: impl FnOnce(&Plan, usize, &Record) -> Result<(), String>,
    ) -> Result<(), String> {
        if self.history.last().is_some_and(|r| r.time > time) {
            return Err("non-monotonic time".into());
        }

        let (state, record) = decide(&self.plan, &self.state, time, event)?;

        self.history.try_reserve(1).map_err(|e| e.to_string())?;
        save(&self.plan, self.history.len(), &record)?;

        if let Event::Revise { plan, .. } = &record.event {
            self.plan = *plan.clone();
        }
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

pub(crate) fn preflight(plan: &Plan) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    let path = std::env::var_os("PATH").unwrap_or_default();

    for (uses, def) in &plan.definitions {
        let Some(argv) = def.operation.argv() else {
            continue;
        };
        let program = &argv[0];

        let executable = |p: &Path| {
            p.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        };
        let found = if program.contains('/') {
            executable(&Path::new(&plan.workspace).join(program))
        } else {
            std::env::split_paths(&path).any(|p| executable(&p.join(program)))
        };

        if !found {
            return Err(format!(
                "{uses}: executable {program:?} unavailable. Check argv and PATH"
            ));
        }
    }

    Ok(())
}

impl Session {
    pub fn apply(
        &mut self,
        db: &mut impl Storage,
        id: &str,
        event: Event,
        elapsed: u64,
    ) -> Result<(), String> {
        loop {
            if self.state.redundant(&event)? {
                return Ok(());
            }

            let time = self.history.last().map_or(elapsed, |r| r.time.max(elapsed));
            match self.commit(time, event.clone(), |plan, v, record| {
                db.append(id, plan, v, record)
            }) {
                Err(e)
                    if e == "version conflict"
                        && !self.history.is_empty()
                        && !matches!(event, Event::Revise { .. } | Event::Begin { .. }) =>
                {
                    *self = db.read(id)?
                }
                other => return other,
            }
        }
    }

    fn reconcile(
        &mut self,
        runtime: &impl Recovery,
        db: &mut impl Storage,
        id: &str,
        attempts: &[String],
    ) -> Result<(), String> {
        for attempt in attempts {
            if let Some(fact) = runtime.reconcile(
                &self.plan,
                self.state
                    .latest
                    .values()
                    .find(|a| &a.attempt_id == attempt)
                    .ok_or("missing action")?,
            )? {
                self.apply(db, id, fact, 0)?;
            }
        }
        Ok(())
    }

    pub fn execute(
        &mut self,
        runtime: &mut (impl Runtime + Recovery),
        db: &mut impl Storage,
        id: &str,
        command: Event,
    ) -> Result<(), String> {
        let mut cursor = self.history.len();
        let old: Vec<_> = self.state.running().cloned().collect();
        if !old.is_empty() {
            self.reconcile(runtime, db, id, &old)?;
        }

        if self.closed() {
            return Ok(());
        }
        self.apply(db, id, command.clone(), 0)?;

        let start = self.history.last().unwrap().time;
        let mut wake = matches!(command, Event::Resume);
        loop {
            if db.version(id)? != self.history.len() {
                *self = db.read(id)?;
            }

            wake |= self.history[cursor..].iter().any(|r| {
                matches!(
                    r.event,
                    Event::Answer { .. } | Event::Resume | Event::Revise { .. }
                )
            });
            self.dispatch(runtime, cursor)?;
            cursor = self.history.len();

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
                self.apply(db, id, Event::Wake, 0)?;
                wake = false;
                continue;
            }

            if self.state.running().all(|attempt| old.contains(attempt)) {
                return Ok(());
            }

            match runtime.next()? {
                Poll::Ready(time, event) => self.apply(db, id, *event, start + time)?,
                Poll::Pending => std::thread::sleep(std::time::Duration::from_millis(20)),
                Poll::Yield => return Ok(()),
            }
        }
    }
}
