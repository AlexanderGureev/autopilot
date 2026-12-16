pub(crate) mod protocol;

use crate::core::{State, decide};

pub(crate) use crate::core::{
    Action, Catalog, Diagnostics, Event, InputSchema, Intent, Map, Operation, Outcome, Plan,
    Project, Record, Resolved, Status, Workflow,
};

pub(crate) trait Runtime {
    fn submit(&mut self, plan: &Plan, intent: &Intent) -> Result<(), String>;
    fn next(&mut self) -> Result<Option<(u64, Event)>, String>;
}

pub(crate) struct Session {
    pub plan: Plan,
    state: State,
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

    fn commit(&mut self, time: u64, event: Event) -> Result<(), String> {
        if self.history.last().is_some_and(|r| r.time > time) {
            return Err("non-monotonic time".into());
        }

        let (state, record) = decide(&self.plan, &self.state, time, event)?;

        self.history.try_reserve(1).map_err(|e| e.to_string())?;
        self.history.push(record);
        self.state = state;
        Ok(())
    }

    pub fn drive(&mut self, runtime: &mut impl Runtime) -> Result<(), String> {
        let mut input = (0, Event::Begin);

        loop {
            self.commit(input.0, input.1)?;

            for intent in &self.history.last().unwrap().actions {
                runtime.submit(&self.plan, intent)?;
            }

            if self.state.finished() {
                return Ok(());
            }

            let Some(next) = runtime.next()? else {
                return Ok(());
            };
            input = next;
        }
    }

    pub fn replay(&self) -> Result<(), String> {
        let mut state = State::default();

        for record in &self.history {
            let (next, actual) = decide(&self.plan, &state, record.time, record.event.clone())?;

            if actual != *record {
                return Err(format!("replay mismatch at {}", record.time));
            }

            state = next;
        }

        if state != self.state {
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
