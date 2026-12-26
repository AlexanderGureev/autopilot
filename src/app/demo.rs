//! Built-in projects and the subset that can run unattended offline.
mod catalog;
mod files;
use catalog::{Add, Demo, Inputs};
pub(crate) use catalog::{EXAMPLES, Example};

use super::{
    Build, Error, materials,
    runs::{self, Entry, Scope},
    view::RunState,
};
use crate::message::{Message, msg};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, File};
use std::path::{Path, PathBuf};

impl Add {
    fn keys(&self) -> &[&str] {
        match self {
            Self::Key(key) | Self::After(key, _) => std::slice::from_ref(key),
            Self::Remaining(keys) => keys,
        }
    }

    fn args<'a>(&'a self, jobs: &[(&str, &'a str)]) -> Result<Vec<&'a str>, Error> {
        Ok(match self {
            Self::Key(key) => vec!["add", key],
            Self::After(key, previous) => {
                let (_, id) = jobs
                    .iter()
                    .find(|(name, _)| name == previous)
                    .ok_or_else(|| {
                        Error::Request(msg!("Missing prerequisite {key}", key = previous))
                    })?;
                vec!["add", key, "--after", id]
            }
            Self::Remaining(_) => vec!["add", "--all"],
        })
    }
}

pub(crate) fn available() -> impl Iterator<Item = &'static Example> {
    EXAMPLES.iter().filter(|e| e.demo.is_some())
}

pub(crate) fn select(name: Option<&str>) -> Result<&'static Example, Error> {
    available()
        .find(|e| name.is_none_or(|name| name == e.name))
        .ok_or_else(|| {
            Error::Request(msg!(
                "Unknown demo {name}. See ap get demo",
                name = format!("{:?}", name.unwrap_or_default())
            ))
        })
}

impl Example {
    pub fn copy_name(&self) -> String {
        format!("autopilot-{}", self.name)
    }

    // In a fresh copy the queue assigns J1, J2, ... . A live import uses
    // the IDs returned by add, even for the very first dependency.
    pub fn commands(&self) -> Option<String> {
        let demo = self.demo.as_ref()?;
        let mut lines = Vec::new();
        let mut jobs = Vec::new();
        for add in demo.queue {
            let ids: Vec<_> = jobs
                .iter()
                .map(|(k, id): &(&str, String)| (*k, id.as_str()))
                .collect();
            lines.push(format!(
                "ap {}",
                add.args(&ids).expect("catalog order").join(" ")
            ));
            for &key in add.keys() {
                jobs.push((key, format!("J{}", jobs.len() + 1)));
            }
        }
        lines.extend(["ap plan".into(), "ap run".into()]);
        Some(lines.join("\n"))
    }
}

pub(crate) enum Io {
    Capture,
    Terminal { transfer: bool },
    Replace,
}

impl Io {
    pub fn transfer(&self) -> bool {
        matches!(self, Self::Replace | Self::Terminal { transfer: true })
    }
}

pub(crate) trait Host {
    fn build_id(&self) -> Result<Build, Error>;
    fn catalog_entries(&self) -> Result<Vec<Entry>, Error>;
    fn create(&self, root: &Path, files: &[(&str, &str)]) -> std::io::Result<()>;
    fn invoke(
        &self,
        root: &Path,
        owner: Option<&Entry>,
        args: &[&str],
        io: Io,
    ) -> Result<(u8, String), Error>;
}

pub(crate) struct Gallery<'a> {
    host: &'a dyn Host,
    build: Build,
    interrupted: &'a dyn Fn() -> bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    pub state: RunState,
    pub live: bool,
    pub counts: Counts,
    pub attention: Vec<super::view::Progress>,

    pub jobs: Vec<Job>,
    #[serde(skip)]
    pub requirements: Requirements,
    revision: usize,
    cursor: usize,
}

#[derive(Deserialize)]
pub(crate) struct Counts {
    pub steps: super::view::StepCounts,
    pub repairs: super::Map<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Job {
    pub job_id: String,
    pub source: Option<Source>,
    pub progress: Option<super::view::Progress>,
    after: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct Source {
    pub key: String,
    revision: String,
}

pub(crate) enum Choice<'a> {
    Batch { json: bool },
    Open(Option<&'a Entry>),
    Plan,
    Confirm(&'a Entry),
}

#[derive(Default)]
pub(crate) struct Outputs {
    pub text: Vec<Message>,
    pub files: Vec<Artifact>,
}

pub(crate) struct Artifact {
    pub name: String,
    pub path: String,
    pub contents: Message,
}

pub(crate) enum PlanAction {
    Start,
    ReviewCancellation,
    ReadOnly,
}

pub(crate) enum Action {
    Plan {
        entry: Entry,
        text: String,
        plan: Value,
        action: PlanAction,
        changed: bool,
    },
    Incomplete(Entry, Status),
    Result(Entry),
    Launch(Entry, Command),
}

#[derive(Clone, Copy)]
pub(crate) enum Command {
    Start,
    Watch,
    Resume,
    Cancel,
    Clean,
}

fn bad_reply(error: impl std::fmt::Display) -> Error {
    Error::Runtime(msg!(
        "Could not read the CLI reply. {error}",
        error = error.to_string()
    ))
}

fn occupied(path: &Path) -> Error {
    Error::Request(msg!(
        "Keep your files in {path} safe. Choose a free directory for a copy or restore the original demo files and permissions.",
        path = path.display()
    ))
}

fn changed() -> Error {
    Error::Conflict(msg!("The selection has changed. Check the current run."))
}

fn failure(code: u8, data: &Value) -> Error {
    let error = &data["error"];
    let reason = Message::from(error["message"].as_str().unwrap_or("invalid CLI reply"));
    match error["code"].as_str() {
        Some("build") => Error::Build(reason),
        Some("missing_tool") => Error::MissingTool(reason),
        Some("version_conflict") => Error::Conflict(reason),
        Some("storage") => Error::Storage(reason),
        Some("io") => Error::Io(reason),
        Some("git") => Error::Git(reason),
        Some("invalid_project") => Error::project(reason),
        _ if code == 2 => Error::Request(reason),
        _ => Error::Runtime(reason),
    }
}

fn directory(example: &Example) -> Result<PathBuf, Error> {
    let path =
        super::local(&format!("share/autopilot/demos/{}", example.name)).map_err(Error::io)?;
    let state = super::local("state/autopilot").map_err(Error::io)?;
    if path.starts_with(&state) || state.starts_with(&path) {
        return Err(Error::Request(msg!(
            "Choose separate XDG data and state directories."
        )));
    }
    Ok(path)
}

fn project(base: &Path, build: &Build) -> PathBuf {
    base.join(format!("{}-{}", build.version, build.sha256))
}

impl<'a> Gallery<'a> {
    pub fn new(host: &'a dyn Host, interrupted: &'a dyn Fn() -> bool) -> Result<Self, Error> {
        Ok(Self {
            host,
            build: host.build_id()?,
            interrupted,
        })
    }

    pub fn history(&self, example: &Example) -> Result<Vec<Entry>, Error> {
        let base = directory(example)?;
        let mut entries = self.host.catalog_entries()?;
        entries.retain(|entry| {
            let a = &entry.address;
            matches!(a.scope, Scope::Local) && project(&base, &a.build) == Path::new(&a.workspace)
        });
        Ok(entries)
    }

    pub fn current(&self, example: &Example) -> Result<Option<Entry>, Error> {
        let entries = self.history(example)?;
        Ok(entries
            .iter()
            .find(|e| !e.closed)
            .or(entries.first())
            .cloned())
    }

    fn json(&self, root: &Path, owner: Option<&Entry>, args: &[&str]) -> Result<Value, Error> {
        let mut args = args.to_vec();
        args.push("--json");
        let (code, text) = self.host.invoke(root, owner, &args, Io::Capture)?;
        let reply: Value = serde_json::from_str(&text).map_err(|_| bad_reply(text.trim()))?;
        if code != 0 {
            return Err(failure(code, &reply));
        }
        Ok(reply)
    }

    fn requirements(&self, example: &Example, entry: &Entry) -> Result<Requirements, Error> {
        if self.build == entry.address.build {
            return Ok(example.requirements());
        }
        let mut help = self.json(
            Path::new(&entry.address.workspace),
            Some(entry),
            &["get", "demo"],
        )?;
        serde_json::from_value(help["data"]["demos"][example.name].take()).map_err(bad_reply)
    }

    pub fn status(&self, example: &Example, entry: &Entry) -> Result<Status, Error> {
        let a = &entry.address;
        let root = Path::new(&a.workspace);
        if !root.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
            return Err(occupied(root));
        }
        let mut reply = self.json(
            Path::new(&a.workspace),
            Some(entry),
            &["status", "--run", &a.id],
        )?;
        let mut status: Status = serde_json::from_value(reply["data"].take()).map_err(bad_reply)?;
        status.requirements = if entry.closed {
            example.requirements()
        } else {
            self.requirements(example, entry)?
        };
        Ok(status)
    }

    fn text(&self, entry: &Entry, args: &[&str]) -> Result<String, Error> {
        let (code, text) = self.host.invoke(
            Path::new(&entry.address.workspace),
            Some(entry),
            args,
            Io::Capture,
        )?;
        if code != 0 {
            return Err(Error::Request(text.into()));
        }
        Ok(text)
    }

    pub fn choose(
        &self,
        example: &Example,
        choice: Choice<'_>,
        run_id: &mut Option<String>,
    ) -> Result<Action, Error> {
        let base = directory(example)?;
        let demo = example.demo.as_ref().expect("selected demo");
        // Validate an existing kit before publishing anything under its
        // data root. On a first local invocation even the binding is new.
        let seen = self.current(example)?;
        if !matches!(choice, Choice::Plan) && seen.as_ref().is_none_or(|entry| entry.closed) {
            example
                .requirements()
                .check_tools(example.name, &project(&base, &self.build))?;
        }
        super::environment::Kit::resolve()
            .and_then(|kit| kit.bind())
            .map_err(Error::Storage)?;
        fs::create_dir_all(&base).map_err(Error::io)?;
        let lock = File::open(&base).map_err(Error::io)?;
        lock.lock().map_err(Error::io)?;
        let current = self.current(example)?;
        let previous = match choice {
            Choice::Confirm(e) | Choice::Open(Some(e)) => Some(e),
            _ => seen.as_ref(),
        };
        if let Some(entry) = &current {
            let a = &entry.address;
            if !entry.closed {
                *run_id = Some(a.id.clone());
                if matches!(choice, Choice::Batch { .. }) {
                    return Err(Error::Request(msg!(
                        "This run is still open. Return with ap demo {name} in a terminal.",
                        name = example.name
                    )));
                }
            }
            if previous.is_some_and(|p| p.address != *a) {
                return Err(changed());
            }
            if entry.closed && previous.is_some_and(|p| !p.closed) {
                return Ok(Action::Result(entry.clone()));
            }
        } else if previous.is_some() {
            return Err(changed());
        }

        let mut entry = if let Some(entry) = current.filter(|e| !e.closed) {
            entry
        } else {
            let root = project(&base, &self.build);
            self.prepare(example, demo, &root, run_id)?
        };
        let root = Path::new(&entry.address.workspace);
        let status = self.status(example, &entry)?;
        entry.version = status.cursor;
        if matches!(status.state, RunState::Succeeded | RunState::Cancelled) {
            entry.closed = true;
            return Ok(Action::Result(entry));
        }
        let queued = status.state == RunState::Queued;
        if !queued && !matches!(choice, Choice::Plan) {
            return Ok(if status.live {
                Action::Launch(entry, Command::Watch)
            } else {
                Action::Result(entry)
            });
        }

        let plan = self.checked_plan(example, &entry)?;
        if plan["queue"]["revision"] != status.revision {
            return Err(changed());
        }
        let stale =
            previous.is_some_and(|e| e.address == entry.address && e.version != entry.version);
        if matches!(choice, Choice::Plan) || stale {
            let text = self.text(&entry, &["plan"])?;
            if queued && self.current(example)?.as_ref() != Some(&entry) {
                return Err(changed());
            }
            return Ok(Action::Plan {
                entry,
                text,
                plan,
                action: if !queued {
                    PlanAction::ReadOnly
                } else if status.incomplete() {
                    PlanAction::ReviewCancellation
                } else {
                    PlanAction::Start
                },
                changed: stale,
            });
        }
        if status.incomplete() {
            return Ok(Action::Incomplete(entry, status));
        }
        if seen.is_some_and(|e| !e.closed) {
            status.requirements.check_tools(example.name, root)?;
        }
        if (self.interrupted)() {
            return Err(Error::Interrupted);
        }
        if let Choice::Batch { json } = choice {
            let args = if json {
                &["run", "--json"][..]
            } else {
                &["run"][..]
            };
            // exec closes the preparation lock. The saved destination binds
            // the exact ID and cursor before the ordinary driver can start.
            self.host.invoke(root, Some(&entry), args, Io::Replace)?;
            unreachable!("successful exec replaces this process");
        }
        Ok(Action::Launch(entry, Command::Start))
    }

    pub fn execute(&self, example: &Example, entry: &Entry, action: Command) -> Result<u8, Error> {
        let root = Path::new(&entry.address.workspace);
        let id = entry.address.id.as_str();
        let transfer = matches!(action, Command::Start);
        if matches!(action, Command::Cancel | Command::Resume)
            && self.current(example)?.as_ref() != Some(entry)
        {
            return Err(changed());
        }
        if !entry.closed && matches!(action, Command::Watch | Command::Resume) {
            self.checked_plan(example, entry)?;
        }
        let args = match action {
            Command::Start => vec!["run"],
            Command::Watch => vec!["watch", "--run", id],
            Command::Resume => {
                self.requirements(example, entry)?
                    .check_tools(example.name, root)?;
                vec!["resume", "--run", id]
            }
            Command::Cancel => vec!["cancel", "--run", id],
            Command::Clean => vec!["clean", "--run", id],
        };
        let (code, _) = self
            .host
            .invoke(root, Some(entry), &args, Io::Terminal { transfer })?;
        Ok(code)
    }

    pub fn summary(&self, entry: &Entry) -> Result<String, Error> {
        self.text(entry, &["status", "--run", &entry.address.id])
    }

    pub fn cleanup_preview(&self, entry: &Entry) -> Result<String, Error> {
        self.text(entry, &["clean", "--run", &entry.address.id, "--dry-run"])
    }
}

// The public facts needed to recognize a prepared queue after an update.
// Import commands stay private to the build that prepared it.
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Requirements {
    pub seconds: u32,
    pub tools: Vec<String>,
    jobs: Vec<Expected>,
}

#[derive(Serialize, Deserialize)]
struct Expected {
    key: String,
    revision: String,
    after: Option<String>,
}

impl Example {
    // These are the original inputs in the binary. Reading them never
    // launches a source or relies on the editable project on disk.
    fn revisions(&self, inputs: &Inputs) -> super::Map<String> {
        use super::receipt::digest;
        match inputs {
            Inputs::Files(dir) => self
                .files
                .iter()
                .filter_map(|(path, body)| {
                    let (folder, key) = path.rsplit_once('/')?;
                    (folder == *dir).then(|| (key.to_owned(), digest(body.as_bytes())))
                })
                .collect(),
            Inputs::Records(path) => {
                let (_, body) = self
                    .files
                    .iter()
                    .find(|(name, _)| name == path)
                    .expect("embedded records");
                let reply: Value = serde_json::from_str(body).expect("embedded source reply");
                reply["items"]
                    .as_array()
                    .expect("embedded items")
                    .iter()
                    .map(|item| {
                        let key = item["key"].as_str().expect("record key");
                        let text = item["text"].as_str().expect("record text");
                        (key.to_owned(), digest(text.as_bytes()))
                    })
                    .collect()
            }
        }
    }

    pub fn requirements(&self) -> Requirements {
        let demo = self.demo.as_ref().expect("selected demo");
        let originals = self.revisions(&demo.inputs);
        let revisions = &originals;
        let jobs = demo
            .queue
            .iter()
            .flat_map(|add| {
                add.keys().iter().map(move |&key| Expected {
                    key: key.into(),
                    revision: revisions[key].clone(),
                    after: match add {
                        Add::After(_, parent) => Some((*parent).into()),
                        _ => None,
                    },
                })
            })
            .collect();
        Requirements {
            seconds: demo.seconds,
            tools: demo.tools.iter().map(|s| (*s).into()).collect(),
            jobs,
        }
    }
}

impl Status {
    pub fn incomplete(&self) -> bool {
        self.state == RunState::Queued && !self.requirements.complete(&self.jobs)
    }
}

impl Requirements {
    fn complete(&self, jobs: &[Job]) -> bool {
        let has_key = |job: &Job, key: &str| job.source.as_ref().is_some_and(|s| s.key == key);
        self.jobs.len() == jobs.len()
            && self.jobs.iter().zip(jobs).all(|(expected, job)| {
                has_key(job, &expected.key)
                    && job
                        .source
                        .as_ref()
                        .is_some_and(|s| s.revision == expected.revision)
                    && match &expected.after {
                        Some(key) => jobs.iter().any(|parent| {
                            has_key(parent, key)
                                && job.after == std::slice::from_ref(&parent.job_id)
                        }),
                        None => job.after.is_empty(),
                    }
            })
    }

    fn check_tools(&self, name: &str, root: &Path) -> Result<(), Error> {
        for tool in &self.tools {
            runs::executable(&root.to_string_lossy(), name, tool).map_err(|_| {
                Error::MissingTool(msg!("Install {tool} on PATH to run {name}.", tool, name))
            })?;
        }
        Ok(())
    }
}
