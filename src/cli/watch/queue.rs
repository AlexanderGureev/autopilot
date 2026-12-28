use crate::app::view::Job;
use crate::locale::tr;
use crate::message::msg;
use unicode_width::UnicodeWidthStr;

use super::Browser;
use super::frame::*;
use super::graph::Graph;
use super::marks::SLOT;
use super::pages::{Item, paint};
use super::paint::*;
use super::voice::headline;
use crate::app::steps::Source;
use crate::app::{Map, Session, Status, WaitKind, WaitReason};

// The wall time of each task from its first step, frozen once it is done.
pub(super) fn spans(s: &Session, now: u64) -> Map<(u64, u64)> {
    let mut spans = Map::<(u64, u64)>::new();
    for a in s.current_attempts() {
        let end = a.end().unwrap_or(now);
        spans
            .entry(s.plan.job(&a.action.node_id).into())
            .and_modify(|(from, to)| {
                *from = (*from).min(a.start);
                *to = (*to).max(end);
            })
            .or_insert((a.start, end));
    }
    spans
}

impl Frame<'_> {
    // A pause holds back new steps only. The issued ones still run, and a task
    // that has not started simply stays in the queue.
    pub(super) fn task_kind(&self, graph: &Graph) -> Kind {
        let started = |id: &String| self.s.state.latest(id).is_some();
        match graph.job(&self.status).progress.kind {
            Kind::Paused if self.live && !self.active(graph).is_empty() => Kind::Running,
            Kind::Paused if !graph.steps.iter().any(started) => Kind::Waiting,
            kind => kind,
        }
    }

    // What the tasks still need. The scale above already counts the done ones.
    pub(super) fn facts(&self, graphs: &[Graph]) -> Vec<(&'static str, String)> {
        let kinds: Vec<_> = graphs.iter().map(|graph| self.task_kind(graph)).collect();
        let mut facts = Vec::new();
        for kind in [
            Kind::NeedsAttention,
            Kind::Failed,
            Kind::Running,
            Kind::Paused,
            Kind::Waiting,
            Kind::Cancelled,
        ] {
            let n = kinds.iter().filter(|k| **k == kind).count();
            if n == 0 {
                continue;
            }
            let text = match kind {
                Kind::NeedsAttention => {
                    msg!("{n} waits for a decision" | "{n} wait for a decision", n)
                }
                Kind::Failed => msg!("{n} failed", n),
                Kind::Running => msg!("{n} in progress", n),
                Kind::Paused if self.live => msg!("{n} paused", n),
                Kind::Paused => msg!("{n} stopped", n),
                Kind::Waiting => msg!("{n} queued", n),
                Kind::Cancelled => msg!("{n} cancelled", n),
                Kind::Completed => unreachable!(),
            };
            facts.push((progress(self.locale, kind).0, self.locale.text(&text)));
        }
        facts
    }

    pub(super) fn wait_text(&self, wait: &WaitReason, job: &str) -> String {
        let plan = &self.s.plan;
        if wait.kind == WaitKind::Dependency
            && let Some(node) = &wait.node_id
        {
            let task = plan.job(node);
            let name = if plan.queue.is_some() && task != job {
                plan.task_key(task).to_owned()
            } else {
                label(self.locale, self.s, node, Some(job))
            };
            return tr!(self.locale, "Waits for {name}", name);
        }
        if wait.kind == WaitKind::Barrier
            && let Some(node) = &wait.node_id
        {
            let task = plan.job(node);
            if task == node {
                let name = plan.task_title(task);
                return tr!(self.locale, "Waits for the audit: {name}", name);
            }
            let name = plan.task_key(task);
            let moving = matches!(
                wait.state.as_deref(),
                Some("waiting" | "running" | "active")
            );
            return if moving {
                tr!(self.locale, "Waits for the integration of {name}", name)
            } else {
                tr!(self.locale, "Waits for {name}, it has stopped", name)
            };
        }
        if let Some(resource) = &wait.name {
            return tr!(self.locale, "Waits for resource {resource}", resource);
        }
        match wait.kind {
            WaitKind::MaxParallel => tr!(self.locale, "Waits for a free executor"),
            WaitKind::Queued => tr!(self.locale, "Queued"),
            _ => self.locale.text(&wait.reason),
        }
    }

    // The scheduler names the nearest unfinished step, which can belong to a
    // neighbour. The owner needs the tasks this one was declared to follow.
    fn predecessors(&self, job: &Job) -> Option<String> {
        let plan = &self.s.plan;
        let done = |id: &str| matches!(self.s.state.status(id), Some(Status::Succeeded { .. }));
        // The call succeeds after all its steps, independently of worktree cleanup.
        let audits = plan
            .nodes
            .get(&format!("{}/@base", job.job_id))
            .into_iter()
            .flat_map(|checkout| &checkout.needs)
            .filter(|id| {
                plan.queue
                    .as_ref()
                    .is_some_and(|q| q.audits.contains_key(*id))
                    && !done(id)
            });

        let ahead: Vec<_> = job
            .dependencies
            .iter()
            .filter(|id| !self.queued() && !done(id))
            .chain(audits)
            .map(|id| self.s.plan.task_key(id))
            .collect();
        (!ahead.is_empty()).then(|| ahead.join(", "))
    }

    fn waiting(&self, job: &Job, width: usize) -> String {
        if let Some(name) = self.predecessors(job) {
            let reason = tr!(self.locale, "Waits for {name}", name);
            return if reason.width() <= width {
                reason
            } else {
                name
            };
        }
        let p = &job.progress;
        p.node_id
            .as_ref()
            .and_then(|node| self.status.waits.get(node)?.first())
            // A long queue would repeat the same words on every row.
            .filter(|wait| wait.kind != WaitKind::MaxParallel)
            .map_or_else(
                || tr!(self.locale, "Queued"),
                |wait| self.wait_text(wait, &job.job_id),
            )
    }

    fn current(&self, line: &mut Line, graph: &Graph, job: &Job, kind: Kind) {
        let p = &job.progress;
        let (tone, _, name) = match progress(self.locale, kind) {
            // The driver is gone together with the step it was running.
            (tone, icon, _) if kind == Kind::Paused && !self.live => {
                (tone, icon, tr!(self.locale, "Interrupted"))
            }
            other => other,
        };
        let step = p
            .node_id
            .as_deref()
            .map(|id| label(self.locale, self.s, id, Some(&graph.id)));
        match (kind, step) {
            (Kind::Completed, _) => {}
            (Kind::Running, _) => {
                let steps = self.active(graph);
                for (i, id) in steps.iter().enumerate() {
                    let name = label(self.locale, self.s, id, Some(&graph.id));
                    let who = actor(self.locale, self.s, id, false);
                    if i > 0 {
                        line.spaces(GAP);
                    }
                    // Parallel steps without room for their names are counted.
                    let rest = steps.len() - i;
                    let more = if rest > 1 { GAP + 2 } else { 0 };
                    if steps.len() > 1 && line.left < name.width() + SLOT + more {
                        let text = match i {
                            0 => tr!(self.locale, "{n} step" | "{n} steps", n = rest),
                            _ => format!("+{rest}"),
                        };
                        line.put(tone, &text);
                        break;
                    }
                    if let Some(mark) = who.mark {
                        mark.put(line, Some(self.tick), false);
                    }
                    line.put(tone, &name);
                }
            }
            (Kind::Waiting, _) => line.put(tone, &self.waiting(job, line.left)),
            _ if p.request_id.is_some() => {
                line.put(tone, &tr!(self.locale, "An answer is needed"));
            }
            (_, Some(step)) => line.put(tone, &format!("{name}  ·  {step}")),
            _ => line.put(tone, &name),
        }
    }

    fn active<'a>(&self, graph: &'a Graph) -> Vec<&'a str> {
        graph
            .steps
            .iter()
            .filter(|id| matches!(self.s.state.status(id), Some(Status::Running { .. })))
            .map(String::as_str)
            .collect()
    }

    fn icon(&self, kind: Kind, asked: bool) -> (&'static str, &'static str) {
        let (tone, mark, _) = progress(self.locale, kind);
        match kind {
            _ if asked => (tone, "?"),
            Kind::Running => (tone, spinner(self.tick)),
            _ => (tone, mark),
        }
    }

    // The rest of the route in graph order. Parallel steps share a stage.
    fn ahead(&self, graph: &Graph) -> String {
        let mut levels = Map::<usize>::new();
        let mut stages: Vec<Vec<String>> = Vec::new();
        for row in &graph.rows {
            let level = row.incoming.iter().filter_map(|id| levels.get(id)).max();
            let level = level.copied().unwrap_or_default();
            let left = matches!(
                self.s.state.status(&row.id),
                None | Some(Status::Waiting | Status::Held { .. })
            );
            let shown = left
                && !graph
                    .rows
                    .iter()
                    .any(|r| self.s.plan.nodes[&r.id].parent.as_ref() == Some(&row.id))
                && self.s.plan.service(&row.id).is_none();

            levels.insert(row.id.clone(), level + usize::from(shown));
            if shown {
                stages.resize(stages.len().max(level + 1), Vec::new());
                stages[level].push(label(self.locale, self.s, &row.id, Some(&graph.id)));
            }
        }
        stages
            .iter()
            .map(|names| names.join(" + "))
            .collect::<Vec<_>>()
            .join("  →  ")
    }

    // What the selected task is busy with, or what it asks the owner.
    fn task_panel(&self, graph: &Graph, height: usize) -> Vec<String> {
        let c = self.canvas;
        let job = graph.job(&self.status);
        let p = &job.progress;
        let mut lines = Vec::new();

        if let Some(q) = p
            .request_id
            .as_ref()
            .and_then(|id| self.s.state.requests().get(id))
        {
            lines.extend(clipped(&self.locale.text(&q.message), PLAIN, c, height));
        } else if matches!(p.kind, Kind::Failed | Kind::NeedsAttention) {
            let why = p
                .node_id
                .as_deref()
                .and_then(|id| reason(self.locale, self.s, id))
                .or_else(|| p.reason.as_ref().map(|r| self.locale.text(r)))
                .unwrap_or_default();
            lines.extend(clipped(&why, PLAIN, c, height));
        } else if p.kind == Kind::Completed {
            if let Some(text) = self.report(graph) {
                lines.extend(clipped(&text, PLAIN, c, height.saturating_sub(2)));
            }
            if let Some(sha) = job.accepted.as_ref().and_then(|v| v.candidate_sha.as_ref()) {
                lines.push(String::new());
                let mut line = c.line();
                line.spaces(2);
                line.put(MUTED, &tr!(self.locale, "Commit"));
                line.spaces(2);
                line.put(PLAIN, &format!("{sha:.8}"));
                lines.push(line.finish());
            }
            return lines;
        }

        if p.kind == Kind::Waiting
            && let Some(name) = self.predecessors(job)
        {
            let reason = tr!(self.locale, "Waits for {name}", name);
            lines.extend(clipped(&reason, MUTED, c, height));
        }

        let active = self.active(graph);
        let rows: Vec<_> = active
            .iter()
            .map(|&id| {
                let name = label(self.locale, self.s, id, Some(&graph.id));
                (id, name, self.row_clock(id))
            })
            .collect();
        let width = rows
            .iter()
            .map(|(_, n, _)| n.width())
            .max()
            .unwrap_or_default();
        let clock = rows
            .iter()
            .map(|(_, _, t)| t.main.width())
            .max()
            .unwrap_or_default();
        for (id, name, time) in rows.into_iter().take(height.saturating_sub(2)) {
            let mut line = c.line();
            line.spaces(2);
            let who = actor(self.locale, self.s, id, false);
            match who.mark {
                Some(mark) => mark.put(&mut line, Some(self.tick), false),
                None => line.column(SLOT, ORANGE, spinner(self.tick)),
            }
            line.column(width.min(24), PLAIN, &name);
            line.spaces(GAP);
            time.put(&mut line, clock, MUTED, 0);
            line.spaces(GAP);
            let words = self.voices.latest(id).or_else(|| {
                let step = &self.s.plan.definitions[&self.s.plan.nodes[id].uses];
                let text = step.description.as_deref()?;
                headline(self.locale.phrase(text))
            });
            line.put(PLAIN, &words.unwrap_or_default());
            lines.push(line.finish());
        }
        for (check, text) in active.iter().flat_map(|id| notes(self.s, id)) {
            let mut line = c.line();
            line.spaces(2 + SLOT);
            let check = label(self.locale, self.s, check, Some(&graph.id));
            line.put(MUTED, &tr!(self.locale, "Feedback of {check}", check));
            line.spaces(GAP);
            line.put(PLAIN, &headline(text).unwrap_or_default());
            lines.push(line.finish());
        }

        let ahead = self.ahead(graph);
        if !ahead.is_empty() && (lines.is_empty() || lines.len() + 2 <= height) {
            if !lines.is_empty() {
                lines.push(String::new());
            }
            let mut line = c.line();
            line.spaces(2);
            line.put(MUTED, &tr!(self.locale, "Next"));
            line.spaces(2);
            line.put(MUTED, &ahead);
            lines.push(line.finish());
        }
        lines.truncate(height);
        lines
    }

    // The author's own summary. Checks only confirm it.
    fn report(&self, graph: &Graph) -> Option<String> {
        let attempts: Vec<_> = self.s.current_attempts().collect();
        attempts.iter().rev().find_map(|a| {
            let id = &a.action.node_id;
            let author = matches!(a.source, Source::Agent { .. })
                && graph.steps.contains(id)
                && !self.s.plan.nodes[id].check;
            author.then(|| a.agent_message().and_then(headline))?
        })
    }

    // A rule that opens the panel and names what the panel is about.
    pub(super) fn rule(&self, right: &str, fill: impl FnOnce(&mut Line)) -> String {
        let mut line = self.canvas.line();
        line.spaces(2);
        line.put(FAINT, "── ");
        fill(&mut line);
        line.spaces(1);
        let tail = if right.is_empty() {
            0
        } else {
            right.width() + 4
        };
        line.put(FAINT, &"─".repeat(line.left.saturating_sub(tail)));
        if tail > 0 {
            line.put(MUTED, &format!(" {right} "));
            line.put(FAINT, &"─".repeat(line.left));
        }
        line.finish()
    }
}

pub(super) fn clipped(text: &str, style: &'static str, c: Canvas, limit: usize) -> Vec<String> {
    let mut rows = paint(&[Item::Text(style, text.trim().into())], c);
    rows.retain(|row| !row.trim().is_empty());
    if rows.len() > limit.max(1) {
        // The mark of the cut needs a column of its own.
        let narrow = Canvas {
            width: c.width.saturating_sub(1).max(1),
            ..c
        };
        rows = paint(&[Item::Text(style, text.trim().into())], narrow);
        rows.retain(|row| !row.trim().is_empty());
        rows.truncate(limit.max(1));
        if let Some(last) = rows.last_mut() {
            last.push('…');
        }
    }
    rows
}

impl Browser {
    // Until the owner picks a task, the list follows the work: a question or a
    // failure first, then the running task. A task in progress keeps its place.
    pub(super) fn locate(&mut self, frame: &crate::app::view::Summary) {
        if !self.track || self.graphs.is_empty() {
            return;
        }
        let kind = |i: usize| self.graphs[i].job(frame).progress.kind;
        let busy = |k| matches!(k, Kind::NeedsAttention | Kind::Failed | Kind::Running);
        if !self.selected.is_empty() && busy(kind(self.task)) {
            return;
        }

        let find = |wanted: &[Kind]| (0..self.graphs.len()).find(|&i| wanted.contains(&kind(i)));
        let next = find(&[Kind::NeedsAttention, Kind::Failed])
            .or_else(|| find(&[Kind::Running, Kind::Paused]))
            .or_else(|| find(&[Kind::Waiting]))
            .unwrap_or(self.task);
        if next != self.task {
            self.select_task(next);
        }
    }

    pub(super) fn queue_lines(&mut self, frame: &Frame, height: usize) -> Vec<String> {
        let c = frame.canvas;
        let Some(selected) = self.graphs.get(self.task) else {
            let text = if frame.s.closed() {
                tr!(frame.locale, "The queue is closed")
            } else if frame.s.state.begun() {
                let add = if frame.writable { ":add" } else { "ap add" };
                let fill = tr!(
                    frame.locale,
                    "The queue is empty  ·  {add} KEY or {add} --workflow NAME",
                    add
                );
                let command = format!("ap cancel --run {}", frame.run());
                let cancel = tr!(frame.locale, "Cancel in a terminal  ·  {command}", command);
                format!("{fill}\n{cancel}")
            } else {
                tr!(frame.locale, "The queue is empty  ·  :add ID adds a job")
            };
            return paint(&[Item::Text(MUTED, text)], c);
        };

        let widest = |text: fn(&Graph) -> &str| {
            let widths = self.graphs.iter().map(|g| text(g).width());
            widths.max().unwrap_or_default()
        };
        let id = widest(|g| &g.key).clamp(2, 16);
        let now = if frame.live {
            frame.now
        } else {
            frame.s.time()
        };
        let spans = spans(frame.s, now);
        let time = |i: usize| {
            let (from, to) = spans.get(&self.graphs[i].id)?;
            let done = self.graphs[i].job(&frame.status).progress.kind == Kind::Completed;
            Some(elapsed(
                if done { *to } else { now.max(*to) }.saturating_sub(*from),
            ))
        };
        let times: Vec<_> = (0..self.graphs.len()).map(time).collect();
        let longest = times.iter().flatten().map(|t| t.width()).max();
        let longest = longest.unwrap_or_default();
        let steps = self.graphs.iter().map(|g| meter_width(g.steps.len()));
        let bars = steps.max().unwrap_or_default();
        // The current step matters more than a long name or a detailed scale.
        let room = c.width.saturating_sub(5 + id + 2);
        let (meter, clock) = match room {
            0..=33 => (0, 0),
            34..=57 => (5, 0),
            _ if room < bars + 46 => (5, longest),
            _ => (bars, longest),
        };
        let taken = [meter, clock]
            .into_iter()
            .filter(|n| *n > 0)
            .map(|n| n + GAP);
        let name = widest(|g| &g.title)
            .min(room.saturating_sub(taken.sum::<usize>() + GAP) * 3 / 5)
            .clamp(1, 40);

        let total = self.graphs.len();
        let limit = match height {
            0..=9 => 0,
            10..=15 => 3,
            _ => 4,
        };
        let panel = if limit > 0 { limit + 3 } else { 0 };
        let room = height.saturating_sub(panel);
        let spaced = room + 1 >= total * 2;
        let count = if spaced { total } else { room.min(total) };
        self.queue_scroll = self
            .queue_scroll
            .min(self.task)
            .max((self.task + 1).saturating_sub(count))
            .min(total.saturating_sub(count));

        let mut lines = Vec::new();
        let rows = self.graphs.iter().enumerate();
        for (i, graph) in rows.skip(self.queue_scroll).take(count) {
            let selected = i == self.task;
            let job = graph.job(&frame.status);
            let kind = frame.task_kind(graph);
            let started = times[i].is_some();
            let quiet = matches!(kind, Kind::Completed | Kind::Waiting | Kind::Cancelled);
            let (tone, mark) = frame.icon(kind, job.progress.request_id.is_some());

            if spaced && !lines.is_empty() {
                lines.push(String::new());
            }
            let mut line = c.line();
            line.put(STRONG, if selected { "› " } else { "  " });
            line.put(tone, mark);
            line.spaces(2);
            line.column(id, MUTED, &graph.key);
            line.spaces(2);
            let style = match (selected, quiet) {
                (true, _) => BOLD,
                (_, true) => MUTED,
                _ => PLAIN,
            };
            line.column(name, style, &graph.title);

            if meter > 0 {
                line.spaces(GAP);
                line.cell(meter, |cell| {
                    if meter < bars {
                        let n = frame.s.step_counts(&graph.steps);
                        cell.put(MUTED, &format!("{}/{}", n.ready(), n.total));
                    } else if started && kind != Kind::Completed {
                        frame.meter(cell, &graph.steps);
                    }
                });
            }
            if clock > 0 {
                line.spaces(GAP);
                line.column(clock, MUTED, times[i].as_deref().unwrap_or_default());
            }
            line.spaces(GAP);
            frame.current(&mut line, graph, job, kind);
            lines.push(line.finish());
        }

        if panel > 0 {
            let body = frame.task_panel(selected, limit);
            if !body.is_empty() {
                lines.push(String::new());
                let place = if count < total {
                    tr!(frame.locale, "{n} of {total}", n = self.task + 1, total)
                } else {
                    String::new()
                };
                lines.push(frame.rule(&place, |line| {
                    line.put(MUTED, &selected.key);
                    line.spaces(2);
                    line.put(BOLD, &selected.title);
                }));
                lines.push(String::new());
                lines.extend(body);
            }
        }

        lines
    }
}

// One dash per step while they fit, then a scale of a constant width.
pub(super) fn meter_width(steps: usize) -> usize {
    if steps <= 12 {
        (2 * steps).saturating_sub(1)
    } else {
        23
    }
}
