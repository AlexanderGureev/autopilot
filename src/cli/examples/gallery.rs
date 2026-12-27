use super::screen::{Key, Screen};
use crate::app::demo::{
    self, Action, AuditResult, Choice, Command, Example, Gallery, Host, PlanAction, Status,
};
use crate::app::{Error, Map, runs::Entry, view::RunState};
use crate::cli::{
    Failure,
    manual::{self, Manual},
    observation, terminal,
};
use crate::locale::{Locale, tr};
use crate::message::{Message, msg};
use serde_json::Value;
use signal_hook::{
    consts::{SIGHUP, SIGINT, SIGTERM},
    flag,
};
use std::fmt::Write;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use unicode_width::UnicodeWidthStr;

pub(crate) fn demo(
    locale: &Locale,
    host: &impl Host,
    name: Option<&str>,
    json: bool,
    run_id: &mut Option<String>,
) -> Result<(u8, Value), Failure> {
    let example = demo::select(name)?;
    let stopped = Arc::new(AtomicBool::new(false));
    for sig in [SIGINT, SIGTERM, SIGHUP] {
        flag::register(sig, Arc::clone(&stopped)).map_err(Error::io)?;
    }
    let interrupted = || stopped.load(Ordering::Relaxed);
    let gallery = Gallery::new(host, &interrupted)?;
    let ui = Browser {
        locale,
        gallery,
        stopped: &stopped,
        cards: Manual::new(locale).examples(),
    };
    let result = if !terminal::interactive(json) {
        ui.gallery
            .choose(example, Choice::Batch { json }, run_id)
            .and_then(|action| {
                let reason = match action {
                    Action::Forwarded(code) => return Ok(code),
                    Action::Incomplete(_, status) => ui.incomplete(&status),
                    _ => tr!(locale, "The run has changed. Open it from the gallery."),
                };
                Err(Error::Request(reason.into()))
            })
    } else if name.is_some() {
        ui.open(example, Choice::Open(None), run_id).map(|()| 0)
    } else {
        ui.list().map(|()| 0)
    };
    result.map(|code| (code, Value::Null)).map_err(|e| {
        let mut failure = Failure::from(e);
        if let Some(id) = run_id
            && let Ok(entries) = ui.gallery.history(example)
            && let Some(entry) = entries.iter().find(|e| &e.address.id == id)
        {
            failure.message = failure
                .message
                .within(format!("{id} · {}", entry.address.workspace));
        }
        failure
    })
}

// The installer deliberately leaves existing names and the shell PATH alone.
// Prefer the stable installed link only when it leads to this very executable.
fn executable() -> Result<String, Error> {
    let path = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .map_err(Error::io)?;
    if let Some(home) = std::env::var_os("HOME")
        && std::path::Path::new(&home)
            .join(".local/bin/autopilot")
            .canonicalize()
            .as_ref()
            .ok()
            == Some(&path)
    {
        return Ok(r#""$HOME/.local/bin/autopilot""#.into());
    }
    Ok(shlex::try_quote(&path.to_string_lossy())
        .expect("path without NUL")
        .into_owned())
}

struct Browser<'a> {
    locale: &'a Locale,
    gallery: Gallery<'a>,
    stopped: &'a AtomicBool,
    cards: Map<manual::Example>,
}

fn navigate(index: &mut usize, len: usize, key: Key) {
    if len > 0 {
        match key {
            Key::Up => *index = (*index + len - 1) % len,
            Key::Down => *index = (*index + 1) % len,
            _ => {}
        }
    }
}

impl Browser<'_> {
    fn state(&self, example: &Example, status: &Status) -> String {
        let l = self.locale;
        if status.incomplete() {
            return tr!(l, "Incomplete queue");
        }
        let mut text = match status.state {
            RunState::Queued => tr!(l, "Queued"),
            RunState::Running => tr!(l, "Running"),
            RunState::Paused => tr!(l, "Paused"),
            RunState::Attention => tr!(l, "Needs attention"),
            RunState::Succeeded => tr!(l, "Completed"),
            RunState::Cancelled => tr!(l, "Cancelled"),
        };
        let steps = status
            .jobs
            .iter()
            .filter_map(|job| {
                let step = job.progress.as_ref()?;
                step.attempt_id.as_ref()?;
                if status.jobs.len() > 1
                    && let Some(source) = &job.source
                {
                    return Some(source.key.as_str());
                }
                let id = step.node_id.as_deref()?;
                let steps = &self.cards[example.name].steps;
                Some(
                    id.rsplit('/')
                        .find_map(|name| steps.get(name))
                        .map_or(id, String::as_str),
                )
            })
            .chain(status.audits.iter().filter_map(|audit| {
                let step = audit.progress.as_ref()?;
                step.attempt_id.as_ref()?;
                let id = step.node_id.as_deref()?;
                let steps = &self.cards[example.name].steps;
                Some(
                    id.rsplit('/')
                        .find_map(|name| steps.get(name))
                        .map_or(id, String::as_str),
                )
            }))
            .collect::<Vec<_>>();
        if !steps.is_empty() {
            write!(text, " · {}", steps.join(" + ")).unwrap();
        } else if status.state == RunState::Attention && !status.live {
            write!(text, " · {}", tr!(l, "Driver offline")).unwrap();
        } else if let Some(reason) = status.attention.iter().find_map(|p| p.reason.as_ref()) {
            write!(text, " · {}", l.text(reason)).unwrap();
        }
        text
    }

    fn list(&self) -> Result<(), Error> {
        let l = self.locale;
        let cards = &self.cards;
        let title_width = cards
            .values()
            .filter(|c| c.story.is_some())
            .map(|c| c.purpose.chars().count())
            .max()
            .unwrap_or_default();
        let examples: Vec<_> = demo::available().collect();
        let name_width = examples
            .iter()
            .map(|e| e.name.len())
            .max()
            .unwrap_or_default();
        let mut index = 0;
        loop {
            let mut screen = Screen::open(self.stopped)?;
            let (key, selected) = loop {
                let mut text = String::new();
                let mut selected = None;
                let mut enter = tr!(l, "Start demo");
                let mut requirements = examples[index].requirements();
                for (i, e) in examples.iter().enumerate() {
                    let marker = if i == index { "›" } else { " " };
                    let state = match self.gallery.current(e) {
                        Ok(Some(entry)) => {
                            let state = self.gallery.status(e, &entry);
                            if i == index {
                                if let Ok(s) = &state {
                                    requirements.inputs.clone_from(&s.requirements.inputs);
                                    requirements.clients.clone_from(&s.requirements.clients);
                                    requirements.approval = s.requirements.approval;
                                    requirements.answer = s.requirements.answer;
                                    requirements.tools.clone_from(&s.requirements.tools);
                                    requirements.seconds = s.requirements.seconds;
                                }
                                enter = if entry.closed {
                                    tr!(l, "Repeat demo")
                                } else if state
                                    .as_ref()
                                    .is_ok_and(|s| s.state == RunState::Queued && !s.incomplete())
                                {
                                    tr!(l, "Start demo")
                                } else {
                                    tr!(l, "Open")
                                };
                                selected = Some(entry);
                            }
                            state
                                .map_or_else(|e| l.text(&e.into()), |status| self.state(e, &status))
                        }
                        Ok(None) => tr!(l, "Ready to start"),
                        Err(e) => l.text(&e.into()),
                    };
                    writeln!(
                        text,
                        "{marker} {:<name_width$} {:<title_width$}    {state}",
                        e.name, cards[e.name].purpose
                    )
                    .unwrap();
                }

                let e = examples[index];
                let story = cards[e.name].story.as_ref().expect("demo card");
                let tools = requirements
                    .tools
                    .iter()
                    .map(|tool| match tool.as_str() {
                        "python3" => "Python 3",
                        "git" => "Git",
                        other => other,
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let answer = if requirements.approval {
                    tr!(l, "Your approval required")
                } else if requirements.answer {
                    tr!(l, "Your answer required")
                } else {
                    tr!(l, "No answer needed")
                };
                let mut parts = vec![tr!(l, "≈ {seconds} s", seconds = requirements.seconds)];
                if !tools.is_empty() {
                    parts.push(tools);
                }
                parts.push(tr!(l, "Offline"));
                if !requirements.clients.is_empty() {
                    parts.push(tr!(l, "Local simulator"));
                }
                parts.push(answer);
                let timing = parts.join(" · ");
                writeln!(text, "\n  {timing}\n").unwrap();
                for (label, value) in [
                    (tr!(l, "Task"), &story.task),
                    (tr!(l, "Steps"), &story.flow),
                    (tr!(l, "Result"), &story.result),
                ] {
                    writeln!(
                        text,
                        "  {label:<10} {}",
                        value.replace('\n', "\n             ")
                    )
                    .unwrap();
                }
                let mut info = tr!(l, "g Steps   ");
                if selected.is_some() {
                    info.push_str(&tr!(l, "i Paths   "));
                }
                let preview = if requirements.inputs.is_some() {
                    tr!(l, "Plan saves the project without starting a run.")
                } else {
                    tr!(l, "Plan saves a project and queues local tasks.")
                };
                let hints = tr!(
                    l,
                    "p {preview}\n↑↓ Select   Enter {action}   h History   c Copy   {info}q Quit",
                    preview,
                    action = enter,
                    info
                );
                let key = screen.key(&tr!(l, "AUTOPILOT   /   Live demos"), &text, &hints, true)?;
                match key {
                    Key::Up | Key::Down => {
                        navigate(&mut index, examples.len(), key);
                        screen.follow = true;
                    }
                    Key::Esc | Key::Char('q') => return Ok(()),
                    Key::Char('i') if selected.is_some() => break (key, selected),
                    Key::Enter | Key::Char('h' | 'c' | 'p' | 'g') => break (key, selected),
                    _ => {}
                }
            };
            drop(screen);

            let e = examples[index];
            let mut id = None;
            let result = match key {
                Key::Char('c') => self.copy(e),
                Key::Char('g') => self.guide(e),
                Key::Char('h') => self.history(e),
                Key::Char('i') => self.paths(e, selected.as_ref().expect("selected run"), &[], ""),
                Key::Char('p') => self.open(e, Choice::Plan, &mut id),
                _ => self.open(e, Choice::Open(selected.as_ref()), &mut id),
            };
            if let Err(error) = result {
                if self.stopped.load(Ordering::Relaxed) {
                    return Err(error);
                }
                let mut message = Message::from(error);
                if let Some(id) = id
                    && let Ok(entries) = self.gallery.history(e)
                    && let Some(entry) = entries.iter().find(|e| e.address.id == id)
                {
                    message = message.within(format!("{id} · {}", entry.address.workspace));
                }
                self.note(e.name, &l.text(&message))?;
            }
        }
    }

    fn open(
        &self,
        example: &Example,
        choice: Choice<'_>,
        run_id: &mut Option<String>,
    ) -> Result<(), Error> {
        let l = self.locale;
        let mut action = self.gallery.choose(example, choice, run_id)?;
        loop {
            match action {
                Action::Plan {
                    entry,
                    text,
                    plan,
                    clients,
                    action: plan_action,
                    changed,
                } => {
                    let mut screen = Screen::open(self.stopped)?;
                    let json = serde_json::to_string_pretty(&plan)
                        .map_err(|e| Error::Runtime(e.to_string().into()))?;
                    let overview = match serde_json::from_value(plan) {
                        Ok(plan) => overview(l, &plan, &clients)?,
                        Err(error)
                            if entry.as_ref().is_some_and(|e| {
                                !e.closed && e.address.build.version != env!("CARGO_PKG_VERSION")
                            }) =>
                        {
                            format!(
                                "{}\n\n{text}",
                                tr!(
                                    l,
                                    "Showing the pinned build's full plan. Preview unavailable · {error}",
                                    error = error.to_string()
                                )
                            )
                        }
                        Err(error) => {
                            return Err(Error::Runtime(
                                msg!("Cannot read the checked plan.").within(error.to_string()),
                            ));
                        }
                    };
                    let mut view = &overview;
                    let hints = match plan_action {
                        PlanAction::Start => {
                            tr!(
                                l,
                                "Enter Start   g Full plan   j JSON   ↑↓ Scroll   Esc Back"
                            )
                        }
                        PlanAction::ReviewCancellation => tr!(
                            l,
                            "Enter Review cancellation   g Full plan   j JSON   ↑↓ Scroll   Esc Back"
                        ),
                        PlanAction::ReadOnly => {
                            tr!(l, "g Full plan   j JSON   ↑↓ Scroll   Esc Back")
                        }
                    };
                    let mut title = tr!(l, "Checked plan  /  {name}", name = example.name);
                    if changed {
                        title = format!(
                            "{}\n{title}",
                            tr!(l, "The queue changed. Review this version before starting.")
                        );
                    }
                    loop {
                        match screen.key(&title, view, &hints, false)? {
                            Key::Esc | Key::Char('q') => return Ok(()),
                            Key::Char(c @ ('g' | 'j')) => {
                                let next = if c == 'g' { &text } else { &json };
                                view = if view == next { &overview } else { next };
                                screen.scroll = 0;
                            }
                            Key::Enter if !matches!(plan_action, PlanAction::ReadOnly) => break,
                            _ => {}
                        }
                    }
                    drop(screen);
                    action =
                        self.gallery
                            .choose(example, Choice::Confirm(entry.as_ref()), run_id)?;
                }
                Action::Incomplete(entry, status) => return self.partial(example, &entry, &status),
                Action::Result(entry) => return self.details(example, &entry),
                Action::Detached => return Ok(()),
                Action::Forwarded(_) => unreachable!("batch only"),
            }
        }
    }

    fn history(&self, example: &Example) -> Result<(), Error> {
        let l = self.locale;
        let entries = self.gallery.history(example)?;
        if entries.is_empty() {
            return self.note(example.name, &tr!(l, "No runs yet."));
        }
        let mut screen = Screen::open(self.stopped)?;
        let mut index = 0;
        loop {
            let mut rows = String::new();
            for (i, entry) in entries.iter().enumerate() {
                let marker = if i == index { "›" } else { " " };
                let label = if entry.closed {
                    tr!(l, "Closed")
                } else {
                    tr!(l, "Open")
                };
                writeln!(
                    rows,
                    "{marker} {}  ·  {label}  ·  v{}",
                    entry.address.id, entry.address.build.version
                )
                .unwrap();
            }
            let entry = &entries[index];

            let hints = if entry.closed {
                tr!(
                    l,
                    "↑↓ Select   Enter Result   w Watch   d Preview cleanup   i Paths   Esc Back"
                )
            } else {
                tr!(l, "↑↓ Select   Enter Open   i Paths   Esc Back")
            };
            match screen.key(
                &tr!(l, "History  /  {name}", name = example.name),
                &rows,
                &hints,
                true,
            )? {
                Key::Esc | Key::Char('q') => return Ok(()),
                key @ (Key::Up | Key::Down) => {
                    navigate(&mut index, entries.len(), key);
                    screen.follow = true;
                }
                Key::Char('i') => {
                    drop(screen);
                    return self.paths(example, entry, &[], "");
                }
                Key::Char('w') if entry.closed => {
                    drop(screen);
                    self.gallery.execute(example, entry, Command::Watch)?;
                    return Ok(());
                }
                Key::Char('d') if entry.closed => {
                    let preview = self.gallery.cleanup_preview(example, entry)?;
                    screen.scroll = 0;
                    loop {
                        match screen.key(
                            &entry.address.id,
                            &preview,
                            &tr!(l, "Enter Clean this run   ↑↓ Scroll   Esc Back"),
                            false,
                        )? {
                            Key::Enter => {
                                drop(screen);
                                self.gallery.execute(example, entry, Command::Clean)?;
                                return Ok(());
                            }
                            Key::Esc | Key::Char('q') => return Ok(()),
                            _ => {}
                        }
                    }
                }
                Key::Enter => {
                    drop(screen);
                    return self.details(example, entry);
                }
                _ => {}
            }
        }
    }

    fn incomplete(&self, status: &Status) -> String {
        let mut text = tr!(
            self.locale,
            "Incomplete queue. Cancel it before repeating this demo."
        );
        for job in &status.jobs {
            write!(
                text,
                "\n{}  {}",
                job.job_id,
                job.source
                    .as_ref()
                    .map_or(job.workflow.as_str(), |s| s.key.as_str())
            )
            .unwrap();
        }
        text
    }

    fn partial(&self, example: &Example, entry: &Entry, status: &Status) -> Result<(), Error> {
        let mut screen = Screen::open(self.stopped)?;
        let text = format!(
            "{}\n{}\n\n{} cancel --run {}",
            self.incomplete(status),
            entry.address.workspace,
            executable()?,
            entry.address.id
        );
        loop {
            match screen.key(
                &entry.address.id,
                &text,
                &tr!(self.locale, "x Cancel this queue   Esc Back"),
                false,
            )? {
                Key::Char('x') => {
                    drop(screen);
                    self.gallery.execute(example, entry, Command::Cancel)?;
                    return Ok(());
                }
                Key::Esc | Key::Char('q') => return Ok(()),
                _ => {}
            }
        }
    }

    fn paths(
        &self,
        example: &Example,
        entry: &Entry,
        files: &[demo::Artifact],
        details: &str,
    ) -> Result<(), Error> {
        let a = &entry.address;
        let mut text = format!(
            "\n{}\n\ncd {}\n",
            tr!(self.locale, "Run {run}", run = &a.id),
            shlex::try_quote(&a.workspace).unwrap()
        );
        if example.has_clients() {
            writeln!(
                text,
                "\n{cli} demo {}\n./bin/demo-env {cli} watch --run {}\n./bin/demo-env {cli} resume --run {}",
                example.name, a.id, a.id, cli = executable()?
            )
            .unwrap();
        }
        for file in files {
            writeln!(
                text,
                "\n{}\n{}\nSHA-256  {}",
                file.name, file.path, file.sha256
            )
            .unwrap();
        }
        if !details.is_empty() {
            write!(text, "\n{details}").unwrap();
        }
        self.note(&tr!(self.locale, "Project and files"), &text)
    }

    fn files(&self, files: &[demo::Artifact]) -> Result<(), Error> {
        let l = self.locale;
        let mut screen = Screen::open(self.stopped)?;
        let mut index = 0;
        let hints = if files.len() > 1 {
            tr!(l, "[ ] File   ↑↓ Scroll   Esc Back")
        } else {
            tr!(l, "↑↓ Scroll   Esc Back")
        };
        loop {
            let file = &files[index];
            let title = format!("{}   ·   {}/{}", file.name, index + 1, files.len());
            let text = l.text(&file.contents);
            match screen.key(&title, &text, &hints, false)? {
                Key::Esc | Key::Char('q') => return Ok(()),
                Key::Char(c @ ('[' | ']')) => {
                    navigate(
                        &mut index,
                        files.len(),
                        if c == ']' { Key::Down } else { Key::Up },
                    );
                    screen.scroll = 0;
                }
                _ => {}
            }
        }
    }

    fn details(&self, example: &Example, entry: &Entry) -> Result<(), Error> {
        let l = self.locale;
        let status = self.gallery.status(example, entry)?;
        if status.state == RunState::Queued {
            return self.open(example, Choice::Plan, &mut None);
        }
        if status.live && !entry.closed {
            self.gallery.execute(example, entry, Command::Watch)?;
            return Ok(());
        }
        let title = format!(
            "{}  /  {}",
            self.state(example, &status),
            self.cards[example.name].purpose
        );
        let closed = matches!(status.state, RunState::Succeeded | RunState::Cancelled);
        let mut body = String::new();
        let mut files = Vec::new();
        let mut details = String::new();
        let has_git =
            status.git_result.is_some() || status.jobs.iter().any(|job| job.accepted.is_some());
        if closed || has_git {
            let steps = &status.counts.steps;
            let repairs = status.counts.repairs.values().sum::<usize>();
            let checked = tr!(
                l,
                "Steps passed  {passed}/{total}",
                passed = steps.succeeded,
                total = steps.total
            );
            write!(body, "\n  {checked}").unwrap();
            if steps.skipped > 0 {
                write!(
                    body,
                    "    ·    {}",
                    tr!(l, "Skipped steps  {count}", count = steps.skipped)
                )
                .unwrap();
            }
            if repairs > 0 {
                write!(
                    body,
                    "    ·    {}",
                    tr!(l, "Repairs  {count}", count = repairs)
                )
                .unwrap();
            }
            for (step, n) in &status.counts.retries {
                write!(
                    body,
                    "\n  {}",
                    tr!(l, "Automatic retries · {step} × {n}", step, n)
                )
                .unwrap();
            }
            body.push_str("\n\n");
            let outputs = self.gallery.outputs(example, entry, &status)?;
            files = outputs.files;
            if has_git {
                render_git(l, &mut body, &mut details, &status, &outputs.audits);
            }
            let only_files = outputs.text.is_empty();
            for value in outputs.highlights.into_iter().chain(outputs.text) {
                let mut line = l.text(&value);
                for file in &files {
                    line = line.replace(&file.sha256, &format!("{:.12}…", file.sha256));
                }
                writeln!(body, "  {}", line.trim_end().replace('\n', "\n  ")).unwrap();
            }
            if !closed && !status.attention.is_empty() {
                for item in &status.attention {
                    if let Some(node) = item.node_id.as_deref().or(item.job_id.as_deref()) {
                        let reason = item.reason.as_ref().map(|r| l.text(r)).unwrap_or_default();
                        writeln!(body, "\n  ! {node}  {reason}").unwrap();
                    }
                }
            }
            if only_files
                && files.len() == 1
                && files[0].name.ends_with(".md")
                && let Some(title) = l.text(&files[0].contents).lines().next()
            {
                writeln!(body, "  {title}").unwrap();
            }
            if !files.is_empty() {
                let names = files
                    .iter()
                    .map(|f| f.name.as_str())
                    .collect::<Vec<_>>()
                    .join("   ");
                write!(body, "\n  {}", tr!(l, "Files   {names}", names)).unwrap();
            }
            if !status.requirements.clients.is_empty() {
                write!(
                    body,
                    "\n\n  {}\n  {}",
                    tr!(
                        l,
                        "Local simulator runs {clients}. Autopilot handles calls, waits and decisions.",
                        clients = status.requirements.clients.join(", ")
                    ),
                    tr!(
                        l,
                        "Open w → Enter to view sessions, Enter to expand tool calls, and [ ] to compare attempts."
                    )
                )
                .unwrap();
            }
        } else {
            if !status.requirements.clients.is_empty() {
                writeln!(
                    body,
                    "{}\n{}\n",
                    tr!(
                        l,
                        "Local simulator runs {clients}. Run commands from this directory through ./bin/demo-env.",
                        clients = status.requirements.clients.join(", ")
                    ),
                    tr!(
                        l,
                        "Open w → Enter to view sessions, Enter to expand tool calls, and [ ] to compare attempts."
                    )
                )
                .unwrap();
            }
            for item in &status.attention {
                let Some(id) = item.node_id.as_ref().or(item.job_id.as_ref()) else {
                    continue;
                };
                let reason = item.reason.as_ref().map(|r| l.text(r)).unwrap_or_default();
                writeln!(body, "\n  {id} · {}", l.phrase(&reason)).unwrap();
                if let Some(attempt) = item.attempt_id.as_ref() {
                    if status.unknown.get(id) == Some(attempt) {
                        writeln!(body, "  {attempt} · {}\n  {}", tr!(l, "effect unknown"),
                            tr!(l, "Check the external effects before deciding. Approval allows one retry of the action.")).unwrap();
                    } else if item.kind == crate::app::view::Kind::Failed {
                        writeln!(body, "  {attempt}").unwrap();
                        if let Some(reason) = self.gallery.failure_reason(example, entry, id)? {
                            writeln!(body, "  {reason}").unwrap();
                        }
                    }
                }
            }
            if status.attention.is_empty() {
                body.push_str(&self.gallery.summary(example, entry)?);
            } else {
                let next = if status.unknown.is_empty() {
                    tr!(l, "Press r to resume. Use ? to review a pending question.")
                } else {
                    tr!(l, "Press w then ? to review the retry before deciding.")
                };
                write!(body, "\n  {next}").unwrap();
            }
        }
        let mut hints = String::new();
        if !files.is_empty() {
            hints.push_str(&tr!(l, "f View files   "));
        }
        if !closed && !status.live {
            hints.push_str(&tr!(l, "r Resume   "));
        }
        hints.push_str(&tr!(l, "g Steps   "));
        hints.push_str(&tr!(
            l,
            "i Paths   w Graph and attempts   ↑↓ Scroll   q Back"
        ));

        let mut screen = Screen::open(self.stopped)?;
        loop {
            let command = match screen.key(&title, &body, &hints, false)? {
                Key::Esc | Key::Char('q') => return Ok(()),
                Key::Char('w') => Command::Watch,
                Key::Char('r') if !closed && !status.live => Command::Resume,
                Key::Char(c @ ('i' | 'f' | 'g'))
                    if c == 'i' || (c == 'f' && !files.is_empty()) || c == 'g' =>
                {
                    drop(screen);
                    match c {
                        'i' => {
                            if !closed && !status.attention.is_empty() {
                                let summary = self.gallery.summary(example, entry)?;
                                self.paths(
                                    example,
                                    entry,
                                    &files,
                                    &format!("{summary}\n{details}"),
                                )?;
                            } else {
                                self.paths(example, entry, &files, &details)?;
                            }
                        }
                        'f' => self.files(&files)?,
                        _ => self.guide(example)?,
                    }
                    screen = Screen::open(self.stopped)?;
                    continue;
                }
                _ => continue,
            };
            drop(screen);
            self.gallery.execute(example, entry, command)?;
            if matches!(command, Command::Resume)
                && let Some(finished) = self
                    .gallery
                    .history(example)?
                    .iter()
                    .find(|e| e.address == entry.address && e.closed)
            {
                return self.details(example, finished);
            }
            return Ok(());
        }
    }

    fn guide(&self, example: &Example) -> Result<(), Error> {
        let story = self.cards[example.name].story.as_ref().expect("demo card");
        let cli = executable()?;
        let mut text = story
            .guide
            .clone()
            .unwrap_or_else(|| format!("{}\n{}\n{}", story.task, story.flow, story.result));
        write!(
            text,
            "\n\n{}\n{}\n\n{} get examples {}",
            tr!(self.locale, "Back in the gallery, press c to try it"),
            story.exercise,
            cli,
            example.name
        )
        .unwrap();
        self.note(
            &tr!(self.locale, "Steps  /  {name}", name = example.name),
            &text.replace("{{cli}}", &cli),
        )
    }

    fn copy(&self, example: &Example) -> Result<(), Error> {
        let l = self.locale;
        let program = executable()?;
        let mut name = example.copy_name();
        let mut screen = Screen::open(self.stopped)?;
        let mut editing = false;
        let mut reason = String::new();
        loop {
            let path = self.gallery.destination(&name);
            let dest = path
                .as_ref()
                .map_or_else(|_| name.clone(), |p| p.display().to_string());
            let warning = if example.has_clients() {
                format!(
                    "\n\n{}",
                    tr!(
                        l,
                        "Outside the training environment, a regular agent workflow may invoke an installed client. Run copy commands through ./bin/demo-env."
                    )
                )
            } else {
                String::new()
            };
            let text = format!(
                "{}{warning}\n\n{dest}{}\n\n{reason}",
                tr!(l, "Copy only the original files. No commands will run."),
                if editing { "▏" } else { "" }
            );
            let hints = if editing {
                tr!(l, "Enter Check destination   Esc Cancel")
            } else {
                tr!(l, "Enter Copy   e Edit name   Esc Cancel")
            };
            match screen.key(&tr!(l, "Use as a template"), &text, &hints, false)? {
                Key::Esc => return Ok(()),
                Key::Char('e') if !editing => {
                    name.clear();
                    editing = true;
                }
                Key::Char(c) if editing && !c.is_control() => name.push(c),
                Key::Delete if editing => {
                    name.pop();
                }
                Key::Enter if editing => match path {
                    Err(e) => reason = l.text(&e.into()),
                    Ok(_) => {
                        editing = false;
                        reason.clear();
                    }
                },
                Key::Enter => match self.gallery.copy(example, &name) {
                    Ok(_) => {
                        drop(screen);
                        return self.copy_ready(example, &name, &program);
                    }
                    Err(e) => reason = l.text(&e.into()),
                },
                _ => {}
            }
        }
    }

    fn copy_ready(&self, example: &Example, name: &str, program: &str) -> Result<(), Error> {
        let l = self.locale;
        let path = format!("./{name}");
        let commands_for = |cli: &str| {
            let mut help = format!("{cli} get examples {}", example.name);
            if example.has_clients() {
                write!(help, "\n\n{}\n./bin/demo-env {cli} watch --run ID\n./bin/demo-env {cli} answer Q --run ID --text \"...\"\n./bin/demo-env {cli} resume --run ID\n./bin/demo-env {cli} retry STEP --run ID",
                    tr!(l, "Use ./bin/demo-env for the rest of the cycle:")).unwrap();
            }
            (example.commands(cli).expect("demo"), help)
        };

        // Prefer a short local shell variable if a command would wrap at 80 columns.
        let mut cli = program;
        let (mut commands, mut help) = commands_for(cli);
        if commands
            .lines()
            .chain(help.lines())
            .any(|line| line.width() > 77)
        {
            cli = r#""$AP_BIN""#;
            (commands, help) = commands_for(cli);
            commands = format!("AP_BIN={program}\n{commands}");
        }
        let exercise = self.cards[example.name]
            .story
            .as_ref()
            .expect("demo card")
            .exercise
            .replace("{{cli}}", cli);
        let commands = format!("cd {}\n{commands}", shlex::try_quote(&path).unwrap());
        let columns = commands
            .lines()
            .chain(help.lines())
            .map(UnicodeWidthStr::width)
            .max()
            .unwrap()
            + 3;
        let body = format!(
            "{commands}\n\n{}\n{exercise}\n\n{help}",
            tr!(l, "Try it in this copy")
        );
        self.show_note(&tr!(l, "Copy ready"), &body, columns)
    }

    fn note(&self, title: &str, body: &str) -> Result<(), Error> {
        self.show_note(title, body, 0)
    }

    fn show_note(&self, title: &str, body: &str, columns: usize) -> Result<(), Error> {
        let mut screen = Screen::open(self.stopped)?;
        loop {
            let warning;
            let title = if columns > 0 && columns > Screen::columns()? {
                warning = format!(
                    "{title}\n{}",
                    tr!(
                        self.locale,
                        "Widen the terminal to {columns} columns before copying commands.",
                        columns
                    )
                );
                &warning
            } else {
                title
            };
            if matches!(
                screen.key(
                    title,
                    body,
                    &tr!(self.locale, "↑↓ Scroll   Esc Back"),
                    false
                )?,
                Key::Esc | Key::Enter | Key::Char('q')
            ) {
                return Ok(());
            }
        }
    }
}

// Use the same order, visible predecessors and lanes as watch. Keep the
// owner's complete plan and JSON available even for an older plan format.
fn overview(locale: &Locale, plan: &crate::app::Plan, clients: &[String]) -> Result<String, Error> {
    use crate::app::{Condition, Names, Operation};
    use crate::cli::{command_line, plan, watch::graph::Graph};

    let invalid =
        |error: String| Error::Runtime(msg!("Cannot read the checked plan.").within(error));
    let (order, ancestors) = plan.display_order().map_err(invalid)?;
    let mut text = format!(
        "\n  {}\n",
        tr!(
            locale,
            "Parallel limit  {limit}",
            limit = plan.execution.max_parallel
        )
    );
    if !clients.is_empty() {
        writeln!(
            text,
            "  {}",
            tr!(
                locale,
                "Local simulator runs {clients}. Autopilot handles calls, waits and decisions.",
                clients = clients.join(", ")
            )
        )
        .unwrap();
    }
    for (resource, capacity) in &plan.resources {
        writeln!(
            text,
            "  {}",
            tr!(
                locale,
                "Resource {resource}  ·  limit {capacity}",
                resource,
                capacity
            )
        )
        .unwrap();
    }

    let mut sections = Vec::new();
    if let Some(queue) = &plan.queue {
        let key = |id: &String| {
            queue
                .jobs
                .iter()
                .find(|j| j.job_id == *id)
                .and_then(|j| j.source.as_ref())
                .map_or(id, |source| &source.key)
                .clone()
        };
        for job in &queue.jobs {
            let mut label = key(&job.job_id);
            if let Some(chain) = queue.chains.get(&job.job_id) {
                let role = if chain.candidate.is_some() {
                    tr!(locale, "Series")
                } else {
                    tr!(locale, "Independent commit")
                };
                write!(label, "   ·   {role}").unwrap();
            }
            for dep in &job.after {
                write!(label, "   ←   {}", key(dep)).unwrap();
            }
            sections.push((&job.job_id, label));
        }
        for (id, audit) in &queue.audits {
            let group = audit.group.iter().map(key).collect::<Vec<_>>().join(" + ");
            sections.push((id, format!("{id} ({})   ←   {group}", audit.workflow)));
        }
    } else {
        let mut label = plan.workflow.clone();
        for (name, value) in &plan.inputs {
            write!(label, "   {name}={value}").unwrap();
        }
        sections.push((&plan.job_id, label));
    }

    for (job, label) in sections {
        writeln!(text, "\n  {label}").unwrap();
        let visible = order
            .iter()
            .copied()
            .filter(|id| {
                plan.nodes[*id].internal_to.is_none()
                    && (plan.queue.is_none() || (*id != job && plan.job(id) == job))
            })
            .collect();
        let graph = Graph::build(plan, job, visible, &ancestors, &Names::new());
        let short = |id: &str| id.strip_prefix(&format!("{job}/")).unwrap_or(id).to_owned();
        for (index, row) in graph.rows.iter().enumerate() {
            let node = &plan.nodes[&row.id];
            let operation = &plan.definitions[&node.uses].operation;
            let command = match operation {
                Operation::External { argv, .. } | Operation::Command { argv } => {
                    command_line(argv)
                }
                Operation::Local => node.uses.clone(),
                other => plan::action(locale, other),
            };
            let mut step = short(&row.id);
            if node.foreach.as_ref().is_some_and(|g| g.members.is_none()) {
                step.push_str(" × N");
            }
            if let Some(before) = &row.before {
                writeln!(text, "    {before}").unwrap();
            }
            let mut rails = row.rails.chars().collect::<Vec<_>>();
            rails.resize(graph.width, ' ');
            rails[row.lane * 2] = if matches!(operation, Operation::Approval) {
                '◇'
            } else {
                '○'
            };
            let rails: String = rails.into_iter().collect();
            write!(text, "    {rails}  {step:<15} {command}").unwrap();
            if !node.resources.is_empty() {
                write!(
                    text,
                    "   ·   {}",
                    tr!(
                        locale,
                        "resources {names}",
                        names = plan::names(&node.resources)
                    )
                )
                .unwrap();
            }
            if let Some(condition) = &node.when {
                match condition {
                    Condition::Equal { from, eq } => write!(
                        text,
                        " · when {}={}",
                        short(from),
                        plan::literal(locale, eq)
                    ),
                    Condition::NonEmpty { non_empty } => {
                        write!(text, "   ·   when.nonEmpty = {}", short(non_empty))
                    }
                }
                .unwrap();
            }
            if let Some(policy) = &node.retry
                && policy.limit > 0
            {
                let causes = policy
                    .on
                    .iter()
                    .map(|cause| {
                        serde_json::to_value(cause)
                            .unwrap()
                            .as_str()
                            .unwrap()
                            .to_owned()
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                write!(
                    text,
                    "   ·   {}",
                    tr!(
                        locale,
                        "retry {limit} × {seconds} s ({causes})",
                        limit = policy.limit,
                        seconds = policy.delay_ms.unwrap_or_default() / 1000,
                        causes
                    )
                )
                .unwrap();
            }
            text.push('\n');
            if row.outgoing.len() > 1
                || plan.queue.as_ref().is_none_or(|q| q.jobs.len() == 1)
                    && graph
                        .rows
                        .get(index + 1)
                        .is_some_and(|next| next.before.is_none())
            {
                writeln!(text, "    {}", row.after).unwrap();
            }
        }
    }
    for (name, review) in &plan.reviews {
        if let Some(action) = plan::integration_repair(locale, plan, name) {
            writeln!(text, "\n  {name}  ·  {action}").unwrap();
        } else if review.max_repairs == 0 {
            writeln!(
                text,
                "\n  {name}  ·  {}",
                tr!(
                    locale,
                    "Rejection stops this version. No automatic repair (maxRepairs = 0)."
                )
            )
            .unwrap();
        } else {
            writeln!(
                text,
                "\n  ↩ {}",
                tr!(
                    locale,
                    "On rejection, return to {step}. Repair limit  {limit}",
                    step = name,
                    limit = review.max_repairs
                )
            )
            .unwrap();
        }
    }
    if let Some(settings) = plan.queue.as_ref().and_then(|q| q.settings.as_ref()) {
        writeln!(
            text,
            "\n  {}",
            tr!(
                locale,
                "Verify  {command}  ·  project repair limit {n}",
                command = command_line(&settings.git.verify),
                n = settings.git.max_repairs
            )
        )
        .unwrap();
        if let Some(key) = &settings.resolve {
            let executor = plan::action(locale, &plan.definitions[key].operation);
            writeln!(
                text,
                "  {}  ·  {executor}",
                tr!(locale, "Conflict resolution  {operation}", operation = key)
            )
            .unwrap();
        }
    }
    Ok(text)
}

fn render_git(
    locale: &Locale,
    body: &mut String,
    details: &mut String,
    status: &Status,
    audits: &[AuditResult],
) {
    if let Some(result) = &status.git_result {
        let c = &result.comparison;
        if let Some(sha) = &result.result_sha {
            let kind = if result.complete {
                tr!(locale, "Series · complete")
            } else if result.partial {
                tr!(locale, "Series · partial result")
            } else {
                tr!(locale, "Series · intermediate result")
            };
            writeln!(body, "  {kind} · {:.8} → {sha:.8}", c.base_sha).unwrap();
            if let Some(warning) = &result.branch_warning {
                writeln!(body, "  {}", locale.text(warning)).unwrap();
            } else if result.observed_head.as_deref() == Some(c.base_sha.as_str()) {
                writeln!(
                    body,
                    "  {}",
                    tr!(
                        locale,
                        "Source branch {branch} stayed at {base}",
                        branch = c.branch(),
                        base = format!("{:.8}", c.base_sha)
                    )
                )
                .unwrap();
            }
            if let Some(save) = &result.save {
                writeln!(details, "{}", observation::save(locale, save)).unwrap();
            }
            writeln!(
                details,
                "{kind} · {}\n{}\n{}",
                c.source_branch,
                observation::stats(locale, c),
                observation::comparison(locale, c, sha)
            )
            .unwrap();
        } else {
            writeln!(
                body,
                "  {}",
                tr!(
                    locale,
                    "Series · {branch} · base {base} · nothing accepted yet",
                    branch = &c.source_branch,
                    base = format!("{:.8}", c.base_sha)
                )
            )
            .unwrap();
        }
    }

    let mut jobs: Vec<_> = status
        .jobs
        .iter()
        .filter_map(|job| Some((job, job.accepted.as_ref()?)))
        .collect();
    jobs.sort_by_key(|(job, _)| {
        status
            .order
            .iter()
            .position(|id| id == &job.job_id)
            .unwrap_or(usize::MAX)
    });
    for (job, accepted) in jobs {
        let label = if accepted.independent {
            tr!(locale, "Independent commit")
        } else {
            job.source
                .as_ref()
                .map_or_else(|| job.job_id.clone(), |s| s.key.clone())
        };
        let mut line = label.clone();
        if let Some(sha) = &accepted.candidate_sha {
            write!(line, " · {sha:.8}").unwrap();
        }
        observation::conflict(locale, accepted, 8, &mut line);
        writeln!(body, "  {}", line.replace('\n', "\n  ")).unwrap();
        writeln!(
            details,
            "\n{} · {label}\n{}",
            job.job_id,
            observation::candidate(locale, accepted, 8, true)
        )
        .unwrap();
    }

    for audit in audits {
        let group = audit.group.join(", ");
        writeln!(
            body,
            "  {}",
            tr!(
                locale,
                "Audit {id} ({group}) · {state}",
                id = &audit.job_id,
                group,
                state = if audit.state == "succeeded" {
                    tr!(locale, "Audit passed")
                } else {
                    audit.state.clone()
                }
            )
        )
        .unwrap();
        for message in &audit.messages {
            writeln!(details, "\n{} · {message}", audit.job_id).unwrap();
        }
    }
    writeln!(
        body,
        "  {}\n",
        tr!(locale, "i  Compare and save commits before clean")
    )
    .unwrap();
}
