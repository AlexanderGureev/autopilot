use std::path::Path;

use unicode_width::UnicodeWidthStr;

use super::frame::*;
use super::graph::{Graph, Row};
use super::pages::{self, Item};
use super::paint::*;
use super::{Browser, Failure, Mode as ScreenMode, Open, Page, Prompt};
use crate::app::{Mode, Operation, Session, Status};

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

    pub(super) fn headline(&self) -> (&'static str, &'static str, &'static str) {
        if self.queued() {
            (MUTED, "○", "В очереди")
        } else if self.status.mode == Mode::Stopped
            && self.status.counts.requests == 0
            && !self.s.closed()
        {
            (GOLD, "Ⅱ", "Остановлен")
        } else {
            progress(self.kind())
        }
    }

    fn header(&self, role: ScreenMode, graphs: &[Graph], size: Size) -> Vec<String> {
        let c = self.canvas;
        let plan = &self.s.plan;
        let (tone, icon, text) = self.headline();
        let status = format!("{icon} {text}");
        let clock = format!("   {}", self.elapsed);
        let workers = format!(
            "{} из {}",
            self.status.counts.active, plan.execution.max_parallel
        );
        let project = Path::new(&plan.workspace)
            .file_name()
            .and_then(|p| p.to_str())
            .unwrap_or(&plan.workspace);

        let title = |line: &mut Line| {
            line.put(BOLD, "Autopilot");
            if c.width >= 76 {
                line.put(FAINT, concat!("  v", env!("CARGO_PKG_VERSION")));
            }
            line.put(
                STRONG,
                match role {
                    ScreenMode::Run => "   RUN",
                    ScreenMode::Resume => "   RESUME",
                    ScreenMode::Watch => "   WATCH",
                },
            );
        };
        let place = |line: &mut Line| {
            line.put(PLAIN, project);
            if let Some(q) = &plan.queue {
                line.put(FAINT, "  /  ");
                line.put(BLUE, q.label().trim_start_matches("refs/heads/"));
                if let Some(r) = &self.status.git_result {
                    let c = &r.comparison;
                    line.put(
                        PLAIN,
                        &format!(
                            "  {:.8} → {:.8}",
                            c.base_sha,
                            r.result_sha.as_deref().unwrap_or("—")
                        ),
                    );
                    if r.result_sha.is_some() {
                        if r.partial {
                            line.put(GOLD, " · частичный");
                        }
                        line.put(FAINT, &format!(" · {}", crate::cli::observation::stats(c)));
                    }
                }
            }
        };
        let job = |line: &mut Line| {
            if plan.queue.is_some() {
                self.queue_counts(line, graphs.len());
            } else {
                line.put(BOLD, &plan.workflow);
            }
        };
        let bar = |line: &mut Line| {
            if plan.queue.is_some() {
                self.queue_bar(line);
            } else {
                self.bar(line, &graphs[0].steps, false);
            }
        };
        let state = [(tone, status.as_str()), (BOLD, clock.as_str())];
        // Free slots matter only while the run can still issue work.
        let crew: &[(&str, &str)] = if self.s.closed() {
            &[]
        } else {
            &[(MUTED, "   Исполнители  "), (PLAIN, workers.as_str())]
        };

        if size == Size::Large {
            let mut rows = vec![String::new()];
            for y in 0..LOGO_ROWS {
                let mut line = c.line();
                line.spaces(2);
                logo(&mut line, y, self.motion());
                line.spaces(4);
                match y {
                    0 => line.sides(&state, title),
                    1 => line.sides(crew, place),
                    3 => job(&mut line),
                    4 => bar(&mut line),
                    _ => {}
                }
                rows.push(line.finish());
            }
            rows.push(String::new());
            return rows;
        }

        let mut first = c.line();
        first.spaces(2);
        first.sides(&state, |line| {
            title(line);
            line.spaces(4);
            if plan.queue.is_some() {
                place(line);
            } else {
                job(line);
            }
        });

        let mut rows = vec![first.finish()];
        if plan.queue.is_some() {
            let mut counts = c.line();
            counts.spaces(2);
            job(&mut counts);
            rows.push(counts.finish());
        } else if size == Size::Medium {
            let mut second = c.line();
            second.spaces(2);
            second.sides(crew, place);
            rows.push(second.finish());
        }

        let mut third = c.line();
        third.spaces(2);
        if plan.queue.is_some() {
            third.sides(crew, bar);
        } else {
            bar(&mut third);
        }
        rows.push(third.finish());

        if c.height >= 16 {
            rows.push(String::new());
        }
        rows
    }

    // One segment per step in graph order, so a glance shows where the run
    // stands and where it stopped. Long runs fall back to a continuous scale.
    pub(super) fn bar(&self, line: &mut Line, steps: &[String], compact: bool) {
        let counts = self.s.step_counts(steps);
        let total = counts.total;
        if total == 0 {
            line.put(MUTED, "Нет шагов");
            return;
        }
        let done = counts.ready();
        let count = if compact {
            format!("/{total}")
        } else {
            format!(" из {total} {}", steps_word(total))
        };
        let gap = if compact { 1 } else { 3 };
        let width = line
            .left
            .saturating_sub(done.to_string().width() + count.width() + gap)
            .min(44);

        let ink = |id: &str| match self.s.state.status(id) {
            None | Some(Status::Waiting) => FAINT,
            _ => state(self.s, id, self.live, 0).0,
        };
        if width >= 8 && total > 0 {
            let seg = (width + 1) / total;
            if seg >= 3 || compact && seg >= 2 {
                for (i, id) in steps.iter().enumerate() {
                    if i > 0 {
                        line.spaces(1);
                    }
                    let tone = ink(id);
                    if tone == ORANGE && self.live {
                        // A light spark runs through the segments in progress.
                        let at = self.tick / 2 % (seg + 3);
                        for x in 0..seg - 1 {
                            line.put(if x == at { "38;5;221" } else { ORANGE }, "━");
                        }
                    } else {
                        line.put(tone, &"━".repeat(seg - 1));
                    }
                }
            } else {
                let mut x = 0;
                while x < width {
                    let tone = ink(&steps[x * total / width]);
                    let start = x;
                    while x < width && ink(&steps[x * total / width]) == tone {
                        x += 1;
                    }
                    line.put(tone, &"━".repeat(x - start));
                }
            }
            line.spaces(gap);
        } else if width >= 8 {
            line.put(FAINT, &"━".repeat(width));
            line.spaces(gap);
        }
        line.put(BOLD, &done.to_string());
        line.put(MUTED, &count);
    }

    fn tabs(&self, ui: &Browser) -> Vec<String> {
        let c = self.canvas;
        let mut names = c.line();
        let mut under = c.line();
        names.spaces(2);
        under.spaces(2);

        let requests = self.status.counts.requests;
        let count = if requests > 0 {
            format!(" {requests}")
        } else {
            String::new()
        };
        let badge = |key| if key == b'?' { count.as_str() } else { "" };
        let width = |key, name: &str| 2 + name.width() + badge(key).width();

        // Keep the active tab visible even when the strip is wider than the terminal.
        let tabs = ui.tabs();
        let mut visible = tabs.as_slice();
        let mut used = 0;
        for &(key, name, current) in &tabs {
            used += width(key, name) + 4;
            if current {
                while used > names.left && !visible[0].2 {
                    used -= width(visible[0].0, visible[0].1) + 4;
                    visible = &visible[1..];
                }
                break;
            }
        }

        for &(key, name, current) in visible {
            let width = width(key, name);
            if names.left < width && !current {
                break;
            }
            let badge = badge(key);
            let key = if key == b'\r' { '↵' } else { char::from(key) }.to_string();
            names.put(if current { STRONG } else { FAINT }, &key);
            names.spaces(1);
            names.put(if current { BOLD } else { MUTED }, name);
            names.put(GOLD, badge);
            names.spaces(4);
            if current {
                under.put(ORANGE, &"━".repeat(width));
            } else {
                under.put(FAINT, &"─".repeat(width));
            }
            under.put(FAINT, "────");
        }
        under.put(FAINT, &"─".repeat(under.left));

        vec![names.finish(), under.finish(), String::new()]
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

const GAP: usize = 4;

struct Columns {
    rails: usize,
    name: usize,
    actor: usize,
    status: usize,
    time: usize,
}

impl Columns {
    // Columns follow their content, so each row reads as one short line.
    fn layout(frame: &Frame, graph: &Graph) -> Self {
        let s = frame.s;
        let width = frame.canvas.width;
        let mut name = 0;
        let mut actors = 0;
        for row in &graph.rows {
            let (depth, text) = short(s, &row.id, frame.heading);
            let mut used = 2 * depth + text.width();
            if s.plan.nodes[&row.id].check {
                used += 2;
            }
            if let Some(flow) = workflow(s, &row.id) {
                used += 2 + 5 + flow.width();
            }
            name = name.max(used);
            actors = actors.max(actor(s, &row.id, false).width());
        }

        let mut columns = Self {
            rails: graph.width.clamp(1, (width / 5).max(1)),
            name: name.clamp(18, 40),
            actor: actors.clamp(16, 28),
            status: 12,
            time: 7,
        };
        while columns.total() > width {
            if columns.actor > 12 {
                columns.actor -= 1;
            } else if columns.name > 12 {
                columns.name -= 1;
            } else if columns.time > 0 {
                columns.time = 0;
            } else if columns.status > 0 {
                columns.status = 0;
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
        4 + self.rails + 2 + self.name + gap(self.actor) + gap(self.status) + gap(self.time)
    }

    fn titles(&self, c: Canvas) -> String {
        let mut line = c.line();
        line.spaces(4 + self.rails + 2);
        line.column(self.name, FAINT, "ШАГ");
        if self.actor > 0 {
            line.spaces(GAP);
            line.column(self.actor, FAINT, "ИСПОЛНИТЕЛЬ");
        }
        if self.status > 0 {
            line.spaces(GAP);
            line.column(self.status, FAINT, "СОСТОЯНИЕ");
        }
        if self.time > 0 {
            line.spaces(GAP);
            line.right(FAINT, "ВРЕМЯ");
        }
        line.finish()
    }

    fn connector(&self, c: Canvas, text: &str) -> String {
        let mut line = c.line();
        line.spaces(4);
        line.column(self.rails, FAINT, text);
        line.finish()
    }

    fn node(&self, frame: &Frame, row: &Row, ui: &Browser) -> String {
        let s = frame.s;
        let id = row.id.as_str();
        let selected = id == ui.selected;
        let (tone, mark, status) = state(s, id, frame.live, frame.tick);
        let quiet = tone == MUTED;
        let busy = matches!(tone, ORANGE | GOLD | RED);

        let mut line = frame.canvas.line();
        line.spaces(2);
        line.put(STRONG, if selected { "›" } else { " " });
        line.spaces(1);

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

        let (depth, name) = short(s, id, frame.heading);
        let style = if selected {
            BOLD
        } else if quiet {
            MUTED
        } else {
            PLAIN
        };
        line.cell(self.name, |cell| {
            cell.spaces(2 * depth);
            if s.plan.is_call(id) {
                cell.put(
                    MUTED,
                    if ui.folded.contains(id) {
                        "▸ "
                    } else {
                        "▾ "
                    },
                );
            }
            cell.put(style, &name);
            if s.plan.nodes[id].check {
                cell.put(BLUE, " ◇");
            }
            if let Some(flow) = workflow(s, id) {
                cell.put(FAINT, "  ·  ");
                cell.put(MUTED, flow);
            }
        });

        if self.actor > 0 {
            let who = actor(s, id, false);
            let focus = busy || selected && !quiet;
            line.spaces(GAP);
            let working = (tone == ORANGE).then_some(frame.tick);
            line.cell(self.actor, |cell| who.put(cell, focus, working));
        }
        if self.status > 0 {
            line.spaces(GAP);
            line.column(self.status, tone, status);
        }
        if self.time > 0 {
            let clock = frame.time(id);
            let style = if tone == ORANGE {
                PLAIN
            } else if selected && !quiet {
                BOLD
            } else {
                MUTED
            };
            line.spaces(GAP);
            line.right(style, &clock);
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
        let heading = s.plan.queue.as_ref().map(|_| graph.id.as_str());
        let steps: Vec<_> = graph
            .steps
            .iter()
            .filter(|id| s.plan.nodes.contains_key(*id))
            .map(String::as_str)
            .collect();
        let names = steps
            .iter()
            .map(|id| label(s, id, heading).width())
            .max()
            .unwrap_or_default()
            .clamp(8, 32);
        let actors = steps
            .iter()
            .map(|id| actor(s, id, false).width())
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
                line.put(
                    MUTED,
                    &format!("…  ещё {}  ·  подробнее  ", steps.len() - 6),
                );
                line.put(PLAIN, &watch);
                lines.push(line.finish());
                break;
            }

            let (color, mark, _) = state(s, id, false, 0);
            let mut line = canvas.line();
            line.spaces(2);
            line.put(color, mark);
            line.spaces(2);
            line.column(names, PLAIN, &label(s, id, heading));
            line.spaces(GAP);
            line.cell(actors, |cell| actor(s, id, false).put(cell, false, None));
            line.spaces(GAP);
            line.put(MUTED, &step_time(durations.get(*id), false));
            lines.push(line.finish().trim_end().to_owned());
        }
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines
    }

    pub(super) fn focus(&mut self, s: &Session, status: &crate::app::view::Summary) {
        if let Some(graph) = self.graphs.get(self.task) {
            let contains = |id: &str| graph.rows.iter().any(|r| r.id == id);
            if self.follow || !contains(&self.selected) {
                let focus = super::frame::job(status, self.task)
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
                            .rev()
                            .find(|r| s.state.latest(&r.id).is_some())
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
        if matches!(self.page, Page::Question(None)) && s.answerable() {
            self.page = Page::Question(s.state.requests().keys().next().cloned());
        }

        let now = crate::app::now().map_err(crate::app::Error::Runtime)?;
        let time = s.observed_time(live, now);
        let status = s.summary(id, live, now);
        let heading = self
            .graphs
            .get(self.task)
            .filter(|_| self.revision.is_some() && matches!(self.page, Page::Graph | Page::Details))
            .map(|g| g.id.clone());
        let frame = Frame {
            s,
            canvas: c,
            live,
            tick,
            now,
            elapsed: elapsed(status.duration_ms.get().copied().unwrap_or_default()),
            writable: self.writable,
            status,
            durations: s.durations(time),
            heading: heading.as_deref(),
        };

        self.focus(s, &frame.status);

        let size = match (Size::of(c), &self.page) {
            (Size::Large, Page::Session(_)) => Size::Medium,
            (size, _) => size,
        };
        // Small screens keep the graph and drop the tabs: the page title and
        // the keys below still tell where the user is.
        let mut lines = frame.header(self.role, &self.graphs, size);
        if size != Size::Small {
            lines.extend(frame.tabs(self));
        }
        let footer = self.footer(&frame, c.height >= 16);

        if heading.is_some() {
            lines.push(frame.task_heading(&self.graphs[self.task], self.task));
        }
        let space = c.height.saturating_sub(lines.len() + footer.len());
        let mut body = if matches!(self.page, Page::Queue) {
            self.queue_lines(&frame, space)
        } else if matches!(self.page, Page::Graph) {
            self.graph_lines(&frame, space)
        } else if let Page::Session(view) = &mut self.page {
            view.render(&frame, space, id, open, &self.selected, &mut self.scroll)
        } else {
            let (title, note, rows) = self.page_rows(&frame, open);
            let count = space.saturating_sub(2);
            self.scroll = self.scroll.min(rows.len().saturating_sub(count));

            let mut head = c.line();
            head.spaces(2);
            let range = if rows.len() > count {
                format!(
                    "{}–{} из {}",
                    self.scroll + 1,
                    self.scroll + count,
                    rows.len()
                )
            } else {
                String::new()
            };
            let tone = if matches!(self.page, Page::Error(_)) {
                RED
            } else {
                BOLD
            };
            head.sides(&[(FAINT, &range)], |line| {
                line.put(tone, &title);
                if !note.is_empty() {
                    line.put(FAINT, "  ·  ");
                    line.put(MUTED, &note);
                }
            });

            let mut body = vec![head.finish(), String::new()];
            body.extend(rows.into_iter().skip(self.scroll).take(count));
            body
        };
        body.resize(space, String::new());
        lines.extend(body);
        lines.extend(footer);
        lines.truncate(c.height);
        Ok(lines)
    }

    fn graph_lines(&mut self, frame: &Frame, height: usize) -> Vec<String> {
        let c = frame.canvas;
        let graph = &self.graphs[self.task];
        let columns = Columns::layout(frame, graph);
        let panel = if height >= 16 {
            5
        } else if height >= 10 {
            3
        } else {
            0
        };

        let mut lines = Vec::new();
        if height >= 8 {
            lines.push(columns.titles(c));
        }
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
            line.spaces(4);
            line.put(MUTED, "В графе пока нет шагов");
            return vec![String::new(), line.finish()];
        };

        self.scroll = self
            .scroll
            .min(index)
            .max((index + 1).saturating_sub(count))
            .min(rows.len().saturating_sub(count));
        lines.extend(rows.into_iter().skip(self.scroll).take(count));
        // The selected step stays close to the graph on tall screens.
        let gap = (lines.len() + 2).min(height - panel);
        lines.resize(gap, String::new());

        if panel > 0 {
            let position = graph
                .rows
                .iter()
                .position(|r| r.id == self.selected)
                .unwrap();
            let mut rule = c.line();
            rule.spaces(2);
            if compact {
                rule.put(FAINT, &format!("{} / {}  ", position + 1, graph.rows.len()));
            }
            rule.put(FAINT, &"─".repeat(rule.left));
            lines.push(rule.finish());
            if panel == 5 {
                lines.push(String::new());
            }
            lines.extend(self.panel(frame, selected, panel == 5));
        }
        lines
    }

    // The selected step: what it is, who does it, why it waits and what
    // comes next. Full logs stay on the details page.
    fn panel(&self, frame: &Frame, row: &Row, full: bool) -> Vec<String> {
        let s = frame.s;
        let c = frame.canvas;
        let id = row.id.as_str();
        let step = &s.plan.nodes[id];
        let def = &s.plan.definitions[&step.uses];
        let (tone, mark, status) = state(s, id, frame.live, frame.tick);
        let group = s.plan.is_call(id);

        let mut title = c.line();
        title.spaces(2);
        let state = format!("{mark} {status}");
        let clock = frame.time(id);
        let mut right = vec![(tone, state.as_str())];
        if !group && clock != "—" {
            right.extend([(FAINT, "   "), (PLAIN, clock.as_str())]);
        }
        title.sides(&right, |line| {
            line.put(BOLD, &label(s, id, frame.heading));
            if let Some(flow) = workflow(s, id) {
                line.put(FAINT, "  ·  ");
                line.put(MUTED, flow);
            }
            if step.check {
                line.put(BLUE, "   ◇ проверка");
            }
        });

        let mut note = c.line();
        note.spaces(2);
        if let Some(q) = s
            .state
            .requests()
            .values()
            .find(|q| q.node_id == id && s.answerable())
        {
            note.put(GOLD, &format!("?  {}", q.message));
        } else if let Some(wait) = frame.status.waits.get(id).and_then(|w| w.first()) {
            note.put(MUTED, &frame.wait_text(wait));
        } else if let Some(reason) = reason(s, id) {
            note.put(tone, reason);
        } else {
            // The executor's last word follows what the step is for. Only an
            // issued attempt can have one.
            // Git reports service details that stay on the details page.
            let local = matches!(def.operation, Operation::Local);
            let message = (s.state.latest(id).is_some() && !local)
                .then(|| s.inspect_at(id, frame.run(), frame.live, frame.now).ok())
                .flatten()
                .and_then(|data| data.nodes[id].message.clone());
            match (def.description.as_deref(), message.as_deref()) {
                (Some(text), Some(message)) => {
                    note.put(PLAIN, text);
                    note.put(FAINT, "   →   ");
                    note.put(MUTED, message);
                }
                (Some(text), None) | (None, Some(text)) => note.put(PLAIN, text),
                (None, None) => note.put(MUTED, &step.uses),
            }
        }

        let mut links = c.line();
        links.spaces(2);
        let names = |ids: &[String]| {
            ids.iter()
                .map(|id| label(s, id, frame.heading))
                .collect::<Vec<_>>()
                .join(", ")
        };
        if group {
            let inner = s
                .plan
                .nodes
                .values()
                .filter(|n| n.parent.as_deref() == Some(id))
                .count();
            links.put(MUTED, "Шагов внутри  ");
            links.put(PLAIN, &inner.to_string());
            links.put(FAINT, "   ·   ");
            links.put(MUTED, crate::cli::keys::GROUP.0);
            links.spaces(1);
            links.put(
                MUTED,
                if self.folded.contains(id) {
                    "раскрыть"
                } else {
                    "свернуть"
                },
            );
        } else {
            let who = actor(s, id, true);
            links.put(MUTED, "Исполнитель  ");
            who.put(&mut links, true, (tone == ORANGE).then_some(frame.tick));
        }
        if !row.incoming.is_empty() {
            links.put(MUTED, "      После  ");
            links.put(PLAIN, &names(&row.incoming));
        }
        if !row.outgoing.is_empty() {
            links.put(MUTED, "      Далее  ");
            links.put(PLAIN, &names(&row.outgoing));
        }

        if full {
            vec![title.finish(), note.finish(), links.finish()]
        } else {
            vec![title.finish(), note.finish()]
        }
    }

    fn notice(&self, frame: &Frame) -> Option<(&'static str, String)> {
        let s = frame.s;
        if self.role != ScreenMode::Watch && !s.state.begun() {
            return Some((GOLD, "Программы могут изменять файлы проекта".into()));
        }
        if let Some(message) = &self.message {
            let text = match message {
                super::Message::Answer(request) => crate::cli::answer(
                    request,
                    frame.run(),
                    s.answer_result(frame.live, request),
                    true,
                ),
                super::Message::Info(text) => text.clone(),
            };
            return Some((GOLD, text));
        }
        if frame.status.progress.request_id.is_some() && !matches!(self.page, Page::Question(_)) {
            return Some((GOLD, "Нужен ответ  ·  нажмите ?".into()));
        }
        if !frame.writable {
            return Some((MUTED, "Только чтение вне каталога проекта".into()));
        }
        if !frame.live
            && frame
                .status
                .progress
                .node_id
                .as_ref()
                .is_some_and(|id| s.state.verifying(id))
            && let Some(args) = &frame.status.advice.next_step
        {
            return Some((GOLD, format!("После сверки → ap {}", args.join(" "))));
        }
        if frame.kind() == Kind::Paused {
            let text = if frame.live {
                "Пауза  ·  p продолжить"
            } else {
                "Исполнитель отключён  ·  ap resume"
            };
            return Some((GOLD, text.into()));
        }
        if !frame.live && frame.queued() {
            return Some((GOLD, "В очереди  ·  ap run для запуска".into()));
        }
        None
    }

    fn footer(&self, frame: &Frame, gap: bool) -> Vec<String> {
        let c = frame.canvas;
        let s = frame.s;
        let mut line = c.line();
        line.spaces(2);
        let mut lines = Vec::new();

        use crate::cli::keys::*;
        if let Some(prompt) = &self.prompt {
            let keys = [
                (BOLD, SUBMIT.0),
                (MUTED, " отправить   "),
                (BOLD, BACK.0),
                (MUTED, " отмена"),
            ];
            line.sides(&keys, |line| {
                line.put(
                    STRONG,
                    if matches!(prompt, Prompt::Text(_)) {
                        "Ответ  "
                    } else {
                        ": "
                    },
                );
                let text = String::from_utf8_lossy(&self.line);
                let mut tail = text.as_ref();
                while tail.width() + 2 > line.left && !tail.is_empty() {
                    tail = &tail[tail.chars().next().unwrap().len_utf8()..];
                }
                line.put(PLAIN, tail);
                line.put(ORANGE, "▏");
            });
        } else {
            let mut keys = match &self.page {
                Page::Queue if self.graphs.is_empty() => Vec::new(),
                Page::Queue => vec![SELECT.hint(), OPEN.hint()],
                Page::Plan { expanded } => vec![
                    if *expanded {
                        (PLAN_DETAILS.0, "Кратко")
                    } else {
                        PLAN_DETAILS.hint()
                    },
                    (SELECT.0, "Прокрутка"),
                    BACK.hint(),
                ],
                Page::Graph => {
                    let group = !self.selected.is_empty() && s.plan.is_call(&self.selected);
                    let mut keys = vec![
                        SELECT.hint(),
                        if group { GROUP.hint() } else { SESSION.hint() },
                        DETAILS.hint(),
                    ];
                    if frame.writable && !group {
                        if s.state
                            .requests()
                            .values()
                            .any(|q| q.node_id == self.selected)
                        {
                            keys.insert(0, (RETRY.0, "К вопросу"));
                        } else if s.state.retryable(&s.plan, &self.selected).is_ok() {
                            keys.insert(0, RETRY.hint());
                        }
                    }
                    if s.plan.queue.is_some() {
                        keys.push((BACK.0, "Очередь"));
                    }
                    keys
                }
                Page::Session(_) if s.state.latest(&self.selected).is_none() => {
                    vec![(BACK.0, GRAPH.1), (SELECT.0, "Прокрутка"), DETAILS.hint()]
                }
                Page::Session(view) => {
                    let mut keys = Vec::new();
                    if let Some(expanded) = view.tools_expanded() {
                        keys.push(if expanded {
                            (TOOLS.0, "Свернуть")
                        } else {
                            TOOLS.hint()
                        });
                    }
                    keys.extend([
                        PREVIOUS.hint(),
                        FOLLOW.hint(),
                        (SELECT.0, "Прокрутка"),
                        (BACK.0, GRAPH.1),
                        DETAILS.hint(),
                    ]);
                    keys
                }
                Page::Question(Some(key)) => {
                    let mut keys = match s.show(key) {
                        Some(_) if !frame.writable => Vec::new(),
                        Some(q)
                            if matches!(
                                q.request.kind,
                                crate::app::RequestKind::Approval { .. }
                            ) =>
                        {
                            vec![APPROVE.hint(), REJECT.hint()]
                        }
                        Some(_) => vec![REPLY.hint()],
                        None => Vec::new(),
                    };
                    keys.extend([QUESTION.hint(), GRAPH.hint()]);
                    keys
                }
                _ => vec![(SELECT.0, "Прокрутка"), BACK.hint()],
            };
            keys.push(TABS.hint());
            if frame.writable && frame.live && s.answerable() {
                keys.push(if s.state.paused() {
                    (PAUSE.0, "Продолжить")
                } else {
                    PAUSE.hint()
                });
            }
            keys.push(HELP.hint());
            if frame.writable {
                keys.push(COMMAND.hint());
            }
            if self.role != ScreenMode::Watch {
                keys.push(STOP.hint());
            }

            let (leave, quit) = if self.role != ScreenMode::Watch {
                DETACH.hint()
            } else {
                CLOSE.hint()
            };
            let mut notice = self.notice(frame);
            if let Some((tone, text)) = &notice
                && (text.contains('\n')
                    || text.width() + 4 > line.left
                    || gap && text.width() > line.left / 2)
            {
                lines = pages::paint(&[Item::Text(tone, text.clone())], c);
                if !gap {
                    return lines;
                }
                notice = None;
            }

            let reserve = notice.as_ref().map_or(0, |(_, text)| text.width() + 4);
            let mut room = line.left.saturating_sub(reserve + quit.width() + 2);
            let notice = notice.unwrap_or((PLAIN, String::new()));
            line.sides(&[(notice.0, &notice.1)], |line| {
                for (key, text) in keys {
                    let width = key.width() + text.width() + 4;
                    if width > room {
                        continue;
                    }
                    room -= width;
                    line.put(BOLD, key);
                    line.put(MUTED, &format!(" {text}"));
                    line.spaces(3);
                }
                line.put(BOLD, leave);
                line.put(MUTED, &format!(" {quit}"));
            });
        }

        if matches!(self.prompt, Some(Prompt::Command(_)))
            && s.state.begun()
            && s.plan.queue.is_some()
            && String::from_utf8_lossy(&self.line)
                .split_whitespace()
                .next()
                == Some("add")
        {
            let mut warning = c.line();
            warning.put(GOLD, "  :add может сразу выдать работу без run");
            lines.push(warning.finish());
        } else if gap && lines.is_empty() {
            lines.push(String::new());
        }
        lines.push(line.finish());
        lines
    }

    fn page_rows(&self, frame: &Frame, open: Open) -> (String, String, Vec<String>) {
        let s = frame.s;
        let node = &self.selected;
        let (title, note, items) = match &self.page {
            Page::Queue | Page::Graph | Page::Session(_) => unreachable!(),
            Page::Overview => ("Сводка".into(), String::new(), pages::overview(frame)),
            Page::Retry(p) => (
                "Повтор агента".into(),
                "Enter  подтвердить    Esc  отмена".into(),
                crate::cli::observation::proposal(p, frame.status.run_id.as_deref().unwrap())
                    .lines()
                    .map(|line| Item::Text(PLAIN, line.to_owned()))
                    .collect(),
            ),
            Page::Preview(text, ..) => (
                "Предпросмотр".into(),
                format!(
                    "{}  подтвердить    {}  отмена",
                    crate::cli::keys::CONFIRM.0,
                    crate::cli::keys::BACK.0
                ),
                text.lines()
                    .map(|line| Item::Text(PLAIN, line.to_owned()))
                    .collect(),
            ),
            Page::Error(e) => (
                "Ошибка".into(),
                String::new(),
                vec![
                    Item::Text(PLAIN, e.clone()),
                    Item::Gap,
                    Item::Text(MUTED, format!("{}  назад", crate::cli::keys::BACK.0)),
                ],
            ),
            Page::Plan { expanded } => {
                let layout = self.plan.get_or_init(|| super::plan::Layout::new(s));
                return super::plan::page(frame, layout, &self.graphs, node, *expanded);
            }
            Page::Details => (
                label(s, node, frame.heading),
                String::new(),
                pages::details(frame, node, open).unwrap_or_else(|e| vec![Item::Text(RED, e)]),
            ),
            Page::Help => (
                "Клавиши".into(),
                String::new(),
                pages::help(
                    self.role != ScreenMode::Watch,
                    s.plan.queue.is_some(),
                    frame.writable,
                ),
            ),
            Page::Question(Some(key)) => pages::question(frame, key),
            Page::Question(None) => (
                "Вопросы".into(),
                String::new(),
                vec![Item::Text(MUTED, "Нет открытых запросов".into())],
            ),
        };
        (title, note, pages::paint(&items, frame.canvas))
    }
}
