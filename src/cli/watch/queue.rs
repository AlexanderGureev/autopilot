use serde_json::Value;
use unicode_width::UnicodeWidthStr;

use super::Browser;
use super::frame::*;
use super::graph::Graph;
use super::marks::SLOT;
use super::paint::*;
use crate::app::Status;

impl Frame<'_> {
    pub(super) fn queue_counts(&self, line: &mut Line, total: usize) {
        line.put(BOLD, &format!("Очередь · {total} {}", jobs_word(total)));

        for (kind, tone, name) in [
            ("completed", GREEN, "готово"),
            ("running", ORANGE, "в работе"),
            ("needsAttention", GOLD, "требуют внимания"),
            ("failed", RED, "с ошибкой"),
            ("paused", GOLD, "на паузе"),
            ("cancelled", MUTED, "отменено"),
            ("waiting", MUTED, "ждут"),
        ] {
            let count = (0..total)
                .filter(|&i| self.job(i)["progress"]["kind"] == kind)
                .count();

            if count > 0
                || self.canvas.width >= 60 && matches!(kind, "completed" | "running" | "waiting")
            {
                let name = match (kind, count) {
                    ("waiting", 1) => "ждёт",
                    ("needsAttention", 1) => "требует внимания",
                    _ => name,
                };
                let item = format!("{count} {name}");
                let gap = if self.canvas.width < 76 { 2 } else { 4 };
                if line.left < item.width() + gap {
                    continue;
                }

                line.spaces(gap);
                line.put(if count > 0 { tone } else { MUTED }, &item);
            }
        }
    }

    pub(super) fn queue_bar(&self, line: &mut Line, graphs: &[Graph]) {
        let steps = graphs.iter().flat_map(|g| &g.steps);
        let total = steps.clone().count();
        let done = steps.filter(|id| self.done(id)).count();
        let count = format!("{done} из {total} {}", steps_word(total));
        let width = line.left.saturating_sub(count.width() + 3).min(44);

        if total > 0 && width >= 8 {
            let filled = width * done / total;
            line.put(GREEN, &"━".repeat(filled));
            line.put(FAINT, &"─".repeat(width - filled));
            line.spaces(3);
        }

        line.put(BOLD, &count);
    }

    pub(super) fn task_heading(&self, graph: &Graph, index: usize) -> String {
        let mut line = self.canvas.line();
        line.spaces(2);
        let workflow = self.job(index)["workflow"].as_str().unwrap();
        let meter = if line.left >= 58 { 20 } else { 7 }.min(line.left / 3);

        line.cell(line.left.saturating_sub(meter + 2), |cell| {
            cell.put(BLUE, &graph.id);
            cell.spaces(2);
            cell.put(BOLD, &graph.title);
            if workflow != graph.title {
                cell.put(FAINT, "  ·  ");
                cell.put(MUTED, workflow);
            }
            cell.spaces(2);
        });
        line.spaces(2);
        self.bar(&mut line, &graph.steps, true);

        line.finish()
    }

    fn task_status(&self, job: &Value) -> (&'static str, String) {
        let p = &job["progress"];
        let kind = p["kind"].as_str().unwrap();
        let (tone, mark, name) = progress(kind);

        if let Some(request) = p["requestId"].as_str() {
            let message = self
                .s
                .state
                .requests()
                .get(request)
                .and_then(|q| q.message.lines().next())
                .unwrap_or(request);

            return (GOLD, format!("? Нужен ответ · {message}"));
        }
        if kind == "waiting" {
            let reason = p["reason"].as_str().unwrap_or_default();
            let text = self.wait_text(reason);
            return (tone, format!("○ {text}"));
        }

        let mut text = format!("{mark} {name}");
        if let Some(reason) = p["reason"].as_str() {
            text.push_str(&format!(" · {reason}"));
        }
        (tone, text)
    }

    pub(super) fn wait_text(&self, reason: &str) -> String {
        let plan = &self.s.plan;
        if let Some(node) = reason.strip_prefix("dependency ") {
            let task = plan.job(node);
            if plan
                .queue
                .as_ref()
                .and_then(|q| q.chains.get(task))
                .is_some_and(|chain| chain.deliver == node)
            {
                return format!("Ждёт доставки {task}");
            }
            return format!("Ждёт {node}");
        }
        if let Some(resource) = reason.strip_prefix("resource ") {
            return format!("Ждёт ресурс {resource}");
        }
        match reason {
            "run" => "В очереди",
            "maxParallel" => "Ждёт свободного исполнителя",
            "scheduler" => "Ожидает",
            "resume" => "Ждёт продолжения",
            other => other,
        }
        .into()
    }

    fn active<'a>(&self, graph: &'a Graph) -> Vec<&'a str> {
        graph
            .steps
            .iter()
            .filter(|id| matches!(self.s.state.status(id), Some(Status::Running { .. })))
            .map(String::as_str)
            .collect()
    }

    fn current(&self, line: &mut Line, graph: &Graph, job: &Value) {
        if job["progress"]["kind"] != "running" {
            let (tone, text) = self.task_status(job);
            line.put(tone, &text);
            return;
        }

        let active = self.active(graph);
        for (i, &id) in active.iter().enumerate() {
            let name = label(self.s, id, Some(&graph.id));
            let who = actor(self.s, id, false);
            let icon = who.mark.filter(|_| line.left > name.width() + 4);
            let width = name.width() + if icon.is_some() { SLOT } else { 0 };
            let more = active.len() - i;

            if i > 0 && line.left < 3 + width + usize::from(more > 1) * 4 {
                line.put(MUTED, &format!("  +{more}"));
                break;
            }
            if i > 0 {
                line.put(MUTED, " + ");
            }
            let reserve = if more > 1 { 4 } else { 0 };
            line.cell(width.min(line.left.saturating_sub(reserve)), |cell| {
                if let Some(icon) = icon {
                    icon.put(cell, Some(self.tick), false);
                }
                cell.put(ORANGE, &name);
            });
        }
    }

    fn task_panel(&self, graph: &Graph, index: usize, height: usize) -> Vec<String> {
        let job = self.job(index);
        let mut lines = vec![self.task_heading(graph, index)];
        let mut context = self.canvas.line();
        context.spaces(2);

        for (key, name) in [
            ("inputs", "Входы"),
            ("dependencies", "После"),
            ("group", "Аудит"),
        ] {
            let text = match &job[key] {
                Value::String(s) => s.clone(),
                Value::Array(ids) if !ids.is_empty() => ids
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", "),
                _ => continue,
            };
            context.put(MUTED, &format!("{name}  "));
            context.put(PLAIN, &text);
            context.spaces(4);
        }
        if context.left + 2 < self.canvas.width {
            lines.push(context.finish());
        }

        if job["progress"]["kind"] != "running" {
            let (tone, text) = self.task_status(job);
            let mut status = self.canvas.line();
            status.spaces(2);
            status.put(tone, &text);
            lines.push(status.finish());
        }

        let active = self.active(graph);
        let mut following = Vec::new();
        for (i, &id) in active.iter().enumerate() {
            let mut line = self.canvas.line();
            line.spaces(2);
            if lines.len() + 1 == height && i + 1 < active.len() {
                line.put(
                    MUTED,
                    &format!("Ещё {} · Enter откроет граф", active.len() - i),
                );
                lines.push(line.finish());
                break;
            }

            let who = actor(self.s, id, false);
            let (tone, mark, text) = state(self.s, id, self.live, self.tick);
            let status = if line.left < 52 {
                format!("  {mark} {}", self.time(id))
            } else {
                format!("  {mark} {text}   {}", self.time(id))
            };
            line.sides(&[(tone, &status)], |left| {
                left.cell((left.left / 2).min(22), |cell| {
                    who.put(cell, true, Some(self.tick))
                });
                left.spaces(2);
                left.put(PLAIN, &label(self.s, id, Some(&graph.id)));
            });
            lines.push(line.finish());

            if let Some(row) = graph.rows.iter().find(|r| r.id == id) {
                for next in &row.outgoing {
                    if !following.contains(next) {
                        following.push(next.clone());
                    }
                }
            }
        }

        if !following.is_empty() {
            let mut line = self.canvas.line();
            line.spaces(2);
            line.put(MUTED, "Далее  ");
            let names = following
                .iter()
                .map(|id| label(self.s, id, Some(&graph.id)))
                .collect::<Vec<_>>();
            line.put(PLAIN, &names.join(", "));
            lines.push(line.finish());
        }

        lines.truncate(height);
        lines
    }
}

impl Browser {
    pub(super) fn queue_lines(&mut self, frame: &Frame, height: usize) -> Vec<String> {
        let c = frame.canvas;
        let Some(selected) = self.graphs.get(self.task) else {
            let mut empty = c.line();
            if frame.s.closed() {
                empty.put(MUTED, "  Очередь закрыта");
            } else {
                empty.put(MUTED, "  Очередь пуста  ·  :add ID добавит задачу");
            }
            return vec![empty.finish()];
        };

        let mut lines = Vec::new();
        let id_width = self
            .graphs
            .iter()
            .map(|g| g.id.width())
            .max()
            .unwrap()
            .max(2)
            + 2;
        let available = c.width.saturating_sub(4 + id_width);
        // Save space for the current steps first. Narrow terminals keep
        // the numeric progress and show the workflow in the selected panel.
        let workflow = if available >= 86 {
            (0..self.graphs.len())
                .map(|i| frame.job(i)["workflow"].as_str().unwrap().width())
                .max()
                .unwrap()
                .clamp(8, (available - 78).min(24))
                + 2
        } else {
            0
        };
        let meter = match available {
            0..=27 => 0,
            28..=75 => 7,
            _ => 21,
        };
        let name = ((available - meter - workflow) * 3 / 7).min(36);

        if height >= 5 {
            let mut head = c.line();
            head.spaces(4);
            head.column(id_width, FAINT, "ID");
            head.column(name, FAINT, "ЗАДАЧА");
            head.column(workflow, FAINT, "WORKFLOW");
            head.column(meter, FAINT, "ШАГИ");
            head.put(
                FAINT,
                if head.left < 17 {
                    "СЕЙЧАС"
                } else {
                    "СЕЙЧАС / ОЖИДАНИЕ"
                },
            );
            lines.push(head.finish());
        }

        let panel = if height >= 10 { 6 } else { 0 };
        let room = height.saturating_sub(lines.len() + panel);
        let spaced = room >= self.graphs.len() * 2;
        let count = if spaced { self.graphs.len() } else { room };
        self.queue_scroll = self
            .queue_scroll
            .min(self.task)
            .max((self.task + 1).saturating_sub(count))
            .min(self.graphs.len().saturating_sub(count));

        for (i, graph) in self
            .graphs
            .iter()
            .enumerate()
            .skip(self.queue_scroll)
            .take(count)
        {
            let selected = i == self.task;
            let job = frame.job(i);
            let quiet = job["progress"]["kind"] == "completed";
            let mut line = c.line();
            line.put(STRONG, if selected { "  › " } else { "    " });
            line.column(id_width, if selected { BLUE } else { MUTED }, &graph.id);
            let style = if selected {
                BOLD
            } else if quiet {
                MUTED
            } else {
                PLAIN
            };
            line.cell(name.saturating_sub(1), |cell| {
                cell.put(style, &graph.title);
                if let Some(input) = frame
                    .s
                    .plan
                    .queue
                    .as_ref()
                    .and_then(|q| q.jobs.iter().find(|j| j.job_id == graph.id))
                    .and_then(|j| {
                        j.inputs.iter().find_map(|k| {
                            frame
                                .s
                                .plan
                                .inputs
                                .get(&format!("{}/{k}", j.job_id))?
                                .as_str()
                        })
                    })
                    .and_then(|s| s.lines().next())
                    && cell.left > 4
                {
                    cell.put(FAINT, " · ");
                    cell.put(MUTED, input);
                }
            });
            line.spaces(1);

            if workflow > 0 {
                line.column(workflow - 2, MUTED, job["workflow"].as_str().unwrap());
                line.spaces(2);
            }
            if meter > 0 {
                line.cell(meter - 2, |cell| frame.bar(cell, &graph.steps, true));
                line.spaces(2);
            }

            frame.current(&mut line, graph, job);
            lines.push(line.finish());
            if spaced {
                lines.push(String::new());
            }
        }

        if panel > 0 {
            let mut rule = c.line();
            rule.spaces(2);
            if self.graphs.len() > count {
                rule.put(
                    MUTED,
                    &format!("{} / {}  ", self.task + 1, self.graphs.len()),
                );
            }
            rule.put(FAINT, &"─".repeat(rule.left));
            lines.push(rule.finish());
            lines.extend(frame.task_panel(selected, self.task, panel - 1));
        }

        lines
    }
}
