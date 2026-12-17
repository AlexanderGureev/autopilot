use schemars::JsonSchema;
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, MapAccess, Visitor},
};
use std::fmt;

use crate::core::{
    Action, Diagnostics, Event, Feedback, Map, Operation, Outcome, Plan, Turn, Values,
};
use serde_json::Value;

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
        #[serde(default, deserialize_with = "unique_object")]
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

// Value and BTreeMap normally keep the last occurrence of a duplicate key.
// Check each map, including maps inside arrays, before that information is lost.
fn unique_object<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Values, D::Error> {
    #[derive(Deserialize, Serialize)]
    #[serde(untagged)]
    enum Field {
        Number(serde_json::Number),
        Object(#[serde(deserialize_with = "unique_object")] Values),
        Array(Vec<Field>),
        Text(String),
        Bool(bool),
        Null,
    }

    struct Object;

    impl<'de> Visitor<'de> for Object {
        type Value = Values;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("object with unique keys")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Values, A::Error> {
            let mut result = Values::new();

            while let Some((key, value)) = map.next_entry::<String, Field>()? {
                if result.contains_key(&key) {
                    return Err(de::Error::custom(format!("duplicate key {key}")));
                }

                result.insert(key, serde_json::to_value(value).map_err(de::Error::custom)?);
            }

            Ok(result)
        }
    }

    deserializer.deserialize_map(Object)
}

pub(crate) fn object(text: &str) -> Result<Value, String> {
    let mut decoder = serde_json::Deserializer::from_str(text);
    let items = unique_object(&mut decoder).map_err(|e| format!("provider JSON: {e}"))?;
    decoder.end().map_err(|e| format!("provider JSON: {e}"))?;
    Ok(Value::Object(items.into_iter().collect()))
}

pub(crate) fn request(plan: &Plan, run_id: &str, action: &Action) -> Option<Vec<u8>> {
    let operation = &plan.definitions[&plan.nodes[&action.node_id].uses].operation;

    if !matches!(
        operation,
        Operation::External { .. } | Operation::Agent { .. }
    ) {
        return None;
    }

    let data = Request {
        version: 1,
        run_id,
        job_id: plan.job(&action.node_id),
        node_id: &action.node_id,
        attempt_id: &action.attempt_id,
        workspace: &plan.workspace,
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
    let response = serde_json::from_str::<Response>(text)
        .map_err(|e| format!("expected one external response: {e}"))?;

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
