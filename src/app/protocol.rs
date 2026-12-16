use schemars::JsonSchema;
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, MapAccess, Visitor},
};
use std::fmt;

use crate::core::{Action, Diagnostics, Event, Operation, Outcome, Plan, Values};

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Request<'a> {
    #[schemars(range(min = 1, max = 1))]
    version: u8,
    run_id: &'a str,
    job_id: &'a str,
    node_id: &'a str,
    attempt_id: &'a str,
    workspace: &'a str,
    inputs: Values,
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

pub(crate) fn request(plan: &Plan, run_id: &str, action: &Action) -> Option<Vec<u8>> {
    let operation = &plan.definitions[&plan.nodes[&action.node_id].uses].operation;

    if !matches!(operation, Operation::External { .. }) {
        return None;
    }

    let data = Request {
        version: 1,
        run_id,
        job_id: &plan.job_id,
        node_id: &action.node_id,
        attempt_id: &action.attempt_id,
        workspace: &plan.workspace,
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
            message: format!("process exited with {:?}", diagnostics.exit_code),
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
