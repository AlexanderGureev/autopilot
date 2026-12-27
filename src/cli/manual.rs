// The guide, command notes and example instructions are documents. They live in
// locales/ as whole texts, unlike the phrases that the code composes.
use serde_json::Value;

use crate::app::Map;
use crate::locale::{Language, Locale};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Reference {
    shared: Map<String>,
    commands: Map<Value>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Example {
    #[serde(default)]
    pub story: Option<Story>,
    #[serde(default)]
    pub steps: Map<String>,
    pub purpose: String,
    pub instructions: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Story {
    pub task: String,
    pub flow: String,
    pub result: String,
    pub exercise: String,
    #[serde(default)]
    pub guide: Option<String>,
}

pub(super) struct Manual {
    pub guide: &'static str,
    reference: &'static str,
    examples: &'static str,
}

const ENGLISH: Manual = Manual {
    guide: include_str!("../../locales/en/guide.txt"),
    reference: include_str!("../../locales/en/commands.toml"),
    examples: include_str!("../../locales/en/examples.toml"),
};

const RUSSIAN: Manual = Manual {
    guide: include_str!("../../locales/ru/guide.txt"),
    reference: include_str!("../../locales/ru/commands.toml"),
    examples: include_str!("../../locales/ru/examples.toml"),
};

impl Manual {
    pub fn new(locale: &Locale) -> &'static Self {
        match locale.language() {
            Language::English => &ENGLISH,
            Language::Russian => &RUSSIAN,
        }
    }

    pub fn examples(&self) -> Map<Example> {
        toml::from_str(self.examples).expect("checked examples")
    }

    pub fn notes(&self, values: &[(&str, &str)]) -> Notes {
        let Reference {
            mut shared,
            mut commands,
        } = toml::from_str(self.reference).expect("checked reference");
        for (key, value) in values {
            shared.insert((*key).into(), (*value).into());
        }
        for note in commands.values_mut() {
            fill(note, &shared);
        }
        Notes { shared, commands }
    }
}

pub(super) struct Notes {
    shared: Map<String>,
    commands: Map<Value>,
}

impl Notes {
    pub fn shared(&self, key: &str) -> &str {
        &self.shared[key]
    }

    pub fn command(&self, topic: &str) -> &Value {
        let topic = match topic {
            // One reference serves the whole dialogue with the owner.
            "inbox" | "show" => "answer",
            other => other,
        };
        &self.commands[topic]
    }
}

fn fill(value: &mut Value, shared: &Map<String>) {
    match value {
        Value::String(text) => {
            for (key, value) in shared {
                *text = text.replace(&format!("{{{{{key}}}}}"), value);
            }
        }
        Value::Object(fields) => fields.values_mut().for_each(|v| fill(v, shared)),
        _ => {}
    }
}
