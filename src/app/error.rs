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
// The flags of the stream belong to the shell too, so they stay as they are.
pub(crate) fn write_stderr(text: &str) -> Result<(), String> {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use rustix::fs::{FileType, Mode, OFlags};
    use rustix::io::Errno;

    let output = std::io::stderr().lock();
    let kind = rustix::fs::fstat(&output).map_err(|e| e.to_string())?;
    // A pipe that is ready has room for this much. A socket promises one byte.
    let room = match FileType::from_raw_mode(kind.st_mode) {
        FileType::Socket => 1,
        _ => 512,
    };
    // A separate open description of the same terminal.
    let terminal = rustix::termios::ttyname(&output, Vec::new())
        .and_then(|name| {
            let flags = OFlags::WRONLY | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
            rustix::fs::open(name, flags, Mode::empty())
        })
        .ok();

    let mut rest = text.as_bytes();
    let mut limit = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    while !rest.is_empty() {
        match poll(&mut [PollFd::new(&output, PollFlags::OUT)], Some(&limit)) {
            Ok(0) => return Err("the reader does not take the output".into()),
            Ok(_) => {}
            Err(Errno::INTR) => continue,
            Err(e) => return Err(e.to_string()),
        }
        let portion = &rest[..rest.len().min(room)];
        let written = match &terminal {
            Some(terminal) => rustix::io::write(terminal, portion),
            None => rustix::io::write(&output, portion),
        };
        match written {
            Ok(count) => rest = &rest[count..],
            Err(Errno::INTR) => {}
            Err(e) => return Err(e.to_string()),
        }
        // Finish a line which a slow reader has already begun to take.
        limit.tv_nsec = 50_000_000;
    }
    Ok(())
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
