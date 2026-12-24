// Text for people. The English wording is canonical: the journal, JSON and
// comparisons use it. Only an interface renders a message in another language.
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Clone, Debug)]
pub(crate) enum Message {
    // Words of programs, agents, the owner and the system, technical diagnostics
    // and messages read back from the journal. They look the same everywhere.
    Verbatim(String),
    Phrase(Phrase),
    // Whole sentences or clauses, each translated on its own.
    Joined(&'static str, Vec<Message>),
}

#[derive(Clone, Debug)]
pub(crate) struct Phrase {
    // The catalogs are keyed by this template.
    pub template: &'static str,
    pub count: Option<Count>,
    pub args: Vec<(&'static str, Message)>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Count {
    pub value: u64,
    pub singular: &'static str,
}

impl Message {
    pub const fn fixed(template: &'static str) -> Self {
        Self::Phrase(Phrase {
            template,
            count: None,
            args: Vec::new(),
        })
    }

    pub fn sentences(parts: impl IntoIterator<Item = Self>) -> Self {
        Self::joined(" ", parts)
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Self::Verbatim(text) => text.is_empty(),
            Self::Phrase(_) => false,
            Self::Joined(_, parts) => parts.iter().all(Self::is_empty),
        }
    }

    // An absent part leaves no separator behind.
    pub fn joined(separator: &'static str, parts: impl IntoIterator<Item = Self>) -> Self {
        let parts = parts.into_iter().filter(|part| !part.is_empty());
        Self::Joined(separator, parts.collect())
    }

    // Name the place where a known problem was found.
    pub fn within(self, place: impl Into<Self>) -> Self {
        Self::joined(": ", [place.into(), self])
    }

    pub fn english(&self) -> String {
        self.render(&Phrase::english)
    }

    // The caller picks the wording of every phrase, nested ones included.
    pub fn render<'a>(&'a self, template: &impl Fn(&'a Phrase) -> &'a str) -> String {
        let mut text = String::new();
        self.write(template, &mut text);
        text
    }

    fn write<'a>(&'a self, template: &impl Fn(&'a Phrase) -> &'a str, out: &mut String) {
        match self {
            Self::Verbatim(text) => out.push_str(text),
            Self::Phrase(phrase) => phrase.fill(template, out),
            Self::Joined(separator, parts) => {
                for (i, part) in parts.iter().enumerate() {
                    if i != 0 {
                        out.push_str(separator);
                    }
                    part.write(template, out);
                }
            }
        }
    }
}

impl Phrase {
    pub fn english(&self) -> &str {
        match self.count {
            Some(count) if count.value == 1 => count.singular,
            _ => self.template,
        }
    }

    // {name} takes an argument, {{ and }} are braces.
    fn fill<'a>(&'a self, template: &impl Fn(&'a Phrase) -> &'a str, out: &mut String) {
        let mut rest = template(self);
        while let Some(at) = rest.find(['{', '}']) {
            out.push_str(&rest[..at]);
            let brace = &rest[at..=at];
            let tail = &rest[at + 1..];

            if let Some(tail) = tail.strip_prefix(brace) {
                out.push_str(brace);
                rest = tail;
                continue;
            }
            let (name, tail) = tail.split_once('}').expect("checked template");
            let arg = self.args.iter().find(|(key, _)| *key == name);
            arg.expect("checked template").1.write(template, out);
            rest = tail;
        }
        out.push_str(rest);
    }
}

// Display is deliberately absent. Every reader states whether it wants the
// canonical English text or the words of the selected locale.
pub(crate) trait Argument {
    fn argument(self) -> Message;
}

impl<T: std::fmt::Display> Argument for T {
    fn argument(self) -> Message {
        Message::Verbatim(self.to_string())
    }
}

impl Argument for Message {
    fn argument(self) -> Message {
        self
    }
}

impl Argument for &Message {
    fn argument(self) -> Message {
        self.clone()
    }
}

// The short form takes a reference to a variable that may be one already.
impl Argument for &&Message {
    fn argument(self) -> Message {
        (*self).clone()
    }
}

// Technical diagnostics are English in every locale and arrive as plain text.
impl From<String> for Message {
    fn from(text: String) -> Self {
        Self::Verbatim(text)
    }
}

impl From<&str> for Message {
    fn from(text: &str) -> Self {
        Self::Verbatim(text.into())
    }
}

// Filesystem helpers return io::Error. A message keeps its template inside one.
#[derive(Debug)]
struct Carried(Message);

impl std::fmt::Display for Carried {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.english())
    }
}

impl std::error::Error for Carried {}

impl From<Message> for std::io::Error {
    fn from(message: Message) -> Self {
        Self::other(Carried(message))
    }
}

impl From<std::io::Error> for Message {
    fn from(error: std::io::Error) -> Self {
        match error.get_ref().and_then(|e| e.downcast_ref::<Carried>()) {
            Some(Carried(message)) => message.clone(),
            None => Self::Verbatim(error.to_string()),
        }
    }
}

impl PartialEq for Message {
    fn eq(&self, other: &Self) -> bool {
        self.english() == other.english()
    }
}

impl Default for Message {
    fn default() -> Self {
        Self::Verbatim(String::new())
    }
}

impl Serialize for Message {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.english())
    }
}

impl<'de> Deserialize<'de> for Message {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::Verbatim)
    }
}

impl JsonSchema for Message {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Message".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        String::json_schema(generator)
    }
}

// msg!("Run {id} is closed", id)
// msg!("{n} task" | "{n} tasks", n = tasks.len())
//
// The first argument of the second form selects the plural. tools/locales.rs
// checks the names against the template and every template against the catalogs.
macro_rules! msg {
    ($template:literal) => {
        $crate::message::Message::fixed($template)
    };
    ($template:literal, $($name:ident $(= $value:expr)?),+ $(,)?) => {
        $crate::message::Message::Phrase($crate::message::Phrase {
            template: $template,
            count: None,
            args: vec![$((
                stringify!($name),
                $crate::message::Argument::argument($crate::message::msg!(@value $name $($value)?)),
            )),+],
        })
    };
    ($singular:literal | $plural:literal, $count:ident $(= $number:expr)?
        $(, $name:ident $(= $value:expr)?)* $(,)?) => {{
        let count = $crate::message::msg!(@count $count $($number)?);
        $crate::message::Message::Phrase($crate::message::Phrase {
            template: $plural,
            count: Some($crate::message::Count {
                value: count as u64,
                singular: $singular,
            }),
            args: vec![
                (stringify!($count), $crate::message::Argument::argument(count)),
                $((
                    stringify!($name),
                    $crate::message::Argument::argument($crate::message::msg!(@value $name $($value)?)),
                )),*
            ],
        })
    }};
    (@count $name:ident) => { $name };
    (@count $name:ident $value:expr) => { $value };
    (@value $name:ident) => { &$name };
    (@value $name:ident $value:expr) => { $value };
}

pub(crate) use msg;
