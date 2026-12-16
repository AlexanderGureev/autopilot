use std::io::{self, IsTerminal, Read, Write};
use std::time::Duration;

use clap::Parser;
use rustix::termios::{self, OptionalActions, SpecialCodeIndex, Termios};
use serde_json::{Value, json};
use signal_hook::{consts::signal::*, iterator::Signals};

use super::{Args, Command, Control, Decision, Failure, render, summary};
use crate::app::{Names, Session};

fn io_error(e: impl std::fmt::Display) -> Failure {
    Failure::execution("watch", e.to_string())
}

pub(crate) fn watch(
    id: &str,
    s: &mut Session,
    machine: bool,
    since: Option<usize>,
    mut refresh: impl FnMut(&mut Session) -> Result<bool, Failure>,
    mut apply: impl FnMut(Command, usize) -> Result<Value, Failure>,
) -> Result<(), Failure> {
    if machine || !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        let mut cursor = since;
        loop {
            let live = refresh(s)?;
            if cursor.is_none_or(|n| n < s.history.len()) {
                let data = s.summary(id, live, crate::app::now()?);
                let line = if machine {
                    json!({"version":1,"command":"watch","runId":id,"data":data}).to_string()
                } else {
                    summary(&data)
                };
                if let Err(e) = writeln!(io::stdout(), "{line}") {
                    return if e.kind() == io::ErrorKind::BrokenPipe {
                        Ok(())
                    } else {
                        Err(io_error(e))
                    };
                }
                cursor = Some(s.history.len());
            }

            if !live || s.closed() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    let mut signals = Signals::new([SIGINT, SIGTERM, SIGHUP]).map_err(io_error)?;
    let terminal = Terminal::open().map_err(io_error)?;
    let mut ui = Browser::default();
    let mut last = String::new();
    let mut input = io::stdin().lock();

    while signals.pending().next().is_none() {
        let live = refresh(s)?;
        let frame = ui.draw(s, id, live)?;
        if frame != last {
            write!(io::stdout(), "\x1b[H\x1b[2J{frame}").map_err(io_error)?;
            io::stdout().flush().map_err(io_error)?;
            last = frame;
        }

        let mut keys = [0; 512];
        let n = input.read(&mut keys).map_err(io_error)?;
        for &key in &keys[..n] {
            if !ui.key(key, s, id, &mut apply) {
                return Ok(());
            }
        }
    }
    drop(terminal);
    Ok(())
}

struct Terminal(Termios);

impl Terminal {
    fn open() -> io::Result<Self> {
        let saved = termios::tcgetattr(io::stdin())?;
        let mut mode = saved.clone();
        mode.make_raw();
        mode.special_codes[SpecialCodeIndex::VMIN] = 0;
        mode.special_codes[SpecialCodeIndex::VTIME] = 2;
        termios::tcsetattr(io::stdin(), OptionalActions::Now, &mode)?;

        let terminal = Self(saved);
        write!(io::stdout(), "\x1b[?1049h\x1b[?25l")?;
        Ok(terminal)
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if let Err(e) = termios::tcsetattr(io::stdin(), OptionalActions::Now, &self.0) {
            eprintln!("watch: {e}");
        }
        if let Err(e) =
            write!(io::stdout(), "\x1b[?25h\x1b[?1049l").and_then(|_| io::stdout().flush())
        {
            eprintln!("watch: {e}");
        }
    }
}

#[derive(Default)]
enum Page {
    #[default]
    Graph,
    Overview,
    Plan,
    Details,
    Question(String),
    Error(String),
}

enum Prompt {
    Command(usize),
    Text(String),
}

#[derive(Default)]
struct Browser {
    page: Page,
    selected: String,
    expanded: Names,
    scroll: usize,
    prompt: Option<Prompt>,
    line: Vec<u8>,
    message: String,
}

fn safe(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
        .collect()
}

fn lines(text: &str, width: usize) -> Vec<String> {
    let mut rows = Vec::new();
    for line in safe(text).split('\n') {
        let chars: Vec<_> = line.chars().collect();
        rows.extend(chars.chunks(width).map(|s| s.iter().collect::<String>()));
        if chars.is_empty() {
            rows.push(String::new());
        }
    }
    rows
}

fn details(view: &Value, node: &str) -> String {
    let info = &view["nodes"][node];
    let mut lines = vec![
        format!(
            "{}  {}  {}",
            node, info["operation"], info["state"]["status"]
        ),
        format!("Ожидание {}  запрос {}", info["waits"], info["requestId"]),
    ];
    if let Some(reason) = info["state"]["reason"].as_str() {
        lines.push(reason.into());
    }
    let review = &info["review"];
    if let Some(author) = review["author"].as_str() {
        lines.push(format!(
            "Автор {author}  осталось доработок {} из {}",
            review["remaining"], review["maxRepairs"]
        ));
        lines.push(format!(
            "{}  ждём {}",
            if review["current"] == true {
                "Сдача"
            } else {
                "Прошлая сдача"
            },
            review["pending"]
        ));
        for (id, check) in review["verdicts"].as_object().unwrap() {
            lines.push(format!(
                "  {id}  {} v{}  accepted={}",
                check["output"], check["version"], check["accepted"]
            ));
        }
    }
    lines.push(format!("План  {}  {}", info["executor"], info["planned"]));
    lines.push(format!("Последняя попытка  {}", info["lastAttempt"]));
    lines.push(format!("Состояние  {}", info["state"]));
    if let Some(message) = info["message"].as_str() {
        lines.push(message.into());
    }
    lines.join("\n")
}

impl Browser {
    fn visible<'a>(&self, s: &'a Session) -> Vec<&'a String> {
        let mut visit: Vec<_> = match &s.plan.queue {
            Some(q) => q
                .jobs
                .iter()
                .map(|job| &job.job_id)
                .chain(q.audits.keys())
                .collect(),
            None => s
                .plan
                .nodes
                .iter()
                .filter_map(|(id, n)| n.parent.is_none().then_some(id))
                .collect(),
        };
        visit.reverse();
        let mut nodes = Vec::new();
        while let Some(id) = visit.pop() {
            nodes.push(id);
            if self.expanded.contains(id) {
                visit.extend(s.plan.nodes.iter().rev().filter_map(|(child, step)| {
                    let parent = step
                        .parent
                        .as_deref()
                        .or_else(|| s.plan.queue.as_ref().map(|_| s.plan.job(child)));
                    (child != id && parent == Some(id)).then_some(child)
                }));
            }
        }
        nodes
    }

    fn draw(&mut self, s: &Session, id: &str, live: bool) -> Result<String, Failure> {
        let size = termios::tcgetwinsize(io::stdout()).map_err(io_error)?;
        let width = usize::from(size.ws_col).max(20) - 1;
        let height = usize::from(size.ws_row).saturating_sub(5).max(1);
        let nodes = self.visible(s);
        let index = nodes.iter().position(|n| **n == self.selected).unwrap_or(0);
        self.selected = nodes.get(index).map(|n| n.to_string()).unwrap_or_default();

        let status = s.summary(id, live, crate::app::now()?);
        let content = match &self.page {
            Page::Graph => {
                self.scroll = self
                    .scroll
                    .min(index)
                    .max((index + 1).saturating_sub(height));
                nodes
                    .iter()
                    .map(|&node| {
                        let step = &s.plan.nodes[node];
                        let marker = if s
                            .plan
                            .nodes
                            .values()
                            .any(|n| n.parent.as_ref() == Some(node))
                        {
                            if self.expanded.contains(node) {
                                "−"
                            } else {
                                "+"
                            }
                        } else {
                            " "
                        };
                        let focus = if node == &self.selected { ">" } else { " " };
                        let state = json!(s.state.nodes[node]);
                        let extra = s
                            .state
                            .waits
                            .get(node)
                            .map(String::as_str)
                            .or_else(|| state["reason"].as_str())
                            .unwrap_or("");
                        let check = if step.check { " check" } else { "" };
                        format!(
                            "{focus}{marker} {node}  {}{check}  {}  {extra}",
                            step.uses,
                            state["status"].as_str().unwrap()
                        )
                        .replace('\n', " ")
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            Page::Overview => summary(&status),
            Page::Error(e) => e.clone(),
            Page::Plan => render(&s.plan, false),
            Page::Details => match s.inspect(&self.selected) {
                Ok(view) => details(&view, &self.selected),
                Err(e) => e,
            },
            Page::Question(key) => match s.show(key) {
                Some(q) => format!(
                    "{key}  {}\n{}\n{}",
                    q["nodeId"],
                    q["message"].as_str().unwrap(),
                    serde_json::to_string_pretty(&q).map_err(io_error)?
                ),
                None => format!("{key} — запрос устарел"),
            },
        };

        let rows = if matches!(self.page, Page::Graph) {
            safe(&content)
                .lines()
                .map(|r| r.chars().take(width).collect())
                .collect()
        } else {
            lines(&content, width)
        };
        self.scroll = self.scroll.min(rows.len().saturating_sub(height));
        let mut frame = vec![format!(
            "{}  #{}  watch {id}",
            super::summary_title(&status),
            s.history.len()
        )];
        frame.extend(rows.into_iter().skip(self.scroll).take(height));
        frame.resize(height + 1, String::new());

        frame.push(
            "j/k выбор или прокрутка   Enter раскрыть   d детали/why   g граф   q выход".into(),
        );
        frame.push("o сводка   f план   ? вопрос/следующий   t текст   p пауза".into());
        let edits = if s.plan.queue.is_some() {
            "   add / move / remove"
        } else {
            ""
        };
        frame.push(format!(": команда   answer ID --approve / --reject{edits}"));
        frame.push(if let Some(prompt) = &self.prompt {
            let prefix = match prompt {
                Prompt::Text(_) => "Ответ> ",
                Prompt::Command(_) => ":",
            };
            let line = format!("{prefix}{}_", String::from_utf8_lossy(&self.line));
            line.chars()
                .skip(line.chars().count().saturating_sub(width))
                .collect()
        } else {
            self.message.clone()
        });
        Ok(frame
            .iter()
            .map(|r| {
                safe(r)
                    .replace('\n', " ")
                    .chars()
                    .take(width)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\r\n"))
    }

    fn key(
        &mut self,
        key: u8,
        s: &Session,
        id: &str,
        apply: &mut impl FnMut(Command, usize) -> Result<Value, Failure>,
    ) -> bool {
        if key == 3 || key == 4 {
            return false;
        }
        if self.prompt.is_some() {
            match key {
                27 => {
                    self.prompt = None;
                    self.line.clear();
                }
                8 | 127 => {
                    self.line.pop();
                    while std::str::from_utf8(&self.line).is_err() {
                        self.line.pop();
                    }
                }
                b'\r' | b'\n' => {
                    let prompt = self.prompt.take().unwrap();
                    let bytes = std::mem::take(&mut self.line);
                    let result = std::str::from_utf8(&bytes)
                        .map_err(|e| Failure::request(e.to_string()))
                        .and_then(|line| self.parse(prompt, line, s, id))
                        .and_then(|(command, revision)| apply(command, revision));
                    self.result(result);
                }
                32.. => self.line.push(key),
                _ => {}
            }
            return true;
        }

        match key {
            b'q' => return false,
            b'j' | b'k' if matches!(self.page, Page::Graph) => {
                let nodes = self.visible(s);
                let at = nodes.iter().position(|n| **n == self.selected).unwrap_or(0);
                if let Some(node) = nodes.get(if key == b'j' {
                    at + 1
                } else {
                    at.saturating_sub(1)
                }) {
                    self.selected = node.to_string();
                }
            }
            b'j' => self.scroll += 1,
            b'k' => self.scroll = self.scroll.saturating_sub(1),
            b'\r' | b'\n' if matches!(self.page, Page::Graph) => {
                if !self.expanded.remove(&self.selected) {
                    self.expanded.insert(self.selected.clone());
                }
            }
            b'p' => self.result(apply(
                Command::Saved(Control::Pause {
                    run: Some(id.into()),
                }),
                0,
            )),
            b':' => {
                self.prompt = Some(Prompt::Command(
                    s.plan.queue.as_ref().map_or(0, |q| q.revision),
                ))
            }
            b't' => {
                if let Page::Question(key) = &self.page {
                    self.prompt = Some(Prompt::Text(key.clone()));
                }
            }
            _ => {
                self.page = match key {
                    b'g' => Page::Graph,
                    b'f' => Page::Plan,
                    b'd' => Page::Details,
                    b'o' => Page::Overview,
                    b'?' => {
                        let keys = &s.state.requests;
                        let Some(first) = keys.keys().next().filter(|_| !s.closed()) else {
                            self.message = "Нет открытых запросов".into();
                            return true;
                        };
                        let next = if let Page::Question(last) = &self.page {
                            keys.keys().find(|k| *k > last).unwrap_or(first)
                        } else {
                            first
                        };
                        Page::Question(next.clone())
                    }
                    _ => return true,
                };
                self.scroll = 0;
                self.message.clear();
            }
        }
        true
    }

    fn result(&mut self, result: Result<Value, Failure>) {
        self.message = match result {
            Ok(data) if data["accepted"] == true => {
                format!("OK  needsResume={}", data["needsResume"])
            }
            Ok(data) if data["queue"].is_object() => {
                format!("OK  revision {}", data["queue"]["revision"])
            }
            Ok(data) => format!("OK  {}", data["mode"]),
            Err(e) => {
                self.scroll = 0;
                self.page = Page::Error(e.message);
                "Ошибка · g вернуться к графу".into()
            }
        };
    }

    fn parse(
        &self,
        prompt: Prompt,
        line: &str,
        s: &Session,
        id: &str,
    ) -> Result<(Command, usize), Failure> {
        let revision = match prompt {
            Prompt::Text(request) => {
                if s.show(&request).is_none() {
                    return Err(Failure::stale());
                }
                return Ok((
                    Command::Saved(Control::Answer {
                        request,
                        run: Some(id.into()),
                        decision: Decision {
                            text: Some(line.into()),
                            file: None,
                            approve: false,
                            reject: false,
                        },
                    }),
                    0,
                ));
            }
            Prompt::Command(revision) => revision,
        };

        let args = shlex::split(line).ok_or_else(|| Failure::request("Незакрытая кавычка"))?;
        let mut cmd = Args::try_parse_from(std::iter::once("autopilot".into()).chain(args))
            .map_err(|e| Failure::request(e.to_string()))?
            .command;
        match &mut cmd {
            Command::Add { dry_run: false, .. } | Command::Move { .. } | Command::Remove { .. }
                if s.plan.queue.is_some() => {}
            Command::Saved(Control::Answer {
                request,
                run,
                decision,
            }) => {
                if !matches!(&self.page, Page::Question(key) if key == request)
                    || run.as_deref().is_some_and(|r| r != id)
                    || s.show(request).is_none()
                {
                    return Err(Failure::stale());
                }
                if !decision.approve
                    && !decision.reject
                    && decision.text.is_none()
                    && decision.file.as_deref().is_none_or(|path| path == "-")
                {
                    return Err(Failure::request("Используйте t или --file ПУТЬ"));
                }
                *run = Some(id.into());
            }
            _ => return Err(Failure::request("См. autopilot get watch")),
        }
        Ok((cmd, revision))
    }
}
