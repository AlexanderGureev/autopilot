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
                let mut text = String::from("\n");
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
                let timing = if requirements.clients.is_empty() {
                    tr!(
                        l,
                        "≈ {seconds} s   ·   {tools}   ·   Offline   ·   {answer}",
                        answer,
                        seconds = requirements.seconds,
                        tools
                    )
                } else {
                    tr!(
                        l,
                        "≈ {seconds} s   ·   {tools}   ·   Offline   ·   Local simulator   ·   {answer}",
                        answer,
                        seconds = requirements.seconds,
                        tools
                    )
                };
                writeln!(text, "\n  {timing}\n").unwrap();
                for (label, value) in [
                    (tr!(l, "Task"), &story.task),
                    (tr!(l, "Steps"), &story.flow),
                    (tr!(l, "Result"), &story.result),
                ] {
                    writeln!(
                        text,
                        "  {label:<10} {}\n",
                        value.replace('\n', "\n             ")
                    )
                    .unwrap();
                }
                let guide = story.guide.as_deref();
                let mut info = String::new();
                if guide.is_some() {
                    info.push_str(&tr!(l, "g Steps   "));
                }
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
                        screen.scroll = 0;
                    }
                    Key::Esc | Key::Char('q') => return Ok(()),
                    Key::Char('g') if guide.is_some() => break (key, selected),
                    Key::Char('i') if selected.is_some() => break (key, selected),
                    Key::Enter | Key::Char('h' | 'c' | 'p') => break (key, selected),
                    _ => {}
                }
            };
            drop(screen);

            let e = examples[index];
            let mut id = None;
            let result = match key {
                Key::Char('c') => self.copy(e),
                Key::Char('g') => self.note(
                    &tr!(l, "Steps  /  {name}", name = e.name),
                    cards[e.name]
                        .story
                        .as_ref()
                        .and_then(|s| s.guide.as_deref())
                        .expect("card guide"),
                ),
                Key::Char('h') => self.history(e),
                Key::Char('i') => self.paths(e, selected.as_ref().expect("selected run"), &[]),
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
                    let overview = overview(l, &plan, &clients)?;
                    let json = serde_json::to_string_pretty(&plan)
                        .map_err(|e| Error::Runtime(e.to_string().into()))?;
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
                key @ (Key::Up | Key::Down) => navigate(&mut index, entries.len(), key),
                Key::Char('i') => {
                    drop(screen);
                    return self.paths(example, entry, &[]);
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
            "{}\n{}\n\nap cancel --run {}",
            self.incomplete(status),
            entry.address.workspace,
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
                "\nap demo {}\n./bin/demo-env ap watch --run {}\n./bin/demo-env ap resume --run {}",
                example.name, a.id, a.id
            )
            .unwrap();
        }
        for file in files {
            writeln!(text, "\n{}\n{}", file.name, file.path).unwrap();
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
        let title = format!(
            "{}  /  {}",
            self.state(example, &status),
            self.cards[example.name].purpose
        );
        let closed = matches!(status.state, RunState::Succeeded | RunState::Cancelled);
        let mut body = String::new();
        let mut files = Vec::new();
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
            body.push_str("\n\n");
            let outputs = self.gallery.outputs(example, entry, &status)?;
            files = outputs.files;
            if has_git {
                render_git(l, &mut body, &status, &files, &outputs.audits);
            }
            for value in outputs.text {
                writeln!(
                    body,
                    "  {}",
                    l.text(&value).trim_end().replace('\n', "\n  ")
                )
                .unwrap();
            }
            if !closed && !status.attention.is_empty() {
                for item in &status.attention {
                    if let Some(node) = item.node_id.as_deref().or(item.job_id.as_deref()) {
                        let reason = item.reason.as_ref().map(|r| l.text(r)).unwrap_or_default();
                        writeln!(body, "\n  ! {node}  {reason}").unwrap();
                    }
                }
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
                        "Local simulator runs {clients}. Return with ap demo {name}, or run commands from this directory through ./bin/demo-env.",
                        clients = status.requirements.clients.join(", "),
                        name = example.name
                    ),
                    tr!(
                        l,
                        "Open w → Enter to view sessions, Enter to expand tool calls, and [ ] to compare attempts."
                    )
                )
                .unwrap();
            }
            body.push_str(&self.gallery.summary(example, entry)?);
        }
        let guide = self.cards[example.name]
            .story
            .as_ref()
            .and_then(|s| s.guide.as_deref());
        let mut hints = String::new();
        if !files.is_empty() {
            hints.push_str(&tr!(l, "f View files   "));
        }
        if !closed && !status.live {
            hints.push_str(&tr!(l, "r Resume   "));
        }
        if guide.is_some() {
            hints.push_str(&tr!(l, "g Steps   "));
        }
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
                    if c == 'i'
                        || (c == 'f' && !files.is_empty())
                        || (c == 'g' && guide.is_some()) =>
                {
                    drop(screen);
                    match c {
                        'i' => self.paths(example, entry, &files)?,
                        'f' => self.files(&files)?,
                        _ => self.note(
                            &tr!(l, "Steps  /  {name}", name = example.name),
                            guide.unwrap(),
                        )?,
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

    fn copy(&self, example: &Example) -> Result<(), Error> {
        let l = self.locale;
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
                    Ok(path) => {
                        let path = path.display().to_string();
                        let commands = example.commands().expect("demo");
                        let extra = if example.has_clients() {
                            format!(
                                "\n\n{}\n./bin/demo-env ap watch --run ID\n./bin/demo-env ap answer Q --run ID --text \"...\"\n./bin/demo-env ap resume --run ID\n./bin/demo-env ap retry STEP --run ID",
                                tr!(l, "Use ./bin/demo-env for the rest of the cycle:")
                            )
                        } else {
                            String::new()
                        };
                        drop(screen);
                        return self.note(
                            &tr!(l, "Copy ready"),
                            &format!("cd {}\n{commands}{extra}", shlex::try_quote(&path).unwrap()),
                        );
                    }
                    Err(e) => reason = l.text(&e.into()),
                },
                _ => {}
            }
        }
    }

    fn note(&self, title: &str, body: &str) -> Result<(), Error> {
        let mut screen = Screen::open(self.stopped)?;
        loop {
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

// A brief view of ap plan --json. Keep the owner's full text and JSON
// available for the complete bindings, conditions and program arguments.
fn overview(locale: &Locale, plan: &Value, clients: &[String]) -> Result<String, Error> {
    let invalid = || Error::Runtime(msg!("Cannot read the checked plan."));
    let nodes = plan["nodes"].as_object().ok_or_else(invalid)?;
    let mut text = format!(
        "\n  {}\n",
        tr!(
            locale,
            "Parallel limit  {limit}",
            limit = plan["execution"]["maxParallel"].to_string()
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
    if let Some(resources) = plan["resources"].as_object() {
        for (resource, capacity) in resources {
            writeln!(
                text,
                "  {}",
                tr!(
                    locale,
                    "Resource {resource}  ·  limit {capacity}",
                    resource,
                    capacity = capacity.to_string()
                )
            )
            .unwrap();
        }
    }
    let key = |job: &Value| {
        job["source"]["key"]
            .as_str()
            .or(job["jobId"].as_str())
            .unwrap_or_default()
            .to_owned()
    };
    let mut sections = Vec::new();
    if let Some(jobs) = plan["queue"]["jobs"].as_array() {
        let chains = plan["queue"]["chains"].as_object();
        for job in jobs {
            let id = job["jobId"].as_str().ok_or_else(invalid)?;
            let mut label = key(job);
            if let Some(chain) = chains.and_then(|c| c.get(id)) {
                let role = if chain.get("candidate").and_then(Value::as_str).is_some() {
                    tr!(locale, "Series")
                } else {
                    tr!(locale, "Independent commit")
                };
                write!(label, "   ·   {role}").unwrap();
            }
            for dep in job["after"].as_array().ok_or_else(invalid)? {
                let parent = jobs
                    .iter()
                    .find(|j| j["jobId"] == *dep)
                    .ok_or_else(invalid)?;
                write!(label, "   ←   {}", key(parent)).unwrap();
            }
            sections.push((format!("{id}/"), label));
        }
        if let Some(audits) = plan["queue"]["audits"].as_object() {
            for (audit_id, audit) in audits {
                let workflow = audit["workflow"].as_str().unwrap_or("audit");
                let mut label = format!("{audit_id} ({workflow})");
                if let Some(group) = audit["group"].as_array() {
                    let members = group
                        .iter()
                        .filter_map(Value::as_str)
                        .map(|member| {
                            jobs.iter()
                                .find(|j| j["jobId"].as_str() == Some(member))
                                .map_or_else(|| member.to_owned(), key)
                        })
                        .collect::<Vec<_>>()
                        .join(" + ");
                    if !members.is_empty() {
                        write!(label, "   ←   {members}").unwrap();
                    }
                }
                sections.push((format!("{audit_id}/"), label));
            }
        }
    } else {
        let mut label = plan["workflow"].as_str().ok_or_else(invalid)?.to_owned();
        for (name, value) in plan["inputs"].as_object().ok_or_else(invalid)? {
            write!(label, "   {name}={value}").unwrap();
        }
        sections.push((String::new(), label));
    }
    for (prefix, label) in sections {
        writeln!(text, "\n  {label}").unwrap();
        for (name, node) in nodes
            .iter()
            .filter(|(name, node)| name.starts_with(&prefix) && node["internalTo"].is_null())
        {
            let uses = node["uses"].as_str().ok_or_else(invalid)?;
            let definition = &plan["definitions"][uses];
            let command = definition["argv"].as_array().map_or_else(
                || {
                    definition["executor"]
                        .as_str()
                        .map_or_else(|| uses.to_owned(), str::to_owned)
                },
                |args| {
                    args.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" ")
                },
            );
            let short = |s: &str| s.strip_prefix(&prefix).unwrap_or(s).to_owned();
            let needs = node["needs"]
                .as_array()
                .ok_or_else(invalid)?
                .iter()
                .filter_map(Value::as_str)
                .map(short)
                .collect::<Vec<_>>();
            let mut step = short(name);
            if node["foreach"].is_object() && node["foreach"].get("members").is_none() {
                step.push_str(" × N");
            }
            write!(text, "    {step:<15} {command}").unwrap();
            let resources: Vec<_> = node["resources"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            if !resources.is_empty() {
                write!(
                    text,
                    "   ·   {}",
                    tr!(locale, "resources {names}", names = resources.join(", "))
                )
                .unwrap();
            }
            if !needs.is_empty() {
                write!(text, "   ←   {}", needs.join(" + ")).unwrap();
            }
            if let Some(retry) = node.get("retry").filter(|r| r.is_object())
                && let Some(limit) = retry["limit"].as_u64().filter(|&n| n > 0)
            {
                let seconds = retry["delayMs"].as_u64().unwrap_or_default() / 1000;
                let causes = retry["on"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ");
                write!(
                    text,
                    "   ·   {}",
                    tr!(
                        locale,
                        "retry {limit} × {seconds} s ({causes})",
                        limit,
                        seconds,
                        causes
                    )
                )
                .unwrap();
            }
            text.push('\n');
        }
    }
    if let Some(reviews) = plan["reviews"].as_object() {
        for (name, review) in reviews {
            writeln!(
                text,
                "\n  ↩ {}",
                tr!(
                    locale,
                    "On rejection, return to {step}. Repair limit  {limit}",
                    step = name,
                    limit = review["maxRepairs"].to_string()
                )
            )
            .unwrap();
        }
    }
    if let Some(settings) = plan["queue"]["settings"].as_object() {
        if let Some(argv) = settings.get("verify").and_then(Value::as_array) {
            let command = argv
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" ");
            let limit = settings
                .get("maxRepairs")
                .and_then(Value::as_u64)
                .unwrap_or_default();
            writeln!(
                text,
                "\n  {}",
                tr!(
                    locale,
                    "Verify  {command}  ·  project repair limit {n}",
                    command,
                    n = limit
                )
            )
            .unwrap();
        }
        if let Some(key) = settings.get("resolve").and_then(Value::as_str) {
            let executor = plan["definitions"][key]["executor"].as_str().unwrap_or(key);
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
    status: &Status,
    files: &[demo::Artifact],
    audits: &[AuditResult],
) {
    let mut push_block = |text: &str| {
        writeln!(body, "  {}\n", text.trim_end().replace('\n', "\n  ")).unwrap();
    };
    if let Some(result) = &status.git_result {
        let c = &result.comparison;
        let block = if let Some(sha) = &result.result_sha {
            let kind = if result.complete {
                tr!(locale, "Series · complete")
            } else if result.partial {
                tr!(locale, "Series · partial result")
            } else {
                tr!(locale, "Series · intermediate result")
            };
            let mut text = format!(
                "{kind} · {} · {:.8} → {sha:.8}",
                c.source_branch, c.base_sha
            );
            if let Some(warning) = &result.branch_warning {
                write!(text, "\n{}", locale.text(warning)).unwrap();
            } else if result.observed_head.as_deref() == Some(c.base_sha.as_str()) {
                write!(
                    text,
                    "\n{}",
                    tr!(
                        locale,
                        "Source branch {branch} stayed at {base}",
                        branch = c.branch(),
                        base = &c.base_sha
                    )
                )
                .unwrap();
            }
            write!(
                text,
                "\n{}\n{}",
                observation::stats(locale, c),
                observation::comparison(locale, c, sha)
            )
            .unwrap();
            if let Some(save) = &result.save {
                write!(text, "\n{}", observation::save(locale, save)).unwrap();
            }
            text
        } else {
            tr!(
                locale,
                "Series · {branch} · base {base} · nothing accepted yet",
                branch = &c.source_branch,
                base = &c.base_sha
            )
        };
        push_block(&block);
    }

    for job in status
        .jobs
        .iter()
        .filter(|job| job.accepted.as_ref().is_some_and(|v| v.independent))
    {
        let accepted = job.accepted.as_ref().unwrap();
        let mut text = format!("{} ({})", job.job_id, job.workflow);
        write!(
            text,
            "\n{}",
            observation::candidate(locale, accepted, 8, true)
        )
        .unwrap();
        for file in files.iter().filter(|f| f.job_id == job.job_id) {
            write!(
                text,
                "\n{}",
                tr!(
                    locale,
                    "Patch  {name}  ·  {path}",
                    name = &file.name,
                    path = &file.path
                )
            )
            .unwrap();
        }
        push_block(&text);
    }

    let ordered = |job_id: &str| {
        status
            .order
            .iter()
            .position(|id| id == job_id)
            .unwrap_or(usize::MAX)
    };
    let mut series_jobs: Vec<_> = status
        .jobs
        .iter()
        .filter(|job| job.accepted.as_ref().is_some_and(|v| !v.independent))
        .collect();
    series_jobs.sort_by_key(|job| ordered(&job.job_id));
    for job in series_jobs {
        let accepted = job.accepted.as_ref().unwrap();
        let label = match &job.source {
            Some(source) => format!("{} · {}", job.job_id, source.key),
            None => job.job_id.clone(),
        };
        let text = format!(
            "{label}\n{}",
            observation::candidate(locale, accepted, 8, true)
        );
        push_block(&text);
    }

    for audit in audits {
        let group = audit.group.join(", ");
        let mut text = tr!(
            locale,
            "Audit {id} ({group}) · {state}",
            id = &audit.job_id,
            group,
            state = &audit.state
        );
        for message in &audit.messages {
            write!(text, "\n{message}").unwrap();
        }
        push_block(&text);
    }
}
