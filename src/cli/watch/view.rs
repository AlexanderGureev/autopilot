use unicode_width::UnicodeWidthStr;

use super::frame::*;
use super::graph::{Graph, Row};
use super::pages::{self, Item};
use super::paint::*;
use super::{Browser, Failure, Mode as ScreenMode, Open, Page, Prompt};
use crate::app::{Mode, Operation, Session, Status};
use crate::locale::tr;

impl Frame<'_> {
    // The dot in the mark repeats the run state in the colours of the table.
    fn motion(&self) -> Motion {
        let Some(frame) = self.tick.checked_sub(INTRO) else {
            return Motion::Intro(self.tick);
        };
        match self.kind() {
            _ if self.live && self.status.counts.active > 0 => Motion::Flow(frame),
            Kind::NeedsAttention if self.live => Motion::Pulse(frame),
            Kind::Completed => Motion::Still(36),
            Kind::Failed => Motion::Still(203),
            Kind::Cancelled => Motion::Still(245),
            _ => Motion::Still(202),
        }
    }

    pub(super) fn headline(&self) -> (&'static str, &'static str, String) {
        if self.queued() {
            (MUTED, "○", tr!(self.locale, "Queued"))
        } else if let Some(status) = self.status.control_status() {
            (GOLD, "Ⅱ", self.locale.text(&status))
        } else if !self.s.closed() && !self.live {
            (GOLD, "Ⅱ", tr!(self.locale, "Stopped"))
        } else if self.status.counts.requests > 0 {
            (GOLD, "?", tr!(self.locale, "An answer is needed"))
        } else {
            progress(self.locale, self.kind())
        }
    }

    // Where the run works, how far it is and what it still needs. IDs, commits
    // and limits stay in the CLI.
    fn header(&self, graphs: &[Graph], size: Size, root: bool) -> Vec<String> {
        let c = self.canvas;
        let plan = &self.s.plan;
        let (tone, icon, text) = self.headline();
        let status = format!("{icon} {text}");
        let clock = format!("   {}", self.elapsed);
        let state = [(tone, status.as_str()), (BOLD, clock.as_str())];
        let place = |line: &mut Line| {
            // A build-specific workspace is named for its binary. Show
            // the enclosing project's name instead of its version and digest.
            let mut project = plan.project();
            if let Some(build) = &self.s.build
                && project.rsplit_once('-') == Some((&build.version, &build.sha256))
                && let Some(parent) = std::path::Path::new(&plan.workspace)
                    .parent()
                    .and_then(|p| p.file_name())
                    .and_then(|p| p.to_str())
            {
                project = parent;
            }
            line.put(BOLD, project);
            let name = plan.queue.as_ref().map_or(plan.workflow.as_str(), |q| {
                q.label().trim_start_matches("refs/heads/")
            });
            if name != project {
                line.put(FAINT, "  /  ");
                line.put(MUTED, name);
            }
        };
        let facts = self.outcome(graphs);

        if size == Size::Large && root {
            let mut rows = vec![String::new()];
            for y in 0..LOGO_ROWS {
                let mut line = c.line();
                line.spaces(2);
                logo(&mut line, y, self.motion());
                line.spaces(4);
                match y {
                    0 => line.sides(&state, place),
                    2 => self.scale(&mut line, graphs, 0),
                    4 => list(&mut line, &facts),
                    _ => {}
                }
                rows.push(line.finish());
            }
            rows.extend([String::new(), String::new()]);
            return rows;
        }

        let mut rows = Vec::new();
        if size != Size::Small {
            rows.push(String::new());
        }
        let mut first = c.line();
        first.spaces(2);
        if status.width() + clock.width() + 12 > first.left {
            place(&mut first);
            rows.push(first.finish());
            rows.extend(pages::paint(&[Item::Text(tone, status)], c));
        } else {
            first.sides(&state, place);
            rows.push(first.finish());
        }
        if root {
            let mut second = c.line();
            second.spaces(2);
            let wanted = facts.iter().map(|(_, text)| text.width() + 3).sum();
            self.scale(&mut second, graphs, wanted);
            second.spaces(3);
            list(&mut second, &facts);
            rows.push(second.finish());
        }
        rows.push(String::new());
        rows
    }

    // A closed queue leaves its size in Git, an open one its unfinished tasks.
    fn outcome(&self, graphs: &[Graph]) -> Vec<(&'static str, String)> {
        let result = self.status.git_result.as_ref();
        let result = result.filter(|r| self.s.closed() && r.result_sha.is_some());
        let apart = if self.s.closed() {
            crate::app::view::independent(&self.status.jobs).count()
        } else {
            0
        };
        let mut facts = Vec::new();
        if let Some(r) = result {
            let v = &r.comparison;
            if let (Some(files), Some(added), Some(removed)) =
                (v.files_changed, v.additions, v.deletions)
            {
                facts.push((MUTED, tr!(self.locale, "Files {files}", files)));
                facts.push((GREEN, format!("+{added}")));
                facts.push((RED, format!("−{removed}")));
            }
            if r.partial {
                facts.push((GOLD, tr!(self.locale, "Partial result")));
            }
        }
        if apart > 0 {
            let text = tr!(
                self.locale,
                "{n} independent commit" | "{n} independent commits",
                n = apart
            );
            facts.push((MUTED, text));
        }
        if !facts.is_empty() {
            return facts;
        }
        if graphs.len() > 1 {
            self.facts(graphs)
        } else {
            Vec::new()
        }
    }

    // A queue is measured in tasks, a single workflow in steps. The numbers
    // always stay, the scale takes the room that is left.
    fn scale(&self, line: &mut Line, graphs: &[Graph], reserve: usize) {
        let (inks, done, tasks) = match graphs {
            [] => return,
            [graph] => {
                let done = self.s.step_counts(&graph.steps).ready();
                (self.inks(&graph.steps), done, false)
            }
            _ => {
                let kinds = graphs.iter().map(|graph| self.task_kind(graph));
                let done = kinds.clone().filter(|k| *k == Kind::Completed).count();
                let ink = |kind| match kind {
                    Kind::Waiting => FAINT,
                    kind => progress(self.locale, kind).0,
                };
                (kinds.map(ink).collect(), done, true)
            }
        };
        let total = inks.len();
        if total == 0 {
            line.put(MUTED, &tr!(self.locale, "No steps"));
            return;
        }

        let count = if tasks {
            tr!(self.locale, "of {total} job" | "of {total} jobs", total)
        } else {
            tr!(self.locale, "of {total} step" | "of {total} steps", total)
        };
        let count = format!(" {count}");
        let digits = done.to_string();
        let room = line
            .left
            .saturating_sub(digits.width() + count.width() + 3 + reserve);
        let width = room.min((2 * total - 1).max(44));
        if width >= 12 {
            self.segments(line, &inks, width);
            line.spaces(3);
        }
        line.put(BOLD, &digits);
        line.put(MUTED, &count);
    }

    fn inks(&self, steps: &[String]) -> Vec<&'static str> {
        let ink = |id: &String| match self.s.state.status(id) {
            None | Some(Status::Waiting | Status::Held { .. }) => FAINT,
            _ => state(self.locale, self.s, id, self.live, 0).0,
        };
        steps.iter().map(ink).collect()
    }

    pub(super) fn meter(&self, line: &mut Line, steps: &[String]) {
        let width = super::queue::meter_width(steps.len()).min(line.left);
        self.segments(line, &self.inks(steps), width);
    }

    // One segment per item in display order, so a glance shows where the run
    // stands and where it stopped. Long runs fall back to a continuous scale.
    // A thin line is what lies ahead, even without colour.
    fn segments(&self, line: &mut Line, inks: &[&'static str], width: usize) {
        let color = self.canvas.color;
        let dash = |line: &mut Line, tone: &str, count: usize| {
            let glyph = match tone {
                FAINT => "─",
                ORANGE | GOLD | RED if !color => "╍",
                _ => "━",
            };
            line.put(tone, &glyph.repeat(count));
        };

        let total = inks.len();
        let seg = (width + 1).checked_div(total).unwrap_or_default();
        if seg >= 2 {
            for (i, &tone) in inks.iter().enumerate() {
                if i > 0 {
                    line.spaces(1);
                }
                // A light spark runs through the segments in progress.
                let spark = (tone == ORANGE && self.live && color)
                    .then(|| self.tick / 2 % (seg + 3))
                    .filter(|at| *at < seg - 1);
                match spark {
                    Some(at) => {
                        dash(line, tone, at);
                        dash(line, SPARK, 1);
                        dash(line, tone, seg - 2 - at);
                    }
                    None => dash(line, tone, seg - 1),
                }
            }
            return;
        }

        let mut x = 0;
        while x < width && total > 0 {
            let tone = inks[x * total / width];
            let start = x;
            while x < width && inks[x * total / width] == tone {
                x += 1;
            }
            dash(line, tone, x - start);
        }
    }

    // The way down from the queue to this page, with its state on the right.
    pub(super) fn trail(
        &self,
        graph: Option<&Graph>,
        step: Option<&str>,
        right: &[(&str, &str)],
    ) -> String {
        let mut line = self.canvas.line();
        line.spaces(2);
        line.sides(right, |line| {
            if let Some(graph) = graph.filter(|_| self.s.plan.queue.is_some()) {
                line.put(MUTED, &graph.key);
                line.spaces(2);
                line.put(if step.is_none() { BOLD } else { PLAIN }, &graph.title);
                if step.is_some() {
                    line.put(FAINT, "  ›  ");
                }
            }
            line.put(BOLD, step.unwrap_or_default());
        });
        line.finish()
    }
}

fn list(line: &mut Line, facts: &[(&'static str, String)]) {
    for (i, (tone, text)) in facts.iter().enumerate() {
        if i > 0 {
            line.spaces(3);
        }
        line.put(tone, text);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Size {
    Small,
    Medium,
    Large,
}

impl Size {
    fn of(c: Canvas) -> Self {
        if c.width >= 70 && c.height >= 30 {
            Self::Large
        } else if c.height >= 20 {
            Self::Medium
        } else {
            Self::Small
        }
    }
}

struct Columns {
    rails: usize,
    name: usize,
    actor: usize,
    time: usize,
}

impl Columns {
    // Columns follow their content, so each row reads as one short line.
    fn layout(frame: &Frame, graph: &Graph) -> Self {
        let s = frame.s;
        let width = frame.canvas.width;
        let mut name = 0;
        let mut actors = 0;
        let mut time = 0;
        for row in &graph.rows {
            let (depth, text) = short(frame.locale, s, &row.id, frame.heading);
            let mut used = 2 * depth + text.width();
            if let Some(flow) = workflow(s, &row.id) {
                used += 2 + 2 + flow.width();
            }
            name = name.max(used);
            actors = actors.max(actor(frame.locale, s, &row.id, false).width());
            time = time.max(frame.row_clock(&row.id).main.width());
        }

        let mut columns = Self {
            rails: graph.width.clamp(1, (width / 5).max(1)),
            name: name.clamp(8, 40),
            actor: actors.clamp(3, 24),
            time,
        };
        while columns.total() > width {
            if columns.name > 16 {
                columns.name -= 1;
            } else if columns.actor > 8 {
                columns.actor -= 1;
            } else if columns.time > 0 {
                columns.time = 0;
            } else if columns.actor > 0 {
                columns.actor = 0;
            } else if columns.name > 1 {
                columns.name -= 1;
            } else {
                break;
            }
        }
        columns
    }

    fn total(&self) -> usize {
        let gap = |n: usize| if n > 0 { n + GAP } else { 0 };
        2 + self.rails + 2 + self.name + gap(self.actor) + gap(self.time)
    }

    fn connector(&self, c: Canvas, text: &str) -> String {
        let mut line = c.line();
        line.spaces(2);
        line.column(self.rails, FAINT, text);
        line.finish()
    }

    fn node(&self, frame: &Frame, row: &Row, ui: &Browser) -> String {
        let s = frame.s;
        let id = row.id.as_str();
        let selected = id == ui.selected;
        let (tone, mark, status) = state(frame.locale, s, id, frame.live, frame.tick);
        let busy = matches!(tone, ORANGE | GOLD | RED);

        let mut line = frame.canvas.line();
        line.put(STRONG, if selected { "› " } else { "  " });

        let start = row.lane * 2;
        if start < self.rails {
            line.put(FAINT, &row.rails.chars().take(start).collect::<String>());
            line.put(tone, mark);
            let rest: String = row.rails.chars().skip(start + 1).collect();
            line.column(self.rails - start - 1, FAINT, &rest);
        } else {
            line.put(tone, mark);
            line.column(self.rails - 1, FAINT, "…");
        }
        line.spaces(2);

        let (depth, name) = short(frame.locale, s, id, frame.heading);
        let style = match (selected, busy) {
            (true, _) => BOLD,
            (_, true) => PLAIN,
            _ => MUTED,
        };
        line.cell(self.name, |cell| {
            cell.spaces(2 * depth);
            if s.plan.is_call(id)
                && s.plan
                    .nodes
                    .values()
                    .any(|n| n.parent.as_deref() == Some(id))
            {
                let folded = ui.folded.contains(id);
                cell.put(MUTED, if folded { "▸ " } else { "▾ " });
            }
            cell.put(style, &name);
            if let Some(flow) = workflow(s, id) {
                cell.spaces(2);
                cell.put(FAINT, flow);
            }
        });

        if self.actor > 0 {
            line.spaces(GAP);
            line.cell(self.actor, |cell| {
                if !s.plan.is_call(id) {
                    let working = (tone == ORANGE).then_some(frame.tick);
                    actor(frame.locale, s, id, false).put(cell, busy, working);
                }
            });
        }

        // The icons tell the routine states. Words are for what needs a person.
        let repairs = frame.status.counts.repairs.get(id).copied();
        let note = if matches!(tone, GOLD | RED) {
            Some((tone, status))
        } else if let Some(n) = repairs.filter(|n| *n > 0) {
            Some((MUTED, tr!(frame.locale, "repair {n}", n)))
        } else if let Some(group) = &s.plan.nodes[id].foreach
            && let Some(members) = &group.members
        {
            let counts = s.member_counts(members);
            Some((MUTED, format!("{}/{}", counts.ready(), counts.total)))
        } else {
            None
        };
        if self.time > 0 {
            line.spaces(GAP);
            let reserve = note.as_ref().map_or(0, |(_, text)| GAP + text.width());
            let style = if busy { PLAIN } else { MUTED };
            frame
                .row_clock(id)
                .put(&mut line, self.time, style, reserve);
        }
        if let Some((style, text)) = note {
            line.spaces(GAP);
            line.put(style, &text);
        }
        line.finish()
    }
}

impl Browser {
    // Keep short runs readable after leaving the alternate screen.
    pub(super) fn result_rows(&self, s: &Session, canvas: Canvas) -> Vec<String> {
        // The CLI prints one final status per task for the whole queue.
        let [graph] = self.graphs.as_slice() else {
            return Vec::new();
        };

        let durations = s.durations(s.time());
        let repairs = s.state.repairs();
        let heading = s.plan.queue.as_ref().map(|_| graph.id.as_str());
        let steps: Vec<_> = graph
            .steps
            .iter()
            .filter(|id| s.plan.nodes.contains_key(*id))
            .map(String::as_str)
            .collect();
        let names = steps
            .iter()
            .map(|id| label(&self.locale, s, id, heading).width())
            .max()
            .unwrap_or_default()
            .clamp(8, 32);
        let actors = steps
            .iter()
            .map(|id| actor(&self.locale, s, id, false).width())
            .max()
            .unwrap_or_default()
            .clamp(8, 24);

        let mut lines = Vec::new();
        for (i, id) in steps.iter().enumerate() {
            if i == 6 && steps.len() > 7 {
                let watch = if s.plan.queue.is_some() {
                    "ap watch".into()
                } else {
                    format!("ap watch --workflow {}", s.plan.workflow)
                };
                let mut line = canvas.line();
                line.spaces(2);
                let more = tr!(
                    self.locale,
                    "…  {n} more  ·  details in",
                    n = steps.len() - 6
                );
                line.put(MUTED, &more);
                line.spaces(2);
                line.put(PLAIN, &watch);
                lines.push(line.finish());
                break;
            }

            let (color, mark, _) = state(&self.locale, s, id, false, 0);
            let mut line = canvas.line();
            line.spaces(2);
            line.put(color, mark);
            line.spaces(2);
            line.column(names, PLAIN, &label(&self.locale, s, id, heading));
            line.spaces(4);
            line.cell(actors, |cell| {
                actor(&self.locale, s, id, false).put(cell, false, None)
            });
            line.spaces(4);
            line.put(MUTED, &step_time(&self.locale, durations.get(*id), false));
            if let Some(n) = repairs.get(*id).copied().filter(|n| *n > 0) {
                line.spaces(4);
                line.put(MUTED, &tr!(self.locale, "repair {n}", n));
            }
            lines.push(line.finish().trim_end().to_owned());
        }
        lines
    }

    pub(super) fn focus(&mut self, s: &Session, status: &crate::app::view::Summary) {
        self.locate(status);
        if let Some(graph) = self.graphs.get(self.task) {
            let contains = |id: &str| graph.rows.iter().any(|r| r.id == id);
            if self.follow || !contains(&self.selected) {
                let focus = graph
                    .job(status)
                    .progress
                    .node_id
                    .as_deref()
                    .filter(|id| contains(id))
                    .or_else(|| {
                        graph
                            .rows
                            .iter()
                            .find(|r| matches!(s.state.status(&r.id), Some(Status::Running { .. })))
                            .map(|r| r.id.as_str())
                    })
                    .or_else(|| {
                        graph
                            .rows
                            .iter()
                            .filter(|r| s.state.latest(&r.id).is_some())
                            .max_by_key(|r| {
                                let step = &s.plan.definitions[&s.plan.nodes[&r.id].uses];
                                !matches!(step.operation, Operation::Local)
                            })
                            .map(|r| r.id.as_str())
                    })
                    .or_else(|| graph.rows.first().map(|r| r.id.as_str()));
                self.selected = focus.unwrap_or_default().to_owned();
            }
        }
    }

    pub(super) fn draw(
        &mut self,
        s: &Session,
        id: &str,
        live: bool,
        c: Canvas,
        tick: usize,
        open: Open,
    ) -> Result<Vec<String>, Failure> {
        let now = crate::app::now().map_err(crate::app::Error::Runtime)?;
        let time = s.observed_time(live, now);
        // The animation runs many times a second, while a summary walks the
        // whole history. Only a record, a receipt or the next second changes it.
        let stamp = (
            id.to_owned(),
            s.history.len(),
            s.receipts.len(),
            live,
            time / 1000,
        );
        let status = match self.summary.take() {
            Some((saved, status)) if saved == stamp => status,
            _ => s.summary(id, live, now),
        };
        self.focus(s, &status);

        let root = matches!(self.page, Page::Queue | Page::Graph);
        let task = self.graphs.get(self.task).map(|g| g.id.clone());
        let heading = task
            .clone()
            .filter(|_| self.revision.is_some() && !matches!(self.page, Page::Queue));
        let mut voices = std::mem::take(&mut self.voices);
        voices.poll(
            s,
            id,
            live && root,
            task.as_deref().unwrap_or_default(),
            open,
        );

        let locale = self.locale.clone();
        let frame = Frame {
            locale: &locale,
            s,
            canvas: c,
            live,
            tick,
            now,
            // The clock stands still while no driver works.
            elapsed: elapsed(status.started_at.get().map_or(0, |start| {
                let end = if live { now } else { s.time() };
                end.saturating_sub(*start)
            })),
            writable: self.writable,
            status,
            durations: s.durations(time),
            heading: heading.as_deref(),
            voices: &voices,
        };

        let compact = self.confirming() && c.height < 20;
        let mut lines = if compact {
            Vec::new()
        } else {
            frame.header(&self.graphs, Size::of(c), root)
        };
        if root && frame.status.mode == Mode::Paused {
            let paths = frame.status.admitted().collect::<Vec<_>>();
            if !paths.is_empty() {
                let mut line = c.line();
                line.spaces(2);
                line.put(GOLD, &paths.join("  "));
                lines.push(line.finish());
            }
        }
        let footer = self.footer(&frame, !compact && c.height >= 16);
        let space = c.height.saturating_sub(lines.len() + footer.len());
        let mut body = match &mut self.page {
            Page::Queue => self.queue_lines(&frame, space),
            Page::Graph => self.graph_lines(&frame, space),
            Page::Session(view) => {
                let graph = self.graphs.get(self.task);
                view.render(&frame, space, open, graph, &self.selected, &mut self.scroll)
            }
            _ => self.text_lines(&frame, space),
        };
        body.resize(space, String::new());
        lines.extend(body);
        lines.extend(footer);
        lines.truncate(c.height);
        self.summary = Some((stamp, frame.status));
        self.voices = voices;
        Ok(lines)
    }

    fn text_lines(&mut self, frame: &Frame, height: usize) -> Vec<String> {
        let (head, mut rows) = self.page_rows(frame);
        let compact = self.confirming() && frame.canvas.height < 20;
        let mut body = if compact {
            Vec::new()
        } else {
            vec![head, String::new()]
        };
        let count = height.saturating_sub(body.len());
        let required = rows.len();
        if let Page::Question(Some(key)) = &self.page
            && self.resume_cursor().is_some()
        {
            let mut inputs = Vec::new();
            pages::inputs(&frame.s.state.requests()[key], &mut inputs);
            rows.extend(pages::paint(&inputs, frame.canvas));
        }
        self.scroll = self.scroll.min(rows.len().saturating_sub(count));
        // A burst of scroll keys must not jump over the choice into the
        // optional input material. The scroll hint itself occupies a row.
        self.more = self.confirming() && self.prompt.is_none() && self.reviewed < required;
        if self.more {
            self.scroll = self
                .scroll
                .min(self.reviewed)
                .min(required.saturating_sub(count));
            self.more = self.scroll + count < required;
            let visible = count.saturating_sub(usize::from(self.more));
            self.reviewed = self.reviewed.max(self.scroll + visible);
        }
        body.extend(rows.into_iter().skip(self.scroll).take(count));
        if self.more
            && let Some(last) = body.last_mut()
        {
            let mut line = frame.canvas.line();
            line.put(GOLD, &tr!(frame.locale, "  ↓  Review choices"));
            *last = line.finish();
        }
        body
    }

    fn graph_lines(&mut self, frame: &Frame, height: usize) -> Vec<String> {
        let c = frame.canvas;
        let graph = &self.graphs[self.task];
        let columns = Columns::layout(frame, graph);
        let mut lines = Vec::new();
        if frame.s.plan.queue.is_some() {
            let counts = frame.s.step_counts(&graph.steps);
            let total = counts.total;
            let count = tr!(frame.locale, "of {total} step" | "of {total} steps", total);
            let count = format!("{} {count}", counts.ready());
            lines.push(frame.trail(Some(graph), None, &[(MUTED, &count)]));
            if height >= 10 {
                lines.push(String::new());
            }
        }

        let limit = match height {
            0..=9 => 0,
            10..=15 => 2,
            _ => 4,
        };
        let panel = if limit > 0 { limit + 3 } else { 0 };
        let count = height.saturating_sub(lines.len() + panel);
        let compact = count < (graph.rows.len() * 2).saturating_sub(1);
        let mut rows = Vec::new();
        let mut focus = None;

        for (i, row) in graph.rows.iter().enumerate() {
            if let Some(before) = &row.before {
                if !compact
                    && !rows.is_empty()
                    && graph.rows[i - 1]
                        .after
                        .chars()
                        .all(|ch| matches!(ch, ' ' | '│'))
                {
                    rows.pop();
                }
                rows.push(columns.connector(c, before));
            }

            if row.id == self.selected {
                focus = Some((row, rows.len()));
            }
            rows.push(columns.node(frame, row, self));
            if i + 1 < graph.rows.len() && (!compact || row.outgoing.len() > 1) {
                rows.push(columns.connector(c, &row.after));
            }
        }

        let Some((selected, index)) = focus else {
            let mut line = c.line();
            line.spaces(2);
            line.put(MUTED, &tr!(frame.locale, "The graph has no steps yet"));
            lines.push(line.finish());
            return lines;
        };

        self.scroll = self
            .scroll
            .min(index)
            .max((index + 1).saturating_sub(count))
            .min(rows.len().saturating_sub(count));
        let hidden = rows.len() > count;
        lines.extend(rows.into_iter().skip(self.scroll).take(count));

        if panel > 0 {
            let id = selected.id.as_str();
            let (tone, _, status) = state(frame.locale, frame.s, id, frame.live, frame.tick);
            let at = graph.rows.iter().position(|r| r.id == id).unwrap() + 1;
            let place = if hidden {
                tr!(
                    frame.locale,
                    "{n} of {total}",
                    n = at,
                    total = graph.rows.len()
                )
            } else {
                String::new()
            };
            lines.push(String::new());
            lines.push(frame.rule(&place, |line| {
                line.put(BOLD, &label(frame.locale, frame.s, id, frame.heading));
                line.spaces(3);
                line.put(tone, &status);
            }));
            lines.push(String::new());
            lines.extend(self.panel(frame, selected, limit));
        }
        lines
    }

    // What the selected step is for, then its latest news or what it waits
    // for. Its place in the graph is already on the screen.
    fn panel(&self, frame: &Frame, row: &Row, height: usize) -> Vec<String> {
        let s = frame.s;
        let c = frame.canvas;
        let id = row.id.as_str();
        let definition = &s.plan.definitions[&s.plan.nodes[id].uses];
        let (tone, ..) = state(frame.locale, s, id, frame.live, frame.tick);
        let clip = |text: &str, style, limit| super::queue::clipped(text, style, c, limit);

        if s.plan.is_call(id) {
            if let Some(group) = &s.plan.nodes[id].foreach {
                if let Some(members) = &group.members {
                    let counts = s.member_counts(members);
                    let text = tr!(
                        frame.locale,
                        "Done {ready} of {total}",
                        ready = counts.ready(),
                        total = counts.total
                    );
                    return clip(&text, MUTED, 1);
                }
                let text = format!("foreach {} as {}", group.from, group.item);
                return clip(&text, MUTED, 1);
            }
            let inner = s
                .plan
                .nodes
                .values()
                .filter(|n| n.parent.as_deref() == Some(id));
            let steps = tr!(frame.locale, "Steps inside: {n}", n = inner.count());
            return clip(&steps, MUTED, 1);
        }

        let mut lines = if let Some(agent) = &s.plan.nodes[id].next_agent {
            clip(&crate::cli::observation::agent_line(agent), BLUE, 1)
        } else {
            match definition.description.as_deref() {
                Some(text) if !text.trim().is_empty() => clip(frame.locale.phrase(text), MUTED, 1),
                _ => clip(&actor(frame.locale, s, id, true).name, MUTED, 1),
            }
        };
        let question = s.step_question(id);
        // Git reports commits and trees. They stay in ap inspect.
        let local = matches!(definition.operation, Operation::Local);
        let (style, news) = if let Some(q) = question {
            (PLAIN, Some(frame.locale.text(&q.message)))
        } else if let Some(reason) = reason(frame.locale, s, id) {
            (if tone == MUTED { MUTED } else { PLAIN }, Some(reason))
        } else if let Some(wait) = frame.status.waits.get(id).and_then(|w| w.first()) {
            (MUTED, Some(frame.wait_text(wait, s.plan.job(id))))
        } else if let Some(words) = frame.voices.latest(id) {
            (PLAIN, Some(words))
        } else if !local && s.state.latest(id).is_some() {
            (PLAIN, s.reported(id).and_then(super::voice::headline))
        } else {
            (PLAIN, None)
        };
        if let Some(text) = news.filter(|text| !text.trim().is_empty()) {
            if height > 2 {
                lines.push(String::new());
            }
            lines.extend(clip(&text, style, height - lines.len()));
        }
        if tone == ORANGE && lines.len() < height {
            for (check, text) in notes(s, id) {
                let check = label(frame.locale, s, check, frame.heading);
                let text = super::voice::headline(text).unwrap_or_default();
                let title = tr!(frame.locale, "Feedback of {check}", check);
                lines.extend(clip(&format!("{title}   {text}"), MUTED, 1));
            }
            lines.truncate(height);
        }
        lines
    }

    // News that the pages do not show themselves.
    fn notice(&self, frame: &Frame) -> Option<(&'static str, String)> {
        let s = frame.s;
        if self.role != ScreenMode::Watch && !s.state.begun() {
            return Some((GOLD, tr!(frame.locale, "Programs may change project files")));
        }
        if let Some(message) = &self.message {
            let text = match message {
                super::Note::Answer(request) => crate::cli::answer(
                    frame.locale,
                    request,
                    frame.run(),
                    s.answer_result(frame.live, request),
                    true,
                ),
                super::Note::Info(text) => text.clone(),
            };
            return Some((GOLD, text));
        }
        if !frame.writable {
            return Some((
                MUTED,
                tr!(frame.locale, "Read only outside the project directory"),
            ));
        }
        if frame.status.state == crate::app::view::RunState::Cancelled {
            return Some((GOLD, format!("ap clean --run {}", frame.run())));
        }
        if frame.live || s.closed() {
            return None;
        }
        if frame.status.mode == Mode::Abandon {
            return Some((GOLD, format!("ap cancel --run {}", frame.run())));
        }
        if self.resume_cursor().is_some() {
            return None;
        }
        if !s.state.withdrawals().is_empty() {
            return Some((
                GOLD,
                tr!(
                    frame.locale,
                    "Complete the approved replacement with add --replace before resuming."
                ),
            ));
        }
        if let Some(q) = s.retry_and_resume(frame.live) {
            return Some((
                GOLD,
                tr!(
                    frame.locale,
                    "?  Review retry and resume · {step}",
                    step = &q.node_id
                ),
            ));
        }
        if frame.status.counts.requests > 0 {
            return Some((
                GOLD,
                tr!(
                    frame.locale,
                    "Open questions {n} · ?  Answer only",
                    n = frame.status.counts.requests
                ),
            ));
        }
        let verifying = |id: &String| s.state.verifying(id);
        if frame
            .status
            .progress
            .node_id
            .as_ref()
            .is_some_and(verifying)
            && let Some(args) = &frame.status.advice.next_step
        {
            let command = format!("ap {}", args.join(" "));
            return Some((
                GOLD,
                tr!(frame.locale, "After reconciling → {command}", command),
            ));
        }
        let text = if frame.queued() {
            tr!(frame.locale, "Start → ap run")
        } else {
            tr!(frame.locale, "Continue → ap resume")
        };
        Some((
            GOLD,
            if frame.queued() {
                text
            } else {
                format!("{text} --run {}", frame.run())
            },
        ))
    }

    fn footer(&self, frame: &Frame, gap: bool) -> Vec<String> {
        use crate::cli::keys::*;
        let c = frame.canvas;
        let mut line = c.line();
        line.spaces(2);

        if let Some(Prompt::Decision { approve }) = &self.prompt
            && let Some(card) = &self.approval
            && card.resume.is_some()
        {
            let question = if *approve {
                tr!(frame.locale, "Allow one retry and resume the run?")
            } else {
                tr!(
                    frame.locale,
                    "Reject version {revision}?",
                    revision = &card.revision
                )
            };
            let keys = tr!(frame.locale, "Enter confirm · Esc cancel");
            return pages::paint(&[Item::Text(STRONG, question), Item::Text(PLAIN, keys)], c);
        }
        if let Some(prompt) = &self.prompt {
            let submit = if matches!(prompt, Prompt::Decision { .. }) {
                tr!(frame.locale, "confirm")
            } else {
                tr!(frame.locale, "send")
            };
            let submit = format!(" {submit}   ");
            let cancel = format!(" {}", tr!(frame.locale, "cancel"));
            let keys = [
                (BOLD, SUBMIT.0),
                (MUTED, submit.as_str()),
                (BOLD, BACK.0),
                (MUTED, cancel.as_str()),
            ];
            // A narrow screen leaves more room to the answer itself.
            let shown = if c.width < 60 { 2 } else { keys.len() };
            line.sides(&keys[..shown], |line| {
                match prompt {
                    Prompt::Text(_) => {
                        line.put(STRONG, &tr!(frame.locale, "Answer"));
                        line.spaces(2);
                    }
                    Prompt::Command(_) => line.put(STRONG, ":"),
                    Prompt::Decision { approve } => {
                        let revision = &self.approval.as_ref().unwrap().revision;
                        let ask = if *approve {
                            tr!(frame.locale, "Approve version {revision}?", revision)
                        } else {
                            tr!(frame.locale, "Reject version {revision}?", revision)
                        };
                        line.put(STRONG, &ask);
                        return;
                    }
                }
                let text = String::from_utf8_lossy(&self.line);
                let mut tail = text.as_ref();
                while tail.width() + 2 > line.left && !tail.is_empty() {
                    tail = &tail[tail.chars().next().unwrap().len_utf8()..];
                }
                line.put(PLAIN, tail);
                line.put(ORANGE, "▏");
            });
            let mut lines = vec![String::new()];
            let add = String::from_utf8_lossy(&self.line);
            if matches!(prompt, Prompt::Command(_))
                && frame.s.state.begun()
                && frame.s.plan.queue.is_some()
                && add.split_whitespace().next() == Some("add")
            {
                let mut warning = c.line();
                warning.spaces(2);
                let note = tr!(frame.locale, ":add may dispatch work at once, without run");
                warning.put(GOLD, &note);
                lines = vec![warning.finish()];
            }
            lines.push(line.finish());
            return lines;
        }

        let mut lines = Vec::new();
        let mut last = Vec::new();
        if self.role == ScreenMode::Watch {
            last.push(CLOSE);
        } else {
            last.extend([STOP, DETACH]);
        }
        let mut room = line.left;
        let last: Vec<_> = last.iter().map(|k| (k.0, k.label(frame.locale))).collect();
        for (key, text) in &last {
            room = room.saturating_sub(key.width() + text.width() + 4);
        }

        let mut notice = self.notice(frame);
        if let Some((tone, text)) = &notice
            && (text.contains('\n')
                || text.width() + 4 > room
                || gap && text.width() > line.left / 2)
        {
            lines = pages::paint(&[Item::Text(tone, text.clone())], c);
            if !gap {
                return lines;
            }
            notice = None;
        }
        if let Some((_, text)) = &notice {
            room = room.saturating_sub(text.width() + 2);
        }

        let (tone, text) = notice.unwrap_or((PLAIN, String::new()));
        line.sides(&[(tone, &text)], |line| {
            for (style, key, text) in self.keys(frame) {
                let width = key.width() + text.width() + 4;
                if width > room {
                    continue;
                }
                room -= width;
                line.put(style, key);
                line.put(MUTED, &format!(" {text}"));
                line.spaces(3);
            }
            for (i, key) in last.iter().enumerate() {
                if i > 0 {
                    line.spaces(3);
                }
                line.put(BOLD, key.0);
                line.put(MUTED, &format!(" {}", key.1));
            }
        });
        if frame.writable
            && frame.live
            && frame.s.answerable()
            && matches!(self.page, Page::Graph | Page::Queue)
        {
            let mut actions = c.line();
            actions.spaces(2);
            let locale = frame.locale;
            if frame.s.can_stop(frame.live) {
                let pause = if frame.status.mode == Mode::Normal {
                    tr!(locale, "Pause new steps")
                } else {
                    tr!(locale, "Continue")
                };
                actions.put(BOLD, &format!("p {pause}   "));
                actions.put(PLAIN, &tr!(locale, "s Stop…   "));
            }
            let cancel = tr!(locale, "c Cancel permanently");
            if actions.left < cancel.width() {
                lines.push(actions.finish());
                actions = c.line();
                actions.spaces(2);
            }
            actions.put(GOLD, &cancel);
            lines.push(actions.finish());
        } else if gap {
            lines.push(String::new());
        }
        lines.push(line.finish());
        lines
    }

    // The keys that matter on this page, the most useful first. A narrow
    // screen drops them from the end.
    fn keys(&self, frame: &Frame) -> Vec<(&'static str, &'static str, String)> {
        use crate::app::RequestKind;
        use crate::cli::keys::*;
        let s = frame.s;
        let locale = frame.locale;
        let hint = |key: Key| (BOLD, key.0, key.label(locale));
        let scroll = (BOLD, SELECT.0, tr!(locale, "Scroll"));
        let asked = frame.status.counts.requests > 0;
        let mut keys = Vec::new();
        if asked
            && !matches!(
                self.page,
                Page::Stop | Page::Question(_) | Page::Reading { .. }
            )
        {
            keys.push((GOLD, QUESTION.0, QUESTION.label(locale)));
        }

        match &self.page {
            Page::Queue if self.graphs.is_empty() => {}
            Page::Queue => keys.extend([hint(SELECT), hint(OPEN)]),
            Page::Graph => {
                let step = &self.selected;
                let group = !step.is_empty() && s.plan.is_call(step);
                if frame.writable && !group {
                    if s.step_question(step).is_some() {
                        keys.push((GOLD, RETRY.0, tr!(locale, "Question")));
                    } else if s.state.retryable(&s.plan, step).is_ok() {
                        keys.push(hint(RETRY));
                    }
                }
                keys.extend([
                    hint(SELECT),
                    match group {
                        true if self.folded.contains(step) => (BOLD, OPEN.0, tr!(locale, "Expand")),
                        true => (BOLD, OPEN.0, tr!(locale, "Collapse")),
                        false => hint(OPEN),
                    },
                ]);
                if self.revision.is_some() {
                    keys.push(hint(BACK));
                }
            }
            Page::Session(view) => {
                keys.push(hint(BACK));
                match view.tools_expanded() {
                    Some(true) => keys.push((BOLD, TOOLS.0, tr!(locale, "Brief"))),
                    Some(false) => keys.push(hint(TOOLS)),
                    None => {}
                }
                keys.push(scroll);
                if view.held() {
                    keys.push(hint(FOLLOW));
                }
                if s.step(&self.selected).attempts.len() > 1 {
                    keys.push(hint(PREVIOUS));
                }
            }
            Page::Question(key) => {
                let open = key.as_ref().and_then(|key| s.show(key));
                match open.map(|q| q.request.kind) {
                    Some(_) if !frame.writable => {}
                    Some(RequestKind::Approval { .. }) => {
                        if self.resume_cursor().is_some() {
                            keys.push((BOLD, APPROVE.0, tr!(locale, "Retry and resume")));
                        } else {
                            keys.push(hint(APPROVE));
                        }
                        keys.push(hint(REJECT));
                    }
                    Some(RequestKind::Question) => keys.push(hint(REPLY)),
                    None => {}
                }
                if frame.status.counts.requests > 1 || asked && key.is_none() {
                    keys.push((BOLD, QUESTION.0, tr!(locale, "Next question")));
                }
                keys.extend([hint(BACK), scroll]);
            }
            Page::Reading { .. } => keys.push((BOLD, BACK.0, tr!(locale, "Cancel"))),
            _ => keys.extend([hint(BACK), scroll]),
        }
        if matches!(self.page, Page::Queue | Page::Graph) {
            keys.push(hint(HELP));
        }
        keys
    }

    fn page_rows(&self, frame: &Frame) -> (String, Vec<String>) {
        use crate::cli::keys::{BACK, CONFIRM, SUBMIT};
        let lines = |text: &str| -> Vec<Item> {
            text.lines()
                .map(|line| Item::Text(PLAIN, line.to_owned()))
                .collect()
        };
        let locale = frame.locale;
        let confirm = |key: &str| {
            format!(
                "{key} {}   {} {}",
                tr!(locale, "confirm"),
                BACK.0,
                tr!(locale, "cancel")
            )
        };
        let (title, right, items) = match &self.page {
            Page::Queue | Page::Graph | Page::Session(_) => unreachable!(),
            Page::Stop => (
                tr!(locale, "Stop run {id}?", id = frame.run()),
                String::new(),
                vec![
                    Item::Text(
                        GOLD,
                        tr!(
                            locale,
                            "Interrupt current steps? A retry may need permission."
                        ),
                    ),
                    Item::Text(BOLD, tr!(locale, "Enter  Stop the entire run")),
                    Item::Text(PLAIN, tr!(locale, "Esc    Back without changes")),
                    Item::Text(
                        PLAIN,
                        if self.role == ScreenMode::Watch {
                            tr!(locale, "q      Close this view")
                        } else {
                            tr!(locale, "q      Keep running in the background")
                        },
                    ),
                ],
            ),
            Page::Cancel => (
                tr!(locale, "Cancel run {id}?", id = frame.run()),
                tr!(locale, "Esc Back"),
                lines(&tr!(
                    locale,
                    "This cannot be resumed. External effects remain.\n1  Cancel\n2  Cancel and clean\nEsc  Back without changes"
                )),
            ),
            Page::Retry(p, selected) => {
                let mut items = lines(&crate::cli::observation::proposal(
                    locale,
                    p,
                    frame.status.run_id.as_deref().unwrap(),
                ));
                items.push(Item::Gap);
                items.push(Item::Text(
                    GOLD,
                    crate::cli::observation::choices(locale, p, *selected),
                ));
                items.push(Item::Text(BOLD, confirm(SUBMIT.0)));
                (tr!(locale, "Agent retry"), String::new(), items)
            }
            Page::Preview(text, ..) | Page::Switch(text, ..) => {
                (tr!(locale, "Preview"), confirm(CONFIRM.0), lines(text))
            }
            Page::Reading { intake, .. } => {
                let (work, note) = if intake.preview {
                    (
                        tr!(locale, "Reading the records"),
                        tr!(locale, "The run goes on. You will see the proposal first."),
                    )
                } else {
                    (
                        tr!(locale, "Reading the records once more"),
                        tr!(
                            locale,
                            "The run goes on. The jobs are added if the proposal is still the same."
                        ),
                    )
                };
                let source = intake.source().to_owned();
                (
                    tr!(locale, "Source {name}", name = source),
                    String::new(),
                    vec![
                        Item::Text(PLAIN, format!("{} {work}", spinner(frame.tick))),
                        Item::Gap,
                        Item::Text(MUTED, note),
                    ],
                )
            }
            Page::Error(e) => (
                tr!(locale, "Error"),
                String::new(),
                vec![Item::Text(RED, e.clone())],
            ),
            Page::Help => (
                tr!(locale, "Keys"),
                // A pinned run opens the screen of its own build.
                concat!("Autopilot ", env!("CARGO_PKG_VERSION")).into(),
                pages::help(
                    locale,
                    self.role != ScreenMode::Watch,
                    frame.s.plan.queue.is_some(),
                    frame.writable,
                ),
            ),
            Page::Question(None) => (
                tr!(locale, "Questions"),
                String::new(),
                vec![Item::Text(
                    MUTED,
                    tr!(locale, "There are no open questions"),
                )],
            ),
            Page::Question(Some(key)) => {
                let (node, items) = if self.resume_cursor().is_some() {
                    let q = &frame.s.state.requests()[key];
                    (
                        Some(q.node_id.as_str()),
                        pages::resume(
                            frame,
                            q,
                            self.reselect,
                            matches!(self.prompt, Some(Prompt::Decision { .. })),
                        ),
                    )
                } else {
                    pages::question(frame, key)
                };
                let graph = node.and_then(|node| {
                    let job = frame.s.plan.job(node);
                    self.graphs.iter().find(|g| g.id == job)
                });
                let step =
                    node.map(|id| label(frame.locale, frame.s, id, graph.map(|g| g.id.as_str())));
                let count = frame.status.counts.requests;
                let right = if count > 1 {
                    tr!(locale, "Open questions {n}", n = count)
                } else {
                    String::new()
                };
                let head = frame.trail(
                    graph,
                    Some(&step.unwrap_or_else(|| tr!(locale, "Question"))),
                    &[(MUTED, &right)],
                );
                return (head, pages::paint(&items, frame.canvas));
            }
        };
        let head = frame.trail(None, Some(&title), &[(MUTED, &right)]);
        (head, pages::paint(&items, frame.canvas))
    }
}
