use std::collections::VecDeque;

use super::actions::Actions;
use super::frame::{Frame, elapsed, label, reason, stamp, state};
use super::graph::Graph;
use super::pages::{Item, paint};
use super::paint::*;
use super::preview as brief;
use crate::app::activity::{Activity, CallId, Entry, Feed, Open, record_text as preview};
use crate::app::steps::{Attempt, Completion, Source, Step};
use crate::app::{Event, Fact, Outcome, Phase, Question, Session, Status, Turn};
use crate::cli::command_line;
use crate::locale::{Locale, tr};
use crate::message::{Message, msg};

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

// A shorter pause is normal for a thinking agent.
const SILENCE: u64 = 60_000;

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
                agent: matches!(attempt.source, Source::Agent { .. }),
                expanded: self.expanded,
                ..Default::default()
            };
            if !matches!(attempt.source, Source::Git) && !attempt.transferred() {
                self.feed = Feed::open(run, attempt, open);
            }
        }
    }

    pub(super) fn tools_expanded(&self) -> Option<bool> {
        self.agent.then_some(self.expanded)
    }

    // The view stays on a chosen attempt or place until the owner returns.
    pub(super) fn held(&self) -> bool {
        self.pinned.is_some() || self.position.is_some()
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
            _ if matches!(step.attempts[index].source, Source::Agent { .. }) => {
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

    fn output(&mut self, locale: &Locale, c: Canvas, attempt: &Attempt, live: bool) {
        if attempt.before_program() {
            if !attempt.active {
                self.feed = Feed::default();
            }
            return;
        }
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
                action_rows(locale, group, attempt.start, live && last + 1 == end, c)
            } else {
                let mut rows = paint(&[activity(locale, entry, attempt.start, self.expanded)], c);
                if !self.expanded && matches!(entry.activity, Activity::Message(_)) {
                    rows.push(String::new());
                }
                rows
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
    locale: &Locale,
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
    let mut items = vec![Item::Moment(
        stamp(start, time),
        tone,
        format!("▸ {}", actions.summary(locale)),
    )];
    if let Some(text) = actions.detail(locale, live) {
        items.push(Item::Moment(
            String::new(),
            if actions.errors() == 0 { BLUE } else { GOLD },
            text,
        ));
    }
    items.push(Item::Gap);
    paint(&items, c)
}

fn activity(locale: &Locale, entry: &Entry, start: u64, expanded: bool) -> Item {
    let step = |id| call_id(id).map_or_else(String::new, |n| format!("#{} ", clean(n)));
    let (tone, text) = match &entry.activity {
        Activity::Stdout(text) => (PLAIN, format!("stdout  {text}")),
        Activity::Stderr(text) => (GOLD, format!("stderr  {text}")),
        Activity::Message(text) if !expanded => {
            (PLAIN, format!("● {}", brief::message(locale, text)))
        }
        Activity::Message(text) => {
            let label = tr!(locale, "Message");
            (PLAIN, format!("● {label}  {text}"))
        }
        Activity::Tool { name, target, id } => {
            let label = if name == "$" {
                String::new()
            } else {
                format!("{}  ", tr!(locale, "Tool"))
            };
            (BLUE, format!("› {label}{}{name} {target}", step(id)))
        }
        Activity::Damage(reason) => (RED, format!("! {}", locale.text(reason))),
        Activity::Result {
            success,
            output,
            id,
        } => {
            let (color, label) = if success.is_none() {
                (MUTED, tr!(locale, "Result"))
            } else if *success == Some(true) {
                (MUTED, format!("✓ {}", tr!(locale, "Result")))
            } else {
                (RED, format!("× {}", tr!(locale, "Error")))
            };
            let body = if output.trim().is_empty() && *success == Some(false) {
                &tr!(locale, "no output")
            } else {
                output.trim_end()
            };
            (color, format!("{label}  {}{body}", step(id)))
        }
    };
    Item::Moment(stamp(start, entry.time), tone, text)
}

fn actor(locale: &Locale, attempt: &Attempt) -> String {
    let who = match attempt.source {
        Source::Git => "Git".into(),
        Source::Command(_) => tr!(locale, "Command"),
        Source::External(_) => "External".into(),
        Source::Agent { agent, executor } => {
            return crate::cli::observation::agent_name(agent, executor);
        }
    };
    match &attempt.action.work {
        Some(w) => format!("{who}  ·  {:?}", w.phase),
        None => who,
    }
}

fn introduction(attempt: &Attempt) -> Vec<Item> {
    match attempt.source {
        Source::Command(argv) | Source::External(argv) => vec![
            Item::Text(BOLD, format!("$ {}", command_line(argv))),
            Item::Gap,
        ],
        Source::Git | Source::Agent { .. } => Vec::new(),
    }
}

fn verdict<'a>(
    locale: &Locale,
    result: Completion<'a>,
    node: &str,
) -> (&'static str, String, Option<&'a Message>) {
    match result.record.changes.get(node) {
        Some(Status::Failed { reason }) => (RED, tr!(locale, "refused"), Some(reason)),
        Some(Status::Blocked { reason }) => (GOLD, tr!(locale, "blocked"), Some(reason)),
        Some(Status::Held { reason }) => (GOLD, tr!(locale, "held"), Some(reason)),
        Some(Status::Skipped { reason }) => (MUTED, tr!(locale, "skipped"), Some(reason)),
        Some(Status::Cancelled) => (RED, tr!(locale, "cancellation"), None),
        Some(Status::Succeeded { .. }) => (GREEN, tr!(locale, "accepted"), None),
        Some(Status::Running { .. }) => (BLUE, tr!(locale, "new dispatch"), None),
        _ => (MUTED, tr!(locale, "waiting"), None),
    }
}

fn git_fact(locale: &Locale, phase: Option<Phase>, fact: &Fact) -> String {
    let (kind, text) = match fact {
        Fact::ReadyToSeal => {
            return format!("Git · {}", tr!(locale, "clean merge, a commit is needed"));
        }
        Fact::Changed(text) => (tr!(locale, "the assignment changed"), text),
        Fact::Obstacle(text) => (tr!(locale, "obstacle"), text),
        Fact::Defect(text) => (tr!(locale, "defect"), text),
        Fact::Conflict(text) => (tr!(locale, "conflict"), text),
        Fact::MergeConflict { message, .. } => (tr!(locale, "merge conflict"), message),
        // The author's commit is made before its check.
        Fact::Candidate { commit, .. } if phase == Some(Phase::Commit) => {
            let created = tr!(
                locale,
                "commit {commit} is created, not checked yet",
                commit
            );
            return format!("Git · {created}");
        }
        Fact::Candidate { commit, .. } => {
            let ready = tr!(locale, "candidate {commit} is ready", commit);
            return format!("Git · {ready}");
        }
    };
    format!("Git · {kind} · {}", preview(text))
}

fn conclusion(
    locale: &Locale,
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
        Outcome::Unstarted { message, .. } => {
            let label = tr!(locale, "not started");
            (RED, format!("{label} · {}", preview(message)))
        }
        Outcome::Lost { message } => {
            let label = tr!(locale, "session lost");
            (RED, format!("{label} · {}", preview(message)))
        }
        Outcome::Unknown { .. }
            if result.diagnostics.group_stopped == Some(true)
                && matches!(result.record.event, Event::Finished { .. }) =>
        {
            let expired = attempt.expired.then(|| msg!("The time limit has expired."));
            let stopped = msg!("The process has stopped. The effects are unknown.");
            let text = Message::sentences(expired.into_iter().chain([stopped]));
            (GOLD, locale.text(&text))
        }
        Outcome::Unknown { message } => {
            let label = tr!(locale, "outcome unknown");
            (GOLD, format!("{label} · {}", preview(message)))
        }
        Outcome::Fact { fact } => (
            BLUE,
            git_fact(locale, attempt.action.work.as_ref().map(|w| w.phase), fact),
        ),
        Outcome::Cancelled => (RED, tr!(locale, "cancelled")),
    };
    let label = if matches!(result.record.event, Event::Reconciled { .. }) {
        tr!(locale, "Reconciled")
    } else {
        tr!(locale, "Outcome")
    };
    let mut items = Vec::new();
    if !compact {
        items.push(Item::Gap);
    }
    match result.outcome {
        Outcome::Completed { message, .. } if compact => {
            if Some(message.as_str()) != shown {
                items.push(Item::Moment(
                    t.clone(),
                    PLAIN,
                    format!("● {}", brief::message(locale, message)),
                ));
                items.push(Item::Gap);
            }
        }
        Outcome::Failed { message } if compact && attempt.agent_message().is_some() => {
            items.push(Item::Moment(
                t.clone(),
                RED,
                format!("× {}", brief::message(locale, message)),
            ));
            items.push(Item::Gap);
        }
        _ => items.push(Item::Moment(
            t.clone(),
            tone,
            format!("{label}  {code}{text}"),
        )),
    }
    if !compact
        && matches!(result.outcome, Outcome::Completed { .. })
        && let Some(problem) = attempt.problem(shown)
    {
        let line = locale.text(&problem.line);
        items.push(Item::Text(RED, preview(&line).into_owned()));
    }
    let (tone, decision, why) = if attempt.rejection().is_some() {
        (RED, tr!(locale, "negative verdict"), None)
    } else if let Some(q) = question
        && matches!(result.record.changes.get(&attempt.action.node_id), Some(Status::Blocked { reason }) if *reason == q.message)
    {
        let decision = if q.retry {
            tr!(locale, "asked for permission to retry")
        } else {
            tr!(locale, "asked for an answer")
        };
        (GOLD, decision, None)
    } else {
        verdict(locale, result, &attempt.action.node_id)
    };
    let detail = match result.record.changes.get(&attempt.action.node_id) {
        Some(Status::Running { attempt_id }) => format!(" · {attempt_id}"),
        _ => why.filter(|reason| !matches!(result.outcome,
            Outcome::Blocked { message } | Outcome::Failed { message } | Outcome::Unstarted { message, .. } if *message == reason.english()))
            .map_or_else(String::new, |reason| {
                format!(" · {}", preview(&locale.text(reason)))
            }),
    };
    if !compact {
        items.push(Item::Moment(
            t,
            tone,
            format!("{}  {decision}{detail}", tr!(locale, "Engine")),
        ));
    } else if attempt.rejection().is_some() {
        items.push(Item::Moment(
            t,
            RED,
            format!("× {}", tr!(locale, "Rejected")),
        ));
    } else if matches!(
        result.record.changes.get(&attempt.action.node_id),
        Some(Status::Succeeded { .. } | Status::Running { .. })
    ) {
        // The next service phase of an accepted answer is not news.
        items.push(Item::Moment(
            t,
            GREEN,
            format!("✓ {}", tr!(locale, "Accepted")),
        ));
    } else if !matches!(result.outcome, Outcome::Failed { .. }) || !detail.is_empty() {
        items.push(Item::Moment(t, tone, format!("{decision}{detail}")));
    }
    items
}

fn question(locale: &Locale, s: &Session, q: &Question, start: u64) -> Vec<Item> {
    let mut items = vec![
        Item::Gap,
        Item::Moment(
            stamp(start, Some(q.opened)),
            GOLD,
            format!(
                "{}\n{}",
                tr!(locale, "Question {id}", id = &q.id),
                preview(&locale.text(&q.message))
            ),
        ),
    ];
    if let Some((subject, revision)) = &q.approval {
        items.push(Item::Field(tr!(locale, "Subject"), PLAIN, subject.clone()));
        items.push(Item::Field(
            tr!(locale, "Subject version"),
            PLAIN,
            revision.clone(),
        ));
    }
    let resolution = match q.resolution(s) {
        None => Item::Text(BOLD, tr!(locale, "Waiting for an answer · ? opens it")),
        Some((time, _)) => {
            let outcome = locale.text(&q.outcome(s));
            Item::Moment(stamp(start, Some(time)), BOLD, outcome)
        }
    };
    items.push(resolution);
    if let Some((index, reason)) = &q.invalidated {
        items.push(Item::Moment(
            stamp(start, Some(s.history[*index].time)),
            GOLD,
            locale.text(reason),
        ));
    }
    items
}

impl Transcript {
    pub(super) fn render(
        &mut self,
        frame: &Frame,
        height: usize,
        open: Open,
        graph: Option<&Graph>,
        node: &str,
        scroll: &mut usize,
    ) -> Vec<String> {
        let s = frame.s;
        let locale = frame.locale;
        let step = s.step(node);
        let c = frame.canvas;
        let (tone, icon, status) = state(locale, s, node, frame.live, frame.tick);
        let status = format!("{icon} {status}");
        let clock = match frame.time(node) {
            time if time.is_empty() => time,
            time => format!("   {time}"),
        };
        let name = label(locale, s, node, frame.heading);
        let mut head = vec![frame.trail(graph, Some(&name), &[(tone, &status), (PLAIN, &clock)])];

        let index = self.pinned.or_else(|| step.preferred());
        let planned = &s.plan.nodes[node];
        // The attempt heading already identifies the agent on an unchanged
        // call. Keep the space for the transcript, especially on small screens.
        if let Some(agent) = s.plan.agent(node)
            && (planned.next_agent.is_some() || index.is_none_or(|i| {
                !matches!(&step.attempts[i].action.assignment.operation,
                    crate::app::Operation::Agent {agent: name,executor,settings,..}
                        if name==&agent.name && executor==&agent.executor && settings==&agent.settings)
            }))
        {
            let next = crate::cli::observation::next_agent(
                locale,
                &agent,
                planned
                    .next_retry
                    .as_ref()
                    .or(planned.planned_agent_retry()),
            );
            head.extend(paint(&[Item::Text(BLUE, next)], c));
        }
        let mut intro = Vec::new();
        let mut tail = Vec::new();
        let mut start = step.questions.first().map_or(s.time(), |q| q.opened);
        if let Some(index) = index {
            self.select(&step, index, frame.run(), open);
            let a = &step.attempts[index];
            // Git has no feed of its own, only a result.
            let compact = a.transferred()
                || match a.source {
                    Source::Agent { .. } => !self.expanded,
                    Source::Git => true,
                    Source::Command(_) | Source::External(_) => false,
                };
            self.output(locale, c, a, frame.live);
            start = a.start;
            let count = step.attempts.len();
            let (style, state) = if a.unknown || a.active && !frame.live {
                (GOLD, tr!(locale, "reconciliation needed"))
            } else if let Some(r) = a.result.filter(|_| !a.active) {
                let (color, label, _) = verdict(locale, r, node);
                match r.outcome {
                    Outcome::Failed { .. } | Outcome::Unstarted { .. } | Outcome::Lost { .. } => {
                        (RED, tr!(locale, "error"))
                    }
                    Outcome::Unknown { .. } => (GOLD, tr!(locale, "not confirmed")),
                    _ if a.rejection().is_some() => (RED, tr!(locale, "rejected")),
                    _ if matches!(
                        r.record.changes.get(node),
                        Some(Status::Running { .. } | Status::Waiting)
                    ) =>
                    {
                        (color, tr!(locale, "finished"))
                    }
                    _ => (color, label),
                }
            } else {
                (ORANGE, tr!(locale, "dispatched"))
            };
            // One quiet line: who works and what sets this attempt apart.
            // Service phases of Git surround the attempts of the executor.
            let own = |a: &&Attempt| !matches!(a.source, Source::Git);
            let turns = step.attempts.iter().filter(own).count();
            let turn = step.attempts[..=index].iter().filter(own).count();
            let repeated = turns > 1 && own(&a);
            let mut facts = vec![actor(locale, a)];
            if let Some(policy) = a.reuse() {
                facts.push(format!("reuse {}", serde_json::json!(policy)));
            }
            if repeated {
                facts.push(tr!(locale, "attempt {turn} of {turns}", turn, turns));
            }
            let mut tone = MUTED;
            if index + 1 < count || a.unknown {
                facts.push(state);
                tone = style;
            }
            if let Some(ms) = a.duration(frame.live, frame.now).filter(|_| repeated) {
                facts.push(elapsed(ms));
            }
            let silent = self
                .feed
                .last_output
                .map(|time| frame.now.saturating_sub(time))
                .filter(|ms| a.active && frame.live && *ms >= SILENCE);
            if let Some(ms) = silent {
                facts.push(tr!(locale, "silent for {time}", time = elapsed(ms)));
            }
            if c.height >= 20 {
                head.push(String::new());
            }
            head.extend(paint(&[Item::Text(tone, facts.join("  ·  "))], c));
            if compact {
                if let Turn::Repair { repair, .. } = &a.action.turn {
                    for f in repair {
                        let check = label(locale, s, &f.node_id, frame.heading);
                        let title = tr!(locale, "Feedback of {check}", check);
                        intro.push(Item::Text(GOLD, title));
                        intro.push(Item::Text(PLAIN, brief::message(locale, &f.message)));
                        intro.push(Item::Gap);
                    }
                }
            } else {
                intro = introduction(a);
                if let Source::Agent { .. } = a.source
                    && let Some(session) = a.session(self.feed.session.as_deref())
                {
                    let line = tr!(locale, "Session  {id}", id = preview(session));
                    intro.push(Item::Text(BLUE, line));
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
                let line = tr!(locale, "Output is unavailable · {error}", error);
                tail.push(Item::Text(RED, format!("! {line}")));
                for row in a.log_fallback(self.feed.missing).iter().rev().take(2) {
                    let name = row.kind.as_str();
                    if name == "message" {
                        // The conclusion or its question already renders the recorded message.
                        continue;
                    }
                    let line = locale.text(&row.line);
                    tail.push(Item::Text(
                        MUTED,
                        format!(
                            "{} · {name}  {}",
                            tr!(locale, "From diagnostics"),
                            preview(&line)
                        ),
                    ));
                }
            } else if self.feed.entries.is_empty()
                && self.feed.partial.is_empty()
                && a.active
                && !matches!(a.source, Source::Git)
                && !a.before_program()
            {
                tail.push(Item::Text(MUTED, tr!(locale, "Waiting for output…")));
            }
            if let Some(result) = a.result {
                let question = step
                    .questions
                    .iter()
                    .copied()
                    .find(|q| q.attempt.as_deref() == Some(result.id));
                let message = question.and_then(|_| a.agent_message()).or(shown);
                let mut result = conclusion(locale, a, result, message, question, compact);
                if self.feed.entries.is_empty() && matches!(result.first(), Some(Item::Gap)) {
                    result.remove(0);
                }
                tail.extend(result);
            }
        } else if step.questions.is_empty() {
            let why = reason(locale, s, node)
                .or_else(|| {
                    frame
                        .status
                        .waits
                        .get(node)
                        .and_then(|v| v.first())
                        .map(|reason| frame.wait_text(reason, s.plan.job(node)))
                })
                .unwrap_or_else(|| {
                    if s.closed() {
                        tr!(locale, "The run is closed")
                    } else if !s.state.begun() {
                        tr!(locale, "Waits for the start")
                    } else if s.state.paused() || !frame.live {
                        tr!(locale, "Waits to be resumed")
                    } else {
                        tr!(locale, "Waits for dispatch")
                    }
                });
            tail.push(Item::Text(tone, why));
        }
        let editions = s.editions(node);
        if editions.is_empty() {
            for q in &step.questions {
                if q.attempt.as_deref()
                    == index.map(|i| step.attempts[i].action.attempt_id.as_str())
                {
                    tail.extend(question(locale, s, q, start));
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
                        tr!(
                            locale,
                            "Version {edition} · no question",
                            edition = material.revision().unwrap()
                        ),
                    ));
                }
                for q in questions {
                    tail.extend(question(locale, s, q, start));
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
                    paint(&[activity(locale, e, start, self.expanded)], c),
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
                notes.push(tr!(locale, "This place has left the feed"));
            }
            notes.push(tr!(
                locale,
                "New records +{n}",
                n = self.total.saturating_sub(p.seen)
            ));
        }
        if let Some(gap) = &self.feed.gap {
            notes.push(if self.agent && !self.expanded {
                tr!(locale, "Part of the log is missing · Enter for details")
            } else {
                locale.text(gap)
            });
        }
        if self.feed.dropped != 0 {
            notes.push(tr!(locale, "Left the feed {n}", n = self.feed.dropped));
        }
        if !notes.is_empty() {
            head.extend(paint(&[Item::Text(GOLD, notes.join(" · "))], c));
        }
        head.push(String::new());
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
