use crate::core::{ProjectError, ReferenceError, ReferenceKind, Rejection};
use crate::message::{Message, msg};

impl ReferenceError {
    pub fn message(&self) -> Message {
        let reason = match self.kind {
            ReferenceKind::Operation => msg!("Unknown operation or version"),
            ReferenceKind::Node => msg!("Unknown step"),
            ReferenceKind::Output => msg!("Unknown output"),
            ReferenceKind::Input => msg!("Unknown graph input"),
        };
        let mut parts = vec![
            format!("{} {}.{} —", self.file, self.node, self.field).into(),
            reason,
            format!("{:?}.", self.received).into(),
        ];

        if !self.available.is_empty() {
            let names: Vec<_> = self.available.iter().map(String::as_str).collect();
            parts.push(msg!("Choices — {names}", names = names.join(", ")));
        } else {
            parts.push(msg!("There are no choices."));
            if matches!(self.kind, ReferenceKind::Operation) {
                parts.push(msg!(
                    "Check [operations] in autopilot.toml or the saved list of built-in operations."
                ));
            }
        }
        Message::sentences(parts)
    }
}

impl From<ProjectError> for Message {
    fn from(error: ProjectError) -> Self {
        match error {
            ProjectError::Message(message) => message,
            ProjectError::Reference(reference) => reference.message(),
        }
    }
}

#[derive(Debug)]
pub(crate) enum Error {
    Interrupted,
    Request(Message),
    Project(ProjectError),
    Stale,
    Conflict(Message),
    MissingTool(Message),
    WaitTimeout(String),
    Git(Message),
    Io(Message),
    Storage(Message),
    Runtime(Message),
    Build(Message),
}

impl Error {
    pub fn project(message: Message) -> Self {
        Self::Project(message.into())
    }

    pub fn io(error: std::io::Error) -> Self {
        Self::Io(error.into())
    }

    pub fn build(error: std::io::Error) -> Self {
        Self::Build(error.into())
    }

    // Reading a source ends in one of these two ways.
    pub fn within(self, source: &str) -> Self {
        let place = msg!("Source {name}", name = source);
        match self {
            Self::Io(message) => Self::Io(message.within(place)),
            Self::Runtime(message) => Self::Runtime(message.within(place)),
            other => other,
        }
    }
}

impl From<Rejection> for Error {
    fn from(error: Rejection) -> Self {
        match error {
            Rejection::Request(message) => Self::Request(message),
            Rejection::Project(message) => Self::project(message),
            Rejection::Stale => Self::Stale,
            Rejection::Conflict => Self::Conflict(error.into()),
        }
    }
}

// Only the storage adapter can report a failed compare-and-swap.
pub(crate) enum WriteError {
    Interrupted,
    Conflict(Message),
    Storage(Message),
}

impl From<Message> for WriteError {
    fn from(message: Message) -> Self {
        Self::Storage(message)
    }
}

impl From<String> for WriteError {
    fn from(message: String) -> Self {
        Self::Storage(message.into())
    }
}

impl From<WriteError> for Error {
    fn from(error: WriteError) -> Self {
        match error {
            WriteError::Interrupted => Self::Interrupted,
            WriteError::Conflict(message) => Self::Conflict(message),
            WriteError::Storage(message) => Self::Storage(message),
        }
    }
}

impl From<Error> for Message {
    fn from(error: Error) -> Self {
        match error {
            Error::Interrupted => msg!("The operation was interrupted before the write"),
            Error::Project(error) => error.into(),
            Error::WaitTimeout(id) => id.into(),
            Error::Request(message)
            | Error::Conflict(message)
            | Error::Storage(message)
            | Error::Io(message)
            | Error::Git(message)
            | Error::MissingTool(message)
            | Error::Build(message)
            | Error::Runtime(message) => message,
            Error::Stale => Rejection::Stale.into(),
        }
    }
}

// Diagnostics and terminal notifications share stderr. Never wait for a
// stopped reader, or let a broken pipe panic in the middle of a transition.
pub(crate) fn write_stderr(text: &str) -> Result<(), String> {
    use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
    use std::io::Write;

    let mut output = std::io::stderr().lock();
    let flags = fcntl_getfl(&output).map_err(|e| e.to_string())?;
    fcntl_setfl(&output, flags | OFlags::NONBLOCK).map_err(|e| e.to_string())?;
    let result = output.write_all(text.as_bytes());
    fcntl_setfl(&output, flags).map_err(|e| e.to_string())?;
    result.map_err(|e| e.to_string())
}

pub(crate) fn diagnostic(message: impl std::fmt::Display) {
    let mut text = message.to_string();
    text.retain(|c| c == '\n' || !c.is_control());
    if !text.ends_with('\n') {
        text.push('\n');
    }
    // An unavailable diagnostic stream cannot report its own failure.
    // Notification channels instead record the result of write_stderr.
    let _ = write_stderr(&text);
}
