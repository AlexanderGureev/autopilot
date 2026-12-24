// The language of the interface. Rules and adapters return messages, and only
// the edge that talks to a person renders them here.
use std::collections::HashMap;
use std::rc::Rc;

use crate::message::{Message, Phrase, msg};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Language {
    #[default]
    English,
    Russian,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum Translation {
    Text(String),
    // One, few and many, in the order of Language::form.
    Forms([String; 3]),
}

#[derive(Clone, Default)]
pub(crate) struct Locale {
    language: Language,
    phrases: Option<Rc<HashMap<String, Translation>>>,
}

impl Language {
    fn form(value: u64) -> usize {
        match (value % 10, value % 100) {
            (_, 11..=14) => 2,
            (1, _) => 0,
            (2..=4, _) => 1,
            _ => 2,
        }
    }
}

impl Locale {
    pub const ENGLISH: Self = Self {
        language: Language::English,
        phrases: None,
    };

    // The catalog is part of the binary and tools/check has read it.
    pub fn russian() -> Self {
        let phrases = toml::from_str(include_str!("../locales/ru/messages.toml"));
        Self {
            language: Language::Russian,
            phrases: Some(Rc::new(phrases.expect("checked catalog"))),
        }
    }

    // AUTOPILOT_LANG is the only switch. Children inherit it.
    pub fn select(name: Option<&str>) -> Result<Self, Message> {
        match name {
            None | Some("" | "en") => Ok(Self::ENGLISH),
            Some("ru") => Ok(Self::russian()),
            Some(name) => Err(msg!(
                "Unsupported AUTOPILOT_LANG {name}. Use en or ru",
                name = format!("{name:?}")
            )),
        }
    }

    pub fn language(&self) -> Language {
        self.language
    }

    pub fn text(&self, message: &Message) -> String {
        message.render(&|phrase| self.template(phrase))
    }

    // The argument parser keeps its own English text.
    pub fn phrase<'a>(&'a self, english: &'a str) -> &'a str {
        match self.phrases.as_ref().and_then(|p| p.get(english)) {
            Some(Translation::Text(text)) => text,
            _ => english,
        }
    }

    fn template<'a>(&'a self, phrase: &'a Phrase) -> &'a str {
        let known = self.phrases.as_ref().and_then(|p| p.get(phrase.template));
        match (known, phrase.count) {
            (Some(Translation::Text(text)), _) => text,
            (Some(Translation::Forms(forms)), Some(count)) => &forms[Language::form(count.value)],
            _ => phrase.english(),
        }
    }
}

// Render at once: tr!(locale, "Run {id} is closed", id)
macro_rules! tr {
    ($locale:expr, $($message:tt)+) => {
        $locale.text(&$crate::message::msg!($($message)+))
    };
}

pub(crate) use tr;
