use crate::app::WriteCheck;
use crate::locale::Locale;
use crate::message::{Message, msg};
mod agents;
mod answers;
pub(crate) use answers::schema as answers_schema;
mod clients;
mod documents;
mod jobs;
mod model_checking;
mod queue;
use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::{
    Delivery, Diagnostics, Event, Journal, Map, Outcome, Plan, Poll, Record, Recovery, Runtime,
    Session, Storage, WriteError, protocol,
};

pub(crate) mod scenarios;

// For direct, completed attempts the accepting record supplies the revision.
// Check the producer against the fact before comparing consumers with it.
fn accepted<'a>(
    session: &'a Session,
    action: &crate::app::Action,
    port: &str,
) -> Result<&'a crate::app::Material, Message> {
    let id = &action.attempt_id;
    let source = format!("{}.{port}", action.node_id);
    for (i, record) in session.history.iter().enumerate() {
        if let Event::Finished {
            attempt_id,
            outcome: Outcome::Completed { outputs, .. },
            diagnostics,
        } = &record.event
            && attempt_id == id
            && let Some(crate::app::Status::Succeeded { outputs: materials }) =
                record.changes.get(&action.node_id)
            && let Some(material) = materials.get(port)
            && material.source == source
            && material.attempt_id.as_ref() == Some(id)
            && material.version == i as u64 + 1
            && Some(&material.value) == outputs.get(port)
            && material.artifact.as_ref() == diagnostics.artifacts.get(port)
            && session.state.status(&action.node_id) == record.changes.get(&action.node_id)
        {
            return Ok(material);
        }
    }
    Err(format!(
        "INV-022: expected {source} from Finished({id}), got missing or inconsistent material"
    )
    .into())
}

fn checks() -> Result<crate::app::Catalog, Message> {
    crate::app::Catalog::read(
        include_str!("../examples/checks/autopilot.toml"),
        &Map::from([(
            "checks".into(),
            include_str!("../examples/checks/workflows/checks.toml").into(),
        )]),
    )
    .map_err(Message::from)
}

#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Reply {
    delay: u64,
    stdout: String,
    exit: i32,
    error: Option<String>,
    cancelled: bool,
    foreign: bool,
}

impl Reply {
    fn event(self, attempt: &str, external: bool) -> Event {
        if self.cancelled {
            return cancelled(attempt);
        }

        let diagnostics = answers::diagnostics(self.delay, self.exit, self.stdout);
        let id = if self.foreign { "foreign" } else { attempt };
        protocol::finished(id.into(), external, diagnostics, self.error)
    }
}

#[derive(Default)]
struct Simulation {
    now: u64,
    epoch: std::cell::OnceCell<std::time::Instant>,
    replies: Map<Reply>,
    answers: Option<answers::Answers>,
    programs: Map<String>,
    pending: BTreeMap<(u64, String), Event>,
    missing: Option<Expected>,
    run_id: String,
    receipts: Map<Event>,
    submitted: Vec<String>,
    interrupt_at: Option<usize>,
    signal: std::rc::Rc<std::cell::Cell<bool>>,
}

impl Runtime for Simulation {
    fn interrupted(&mut self) -> bool {
        self.signal.replace(false)
            || self
                .interrupt_at
                .take_if(|n| *n == self.submitted.len())
                .is_some()
    }

    fn monotonic(&self) -> std::time::Instant {
        *self.epoch.get_or_init(std::time::Instant::now)
            + std::time::Duration::from_millis(self.now)
    }

    fn now(&self) -> Result<u64, Message> {
        Ok(self.now)
    }

    fn site(
        &mut self,
        plan: &Plan,
        action: &crate::app::Action,
        _: Option<&str>,
        lookup: Option<crate::app::Lookup>,
    ) -> Result<Option<crate::app::Site>, Message> {
        if lookup.is_some() {
            return Err("simulation cannot read history".into());
        }
        let mut place = site(plan, action);
        if let crate::app::Launch::Program { program, .. } = &mut place.launch
            && let Some(path) = self.programs.get(program)
        {
            program.clone_from(path);
        }
        Ok(Some(place))
    }

    fn release(&mut self, _: &str) -> Result<(), Message> {
        Err("unexpected process gate in simulation".into())
    }

    fn stop(&mut self, attempt_id: &str) -> Result<(), Message> {
        self.pending.retain(|(_, id), _| id != attempt_id);
        self.pending
            .insert((self.now, attempt_id.into()), cancelled(attempt_id));
        Ok(())
    }

    fn start(
        &mut self,
        _plan: &Plan,
        action: &crate::app::Action,
        site: &crate::app::Site,
        _admitted: std::time::Instant,
        _: impl FnOnce() -> Option<crate::app::protocol::TurnAddress>,
    ) -> Result<(), Message> {
        self.submitted.push(action.attempt_id.clone());
        if self.answers.is_some() && self.missing.is_some() {
            return Ok(());
        }
        let request = protocol::request(&site.workspace, &self.run_id, action);
        let result = match &mut self.answers {
            Some(entries) => answers::program(entries, action),
            None => self.replies.remove(&action.node_id).map(|reply| {
                (
                    reply.delay,
                    reply.event(&action.attempt_id, request.is_some()),
                )
            }),
        };
        let Some((delay, event)) = result else {
            self.missing.get_or_insert_with(|| Expected {
                action: action.clone(),
                expected: match (self.answers.is_some(), request.is_some()) {
                    (true, true) => json!({"response":{"status":"completed","message":"OK"}}),
                    (true, false) => json!({"exit":0}),
                    (false, true) => json!("external response and exit code"),
                    (false, false) => json!("exit code, stdout and stderr"),
                },
                outputs: action.assignment.outputs.clone(),
            });
            return Ok(());
        };

        let attempt = &action.attempt_id;
        let time = self
            .now
            .checked_add(delay)
            .ok_or("virtual clock overflow")?;
        if let Some(ms) = action.timeout_ms
            && ms < delay
        {
            self.pending.insert(
                (self.now + ms, attempt.clone()),
                Event::AttemptTimeout {
                    attempt_id: attempt.clone(),
                    elapsed_ms: ms,
                },
            );
        }
        self.pending.insert((time, attempt.clone()), event);
        Ok(())
    }

    fn next(&mut self, can_wait: bool) -> Result<Poll, Message> {
        if !can_wait {
            return Ok(Poll::Pending);
        }
        if self.missing.is_some() {
            return Ok(Poll::Yield);
        }

        if self
            .pending
            .first_key_value()
            .is_some_and(|((time, _), _)| *time <= self.now)
        {
            let (_, event) = self.pending.pop_first().unwrap();
            return Ok(Poll::Ready(Box::new(event)));
        }
        Ok(Poll::Pending)
    }

    fn wait(&mut self, limit: std::time::Duration, _: crate::app::Monitor) -> Result<(), Message> {
        let event = self.pending.first_key_value().map(|((time, _), _)| *time);
        let elapsed = u64::try_from(limit.as_millis()).ok();
        let deadline = elapsed.map(|ms| self.now.saturating_add(ms));
        self.now = event
            .into_iter()
            .chain(deadline)
            .min()
            .ok_or("expected an event, got deadlock")?;
        if self.now > 60_000 {
            return Err(format!("expected result by virtual 60000 ms, got {}", self.now).into());
        }
        Ok(())
    }
}

fn switch_to(session: &Session, step: &str, name: &str) -> Event {
    use crate::app::{AgentAssignment, SwitchChange, SwitchScope};
    let scope = SwitchScope {
        step: Some(step.into()),
        ..Default::default()
    };
    let change = SwitchChange::Replace {
        agent: AgentAssignment {
            name: name.into(),
            executor: name.into(),
            settings: Default::default(),
        },
        overrides: None,
    };
    Event::Switch {
        rule: Box::new(session.state.bind_switch(&session.plan, scope, change)),
    }
}

fn site(plan: &Plan, action: &crate::app::Action) -> crate::app::Site {
    use crate::app::{Launch, Site};
    let workspace = action.work.as_ref().map_or_else(
        || plan.workspace.clone(),
        |w| format!("/virtual/{}", w.slot),
    );
    let launch = if action.assignment.git() {
        Launch::Git { identity: None }
    } else {
        let program = action
            .assignment
            .provider()
            .unwrap_or_else(|| &action.assignment.operation.argv().unwrap()[0]);
        Launch::Program {
            program: program.into(),
            identity: workspace.clone(),
        }
    };

    Site { workspace, launch }
}

fn stopped() -> Diagnostics {
    Diagnostics {
        group_stopped: Some(true),
        ..Default::default()
    }
}

fn cancelled(attempt: &str) -> Event {
    Event::Finished {
        attempt_id: attempt.into(),
        outcome: Outcome::Cancelled,
        diagnostics: stopped(),
    }
}

#[derive(serde::Serialize)]
struct Expected {
    action: crate::app::Action,
    expected: Value,
    outputs: crate::app::Values,
}

pub(crate) fn preview(
    locale: &Locale,
    plan: Plan,
    run_id: String,
    machine: bool,
    answers: Option<&str>,
) -> Result<(u8, Value), crate::app::Error> {
    let entries = answers
        .map(|text| answers::parse(text, &plan))
        .transpose()
        .map_err(|e| crate::app::Error::Request(format!("--answers: {}", e.english()).into()))?;
    let mut simulation = Simulation {
        answers: entries,
        run_id,
        ..Default::default()
    };
    let mut session = Session::new(plan);
    simulation.begin(&mut session)?;

    let code = if simulation.missing.is_some() && answers.is_some() {
        3
    } else {
        session.exit_code()
    };
    if !machine {
        let label = session.state.result().label();
        let mut lines = vec![msg!(
            "Simulation of {workflow}  ·  no programs were started",
            workflow = &session.plan.workflow
        )];
        if answers.is_some() {
            lines.push(msg!("Outcome of the graph — {label}", label));
        }
        if let Some(waiting) = simulation.missing {
            let hint = match waiting.expected {
                Value::String(text) => text,
                entry => entry.to_string(),
            };
            lines.push(msg!(
                "Step {step} waits for the result of a program ({hint})",
                step = &waiting.action.node_id,
                hint
            ));
        } else if answers.is_none() {
            lines.push(label.into());
        } else if let Some(q) = answers::question(&session) {
            let hint = match q.kind {
                crate::app::RequestKind::Question => msg!(
                    "add {answer} and the next result",
                    answer = r#"{"answer":{"text":"..."}}"#
                ),
                crate::app::RequestKind::Approval { retry: false, .. } => msg!(
                    "add {approve} or {reject}",
                    approve = r#"{"answer":"approve"}"#,
                    reject = r#"{"answer":"reject"}"#
                ),
                crate::app::RequestKind::Approval { retry: true, .. } => {
                    msg!("the attempt has timed out. Change delayMs and start the simulation again")
                }
            };
            lines.push(msg!(
                "Step {step}, question {question} — {hint}",
                step = &q.node_id,
                question = &q.request_id,
                hint
            ));
        } else {
            if matches!(session.state.result(), crate::app::Status::Failed { .. }) {
                for (port, source) in &session.plan.outputs {
                    if session.state.material(&session.plan, source).is_err() {
                        lines.push(msg!(
                            "Output {port} of {source} is unavailable",
                            port,
                            source
                        ));
                    }
                }
            }

            for (id, status) in session.state.nodes() {
                match status {
                    crate::app::Status::Failed { .. } => {
                        lines.push(msg!("Error in step {step}", step = id))
                    }
                    crate::app::Status::Blocked { .. } => {
                        lines.push(msg!("Step {id} stopped without an approval", id))
                    }
                    _ => (),
                }
            }
        }
        let text = locale.text(&Message::joined("\n", lines));
        return Ok((code, Value::String(text)));
    }
    let mut report = session.report();
    report["waitingFor"] = json!(simulation.missing);

    Ok((code, report))
}

impl Simulation {
    fn begin(&mut self, s: &mut Session) -> Result<(), crate::app::Error> {
        let mut db = Memory::snapshot(s);
        let id = self.run_id.clone();
        let mut journal = db.journal();
        let mut event = Event::Begin { run_id: id.clone() };
        loop {
            s.execute(self, &mut journal, &id, event)?;
            let Some(entries) = &mut self.answers else {
                return Ok(());
            };
            let missing = self.missing.as_ref().map(|w| w.action.node_id.as_str());
            let Some(next) = answers::next(entries, s, missing)? else {
                return Ok(());
            };
            event = next;
        }
    }
}

impl Recovery for Simulation {
    fn reconcile(
        &mut self,
        _plan: &Plan,
        action: &crate::app::Action,
        _site: &crate::app::Site,
        _retry: bool,
    ) -> Result<Option<Event>, Message> {
        Ok(self.receipts.get(&action.attempt_id).cloned())
    }
}

enum BeforeAdmission {
    Switch,
    Pause,
    Stop,
    Failure,
    Interrupt(std::rc::Rc<std::cell::Cell<bool>>),
}

struct Memory {
    plan: Plan,
    records: Vec<Record>,
    conflicts: usize,
    reject: bool,
    lose_reply: bool,
    before_admission: Option<BeforeAdmission>,
    answer_during_notification: Option<String>,
    receipts: Map<Delivery>,
}

impl Memory {
    fn channels() -> Map<crate::app::Channel> {
        fn check(text: &str) -> Result<(), String> {
            if text.contains("SECRET") {
                return Err("unexpected secret in notification".into());
            }
            Ok(())
        }
        let mut channels = Map::<crate::app::Channel>::new();
        channels.insert("terminal".into(), crate::app::Channel::Immediate(check));
        channels.insert(
            "desktop".into(),
            crate::app::Channel::Async(|text| {
                check(text)?;
                Err("simulated desktop unavailable".into())
            }),
        );
        channels
    }

    fn journal(&mut self) -> Journal<'_> {
        Journal::new(self, Self::channels(), Locale::ENGLISH)
    }

    fn snapshot(session: &Session) -> Self {
        Self {
            plan: session.initial.clone(),
            records: session.history.clone(),
            conflicts: 0,
            reject: false,
            lose_reply: false,
            before_admission: None,
            answer_during_notification: None,
            receipts: session.receipts.clone(),
        }
    }
}

impl Storage for Memory {
    fn read(&self, _: &str) -> Result<Session, Message> {
        let mut s = Session::restore(self.plan.clone(), self.records.clone())?;
        s.receipts = self.receipts.clone();
        Ok(s)
    }

    fn sync(&self, _: &str, session: &mut Session) -> Result<(), Message> {
        let records = self
            .records
            .get(session.history.len()..)
            .ok_or("history shrank")?;
        session.extend(records.to_vec())?;
        session.restore_deliveries(self.receipts.clone())
    }

    fn receipt(&mut self, id: &str, key: &str, delivery: &Delivery) -> Result<(), Message> {
        if let Some(text) = self.answer_during_notification.take() {
            let mut other = self.read(id)?;
            let request_id = other
                .state
                .requests()
                .keys()
                .next()
                .ok_or("no pending request")?
                .clone();
            other.apply(
                &mut self.journal(),
                id,
                Event::Answer {
                    request_id,
                    answer: crate::app::Answer::Text(text),
                },
                other.time(),
            )?;
        }

        if self.receipts.insert(key.into(), delivery.clone()).is_some() {
            return Err("duplicate notification".into());
        }
        Ok(())
    }

    fn append(
        &mut self,
        _: &str,
        commit: crate::app::Commit<'_>,
        check: WriteCheck<'_>,
    ) -> Result<(), WriteError> {
        let r = commit.record;
        if matches!(r.event, Event::Admit { .. })
            && let Some(race) = self.before_admission.take()
        {
            match race {
                BeforeAdmission::Switch => {
                    let mut peer = self.read("simulation")?;
                    let event = switch_to(&peer, "go", "claude");
                    peer.apply(&mut self.journal(), "simulation", event, r.time)
                        .map_err(Message::from)?;
                }
                BeforeAdmission::Interrupt(signal) => signal.set(true),
                BeforeAdmission::Failure => {
                    return Err(WriteError::Storage("admission not saved".into()));
                }
                BeforeAdmission::Pause | BeforeAdmission::Stop => {
                    let event = if matches!(race, BeforeAdmission::Pause) {
                        Event::Pause
                    } else {
                        Event::Stop
                    };
                    let mut client = self.read("simulation")?;
                    client
                        .apply(&mut self.journal(), "simulation", event, r.time)
                        .map_err(Message::from)?;
                }
            }
        }

        if self.reject {
            return Err(WriteError::Storage("write refused".into()));
        }
        if commit.before.history.len() != self.records.len() {
            self.conflicts += 1;
            return Err(WriteError::Conflict(
                "another client moved the cursor".into(),
            ));
        }
        if let WriteCheck::Scope(validate) = &check {
            validate()?;
        }
        if let WriteCheck::Interrupt(interrupted) = check
            && interrupted()
        {
            return Err(WriteError::Interrupted);
        }
        self.records.push(r.clone());
        if std::mem::take(&mut self.lose_reply) {
            return Err(WriteError::Storage("lost append reply".into()));
        }
        Ok(())
    }
}

fn missing_output() -> crate::app::events::Timeline<'static> {
    crate::app::events::Timeline {
        run: "run",
        live: false,
        open: |_, _, _| Err("no materials".into()),
    }
}

// Exercise the schema shipped by get, including the same outer envelope as the CLI.
fn public(command: &str, data: impl serde::Serialize) -> Result<Value, Message> {
    let schema = crate::app::schema::result(command).ok_or("missing result schema")?;
    let mut result =
        json!({"version":crate::app::JSON_VERSION,"command":command,"runId":"run","data":data});
    crate::app::schema::compact_plans(command, &mut result["data"]);
    jsonschema::validator_for(&schema)
        .map_err(|e| e.to_string())?
        .validate(&result)
        .map_err(|e| format!("{command} {}: {e}", e.instance_path()))?;
    Ok(result["data"].clone())
}
