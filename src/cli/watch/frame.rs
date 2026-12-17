use serde_json::Value;
use unicode_width::UnicodeWidthStr;

use super::marks::{Mark, SLOT, mark};
use super::paint::*;
use crate::app::{Map, Operation, Phase, Session, Status, work};
use crate::cli::command_line;

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub(super) fn elapsed(ms: u64) -> String {
    let seconds = ms / 1000;
    let clock = format!("{:02}:{:02}", seconds / 60 % 60, seconds % 60);
    if seconds >= 3600 {
        format!("{}:{clock}", seconds / 3600)
    } else {
        clock
    }
}

pub(super) fn step_time(ms: Option<&u64>, running: bool) -> String {
    match ms {
        Some(ms) if *ms < 1000 && !running => "< 1 с".into(),
        Some(ms) => elapsed(*ms),
        None => "—".into(),
    }
}

pub(super) fn steps_word(n: usize) -> &'static str {
    if n % 10 == 1 && n % 100 != 11 {
        "шага"
    } else {
        "шагов"
    }
}

pub(super) fn jobs_word(n: usize) -> &'static str {
    match (n % 10, n % 100) {
        (1, 11) | (2..=4, 12..=14) => "задач",
        (1, _) => "задача",
        (2..=4, _) => "задачи",
        _ => "задач",
    }
}

pub(super) fn progress(kind: &str) -> (&'static str, &'static str, &'static str) {
    match kind {
        "running" => (ORANGE, "●", "В работе"),
        "paused" => (GOLD, "Ⅱ", "Пауза"),
        "needsAttention" => (GOLD, "◆", "Нужно решение"),
        "failed" => (RED, "×", "Ошибка"),
        "completed" => (GREEN, "✓", "Завершено"),
        "cancelled" => (MUTED, "×", "Отменено"),
        "queued" => (MUTED, "○", "В очереди"),
        _ => (MUTED, "○", "Ожидание"),
    }
}

pub(super) fn state(
    s: &Session,
    id: &str,
    live: bool,
    tick: usize,
) -> (&'static str, &'static str, &'static str) {
    if s.answerable() && s.state.requests.values().any(|q| q.node_id == id) {
        return (GOLD, "?", "Ждёт ответа");
    }
    match s.state.nodes.get(id).unwrap_or(&Status::Waiting) {
        Status::Succeeded { .. } => (GREEN, "✓", "Готово"),
        Status::Skipped { .. } => (MUTED, "–", "Пропущен"),
        Status::Failed { .. } => (RED, "×", "Ошибка"),
        Status::Blocked { .. } => (GOLD, "!", "Блокировка"),
        Status::Held { .. } => (GOLD, "◌", "Задержан"),
        Status::Cancelled => (MUTED, "×", "Отменён"),
        Status::Running { .. } if !live => (GOLD, "!", "Нужна сверка"),
        Status::Running { .. } => (ORANGE, SPINNER[tick % SPINNER.len()], "Выполняется"),
        Status::Active => (BLUE, "◆", "Открыт"),
        Status::Waiting => (MUTED, "○", "Ожидает"),
    }
}

// Git checkout and cleanup are steps of the queue, named by their route.
pub(super) fn local(s: &Session, id: &str) -> Option<&'static str> {
    let step = &s.plan.nodes[id];
    if !matches!(s.plan.definitions[&step.uses].operation, Operation::Local) {
        return None;
    }
    match s.plan.queue.as_ref()?.routes.get(id)?.first()? {
        Phase::Checkout => Some("Подготовка"),
        Phase::Cleanup => Some("Очистка"),
        _ => None,
    }
}

// The full name outside the job shown in the header.
pub(super) fn label(s: &Session, id: &str, heading: Option<&str>) -> String {
    if let Some(title) = local(s, id) {
        return match heading {
            Some(job) if job == s.plan.job(id) => title.into(),
            _ => format!("{}/{title}", s.plan.job(id)),
        };
    }
    heading
        .and_then(|job| id.strip_prefix(job))
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(id)
        .into()
}

// The name inside its group and the depth of that group in the tree.
pub(super) fn short(s: &Session, id: &str, heading: Option<&str>) -> (usize, String) {
    let mut depth = 0;
    let mut parent = s.plan.nodes[id].parent.as_deref();
    while let Some(p) = parent {
        depth += usize::from(Some(p) != heading);
        parent = s.plan.nodes[p].parent.as_deref();
    }

    if local(s, id).is_some() {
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
    let phase = s
        .state
        .latest
        .get(id)
        .filter(|_| matches!(s.state.nodes.get(id), Some(Status::Running { .. })))
        .and_then(|a| a.work.as_ref())
        .map(|w| w.phase);
    let command = |argv: &[String]| {
        if full {
            command_line(argv)
        } else {
            argv[0].clone()
        }
    };
    let plain = |style, name| Actor {
        style,
        name,
        mark: None,
    };

    match work::executor(&s.plan, id, phase) {
        work::Executor::Git => plain(BLUE, "Git".into()),
        work::Executor::Command(argv) => plain(PLAIN, command(argv)),
        work::Executor::Operation(uses) => match &s.plan.definitions[uses].operation {
            Operation::Command { argv } | Operation::External { argv } => {
                plain(PLAIN, command(argv))
            }
            Operation::Agent { executor, .. } => Actor {
                style: VIOLET,
                name: executor.clone(),
                mark: mark(executor),
            },
            Operation::Approval => plain(GOLD, "Владелец".into()),
            Operation::Workflow { .. } => plain(MUTED, "Процесс".into()),
            Operation::Local => plain(BLUE, "Git".into()),
        },
    }
}

pub(super) fn reason<'a>(s: &'a Session, id: &str) -> Option<&'a str> {
    match s.state.nodes.get(id)? {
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
    pub(super) status: Value,
    pub(super) live: bool,
    pub(super) now: u64,
    pub(super) tick: usize,
    pub(super) elapsed: String,
    pub(super) durations: Map<u64>,
    pub(super) heading: Option<&'a str>,
}

impl Frame<'_> {
    pub(super) fn done(&self, id: &str) -> bool {
        matches!(
            self.s.state.nodes.get(id),
            Some(Status::Succeeded { .. } | Status::Skipped { .. })
        )
    }

    pub(super) fn job(&self, index: usize) -> &Value {
        job(&self.status, index)
    }

    pub(super) fn count(&self, key: &str) -> u64 {
        self.status["counts"][key].as_u64().unwrap_or_default()
    }

    pub(super) fn kind(&self) -> &str {
        if self.status["state"] == "queued" {
            return "queued";
        }
        self.status["progress"]["kind"].as_str().unwrap_or_default()
    }

    pub(super) fn time(&self, id: &str) -> String {
        let running = matches!(self.s.state.nodes.get(id), Some(Status::Running { .. }));
        step_time(self.durations.get(id), running)
    }
}

pub(super) fn job(status: &Value, index: usize) -> &Value {
    // Graphs and the summary both follow queue order, then audit order.
    let jobs = &status["jobs"];
    jobs.get(index)
        .unwrap_or_else(|| &status["audits"][index - jobs.as_array().unwrap().len()])
}
