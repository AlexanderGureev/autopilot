pub(super) use crate::app::view::Kind;
use crate::app::view::{Job, RunState, Summary};
use unicode_width::UnicodeWidthStr;

use super::marks::{Mark, SLOT, mark};
use super::paint::*;
use super::voice::Voices;
use crate::app::{Map, Operation, Session, Status, Turn};
use crate::cli::command_line;

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub(super) fn spinner(tick: usize) -> &'static str {
    SPINNER[tick % SPINNER.len()]
}

pub(super) fn elapsed(ms: u64) -> String {
    let seconds = ms / 1000;
    let clock = format!("{:02}:{:02}", seconds / 60 % 60, seconds % 60);
    if seconds >= 3600 {
        format!("{}:{clock}", seconds / 3600)
    } else {
        clock
    }
}

pub(super) fn stamp(start: u64, time: Option<u64>) -> String {
    time.map_or("??:??".into(), |t| elapsed(t.saturating_sub(start)))
}

pub(super) fn step_time(ms: Option<&u64>, running: bool) -> String {
    match ms {
        Some(ms) if *ms < 1000 && !running => "< 1 с".into(),
        Some(ms) => elapsed(*ms),
        None => "—".into(),
    }
}

// The noun after «N из».
pub(super) fn out_of(n: usize, one: &'static str, many: &'static str) -> &'static str {
    if n % 10 == 1 && n % 100 != 11 {
        one
    } else {
        many
    }
}

pub(super) fn progress(kind: Kind) -> (&'static str, &'static str, &'static str) {
    match kind {
        Kind::Running => (ORANGE, "●", "В работе"),
        Kind::Paused => (GOLD, "Ⅱ", "Пауза"),
        Kind::NeedsAttention => (GOLD, "◆", "Нужно решение"),
        Kind::Failed => (RED, "×", "Ошибка"),
        Kind::Completed => (GREEN, "✓", "Завершено"),
        Kind::Cancelled => (MUTED, "×", "Отменено"),
        Kind::Waiting => (MUTED, "○", "Ожидание"),
    }
}

pub(super) fn state(
    s: &Session,
    id: &str,
    live: bool,
    tick: usize,
) -> (&'static str, &'static str, &'static str) {
    if s.answerable() && s.state.requests().values().any(|q| q.node_id == id) {
        return (GOLD, "?", "Ждёт ответа");
    }
    match s.state.status(id).unwrap_or(&Status::Waiting) {
        Status::Succeeded { .. } => (GREEN, "✓", "Готово"),
        Status::Skipped { .. } => (MUTED, "–", "Пропущен"),
        Status::Failed { .. } => (RED, "×", "Ошибка"),
        Status::Blocked { .. } if s.state.verifying(id) => (GOLD, "!", "Нужна сверка"),
        Status::Blocked { .. } => (GOLD, "!", "Блокировка"),
        Status::Held { .. } => (MUTED, "○", "Задержан"),
        Status::Cancelled => (MUTED, "×", "Отменён"),
        Status::Running { .. } if !live => (GOLD, "!", "Нужна сверка"),
        Status::Running { .. } => (ORANGE, spinner(tick), "Выполняется"),
        Status::Active => (BLUE, "◆", "Открыт"),
        Status::Waiting => (MUTED, "○", "Ожидает"),
    }
}

// The full name outside the job shown in the header.
pub(super) fn label(s: &Session, id: &str, heading: Option<&str>) -> String {
    let job = s.plan.job(id);
    match s.plan.service(id) {
        _ if heading == Some(job) => s.plan.step_name(id).into(),
        Some(title) => format!("{job}/{title}"),
        None => id.into(),
    }
}

// The name inside its group and the depth of that group in the tree.
pub(super) fn short(s: &Session, id: &str, heading: Option<&str>) -> (usize, String) {
    let mut depth = 0;
    let mut parent = s.plan.nodes[id].parent.as_deref();
    while let Some(p) = parent {
        depth += usize::from(Some(p) != heading);
        parent = s.plan.nodes[p].parent.as_deref();
    }

    if s.plan.service(id).is_some() {
        return (depth, label(s, id, heading));
    }
    let name = s.plan.nodes[id]
        .parent
        .as_deref()
        .and_then(|p| id.strip_prefix(p))
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(id);
    (depth, name.into())
}

pub(super) fn workflow<'a>(s: &'a Session, id: &str) -> Option<&'a str> {
    match &s.plan.definitions[&s.plan.nodes[id].uses].operation {
        Operation::Workflow { workflow } => Some(workflow),
        _ => None,
    }
}

// Agents, people and Git are told apart by colour, programs stay plain.
// Known agent CLIs also carry the mark of their own screen.
pub(super) struct Actor {
    pub style: &'static str,
    pub name: String,
    pub mark: Option<&'static Mark>,
}

impl Actor {
    pub fn width(&self) -> usize {
        self.name.width() + self.mark.map_or(0, |_| SLOT)
    }

    // A name in focus keeps its colour, the others are muted. The mark of a
    // working agent moves.
    pub fn put(&self, line: &mut Line, focus: bool, working: Option<usize>) {
        let style = match (focus, self.mark) {
            (false, _) => MUTED.to_owned(),
            (true, Some(mark)) => mark.style(),
            (true, None) => self.style.to_owned(),
        };

        if let Some(mark) = self.mark {
            mark.put(line, working, !focus);
        }
        line.put(&style, &self.name);
    }
}

pub(super) fn actor(s: &Session, id: &str, full: bool) -> Actor {
    let operation = s
        .state
        .latest(id)
        .filter(|_| {
            matches!(
                s.state.status(id),
                Some(Status::Running { .. })
                    | Some(Status::Blocked { .. })
                    | Some(Status::Failed { .. })
            )
        })
        .map_or(&s.plan.definitions[&s.plan.nodes[id].uses].operation, |a| {
            &a.assignment.operation
        });
    let command = |argv: &[String]| {
        if full {
            command_line(argv)
        } else {
            argv[0].rsplit('/').next().unwrap_or(&argv[0]).to_owned()
        }
    };
    let plain = |style, name| Actor {
        style,
        name,
        mark: None,
    };

    match operation {
        Operation::Command { argv } | Operation::External { argv } => plain(PLAIN, command(argv)),
        Operation::Agent { executor, .. } => Actor {
            style: VIOLET,
            name: executor.clone(),
            mark: mark(executor),
        },
        Operation::Approval => plain(GOLD, "Владелец".into()),
        Operation::Workflow { .. } => plain(MUTED, "Процесс".into()),
        Operation::Local => plain(BLUE, "Git".into()),
    }
}

// What the checks asked to fix, while the author works on it.
pub(super) fn notes<'a>(s: &'a Session, id: &str) -> Vec<(&'a str, &'a str)> {
    match s.state.latest(id).map(|a| &a.turn) {
        Some(Turn::Repair { repair, .. }) => repair
            .iter()
            .map(|f| (f.node_id.as_str(), f.message.as_str()))
            .collect(),
        _ => Vec::new(),
    }
}

pub(super) fn reason<'a>(s: &'a Session, id: &str) -> Option<&'a str> {
    match s.state.status(id)? {
        Status::Blocked { .. } if s.state.verifying(id) => {
            Some("Повтор одобрен. Проверьте последствия предыдущей попытки.")
        }
        Status::Failed { reason }
        | Status::Blocked { reason }
        | Status::Skipped { reason }
        | Status::Held { reason } => Some(reason),
        _ => None,
    }
}

pub(super) struct Frame<'a> {
    pub(super) s: &'a Session,
    pub(super) canvas: Canvas,
    pub(super) status: Summary,
    pub(super) writable: bool,
    pub(super) live: bool,
    pub(super) now: u64,
    pub(super) tick: usize,
    pub(super) elapsed: String,
    pub(super) durations: Map<u64>,
    pub(super) heading: Option<&'a str>,
    pub(super) voices: &'a Voices,
}

impl Frame<'_> {
    pub(super) fn job(&self, index: usize) -> &Job {
        job(&self.status, index)
    }
    pub(super) fn kind(&self) -> Kind {
        self.status.progress.kind
    }
    pub(super) fn queued(&self) -> bool {
        self.status.state == RunState::Queued
    }
    pub(super) fn run(&self) -> &str {
        self.status.run_id.as_deref().unwrap_or_default()
    }

    // Service steps end within a second. Their time only adds noise.
    pub(super) fn time(&self, id: &str) -> String {
        let running = matches!(self.s.state.status(id), Some(Status::Running { .. }));
        self.durations
            .get(id)
            .filter(|ms| running || **ms >= 1000)
            .map_or(String::new(), |ms| elapsed(*ms))
    }
}

pub(super) fn job(status: &Summary, index: usize) -> &Job {
    status
        .jobs
        .get(index)
        .unwrap_or_else(|| &status.audits[index - status.jobs.len()])
}
