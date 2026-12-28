pub(super) use crate::app::view::Kind;
use crate::app::view::{RunState, Summary};
use crate::locale::{Locale, tr};
use unicode_width::UnicodeWidthStr;

use super::marks::{Mark, SLOT, mark};
use super::paint::*;
use super::voice::Voices;
use crate::app::{Map, Operation, Session, Status, Turn};
use crate::cli::command_line;

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
pub(super) const GAP: usize = 3;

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

pub(super) fn step_time(locale: &Locale, ms: Option<&u64>, running: bool) -> String {
    match ms {
        Some(ms) if *ms < 1000 && !running => tr!(locale, "< 1 s"),
        Some(ms) => elapsed(*ms),
        None => "—".into(),
    }
}

pub(super) fn progress(locale: &Locale, kind: Kind) -> (&'static str, &'static str, String) {
    match kind {
        Kind::Running => (ORANGE, "●", tr!(locale, "In progress")),
        Kind::Paused => (GOLD, "Ⅱ", tr!(locale, "Pause")),
        Kind::NeedsAttention => (GOLD, "◆", tr!(locale, "Decision needed")),
        Kind::Failed => (RED, "×", tr!(locale, "Error")),
        Kind::Completed => (GREEN, "✓", tr!(locale, "Completed")),
        Kind::Cancelled => (MUTED, "×", tr!(locale, "Cancelled")),
        Kind::Waiting => (MUTED, "○", tr!(locale, "Waiting")),
    }
}

pub(super) fn state(
    locale: &Locale,
    s: &Session,
    id: &str,
    live: bool,
    tick: usize,
) -> (&'static str, &'static str, String) {
    if s.answerable() && s.state.requests().values().any(|q| q.node_id == id) {
        return (GOLD, "?", tr!(locale, "Waiting for an answer"));
    }
    match s.state.status(id).unwrap_or(&Status::Waiting) {
        Status::Succeeded { .. } => (GREEN, "✓", tr!(locale, "Done")),
        Status::Skipped { .. } => (MUTED, "–", tr!(locale, "Skipped")),
        Status::Failed { .. } => (RED, "×", tr!(locale, "Error")),
        Status::Blocked { .. } if s.state.verifying(id) => {
            (GOLD, "!", tr!(locale, "Reconciliation is needed"))
        }
        Status::Blocked { .. } => (GOLD, "!", tr!(locale, "Blocked")),
        Status::Held { .. } => (MUTED, "○", tr!(locale, "Held")),
        Status::Cancelled => (MUTED, "×", tr!(locale, "Step cancelled")),
        Status::Running { .. } if !live => (GOLD, "!", tr!(locale, "Reconciliation is needed")),
        Status::Running { .. } => (ORANGE, spinner(tick), tr!(locale, "Running")),
        Status::Active => (BLUE, "◆", tr!(locale, "Started")),
        Status::Waiting => (MUTED, "○", tr!(locale, "Not started")),
    }
}

// The full name outside the job shown in the header.
pub(super) fn label(locale: &Locale, s: &Session, id: &str, heading: Option<&str>) -> String {
    let job = s.plan.job(id);
    match s.plan.service(id) {
        _ if heading == Some(job) => locale.text(&s.plan.step_name(id)),
        Some(title) => format!("{job}/{}", locale.text(&title)),
        None => id.into(),
    }
}

// The name inside its group and the depth of that group in the tree.
pub(super) fn short(
    locale: &Locale,
    s: &Session,
    id: &str,
    heading: Option<&str>,
) -> (usize, String) {
    let mut depth = 0;
    let mut parent = s.plan.nodes[id].parent.as_deref();
    while let Some(p) = parent {
        depth += usize::from(Some(p) != heading);
        parent = s.plan.nodes[p].parent.as_deref();
    }

    if s.plan.service(id).is_some() {
        return (depth, label(locale, s, id, heading));
    }
    let name = s.plan.nodes[id]
        .parent
        .as_deref()
        .and_then(|p| id.strip_prefix(p))
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(id);
    if s.plan.nodes[id]
        .foreach
        .as_ref()
        .is_some_and(|g| g.members.is_none())
    {
        return (depth, format!("{name} × N"));
    }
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

pub(super) fn actor(locale: &Locale, s: &Session, id: &str, full: bool) -> Actor {
    let issued = s.state.latest(id).filter(|_| {
        matches!(
            s.state.status(id),
            Some(Status::Running { .. } | Status::Failed { .. } | Status::Blocked { .. })
        )
    });
    if let Some(next) = s.plan.agent(id) {
        let mut name = crate::cli::observation::agent_name(&next.name, &next.executor);
        if let Some(action) = issued
            && let Operation::Agent {
                agent, executor, ..
            } = &action.assignment.operation
            && (agent != &next.name || executor != &next.executor)
        {
            name = if !full && agent != &next.name {
                format!("{agent} → {}", next.name)
            } else {
                format!(
                    "{} → {name}",
                    crate::cli::observation::agent_name(agent, executor)
                )
            };
        }
        if issued.is_none_or(|a| a.assignment.provider().is_some()) {
            return Actor {
                style: VIOLET,
                name,
                mark: mark(&next.executor),
            };
        }
    }
    let operation = issued.map_or(&s.plan.definitions[&s.plan.nodes[id].uses].operation, |a| {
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
        Operation::Command { argv } | Operation::External { argv, .. } => {
            plain(PLAIN, command(argv))
        }
        Operation::Agent {
            agent, executor, ..
        } => Actor {
            style: VIOLET,
            name: crate::cli::observation::agent_name(agent, executor),
            mark: mark(executor),
        },
        Operation::Approval => plain(GOLD, tr!(locale, "Owner")),
        Operation::Workflow { .. } => plain(MUTED, tr!(locale, "Workflow")),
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

pub(super) fn reason(locale: &Locale, s: &Session, id: &str) -> Option<String> {
    match s.state.status(id)? {
        Status::Blocked { .. } if s.state.verifying(id) => Some(tr!(
            locale,
            "The retry is approved. Check the effects of the previous attempt."
        )),
        Status::Failed { reason }
        | Status::Blocked { reason }
        | Status::Skipped { reason }
        | Status::Held { reason } => Some(locale.text(reason)),
        _ => None,
    }
}

pub(super) struct Frame<'a> {
    pub(super) locale: &'a Locale,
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

pub(super) struct StepClock {
    pub main: String,
    total: Option<String>,
}

impl StepClock {
    pub fn put(&self, line: &mut Line, width: usize, style: &str, reserve: usize) {
        line.column(width, style, &self.main);
        if let Some(total) = &self.total
            && GAP + total.width() + reserve <= line.left
        {
            line.spaces(GAP);
            line.put(MUTED, total);
        }
    }
}

impl Frame<'_> {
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

    pub(super) fn row_clock(&self, id: &str) -> StepClock {
        if let Some(prior) = self.s.active_before_attempt(id) {
            let total = self.durations.get(id).copied().unwrap_or_default();
            return StepClock {
                main: elapsed(total - prior),
                total: Some(tr!(self.locale, "total {time}", time = elapsed(total))),
            };
        }
        StepClock {
            main: self.time(id),
            total: None,
        }
    }
}
