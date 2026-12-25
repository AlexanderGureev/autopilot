use crate::app::{
    Action, Answer, Diagnostics, Error, Event, Map, Operation, Outcome, Plan, ProgramStart,
    RequestKind, Session, protocol,
};
use crate::message::Message;
use schemars::{JsonSchema, generate::SchemaSettings};
use serde_json::{Value, json};
use std::collections::VecDeque;

#[derive(JsonSchema)]
#[schemars(untagged, deny_unknown_fields)]
pub(super) enum Entry {
    Command {
        #[schemars(range(min = i32::MIN, max = i32::MAX))]
        exit: i32,
        #[schemars(default)]
        stdout: String,
        #[schemars(default, rename = "delayMs", range(min = 0, max = u64::MAX))]
        delay_ms: u64,
    },
    Response {
        #[schemars(with = "protocol::Response")]
        response: Outcome,
        #[schemars(default, rename = "delayMs", range(min = 0, max = u64::MAX))]
        delay_ms: u64,
    },
    Decision {
        #[schemars(extend("properties" = {"text": {"pattern": r"\S"}}))]
        answer: Answer,
    },
}

pub(crate) fn schema() -> Value {
    let entry = SchemaSettings::draft2020_12()
        .with(|settings| settings.inline_subschemas = true)
        .into_generator()
        .into_root_schema_for::<Entry>();
    json!({
        "type":"object", "additionalProperties":false, "required":["format","nodes"],
        "properties":{
            "format":{"const":1},
            "nodes":{"type":"object","additionalProperties":{"type":"array","items":entry}}
        }
    })
}

impl Entry {
    fn parse(mut value: Value, operation: &Operation) -> Result<Self, Message> {
        let fields = value.as_object_mut().ok_or("expected an object")?;
        let entry = if let Some(answer) = fields.remove("answer") {
            let compatible = match operation {
                Operation::Approval => answer.is_string(),
                Operation::External { .. } | Operation::Agent { .. } => answer["text"]
                    .as_str()
                    .is_some_and(|text| !text.trim().is_empty()),
                _ => false,
            };
            if !compatible {
                return Err("expected a compatible, nonempty answer".into());
            }
            let answer = serde_json::from_value(answer).map_err(|_| "invalid answer")?;
            Self::Decision { answer }
        } else {
            let delay_ms = match fields.remove("delayMs") {
                Some(ms) => ms.as_u64().ok_or("expected unsigned integer delayMs")?,
                None => 0,
            };

            match operation {
                Operation::Command { .. } => {
                    let exit = fields
                        .remove("exit")
                        .and_then(|code| code.as_i64())
                        .and_then(|code| i32::try_from(code).ok())
                        .ok_or("expected integer exit")?;
                    let stdout = match fields.remove("stdout") {
                        Some(Value::String(text)) => text,
                        None => String::new(),
                        _ => return Err("expected string stdout".into()),
                    };
                    Self::Command {
                        exit,
                        stdout,
                        delay_ms,
                    }
                }
                Operation::External { .. } | Operation::Agent { .. } => {
                    let response =
                        protocol::response(fields.remove("response").ok_or("expected response")?)?;
                    Self::Response { response, delay_ms }
                }
                _ => return Err("expected approval decision".into()),
            }
        };

        if !fields.is_empty() {
            return Err("unexpected fields in entry".into());
        }
        Ok(entry)
    }
}

pub(super) type Answers = Map<VecDeque<(usize, Entry)>>;

pub(super) fn parse(text: &str, plan: &Plan) -> Result<Answers, Message> {
    // Four containers around a response, plus response and outputs.
    let mut file = protocol::json_located(text, 6, |path| {
        let reason = "duplicate JSON field";
        match path {
            [key, Value::String(id), tail @ ..] if key == "nodes" => {
                if let Some(Value::Number(i)) = tail.first() {
                    format!("{id:?}[{i}]: {reason}")
                } else {
                    format!("{id:?}: {reason}")
                }
            }
            _ => reason.into(),
        }
    })?;
    if file["format"] != 1 || file.as_object().is_none_or(|fields| fields.len() != 2) {
        return Err("expected format 1 and nodes".into());
    }
    let nodes = file["nodes"]
        .as_object_mut()
        .ok_or("expected nodes object")?;
    let mut answers = Map::new();

    for (id, values) in nodes {
        let op = if let Some(node) = plan.nodes.get(id) {
            let op = &plan.definitions[&node.uses].operation;
            if plan.is_call(id) || !op.is_program() && !matches!(op, Operation::Approval) {
                return Err(format!("{id}: expected a program or approval node").into());
            }
            op
        } else if let Some((_, template, _)) = plan.dynamic_template(id) {
            &plan.definitions[&template.uses].operation
        } else {
            return Err(format!("unknown node {id:?}").into());
        };

        let values = values
            .as_array_mut()
            .ok_or_else(|| format!("{id}: expected array"))?;
        let mut entries = VecDeque::new();
        for (i, value) in values.iter_mut().enumerate() {
            let entry = Entry::parse(value.take(), op)
                .map_err(|e| format!("{id}[{i}]: {}", e.english()))?;
            entries.push_back((i, entry));
        }
        answers.insert(id.clone(), entries);
    }
    Ok(answers)
}

pub(super) fn diagnostics(delay: u64, exit: i32, stdout: String) -> Diagnostics {
    Diagnostics {
        program_start: Some(ProgramStart::Confirmed),
        group_stopped: Some(true),
        duration_ms: delay,
        exit_code: Some(exit),
        stdout,
        ..Default::default()
    }
}

pub(super) fn program(answers: &mut Answers, action: &Action) -> Option<(u64, Event)> {
    let (_, entry) = answers
        .get_mut(&action.node_id)?
        .pop_front_if(|(_, entry)| !matches!(entry, Entry::Decision { .. }))?;
    let attempt = &action.attempt_id;
    match entry {
        Entry::Command {
            exit,
            stdout,
            delay_ms,
        } => {
            let diagnostics = diagnostics(delay_ms, exit, stdout);
            let event = protocol::finished(attempt.clone(), false, diagnostics, None);
            Some((delay_ms, event))
        }
        Entry::Response { response, delay_ms } => {
            let mut diagnostics = diagnostics(delay_ms, 0, String::new());
            if action.reuse.is_some() {
                diagnostics.program_start = None;
                diagnostics.exit_code = None;
            }
            if action.assignment.provider().is_some() {
                diagnostics.agent_fact = Some(crate::app::AgentFact::Response);
                diagnostics.session = Some(
                    action
                        .session
                        .clone()
                        .unwrap_or_else(|| format!("session-{attempt}")),
                );
            }
            let mut event = Event::Finished {
                attempt_id: attempt.clone(),
                outcome: response,
                diagnostics,
            };
            protocol::capture(&mut event, action.artifact_ports(), |port, path| {
                crate::app::materials::relative_file(path)?;
                Ok(format!("preview:{attempt}:{port}"))
            });
            Some((delay_ms, event))
        }
        Entry::Decision { .. } => unreachable!(),
    }
}

pub(super) fn question(session: &Session) -> Option<&crate::app::Request> {
    session.state.requests().values().min_by_key(|q| &q.node_id)
}

pub(super) fn next(
    answers: &mut Answers,
    session: &Session,
    missing: Option<&str>,
) -> Result<Option<Event>, Error> {
    if let Some(id) = missing {
        if let Some((i, _)) = answers.get(id).and_then(VecDeque::front) {
            return Err(Error::Request(
                format!("--answers: {id}[{i}]: expected program result").into(),
            ));
        }
        return Ok(None);
    }

    if session.exit_code() == 0 {
        for (id, entries) in answers {
            if let Some((i, _)) = entries.front() {
                return Err(Error::Request(
                    format!("--answers: {id}[{i}]: unused entry").into(),
                ));
            }
        }
        return Ok(None);
    }

    let Some(question) = question(session) else {
        return Ok(None);
    };
    if matches!(question.kind, RequestKind::Approval { retry: true, .. }) {
        return Ok(None);
    }

    let id = &question.node_id;
    let Some((i, entry)) = answers.get_mut(id).and_then(VecDeque::pop_front) else {
        return Ok(None);
    };
    let Entry::Decision { answer } = entry else {
        return Err(Error::Request(
            format!("--answers: {id}[{i}]: expected answer").into(),
        ));
    };
    Ok(Some(Event::Answer {
        request_id: question.request_id.clone(),
        answer,
    }))
}
