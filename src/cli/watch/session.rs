use std::collections::VecDeque;

use super::actions::Actions;
use super::frame::{Frame, elapsed, reason, stamp, state};
use super::pages::{Item, paint};
use super::paint::*;
use super::preview as brief;
use crate::app::activity::{Activity, CallId, Entry, Feed, Open, record_text as preview};
use crate::app::steps::{Attempt, Completion, Source, Step};
use crate::app::{Event, Fact, Outcome, Question, Session, Status};
use crate::cli::command_line;

#[derive(Default)]
pub(super) struct Transcript {
    attempt: Option<usize>,
    pinned: Option<usize>,
    feed: Feed,
    agent: bool,
    expanded: bool,
    width: usize,
    cache: VecDeque<Block>,
    live: bool,
    position: Option<Position>,
    lines: Vec<(Anchor, usize)>,
    total: usize,
    end: usize,
}

struct Block {
    first: usize,
    last: usize,
    rows: Vec<String>,
}

#[derive(Clone, Copy, PartialOrd, PartialEq)]
enum Anchor {
    Start,
    Output(usize, usize),
    Fact(usize),
}

struct Position {
    entry: Anchor,
    row: usize,
    seen: usize,
}

impl Transcript {
    fn select(&mut self, step: &Step, index: usize, run: &str, open: Open) {
        let attempt = &step.attempts[index];
        if self.attempt != Some(index) {
            *self = Self {
                attempt: Some(index),
                pinned: self.pinned,
                agent: matches!(attempt.source, Source::Agent(_)),
                expanded: self.expanded,
                ..Default::default()
            };
            if !matches!(attempt.source, Source::Git) {
                self.feed = Feed::open(run, attempt, open);
            }
        }
    }

    pub(super) fn tools_expanded(&self) -> Option<bool> {
        self.agent.then_some(self.expanded)
    }

    pub(super) fn navigate(&mut self, key: u8, step: &Step) {
        if key == b'G' {
            self.pinned = None;
            self.position = None;
            return;
        }

        let current = self.pinned.or_else(|| step.preferred());
        let Some(index) = current else { return };
        match key {
            b'[' => self.pinned = Some(index.saturating_sub(1)),
            b']' => self.pinned = Some((index + 1).min(step.attempts.len() - 1)),
            _ if matches!(step.attempts[index].source, Source::Agent(_)) => {
                self.expanded = !self.expanded;
                self.cache.clear();
                if let Some(p) = &mut self.position {
                    p.row = 0;
                }
            }
            _ => {}
        }
    }

    pub(super) fn scroll(&mut self, at: usize) {
        if self.pinned.is_some() && self.pinned != self.attempt || at > self.end || self.end == 0 {
            return;
        }

        if let Some(&(entry, row)) = self.lines.get(at) {
            self.pinned = self.attempt;
            self.position = Some(Position {
                entry,
                row,
                seen: self.position.as_ref().map_or(self.total, |p| p.seen),
            });
        }
    }

    fn output(&mut self, c: Canvas, attempt: &Attempt, live: bool) {
        let done = attempt.output_done(live);
        self.feed.poll(done);
        let live = !done && self.feed.error.is_none();
        let entries = &self.feed.entries;
        let first = self.feed.dropped + 1;
        let end = first + entries.len();
        if self.width != c.width {
            self.width = c.width;
            self.cache.clear();
        }
        while self.cache.front().is_some_and(|b| b.last < first) {
            self.cache.pop_front();
        }
        if self.cache.front().is_some_and(|b| b.first < first) {
            self.cache.clear();
        }
        // Only the final group can grow. Keep anchors in original event
        // coordinates so unfolding a block never changes the attempt or count.
        if !self.expanded
            && let Some(b) = self.cache.back()
            && (b.last + 1 < end || self.live != live)
            && is_tool(&entries[b.last - first])
        {
            self.cache.pop_back();
        }
        self.live = live;
        let mut at = self.cache.back().map_or(first, |b| b.last + 1);
        while at < end {
            let entry = &entries[at - first];
            let mut last = at;
            let rows = if !self.expanded && is_tool(entry) {
                while last + 1 < end && is_tool(&entries[last + 1 - first]) {
                    last += 1;
                }
                let group = entries.range(at - first..=last - first);
                action_rows(group, attempt.start, live && last + 1 == end, c)
            } else {
                paint(&[activity(entry, attempt.start, self.expanded)], c)
            };
            self.cache.push_back(Block {
                first: at,
                last,
                rows,
            });
            at = last + 1;
        }
    }
}

fn is_tool(entry: &Entry) -> bool {
    matches!(
        entry.activity,
        Activity::Tool { .. } | Activity::Result { .. }
    )
}

fn call_id(id: &Option<CallId>) -> Option<&str> {
    match id.as_ref()? {
        CallId::Step(n) | CallId::Opaque(n) => Some(n),
    }
}

fn action_rows<'a>(
    entries: impl Iterator<Item = &'a Entry>,
    start: u64,
    live: bool,
    c: Canvas,
) -> Vec<String> {
    let mut actions = Actions::default();
    let mut time = None;
    for e in entries {
        time = e.time;
        match &e.activity {
            Activity::Tool { name, target, id } => actions.start(call_id(id), name, target),
            Activity::Result { id, success, .. } => actions.finish(call_id(id), *success),
            _ => unreachable!(),
        }
    }
    let tone = if actions.errors() == 0 { MUTED } else { GOLD };
    let mut items = vec![
        Item::Gap,
        Item::Field(stamp(start, time), tone, format!("▸ {}", actions.summary())),
    ];
    if let Some(text) = actions.detail(live) {
        items.push(Item::Field(
            String::new(),
            if actions.errors() == 0 { BLUE } else { GOLD },
            text,
        ));
    }
    items.push(Item::Gap);
    paint(&items, c)
}

fn activity(entry: &Entry, start: u64, expanded: bool) -> Item {
    let step = |id| call_id(id).map_or_else(String::new, |n| format!("#{} ", clean(n)));
    let (tone, text) = match &entry.activity {
        Activity::Stdout(text) => (PLAIN, format!("stdout  {text}")),
        Activity::Stderr(text) => (GOLD, format!("stderr  {text}")),
        Activity::Message(text) if !expanded => (PLAIN, format!("● {}", brief::message(text))),
        Activity::Message(text) => (PLAIN, format!("● Сообщение  {text}")),
        Activity::Tool { name, target, id } => {
            let label = if name == "$" {
                ""
            } else {
                "Инструмент  "
            };
            (BLUE, format!("› {label}{}{name} {target}", step(id)))
        }
        Activity::Damage(text) => (RED, format!("! {text}")),
        Activity::Result {
            success,
            output,
            id,
        } => {
            let (color, label) = if success.is_none() {
                (MUTED, "Результат")
            } else if *success == Some(true) {
                (MUTED, "✓ Результат")
            } else {
                (RED, "× Ошибка")
            };
            let body = if output.trim().is_empty() && *success == Some(false) {
                "нет вывода"
            } else {
                output.trim_end()
            };
            (color, format!("{label}  {}{body}", step(id)))
        }
    };
    Item::Field(stamp(start, entry.time), tone, text)
}

fn actor(attempt: &Attempt) -> String {
    let who = match attempt.source {
        Source::Git => "Git",
        Source::Command(_) => "Команда",
        Source::External(_) => "External",
        Source::Agent(name) => name,
    };
    match &attempt.action.work {
        Some(w) => format!("{who} · {:?}", w.phase),
        None => who.into(),
    }
}

fn introduction(s: &Session, attempt: &Attempt) -> Vec<Item> {
    let a = attempt.action;
    let cause = s.issuance(attempt).cause;
    let mut items = vec![Item::Field(
        "+00:00.000".into(),
        MUTED,
        format!("Выдано {} · {cause}", a.attempt_id),
    )];
    match attempt.source {
        Source::Command(argv) | Source::External(argv) => {
            items.push(Item::Text(BOLD, format!("$ {}", command_line(argv))))
        }
        Source::Git => {
            if let Some(q) = &s.plan.queue {
                items.push(Item::Text(PLAIN, format!("Ветка  {}", q.label())));
            }
            if let Some(work) = &a.work {
                for (title, text) in [
                    ("Дерево", &work.slot),
                    ("База", &work.base),
                    ("Снимок", &work.tree),
                    ("Источник", &work.source),
                    ("Цель", &work.target),
                    ("Кандидат", &work.candidate),
                ] {
                    if !text.is_empty() {
                        items.push(Item::Text(PLAIN, format!("{title}  {text}")));
                    }
                }
            }
            if let Some(path) = attempt
                .result
                .and_then(|r| r.diagnostics.workspace.as_ref())
            {
                items.push(Item::Text(PLAIN, format!("Worktree  {path}")));
            }
        }
        Source::Agent(_) => {}
    }
    items
}

fn verdict<'a>(
    result: Completion<'a>,
    node: &str,
) -> (&'static str, &'static str, Option<&'a str>) {
    match result.record.changes.get(node) {
        Some(Status::Failed { reason }) => (RED, "отказ", Some(reason)),
        Some(Status::Blocked { reason }) => (GOLD, "блокировка", Some(reason)),
        Some(Status::Held { reason }) => (GOLD, "задержано", Some(reason)),
        Some(Status::Skipped { reason }) => (MUTED, "пропуск", Some(reason)),
        Some(Status::Cancelled) => (RED, "отмена", None),
        Some(Status::Succeeded { .. }) => (GREEN, "принято", None),
        Some(Status::Running { .. }) => (BLUE, "новая выдача", None),
        _ => (MUTED, "ожидание", None),
    }
}

fn git_fact(fact: &Fact) -> String {
    let (kind, text) = match fact {
        Fact::ReadyToSeal => return "Git · чистое слияние, требуется коммит".into(),
        Fact::Changed(text) => ("назначение изменилось", text),
        Fact::Obstacle(text) => ("препятствие", text),
        Fact::Defect(text) => ("дефект", text),
        Fact::Conflict(text) => ("конфликт", text),
        Fact::MergeConflict { message, .. } => ("конфликт слияния", message),
        Fact::Candidate { commit, .. } => return format!("Git · подготовлен кандидат {commit}"),
    };
    format!("Git · {kind} · {}", preview(text))
}

fn conclusion(
    attempt: &Attempt,
    result: Completion,
    shown: Option<&str>,
    question: Option<&Question>,
    compact: bool,
) -> Vec<Item> {
    let t = stamp(attempt.start, Some(result.record.time));
    let code = result
        .diagnostics
        .exit_code
        .map_or_else(String::new, |n| format!("exit {n} · "));
    let (tone, text) = match result.outcome {
        Outcome::Completed { message, .. }
            if attempt.rejection().is_some()
                || message == "exit 0" && matches!(attempt.source, Source::Command(_)) =>
        {
            (GREEN, "completed".into())
        }
        Outcome::Completed { message, .. } => (GREEN, format!("completed · {}", preview(message))),
        Outcome::Blocked { message } if Some(message.as_str()) == shown => (GOLD, "blocked".into()),
        Outcome::Blocked { message } => (GOLD, format!("blocked · {}", preview(message))),
        Outcome::Failed { message } => (RED, format!("failed · {}", preview(message))),
        Outcome::Unstarted { message, .. } => (RED, format!("не запущено · {}", preview(message))),
        Outcome::Lost { message } => (RED, format!("сессия потеряна · {}", preview(message))),
        Outcome::Unknown { .. }
            if result.diagnostics.group_stopped == Some(true)
                && matches!(result.record.event, Event::Finished { .. }) =>
        {
            let cause = if attempt.expired {
                "Истёк лимит времени. "
            } else {
                ""
            };
            (
                GOLD,
                format!("{cause}Процесс остановлен. Последствия неизвестны."),
            )
        }
        Outcome::Unknown { message } => (GOLD, format!("исход неизвестен · {}", preview(message))),
        Outcome::Fact { fact } => (BLUE, git_fact(fact)),
        Outcome::Cancelled => (RED, "отменено".into()),
    };
    let label = if matches!(result.record.event, Event::Reconciled { .. }) {
        "Сверка"
    } else {
        "Итог"
    };
    let mut items = vec![Item::Gap];
    match result.outcome {
        Outcome::Completed { message, .. } if compact => {
            if Some(message.as_str()) != shown && attempt.rejection().is_none() {
                items.push(Item::Field(
                    t.clone(),
                    PLAIN,
                    format!("● {}", brief::message(message)),
                ));
            }
        }
        Outcome::Failed { message } if compact => {
            items.push(Item::Field(
                t.clone(),
                RED,
                format!("× {}", brief::message(message)),
            ));
        }
        _ => items.push(Item::Field(
            t.clone(),
            tone,
            format!("{label}  {code}{text}"),
        )),
    }
    if matches!(result.outcome, Outcome::Completed { .. })
        && let Some(problem) = attempt.problem(shown)
    {
        items.push(Item::Text(RED, preview(&problem.line).into_owned()));
    }
    let (tone, decision, why) = if attempt.rejection().is_some() {
        (RED, "отрицательный вердикт", None)
    } else if let Some(q) = question
        && matches!(result.record.changes.get(&attempt.action.node_id), Some(Status::Blocked { reason }) if *reason == q.message)
    {
        let decision = if q.retry {
            "запросил разрешение на повтор"
        } else {
            "запросил ответ"
        };
        (GOLD, decision, None)
    } else {
        verdict(result, &attempt.action.node_id)
    };
    let detail = match result.record.changes.get(&attempt.action.node_id) {
        Some(Status::Running { attempt_id }) => format!(" · {attempt_id}"),
        _ => why.filter(|reason| !matches!(result.outcome,
            Outcome::Blocked { message } | Outcome::Failed { message } | Outcome::Unstarted { message, .. } if message == reason))
            .map_or_else(String::new, |reason| format!(" · {}", preview(reason))),
    };
    if !compact {
        items.push(Item::Field(t, tone, format!("Движок  {decision}{detail}")));
    } else if !matches!(result.outcome, Outcome::Failed { .. }) || !detail.is_empty() {
        items.push(Item::Field(
            "Решение".into(),
            tone,
            format!("{decision}{detail}"),
        ));
    }
    items
}

fn question(s: &Session, q: &Question, start: u64) -> Vec<Item> {
    let mut items = vec![
        Item::Gap,
        Item::Field(
            stamp(start, Some(q.opened)),
            GOLD,
            format!("Вопрос {}\n{}", q.id, preview(&q.message)),
        ),
    ];
    if let Some((subject, revision)) = &q.approval {
        items.push(Item::Field("Предмет".into(), PLAIN, subject.clone()));
        items.push(Item::Field("Версия".into(), PLAIN, revision.clone()));
    }
    let resolution = match q.resolution(s) {
        None => Item::Text(BOLD, "Ждёт ответа · ? открыть".into()),
        Some((time, _)) => Item::Field(stamp(start, Some(time)), BOLD, q.outcome(s).into()),
    };
    items.push(resolution);
    if let Some((index, reason)) = &q.invalidated {
        items.push(Item::Field(
            stamp(start, Some(s.history[*index].time)),
            GOLD,
            reason.clone(),
        ));
    }
    items
}

impl Transcript {
    pub(super) fn render(
        &mut self,
        frame: &Frame,
        height: usize,
        run: &str,
        open: Open,
        node: &str,
        scroll: &mut usize,
    ) -> Vec<String> {
        let s = frame.s;
        let step = s.step(node);
        let c = frame.canvas;
        let (tone, icon, status) = state(s, node, frame.live, frame.tick);
        let mut current = format!("{node}   {icon} {status}");
        if let Some(active) = step
            .attempts
            .last()
            .filter(|a| a.active && (self.expanded || !matches!(a.source, Source::Agent(_))))
        {
            current.push_str(&format!(" · {}", actor(active)));
        }
        if let Some(q) = step.questions.iter().find(|q| q.closed.is_none()) {
            current.push_str(&format!(" · ? {}", q.id));
        }
        let mut head = paint(&[Item::Text(tone, current)], c);

        let index = self.pinned.or_else(|| step.preferred());
        let mut intro = Vec::new();
        let mut tail = Vec::new();
        let mut start = step.questions.first().map_or(s.time(), |q| q.opened);
        if let Some(index) = index {
            self.select(&step, index, run, open);
            let a = &step.attempts[index];
            let compact = self.agent && !self.expanded;
            self.output(c, a, frame.live);
            start = a.start;
            let count = step.attempts.len();
            let mode = if index + 1 < count {
                "История"
            } else if self.pinned.is_some() {
                "Выбрано"
            } else {
                "Слежение"
            };
            let (style, state) = if a.unknown || a.active && !frame.live {
                (GOLD, "нужна сверка")
            } else if let Some(r) = a.result.filter(|_| !a.active) {
                let (color, label, _) = verdict(r, node);
                match r.outcome {
                    Outcome::Failed { .. } | Outcome::Unstarted { .. } | Outcome::Lost { .. } => {
                        (RED, "ошибка")
                    }
                    Outcome::Unknown { .. } => (GOLD, "не подтверждено"),
                    _ if a.rejection().is_some() => (RED, "отклонено"),
                    _ if matches!(
                        r.record.changes.get(node),
                        Some(Status::Running { .. } | Status::Waiting)
                    ) =>
                    {
                        (color, "завершена")
                    }
                    _ => (color, label),
                }
            } else {
                (ORANGE, "выдано")
            };
            let duration = match a.duration(frame.live, frame.now) {
                Some(ms) if ms < 1000 && !a.active => format!("{ms} мс"),
                Some(ms) => elapsed(ms),
                None => "длительность неизвестна".into(),
            };
            let latest = self.feed.last_output;
            let age = match latest {
                Some(time) => format!("{} назад", elapsed(frame.now.saturating_sub(time))),
                None if self.feed.entries.is_empty()
                    && self.feed.partial.is_empty()
                    && self.feed.gap.is_none()
                    && self.feed.error.is_none() =>
                {
                    "нет вывода".into()
                }
                None => "время неизвестно".into(),
            };
            let duration_label = if c.width < 50 {
                "Время"
            } else {
                "Длительность"
            };
            let selected = format!("{mode}  {}/{} · {}", index + 1, count, actor(a));
            if compact {
                let state = if index + 1 < count {
                    format!(" · {state}")
                } else {
                    String::new()
                };
                head.extend(paint(
                    &[Item::Text(
                        MUTED,
                        format!("{selected}{state} · {duration} · Активность {age}"),
                    )],
                    c,
                ));
                intro.push(Item::Text(FAINT, s.issuance(a).cause.into()));
                intro.push(Item::Gap);
            } else {
                head.extend(paint(
                    &[
                        Item::Text(style, format!("{selected} · {state}")),
                        Item::Text(
                            MUTED,
                            format!("{duration_label} {duration} · Активность {age}"),
                        ),
                    ],
                    c,
                ));
                intro = introduction(s, a);
                if let Source::Agent(_) = a.source
                    && let Some(session) = a.session(self.feed.session.as_deref())
                {
                    intro.push(Item::Text(BLUE, format!("Сеанс  {}", preview(session))));
                }
            }

            let shown = self
                .feed
                .entries
                .iter()
                .rev()
                .find_map(|entry| match &entry.activity {
                    Activity::Message(message) => Some(message.as_str()),
                    _ => None,
                });
            if let Some(error) = &self.feed.error {
                tail.push(Item::Text(RED, format!("! Вывод недоступен · {error}")));
                for row in a.log_fallback(self.feed.missing).iter().rev().take(2) {
                    let name = row.kind.as_str();
                    if name == "message" {
                        // The conclusion or its question already renders the recorded message.
                        continue;
                    }
                    let line = row.line.as_str();
                    tail.push(Item::Text(
                        MUTED,
                        format!("Из диагностики · {name}  {}", preview(line)),
                    ));
                }
            } else if self.feed.entries.is_empty()
                && self.feed.partial.is_empty()
                && a.active
                && !matches!(a.source, Source::Git)
            {
                tail.push(Item::Text(MUTED, "Ожидание вывода…".into()));
            }
            if let Some(result) = a.result {
                let question = step
                    .questions
                    .iter()
                    .copied()
                    .find(|q| q.attempt.as_deref() == Some(result.id));
                let message = question.and_then(|_| a.agent_message()).or(shown);
                tail.extend(conclusion(a, result, message, question, compact));
            }
        } else if step.questions.is_empty() {
            let why = reason(s, node)
                .map(str::to_owned)
                .or_else(|| {
                    frame
                        .status
                        .waits
                        .get(node)
                        .and_then(|v| v.first())
                        .map(|reason| frame.wait_text(reason))
                })
                .unwrap_or_else(|| {
                    if s.closed() {
                        "Запуск закрыт"
                    } else if !s.state.begun() {
                        "Ожидает запуска"
                    } else if s.state.paused() || !frame.live {
                        "Ждёт продолжения"
                    } else {
                        "Ожидает выдачи"
                    }
                    .into()
                });
            tail.push(Item::Text(tone, why));
        }
        let editions = s.editions(node);
        if editions.is_empty() {
            for q in &step.questions {
                if q.attempt.as_deref()
                    == index.map(|i| step.attempts[i].action.attempt_id.as_str())
                {
                    tail.extend(question(s, q, start));
                }
            }
        } else {
            for material in editions {
                let mut questions = step
                    .questions
                    .iter()
                    .filter(|q| q.edition == Some(material.version))
                    .peekable();
                if questions.peek().is_none() {
                    tail.push(Item::Text(
                        MUTED,
                        format!("Редакция {} · без вопроса", material.revision().unwrap()),
                    ));
                }
                for q in questions {
                    tail.extend(question(s, q, start));
                }
            }
        }

        let intro = paint(&intro, c);
        let tail: Vec<_> = tail.into_iter().map(|item| paint(&[item], c)).collect();
        let mut lines = Vec::new();
        self.lines.clear();
        let partial: Vec<_> = self
            .feed
            .partial
            .iter()
            .enumerate()
            .filter(|(_, (after, _))| *after >= self.feed.dropped)
            .map(|(i, (after, e))| {
                (
                    Anchor::Output(*after, i + 1),
                    paint(&[activity(e, start, self.expanded)], c),
                )
            })
            .collect();
        let mut groups: Vec<_> = std::iter::once((Anchor::Start, &intro))
            .chain(
                self.cache
                    .iter()
                    .map(|b| (Anchor::Output(b.first, 0), &b.rows)),
            )
            .chain(
                tail.iter()
                    .enumerate()
                    .map(|(id, rows)| (Anchor::Fact(id), rows)),
            )
            .collect();
        for (id, rows) in &partial {
            let at = groups.partition_point(|(other, _)| other < id);
            groups.insert(at, (*id, rows));
        }
        for (id, rows) in groups {
            self.lines.extend((0..rows.len()).map(|n| (id, n)));
            lines.extend(rows.iter().map(String::as_str));
        }
        self.total = self.feed.dropped + self.feed.entries.len() + self.feed.partial.len();

        let mut notes = Vec::new();
        if let Some(p) = &self.position {
            let anchor = match p.entry {
                Anchor::Output(id, 0) => self
                    .cache
                    .iter()
                    .find(|b| b.first <= id && id <= b.last)
                    .map_or(p.entry, |b| Anchor::Output(b.first, 0)),
                _ => p.entry,
            };
            *scroll = self
                .lines
                .iter()
                .position(|&key| key >= (anchor, p.row))
                .unwrap_or(lines.len());
            if let Anchor::Output(id, part) = p.entry
                && (id < self.feed.dropped || id == self.feed.dropped && part == 0)
            {
                notes.push("Место вытеснено".into());
            }
            notes.push(format!(
                "Новых записей +{}",
                self.total.saturating_sub(p.seen)
            ));
        }
        if let Some(gap) = &self.feed.gap {
            notes.push(if self.agent && !self.expanded {
                "Часть журнала пропущена · Enter для подробностей".into()
            } else {
                gap.clone()
            });
        }
        if self.feed.dropped != 0 {
            notes.push(format!("Вытеснено {}", self.feed.dropped));
        }
        if !notes.is_empty() {
            head.extend(paint(&[Item::Text(GOLD, notes.join(" · "))], c));
        }
        let count = height.saturating_sub(head.len());
        let end = lines.len().saturating_sub(count);
        self.end = end;
        *scroll = if self.position.is_some() {
            (*scroll).min(end)
        } else {
            end
        };
        head.extend(
            lines
                .into_iter()
                .skip(*scroll)
                .take(count)
                .map(str::to_owned),
        );
        head
    }
}
