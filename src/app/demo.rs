//! Built-in projects and the subset that can run offline.
mod catalog;
mod files;
use catalog::{Add, Inputs, Start};
pub(crate) use catalog::{EXAMPLES, Example, Repository};

use super::{
    Build, Error, materials,
    runs::{self, Entry, Scope},
    view::RunState,
};
use crate::message::{Message, msg};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::ffi::OsString;
use std::fs::{self, File};
use std::path::{Path, PathBuf};

const GIT_ENV: &[(&str, &str)] = &[
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
];

impl Add {
    fn keys(&self) -> &[&str] {
        match self {
            Self::Keys { keys, .. } | Self::Remaining(keys) => keys,
            Self::Workflow(_) => &[],
        }
    }

    fn args<'a>(&'a self, jobs: &[(&str, &'a str)]) -> Result<Vec<&'a str>, Error> {
        Ok(match self {
            Self::Keys {
                keys,
                workflow,
                after,
            } => {
                let mut args = vec!["add"];
                args.extend(*keys);
                if let Some(workflow) = workflow {
                    args.extend(["--workflow", *workflow]);
                }
                if let Some(previous) = after {
                    let (_, id) =
                        jobs.iter()
                            .find(|(name, _)| name == previous)
                            .ok_or_else(|| {
                                Error::Request(msg!("Missing prerequisite {key}", key = previous))
                            })?;
                    args.extend(["--after", id]);
                }
                args
            }
            Self::Remaining(_) => vec!["add", "--all"],
            Self::Workflow(workflow) => vec!["add", "--workflow", workflow],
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
    pub fn has_clients(&self) -> bool {
        self.demo.as_ref().is_some_and(|d| !d.clients.is_empty())
    }

    pub fn copy_name(&self) -> String {
        format!("autopilot-{}", self.name)
    }

    pub fn preview(&self) -> String {
        self.preview
            .map(str::to_owned)
            .unwrap_or_else(|| self.requirements().command("ap", self.name, "plan"))
    }

    pub(super) fn repository(&self) -> Option<Repository> {
        self.demo.as_ref().and_then(|d| d.repository)
    }

    pub(super) fn env(&self) -> &'static [(&'static str, &'static str)] {
        if self.repository().is_some() {
            GIT_ENV
        } else {
            &[]
        }
    }

    // In a fresh copy the queue assigns J1, J2, ... . A live import uses
    // the IDs returned by add, even for the very first dependency.
    pub fn commands(&self, cli: &str) -> Option<String> {
        let demo = self.demo.as_ref()?;
        let prefix = if demo.clients.is_empty() {
            ""
        } else {
            "./bin/demo-env "
        };
        let mut lines = Vec::new();
        if let Some(repo) = &demo.repository {
            lines.push(format!("git init -b {}", repo.branch));
            lines.push(format!(
                "git config user.name {}",
                shlex::try_quote(repo.author_name).expect("author name")
            ));
            lines.push(format!(
                "git config user.email {}",
                shlex::try_quote(repo.author_email).expect("author email")
            ));
            lines.push("git add .".into());
            lines.push(format!(
                "git commit -m {}",
                shlex::try_quote(repo.message).expect("commit message")
            ));
        }
        if let Start::Queue(_, adds) = demo.start {
            if demo.repository.is_some() && adds.iter().any(|add| !matches!(add, Add::Workflow(_)))
            {
                lines.push(format!("{prefix}{cli} available"));
                lines.push(format!("{prefix}{cli} add --all --dry-run"));
            }
            let mut jobs = Vec::new();
            for add in adds {
                let ids: Vec<_> = jobs
                    .iter()
                    .map(|(k, id): &(&str, String)| (*k, id.as_str()))
                    .collect();
                lines.push(format!(
                    "{prefix}{cli} {}",
                    add.args(&ids).expect("catalog order").join(" ")
                ));
                match add {
                    Add::Workflow(wf) => jobs.push((wf, format!("J{}", jobs.len() + 1))),
                    other => {
                        for &key in other.keys() {
                            jobs.push((key, format!("J{}", jobs.len() + 1)));
                        }
                    }
                }
            }
        }
        let requirements = self.requirements();
        for command in ["plan", "run"] {
            lines.push(format!(
                "{prefix}{}",
                requirements.command(cli, self.name, command)
            ));
        }
        Some(lines.join("\n"))
    }
}

pub(crate) enum Io<'a> {
    Capture,
    SavedReport,
    Terminal,
    Start(Option<&'a mut dyn FnMut() -> bool>),
}

impl Io<'_> {
    pub fn transfer(&self) -> bool {
        matches!(self, Self::SavedReport | Self::Start(_))
    }
}

pub(crate) trait Host {
    fn build_id(&self) -> Result<Build, Error>;
    fn catalog_entries(&self) -> Result<Vec<Entry>, Error>;
    fn create(&self, root: &Path, files: &[(&str, &str)]) -> std::io::Result<()>;
    fn check_git(&self) -> Result<(), Error>;
    fn init_git(&self, root: &Path, repo: &Repository) -> Result<(), Error>;
    fn verify_git(
        &self,
        root: &Path,
        repo: &Repository,
        files: &[(&str, &str)],
    ) -> Result<(), Error>;
    fn invoke(
        &self,
        root: &Path,
        owner: Option<&Entry>,
        args: &[&str],
        env: &[(OsString, OsString)],
        io: Io<'_>,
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
    #[serde(default)]
    pub unknown: super::Map<String>,

    pub jobs: Vec<Job>,
    #[serde(default)]
    pub audits: Vec<Audit>,
    #[serde(default)]
    pub order: Vec<String>,
    pub git_result: Option<super::delivery::GitResult>,
    #[serde(skip)]
    pub requirements: Requirements,
    revision: Option<usize>,
    cursor: usize,
}

#[derive(Deserialize)]
pub(crate) struct Counts {
    pub steps: super::view::StepCounts,
    pub repairs: super::Map<usize>,
    #[serde(default)]
    pub retries: super::Map<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Job {
    pub job_id: String,
    #[serde(default)]
    pub workflow: String,
    pub source: Option<Source>,
    pub progress: Option<super::view::Progress>,
    pub accepted: Option<super::delivery::Candidate>,
    after: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Audit {
    pub job_id: String,
    #[serde(default)]
    pub group: Vec<String>,
    pub progress: Option<super::view::Progress>,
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
    Confirm(Option<&'a Entry>),
}

#[derive(Default)]
pub(crate) struct Outputs {
    pub highlights: Vec<Message>,
    pub text: Vec<Message>,
    pub files: Vec<Artifact>,
    pub audits: Vec<AuditResult>,
}

pub(crate) struct Artifact {
    pub sha256: String,
    pub name: String,
    pub path: String,
    pub contents: Message,
}

pub(crate) struct AuditResult {
    pub job_id: String,
    pub group: Vec<String>,
    pub state: String,
    pub messages: Vec<String>,
}

pub(crate) enum PlanAction {
    Start,
    ReviewCancellation,
    ReadOnly,
}

pub(crate) enum Action {
    Plan {
        entry: Option<Entry>,
        text: String,
        plan: Value,
        clients: Vec<String>,
        action: PlanAction,
        changed: bool,
    },
    Incomplete(Entry, Box<Status>),
    Result(Entry),
    Detached,
    Forwarded(u8),
}

#[derive(Clone, Copy)]
pub(crate) enum Command {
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
        let demo = example.demo.as_ref().expect("selected demo");
        let mut entries = self.host.catalog_entries()?;
        entries.retain(|entry| {
            let a = &entry.address;
            project(&base, &a.build) == Path::new(&a.workspace)
                && match (&demo.start, &demo.repository, &a.scope) {
                    (Start::Queue(..), Some(repo), Scope::Git(target)) => {
                        target.branch == format!("refs/heads/{}", repo.branch)
                    }
                    (Start::Queue(..), None, Scope::Local) => true,
                    (Start::Direct(_), None, Scope::Direct(name)) => name == example.name,
                    _ => false,
                }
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

    fn json(
        &self,
        root: &Path,
        owner: Option<&Entry>,
        args: &[&str],
        env: &[(OsString, OsString)],
    ) -> Result<Value, Error> {
        let mut args = args.to_vec();
        args.push("--json");
        let (code, text) = self.host.invoke(root, owner, &args, env, Io::Capture)?;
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
        let env = self.metadata_env(example);
        let mut help = self.json(
            Path::new(&entry.address.workspace),
            Some(entry),
            &["get", "demo"],
            &env,
        )?;
        serde_json::from_value(help["data"]["demos"][example.name].take()).map_err(bad_reply)
    }

    pub fn status(&self, example: &Example, entry: &Entry) -> Result<Status, Error> {
        let a = &entry.address;
        let root = Path::new(&a.workspace);
        if !root.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
            return Err(occupied(root));
        }
        let env = self.read_env(example, entry)?;
        let mut reply = self.json(root, Some(entry), &["status", "--run", &a.id], &env)?;
        let mut status: Status = serde_json::from_value(reply["data"].take()).map_err(bad_reply)?;
        status.requirements = if entry.closed {
            example.requirements()
        } else {
            self.requirements(example, entry)?
        };
        Ok(status)
    }

    fn text(
        &self,
        root: &Path,
        entry: Option<&Entry>,
        args: &[&str],
        env: &[(OsString, OsString)],
    ) -> Result<String, Error> {
        let (code, text) = self.host.invoke(root, entry, args, env, Io::Capture)?;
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
        if seen.as_ref().is_none_or(|entry| entry.closed) {
            if demo.repository.is_some() {
                self.host.check_git()?;
            }
            if !matches!(choice, Choice::Plan) {
                example
                    .requirements()
                    .check_tools(example.name, &project(&base, &self.build))?;
            }
        }
        super::environment::Kit::resolve()
            .and_then(|kit| kit.bind())
            .map_err(Error::Storage)?;
        fs::create_dir_all(&base).map_err(Error::io)?;
        let lock = File::open(&base).map_err(Error::io)?;
        lock.lock().map_err(Error::io)?;
        let current = self.current(example)?;
        let previous = match choice {
            Choice::Confirm(None) if current.is_some() => return Err(changed()),
            Choice::Confirm(e) | Choice::Open(e @ Some(_)) => e,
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

        let mut entry = if let Some(entry) = current.as_ref().filter(|e| !e.closed) {
            entry.clone()
        } else {
            let root = project(&base, &self.build);
            match &demo.start {
                Start::Queue(_, adds) => self.prepare_queue(example, adds, &root, run_id)?,
                Start::Direct(_) => {
                    let requirements = example.requirements();
                    self.prepare_project(example, &root)?;
                    if matches!(choice, Choice::Plan) {
                        return self.direct_plan(example, &root, current, &requirements);
                    }
                    return self.launch(
                        example,
                        &root,
                        current.as_ref(),
                        &requirements,
                        choice,
                        lock,
                    );
                }
            }
        };
        let root = Path::new(&entry.address.workspace);
        let status = self.status(example, &entry)?;
        entry.version = status.cursor;
        if matches!(status.state, RunState::Succeeded | RunState::Cancelled) {
            entry.closed = true;
            return Ok(Action::Result(entry));
        }
        if matches!(entry.address.scope, Scope::Direct(_)) && matches!(choice, Choice::Plan) {
            self.check_direct(example, &entry, &status.requirements)?;
            return self.direct_plan(example, root, Some(entry.clone()), &status.requirements);
        }
        let queued = status.state == RunState::Queued;
        if !queued && !matches!(choice, Choice::Plan) {
            return Ok(if status.live {
                drop(lock);
                if self.execute(example, &entry, Command::Watch)? == 0 {
                    Action::Detached
                } else {
                    Action::Result(entry)
                }
            } else {
                Action::Result(entry)
            });
        }

        let plan = self.checked_plan(example, &entry, &status.requirements)?;
        if plan["queue"]["revision"] != status.revision.ok_or_else(changed)? {
            return Err(changed());
        }
        let stale =
            previous.is_some_and(|e| e.address == entry.address && e.version != entry.version);
        if matches!(choice, Choice::Plan) || stale {
            let env = self.tool_only_env(example, root, &status.requirements)?;
            let text = self.text(root, Some(&entry), &["plan"], &env)?;
            if queued && self.current(example)?.as_ref() != Some(&entry) {
                return Err(changed());
            }
            return Ok(Action::Plan {
                entry: Some(entry),
                text,
                plan,
                clients: status.requirements.clients.clone(),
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
            return Ok(Action::Incomplete(entry, Box::new(status)));
        }
        if seen.is_some_and(|e| !e.closed) {
            if demo.repository.is_some() {
                self.host.check_git()?;
            }
            status.requirements.check_tools(example.name, root)?;
        }
        self.launch(
            example,
            root,
            Some(&entry),
            &status.requirements,
            choice,
            lock,
        )
    }

    // With a Saved destination the ordinary run command can only report
    // this exact open run. Its owner compares the freshly compiled plan
    // (including inputs) with the pinned one before returning a report.
    fn check_direct(
        &self,
        example: &Example,
        entry: &Entry,
        requirements: &Requirements,
    ) -> Result<(), Error> {
        self.originals(example, entry, &requirements.clients)?;
        let a = &entry.address;
        let root = Path::new(&a.workspace);
        let env = self.tool_only_env(example, root, requirements)?;
        let mut args = requirements.args(example.name, "run");
        args.push("--json");
        let (code, text) = self
            .host
            .invoke(root, Some(entry), &args, &env, Io::SavedReport)?;
        let reply: Value = serde_json::from_str(&text).map_err(|_| bad_reply(text.trim()))?;
        // A waiting or failed run also returns a report with a nonzero code.
        if reply.get("error").is_some() {
            return Err(failure(code, &reply));
        }
        if reply["runId"] != a.id || reply["data"]["status"]["runId"] != a.id {
            return Err(changed());
        }
        Ok(())
    }

    fn direct_plan(
        &self,
        example: &Example,
        root: &Path,
        previous: Option<Entry>,
        requirements: &Requirements,
    ) -> Result<Action, Error> {
        let owner = previous.as_ref().filter(|e| !e.closed);
        let action = if owner.is_some() {
            PlanAction::ReadOnly
        } else {
            PlanAction::Start
        };
        let env = self.tool_only_env(example, root, requirements)?;
        let args = requirements.args(example.name, "plan");
        let mut reply = self.json(root, owner, &args, &env)?;
        let text = self.text(root, owner, &args, &env)?;
        Ok(Action::Plan {
            entry: previous,
            text,
            plan: reply["data"].take(),
            clients: requirements.clients.clone(),
            action,
            changed: false,
        })
    }

    fn launch(
        &self,
        example: &Example,
        root: &Path,
        previous: Option<&Entry>,
        requirements: &Requirements,
        choice: Choice<'_>,
        lock: File,
    ) -> Result<Action, Error> {
        if (self.interrupted)() {
            return Err(Error::Interrupted);
        }
        let mut args = requirements.args(example.name, "run");
        if matches!(choice, Choice::Batch { json: true }) {
            args.push("--json");
        }

        // An imported queue already has its destination. For a direct run
        // serialize starts across builds until the new ID appears or the
        // client exits. Never hold the name lock for an owner's answer.
        let owner = previous.filter(|e| !e.closed);
        let expected = owner
            .is_none_or(|e| e.address.build == self.build)
            .then_some(example.files);
        let env = self.client_env(example, root, requirements, expected)?;
        let mut lock = owner.is_none().then_some(lock);
        let mut selected = owner.map(|e| Ok(e.address.clone()));
        let mut published = || {
            selected = match self.current(example) {
                Ok(Some(e))
                    if Path::new(&e.address.workspace) == root
                        && previous.is_none_or(|p| p.address != e.address) =>
                {
                    Some(Ok(e.address))
                }
                Ok(_) => return false,
                Err(error) => Some(Err(error)),
            };
            lock.take();
            true
        };
        let observe = if owner.is_none() {
            Some(&mut published as &mut dyn FnMut() -> bool)
        } else {
            None
        };
        let (code, _) = self
            .host
            .invoke(root, owner, &args, &env, Io::Start(observe))?;
        if matches!(choice, Choice::Batch { .. }) {
            return Ok(Action::Forwarded(code));
        }
        let address = selected.transpose()?.ok_or_else(|| {
            Error::Runtime(msg!(
                "The client exited with code {code} before creating a run in {path}.",
                code,
                path = root.display()
            ))
        })?;
        let entry = self
            .history(example)?
            .into_iter()
            .find(|e| e.address == address)
            .ok_or_else(changed)?;
        Ok(if entry.closed || code != 0 {
            Action::Result(entry)
        } else {
            Action::Detached
        })
    }

    pub fn execute(&self, example: &Example, entry: &Entry, action: Command) -> Result<u8, Error> {
        let root = Path::new(&entry.address.workspace);
        let id = entry.address.id.as_str();
        if matches!(action, Command::Cancel | Command::Resume)
            && self.current(example)?.as_ref() != Some(entry)
        {
            return Err(changed());
        }
        let requirements = if entry.closed {
            example.requirements()
        } else {
            self.requirements(example, entry)?
        };
        let env = if !entry.closed && matches!(action, Command::Watch | Command::Resume) {
            if matches!(entry.address.scope, Scope::Direct(_)) {
                self.check_direct(example, entry, &requirements)?;
            } else {
                self.checked_plan(example, entry, &requirements)?;
            }
            if matches!(action, Command::Resume) {
                if example.repository().is_some() {
                    self.host.check_git()?;
                }
                requirements.check_tools(example.name, root)?;
            }
            let expected = (entry.address.build == self.build).then_some(example.files);
            self.client_env(example, root, &requirements, expected)?
        } else if !matches!(entry.address.scope, Scope::Git(_)) {
            self.metadata_env(example)
        } else {
            self.tool_only_env(example, root, &requirements)?
        };
        let args = match action {
            Command::Watch => vec!["watch", "--run", id],
            Command::Resume => vec!["resume", "--run", id],
            Command::Cancel => vec!["cancel", "--run", id],
            Command::Clean => vec!["clean", "--run", id],
        };
        let (code, _) = self
            .host
            .invoke(root, Some(entry), &args, &env, Io::Terminal)?;
        Ok(code)
    }

    pub fn summary(&self, example: &Example, entry: &Entry) -> Result<String, Error> {
        let env = self.read_env(example, entry)?;
        self.text(
            Path::new(&entry.address.workspace),
            Some(entry),
            &["status", "--run", &entry.address.id],
            &env,
        )
    }

    pub fn cleanup_preview(&self, example: &Example, entry: &Entry) -> Result<String, Error> {
        let env = self.read_env(example, entry)?;
        self.text(
            Path::new(&entry.address.workspace),
            Some(entry),
            &["clean", "--run", &entry.address.id, "--dry-run"],
            &env,
        )
    }
}

// Public facts used to inspect an open demo after an update.
// Import commands stay private to the build that prepared it.
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Requirements {
    pub seconds: u32,
    pub tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clients: Vec<String>,
    #[serde(default)]
    pub approval: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub answer: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inputs: Option<Vec<String>>,
    jobs: Vec<Expected>,
}

#[derive(Serialize, Deserialize)]
struct Expected {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workflow: Option<String>,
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
            Inputs::Specs(specs) => specs
                .iter()
                .map(|(key, path)| {
                    let (_, body) = self
                        .files
                        .iter()
                        .find(|(name, _)| name == path)
                        .expect("embedded spec");
                    ((*key).to_owned(), digest(body.as_bytes()))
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
        let mut requirements = Requirements {
            seconds: demo.seconds,
            tools: demo.tools.iter().map(|s| (*s).into()).collect(),
            clients: demo.clients.iter().map(|s| (*s).into()).collect(),
            approval: demo.approval,
            answer: demo.answer,
            ..Requirements::default()
        };
        match demo.start {
            Start::Direct(inputs) => {
                requirements.inputs = Some(inputs.iter().map(|s| (*s).into()).collect())
            }
            Start::Queue(ref inputs, adds) => {
                let originals = self.revisions(inputs);
                let revisions = &originals;
                let mut jobs = Vec::new();
                for add in adds {
                    match add {
                        Add::Workflow(wf) => jobs.push(Expected {
                            key: None,
                            revision: None,
                            workflow: Some((*wf).into()),
                            after: None,
                        }),
                        Add::Keys {
                            keys,
                            workflow,
                            after,
                        } => {
                            for &key in *keys {
                                jobs.push(Expected {
                                    key: Some(key.into()),
                                    revision: Some(revisions[key].clone()),
                                    workflow: workflow.map(Into::into),
                                    after: after.map(Into::into),
                                });
                            }
                        }
                        Add::Remaining(keys) => {
                            for &key in *keys {
                                jobs.push(Expected {
                                    key: Some(key.into()),
                                    revision: Some(revisions[key].clone()),
                                    workflow: None,
                                    after: None,
                                });
                            }
                        }
                    }
                }
                requirements.jobs = jobs;
            }
        }
        requirements
    }
}

impl Status {
    pub fn incomplete(&self) -> bool {
        self.state == RunState::Queued && !self.requirements.complete(&self.jobs)
    }
}

impl Requirements {
    fn args<'a>(&'a self, name: &'a str, command: &'a str) -> Vec<&'a str> {
        let mut args = vec![command];
        if let Some(inputs) = &self.inputs {
            args.extend(["--workflow", name]);
            for input in inputs {
                args.extend(["--input", input]);
            }
        }
        args
    }

    fn command(&self, cli: &str, name: &str, command: &str) -> String {
        let args = self.args(name, command);
        format!(
            "{cli} {}",
            shlex::try_join(args).expect("catalog arguments")
        )
    }

    fn complete(&self, jobs: &[Job]) -> bool {
        let has_key = |job: &Job, key: &str| job.source.as_ref().is_some_and(|s| s.key == key);
        self.jobs.len() == jobs.len()
            && self.jobs.iter().zip(jobs).all(|(expected, job)| {
                let matches_item = match (&expected.key, &expected.revision, &expected.workflow) {
                    (Some(key), Some(revision), workflow) => {
                        has_key(job, key)
                            && job.source.as_ref().is_some_and(|s| s.revision == *revision)
                            && workflow.as_deref().is_none_or(|wf| job.workflow == wf)
                    }
                    (None, None, Some(workflow)) => {
                        job.source.is_none() && job.workflow == *workflow
                    }
                    _ => false,
                };
                matches_item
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
