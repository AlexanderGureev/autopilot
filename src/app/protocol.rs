use schemars::JsonSchema;
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{MapAccess, Visitor},
};
use std::fmt;

use crate::core::{Action, Diagnostics, Event, Feedback, Map, Operation, Outcome, Turn, Values};
use serde_json::Value;

pub(crate) const RESPONSE: usize = 8 * 1024 * 1024;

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
    inputs: Values,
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

// Keep pairs until the complete JSON has been decoded. An error raised
// inside an untagged alternative would lose the reason for a duplicate.
#[derive(Deserialize)]
#[serde(untagged)]
enum Field {
    Number(serde_json::Number),
    Object(#[serde(deserialize_with = "pairs")] Vec<(String, Field)>),
    Array(Vec<Field>),
    Text(String),
    Bool(bool),
    Null,
}

fn pairs<'de, D: Deserializer<'de>>(decoder: D) -> Result<Vec<(String, Field)>, D::Error> {
    struct Object;

    impl<'de> Visitor<'de> for Object {
        type Value = Vec<(String, Field)>;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("JSON object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut fields = Vec::new();
            while let Some(pair) = map.next_entry()? {
                fields.push(pair);
            }
            Ok(fields)
        }
    }

    decoder.deserialize_map(Object)
}

impl Field {
    fn checked(self) -> Result<Value, String> {
        Ok(match self {
            Field::Number(n) => Value::Number(n),
            Field::Bool(b) => Value::Bool(b),
            Field::Text(s) => Value::String(s),
            Field::Null => Value::Null,
            Field::Array(items) => Value::Array(
                items
                    .into_iter()
                    .map(Self::checked)
                    .collect::<Result<_, _>>()?,
            ),
            Field::Object(fields) => {
                let mut object = serde_json::Map::new();
                for (key, field) in fields {
                    if object.insert(key, field.checked()?).is_some() {
                        return Err("duplicate JSON field".into());
                    }
                }
                Value::Object(object)
            }
        })
    }
}

pub(crate) fn object(text: &str) -> Result<Value, String> {
    let mut decoder = serde_json::Deserializer::from_str(text);
    let fields = pairs(&mut decoder).map_err(|_| "malformed JSON object")?;
    decoder.end().map_err(|_| "unexpected trailing JSON")?;
    Field::Object(fields).checked()
}

pub(crate) fn request(workspace: &str, run_id: &str, action: &Action) -> Option<Vec<u8>> {
    let operation = &action.assignment.operation;

    if !matches!(
        operation,
        Operation::External { .. } | Operation::Agent { .. }
    ) {
        return None;
    }

    let data = Request {
        version: 1,
        run_id,
        job_id: &action.job_id,
        node_id: &action.node_id,
        attempt_id: &action.attempt_id,
        workspace,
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
            .map(|(k, v)| (k.clone(), v.value.clone()))
            .collect(),
    };

    Some(serde_json::to_vec(&data).expect("request consists of JSON values"))
}

fn parse(text: &str) -> Result<Outcome, String> {
    let value = object(text).map_err(|e| format!("expected one external response: {e}"))?;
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
        Response::Completed { message, outputs } => Outcome::Completed { message, outputs },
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
                Some(code) => format!("процесс завершился с кодом {code}"),
                None => "процесс завершился без кода выхода".into(),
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
