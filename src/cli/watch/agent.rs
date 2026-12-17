use super::frame::{Frame, reason, state};
use super::marks::mark;
use super::pages::{Item, paint};
use super::paint::*;
use super::{Browser, Page, ReadAgent, Transcript};
use crate::app::{Activity, Status};

impl Browser {
    pub(super) fn agent_lines(
        &mut self,
        frame: &Frame,
        height: usize,
        run: &str,
        read: ReadAgent,
    ) -> Vec<String> {
        let Page::Agent(view) = &mut self.page else {
            unreachable!()
        };
        let s = frame.s;
        let node = &self.selected;
        let Some(attempt) = s.agent_attempt(node) else {
            return vec!["  Сессия недоступна".into()];
        };

        let c = frame.canvas;
        let (tone, icon, status) = state(s, node, frame.live, frame.tick);
        let running = frame.live
            && matches!(
                s.state.nodes.get(node),
                Some(Status::Running { attempt_id }) if attempt_id == attempt.id
            );
        let executor = attempt.executor;
        let id = attempt.id;
        let mut head = c.line();
        head.spaces(2);
        head.sides(
            &[
                (tone, &format!("{icon} {status}")),
                (PLAIN, &format!("   {}", frame.time(node))),
            ],
            |line| {
                if let Some(mark) = mark(executor) {
                    mark.put(line, running.then_some(frame.tick), false);
                }
                line.put(BOLD, executor);
                line.put(FAINT, "  /  ");
                line.put(BOLD, node);
            },
        );

        if view.attempt != id {
            *view = Transcript {
                attempt: id.into(),
                ..Default::default()
            };
        }
        if view.width != c.width {
            view.width = c.width;
            view.bytes = None;
        }

        match read(run, attempt, view.bytes) {
            Ok(Some(output)) => {
                view.bytes = Some(output.bytes);
                if !output.truncated || output.session.is_some() {
                    view.session = output.session;
                }
                view.rows = activity(c, executor, output.truncated, output.entries);
            }
            Ok(None) => {}
            Err(error) => {
                view.bytes = None;
                view.rows = paint(&[Item::Text(RED, error)], c);
            }
        }

        let note = if let Some(text) = reason(s, node) {
            paint(&[Item::Text(tone, text.into())], c)
        } else if view.rows.is_empty() {
            let text = if running {
                "Ждём первых сообщений агента…"
            } else {
                "Нет сообщений агента"
            };
            paint(&[Item::Text(MUTED, text.into())], c)
        } else {
            Vec::new()
        };

        let total = view.rows.len() + note.len();
        let count = height.saturating_sub(3);
        let end = total.saturating_sub(count);
        self.scroll = if view.scrolled {
            self.scroll.min(end)
        } else {
            end
        };
        view.scrolled = self.scroll < end;

        let mut info = c.line();
        info.spaces(2);
        let position = if !view.scrolled {
            "Только просмотр".into()
        } else {
            format!("{}–{} из {}", self.scroll + 1, self.scroll + count, total)
        };
        info.sides(&[(FAINT, "  "), (FAINT, &position)], |line| {
            line.put(MUTED, &format!("Попытка  {id}"));
            if let Some(session) = &view.session {
                line.put(FAINT, "   ·   ");
                line.put(MUTED, session);
            }
        });

        let mut lines = vec![head.finish(), info.finish(), String::new()];
        lines.extend(
            view.rows
                .iter()
                .chain(&note)
                .skip(self.scroll)
                .take(count)
                .cloned(),
        );
        lines
    }
}

fn activity(c: Canvas, executor: &str, truncated: bool, entries: Vec<Activity>) -> Vec<String> {
    let mut items = Vec::new();
    if truncated {
        items.push(Item::Text(FAINT, "… показан конец журнала".into()));
    }
    for entry in entries {
        items.push(match entry {
            Activity::Message(text) => Item::Field(executor.into(), PLAIN, text),
            Activity::Tool { name, target } => Item::Field(name, BLUE, target),
            Activity::Result { success, output } => {
                let (label, color) = if success { ("✓", MUTED) } else { ("×", RED) };
                let text = output.trim_end();
                let start = text
                    .rmatch_indices('\n')
                    .nth(4)
                    .map_or(0, |(i, _)| i + 1)
                    .max(text.ceil_char_boundary(text.len().saturating_sub(1024)));
                let preview = if start > 0 {
                    format!("… {}", &text[start..])
                } else {
                    text.into()
                };
                Item::Field(label.into(), color, preview)
            }
        });
    }

    paint(&items, c)
}
