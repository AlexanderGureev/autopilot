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
