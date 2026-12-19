use crate::core::Rejection;

#[derive(Debug)]
pub(crate) enum Error {
    Interrupted,
    Request(String),
    Project(String),
    Stale,
    Conflict(String),
    MissingTool(String),
    WaitTimeout(String),
    Git(String),
    Io(String),
    Storage(String),
    Runtime(String),
    Build(String),
}

impl Error {
    pub fn io(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }

    pub fn build(error: std::io::Error) -> Self {
        Self::Build(error.to_string())
    }
}

impl From<Rejection> for Error {
    fn from(error: Rejection) -> Self {
        match error {
            Rejection::Request(message) => Self::Request(message),
            Rejection::Project(message) => Self::Project(message),
            Rejection::Stale => Self::Stale,
            Rejection::Conflict => Self::Conflict("Изменилась версия запуска".into()),
        }
    }
}

// Only the storage adapter can report a failed compare-and-swap.
pub(crate) enum WriteError {
    Interrupted,
    Conflict(String),
    Storage(String),
}

impl From<String> for WriteError {
    fn from(message: String) -> Self {
        Self::Storage(message)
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

impl From<Error> for String {
    fn from(error: Error) -> Self {
        match error {
            Error::Interrupted => "Операция прервана до записи".into(),
            Error::WaitTimeout(message)
            | Error::Request(message)
            | Error::Project(message)
            | Error::Conflict(message)
            | Error::Storage(message)
            | Error::Io(message)
            | Error::Git(message)
            | Error::MissingTool(message)
            | Error::Build(message)
            | Error::Runtime(message) => message,
            Error::Stale => "Устаревший запрос".into(),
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
