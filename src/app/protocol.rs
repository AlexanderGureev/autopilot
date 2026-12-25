pub(crate) use crate::core::json_located;
use crate::core::{Action, Diagnostics, Event, Feedback, Map, Operation, Outcome, Turn, Values};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub(crate) const RESPONSE: usize = 8 * 1024 * 1024;

// Only this address crosses the private launcher boundary for a resume check.
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TurnAddress {
    pub run_id: String,
    pub job_id: String,
    pub node_id: String,
    pub attempt_id: String,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schemars(extend("not"={"required":["answer","repair"]}))]
pub(crate) struct Request<'a> {
    #[schemars(range(min = 1, max = 1))]
    version: u8,
    run_id: &'a str,
    job_id: &'a str,
    node_id: &'a str,
    attempt_id: &'a str,
    workspace: &'a str,
    /// Fresh workspace-relative directory for local artifact outputs only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "String", regex(pattern = r"^\.?[a-zA-Z0-9_-]+$"))]
    pub artifact_dir: Option<String>,
    inputs: Map<&'a Value>,
    #[serde(flatten)]
    continuation: Continuation<'a>,
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
enum Continuation<'a> {
    Initial {},
    Answer {
        #[serde(rename = "requestId")]
        request_id: &'a str,
        answer: &'a str,
    },
    Repair {
        #[serde(rename = "previousOutputs")]
        previous_outputs: Map<Previous<'a>>,
        #[schemars(length(min = 1))]
        repair: &'a [Feedback],
    },
}

#[derive(Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Previous<'a> {
    revision: u64,
    value: &'a Value,
}

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "status", rename_all = "lowercase", deny_unknown_fields)]
pub(crate) enum Response {
    Completed {
        #[schemars(regex(pattern = r"\S"))]
        message: String,
        #[serde(default)]
        #[schemars(with = "Values")]
        outputs: Values,
    },
    Blocked {
        #[schemars(regex(pattern = r"\S"))]
        message: String,
    },
    Failed {
        #[schemars(regex(pattern = r"\S"))]
        message: String,
    },
}

// The provider may wrap { status, outputs } in both a result and a response.
const PROVIDER_LAYERS: usize = 4;

pub(crate) fn packet(text: &str) -> Result<Value, String> {
    crate::core::json_with_envelope(text, PROVIDER_LAYERS)
}

pub(crate) fn object(text: &str) -> Result<Value, String> {
    object_with_envelope(text, PROVIDER_LAYERS)
}

pub(crate) fn object_with_envelope(text: &str, layers: usize) -> Result<Value, String> {
    let value = crate::core::json_with_envelope(text, layers)?;
    if !value.is_object() {
        return Err("expected JSON object".into());
    }
    Ok(value)
}

pub(crate) fn artifact_dir(run: &str, action: &Action) -> Option<String> {
    // Commands have no output ports. Git captures from its worktree.
    if action.work.is_some() {
        return None;
    }
    artifact_ports(action).next()?;
    let key = super::receipt::key(&format!("{run}/{}", action.attempt_id));
    Some(format!(".autopilot-artifacts-{key}"))
}

pub(crate) fn artifact_ports(action: &Action) -> impl Iterator<Item = &String> {
    action
        .assignment
        .outputs
        .iter()
        .filter(|(_, schema)| schema["format"] == "artifact")
        .map(|(port, _)| port)
}

// Only publish revisions after every file has been captured. The engine
// validates the complete set of ports and their JSON types.
pub(crate) fn capture<'a>(
    event: &mut Event,
    ports: impl Iterator<Item = &'a String>,
    mut save: impl FnMut(&str, &str) -> std::io::Result<String>,
) {
    let Event::Finished {
        attempt_id,
        outcome,
        diagnostics,
    } = event
    else {
        return;
    };
    let Outcome::Completed { outputs, .. } = outcome else {
        return;
    };

    let mut revisions = Map::new();
    for port in ports {
        if let Some(path) = outputs.get(port).and_then(Value::as_str) {
            match save(port, path) {
                Ok(hash) => {
                    revisions.insert(port.clone(), hash);
                }
                Err(e) => {
                    *outcome = Outcome::Failed {
                        message: format!("{attempt_id}: capture artifact {port}: {e}"),
                    };
                    return;
                }
            }
        }
    }
    diagnostics.artifacts = revisions;
}

pub(crate) fn request<'a>(
    workspace: &'a str,
    run_id: &'a str,
    action: &'a Action,
) -> Option<Request<'a>> {
    let operation = &action.assignment.operation;

    if !matches!(
        operation,
        Operation::External { .. } | Operation::Agent { .. }
    ) {
        return None;
    }

    Some(Request {
        version: 1,
        run_id,
        job_id: &action.job_id,
        node_id: &action.node_id,
        attempt_id: &action.attempt_id,
        workspace,
        artifact_dir: artifact_dir(run_id, action),
        continuation: match &action.turn {
            Turn::Answer { request_id, answer } => Continuation::Answer { request_id, answer },
            Turn::Initial => Continuation::Initial {},
            Turn::Repair {
                previous_outputs,
                repair,
            } => Continuation::Repair {
                previous_outputs: previous_outputs
                    .iter()
                    .map(|(port, m)| {
                        (
                            port.clone(),
                            Previous {
                                revision: m.version,
                                value: &m.value,
                            },
                        )
                    })
                    .collect(),
                repair,
            },
        },
        inputs: action
            .inputs
            .iter()
            .map(|(k, v)| (k.clone(), &v.value))
            .collect(),
    })
}

pub(crate) fn parse(text: &str) -> Result<Outcome, String> {
    let value = crate::core::json_with_envelope(text, 2)
        .map_err(|e| format!("expected one external response: {e}"))?;
    response(value)
}

pub(crate) fn response(mut value: Value) -> Result<Outcome, String> {
    if !value.is_object() {
        return Err("expected one external response: expected JSON object".into());
    }
    // The port values were decoded exactly once. Let Serde
    // check the envelope (including the presence and type of outputs) without
    // feeding arbitrary keys or high precision numbers through it again.
    let ports = value
        .get_mut("outputs")
        .and_then(Value::as_object_mut)
        .map(std::mem::take);
    let response = serde_json::from_value::<Response>(value)
        .map_err(|_| "expected one external response: unknown variant or invalid fields")?;

    let message = match &response {
        Response::Completed { message, .. }
        | Response::Failed { message }
        | Response::Blocked { message } => message,
    };

    if message.trim().is_empty() {
        return Err("expected nonempty external message".into());
    }

    Ok(match response {
        Response::Completed {
            message,
            mut outputs,
        } => {
            outputs.extend(ports.into_iter().flatten());
            Outcome::Completed { message, outputs }
        }
        Response::Failed { message } => Outcome::Failed { message },
        Response::Blocked { message } => Outcome::Blocked { message },
    })
}

pub(crate) fn finished(
    attempt_id: String,
    external: bool,
    mut diagnostics: Diagnostics,
    error: Option<String>,
) -> Event {
    let outcome = if let Some(message) = error {
        Outcome::Failed { message }
    } else if diagnostics.exit_code != Some(0) {
        Outcome::Failed {
            message: match diagnostics.exit_code {
                Some(code) => format!("the process exited with code {code}"),
                None => "the process ended without an exit code".into(),
            },
        }
    } else if external {
        parse(&diagnostics.stdout).unwrap_or_else(|message| Outcome::Failed { message })
    } else {
        Outcome::Completed {
            message: "exit 0".into(),
            outputs: Values::new(),
        }
    };

    if external {
        diagnostics.stdout.clear();
    }

    Event::Finished {
        attempt_id,
        outcome,
        diagnostics,
    }
}
