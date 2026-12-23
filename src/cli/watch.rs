mod actions;
mod frame;
mod graph;
mod marks;
mod pages;
mod paint;
mod plan;
mod preview;
mod queue;
mod session;
mod view;

use super::terminal::{interactive, report, terminal};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::time::Instant;

use nix::poll::{PollFd, PollFlags, poll};
use nix::sys::signal::{Signal, raise};
use rustix::termios::{self, OptionalActions, SpecialCodeIndex, Termios};
use signal_hook::{consts::signal::*, iterator::Signals};

use super::{Command, Control, Failure};
use crate::app::control::{Change, Host, Operator, Reader, Reply, Request, RetryProposal};
use crate::app::{Monitor, Names, Session, activity::Open};
use graph::Graph;
use paint::Canvas;

fn io_error(e: impl std::fmt::Display) -> Failure {
    Failure::execution("watch", e.to_string())
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Mode {
    #[default]
    Watch,
    Run,
    Resume,
}

pub(super) fn observed(
    host: &impl Host,
    id: &str,
    change: Change,
    revision: usize,
    outbox: Option<&crate::app::Outbox>,
) -> Result<Reply, Failure> {
    Operator {
        host,
        run_id: &mut None,
        observed: Some((id, revision)),
        outbox,
    }
    .execute(
        Request::Change {
            run: Some(id.into()),
            change,
        },
        |_, _| Monitor::Batch,
        || {},
    )
    .map_err(Into::into)
}

// Run shows the preflight plan. Resume starts on the reconciled session.
// Opening the screen only once is essential after q.
pub(super) fn launch<'a>(
    machine: bool,
    mut apply: impl FnMut(&str, Change, usize) -> Result<Reply, Failure> + 'a,
    open: Open,
    detach: impl Fn(&str) -> io::Result<()> + 'a,
    mut selected: Option<String>,
) -> impl FnMut(&str, &Session) -> Monitor + 'a {
    let launcher = nix::unistd::getppid();
    let mut screen = None;
    let mut first = true;
    let mut monitor = Monitor::Batch;

    move |id, s| {
        if first {
            first = false;
            if interactive(machine) {
                let mode = if s.state.begun() {
                    Mode::Resume
                } else {
                    Mode::Run
                };
                match Screen::open(mode, open) {
                    Ok(mut view) => {
                        if let Some(step) = selected.take() {
                            view.ui.selected = step;
                            view.ui.follow = false;
                        }
                        screen = Some(view);
                    }
                    Err(e) => report(&format!("Autopilot · {}\n", e.message)),
                }
            } else if !s.state.begun() {
                crate::app::diagnostic(super::plan::render(&s.plan, false));
            }
        }

        let Some(view) = screen.as_mut() else {
            return monitor;
        };
        // After setsid the launcher is the shell's only foreground process.
        // If it dies without forwarding a hangup, the shell owns input again.
        if nix::unistd::getppid() != launcher {
            drop(screen.take());
            if let Err(e) = raise(Signal::SIGHUP) {
                report(&format!("Autopilot · SIGHUP · {e}\n"));
            }
            return Monitor::Batch;
        }
        if s.closed() {
            let mut rows = view.ui.result_rows(s, view.canvas());
            // A final answer can close the graph before the next repaint.
            if view.last.is_none()
                && let Some(Message::Answer(request)) = &view.ui.message
            {
                rows.push(super::answer(
                    request,
                    id,
                    s.answer_result(true, request),
                    true,
                ));
            }

            drop(screen.take());
            report(&format!("{}\n", rows.join("\n")));
            return Monitor::Batch;
        }

        match view.update(s, id, true, &mut |cmd, rev| apply(id, cmd, rev)) {
            Ok(true) => {
                return Monitor::Terminal {
                    output: !view.pending.is_empty() || view.last.is_none(),
                };
            }
            Ok(false) => {
                drop(screen.take());
                match detach(id) {
                    Ok(()) => monitor = Monitor::Background,
                    Err(e) => report(&format!("Не удалось перейти в фон · {e}\n")),
                }
            }
            Err(e) => {
                drop(screen.take());
                report(&format!("Autopilot · {}\n", e.message));
            }
        }
        monitor
    }
}

pub(super) fn watch<H: Host>(
    reader: &mut Reader<H::Database>,
    writable: bool,
    host: &H,
    retry: impl Fn(Vec<String>) -> io::Result<Option<u8>>,
    open: Open,
) -> Result<(), Failure> {
    let mut signals = Signals::new([SIGINT, SIGTERM, SIGHUP]).map_err(io_error)?;
    let mut view = Screen::open(Mode::Watch, open)?;
    view.ui.writable = writable;
    let id = reader.id.clone();

    while signals.pending().next().is_none() {
        host.collect_answers();
        let live = reader.refresh()?;
        if !view.update(&reader.session, &id, live, &mut |cmd, rev| {
            observed(host, &id, cmd, rev, None)
        })? {
            break;
        }
        if let Some(args) = view.ui.takeover.take() {
            // The observer owns its access lock and terminal directly.
            // Only a confirmed retry needs a detachable foreground driver.
            let mut ui = std::mem::take(&mut view.ui);
            drop(view);
            let Some(code) = retry(args).map_err(io_error)? else {
                break;
            };
            if code == 2 {
                ui.result(Err(Failure::request(
                    "Проверьте обновлённое состояние и заново откройте предложение через R",
                )));
            } else if code != 0 || !reader.refresh()? {
                break;
            }
            view = Screen::open(Mode::Watch, open)?;
            view.ui = ui;
        }
    }
    Ok(())
}

pub(super) fn confirm(text: &str) -> Result<bool, Failure> {
    let mut signals = Signals::new([SIGINT, SIGTERM, SIGHUP]).map_err(io_error)?;
    let saved = termios::tcgetattr(io::stdin()).map_err(io_error)?;
    let mut raw = saved.clone();
    raw.make_raw();
    termios::tcsetattr(io::stdin(), OptionalActions::Now, &raw).map_err(io_error)?;
    let stdin = io::stdin();
    let result: io::Result<bool> = (|| {
        writeln!(
            io::stdout(),
            "{}\r\nEnter  подтвердить    Esc  отмена\r",
            text.replace('\n', "\r\n")
        )?;
        loop {
            if signals.pending().next().is_some() {
                return Ok(false);
            }
            let mut fds = [PollFd::new(stdin.as_fd(), PollFlags::POLLIN)];
            if poll(&mut fds, 100u16).map_err(io::Error::from)? == 0 {
                continue;
            }
            let mut key = [0];
            io::stdin().read_exact(&mut key)?;
            match key[0] {
                3 | 4 | 27 => return Ok(false),
                b'\r' | b'\n' => return Ok(true),
                _ => {}
            }
        }
    })();
    termios::tcsetattr(io::stdin(), OptionalActions::Now, &saved).map_err(io_error)?;
    result.map_err(io_error)
}

struct Screen {
    terminal: File,
    pending: Vec<u8>,
    written: usize,
    saved: Termios,
    open: Open,
    ui: Browser,
    previous: Vec<String>,
    size: (u16, u16),
    start: Instant,
    receipts: usize,
    last: Option<(usize, usize, bool)>,
    color: bool,
}

impl Screen {
    fn open(role: Mode, open: Open) -> Result<Self, Failure> {
        let driver = role != Mode::Watch;
        let terminal = terminal().map_err(io_error)?;
        let saved = termios::tcgetattr(io::stdin()).map_err(io_error)?;
        let mut mode = saved.clone();
        mode.make_raw();
        // A foreground driver must receive Ctrl+C even while SQLite is
        // waiting for the lock to commit Begin or an admission. Keep the
        // other signal keys disabled as in raw mode.
        if driver
            && termios::tcgetpgrp(io::stdin())
                .is_ok_and(|group| group.as_raw_pid() == nix::unistd::getpgrp().as_raw())
        {
            mode.local_modes.insert(termios::LocalModes::ISIG);
            mode.special_codes[SpecialCodeIndex::VINTR] = 3;
            mode.special_codes[SpecialCodeIndex::VQUIT] = nix::libc::_POSIX_VDISABLE;
            mode.special_codes[SpecialCodeIndex::VSUSP] = nix::libc::_POSIX_VDISABLE;
            #[cfg(target_os = "macos")]
            {
                mode.special_codes[SpecialCodeIndex::VDSUSP] = nix::libc::_POSIX_VDISABLE;
                mode.special_codes[SpecialCodeIndex::VSTATUS] = nix::libc::_POSIX_VDISABLE;
            }
        }
        if driver {
            // Start the new session before any process groups are created.
            // The launcher forwards foreground signals until detach.
            nix::unistd::setsid().map_err(io_error)?;
        }
        mode.special_codes[SpecialCodeIndex::VMIN] = 0;
        mode.special_codes[SpecialCodeIndex::VTIME] = 0;
        termios::tcsetattr(io::stdin(), OptionalActions::Now, &mode).map_err(io_error)?;

        let screen = Self {
            terminal,
            pending: b"\x1b[?1049h\x1b[?25l".to_vec(),
            written: 0,
            saved,
            open,
            ui: Browser {
                writable: driver,
                role,
                follow: true,
                ..Browser::default()
            },
            previous: Vec::new(),
            size: (0, 0),
            start: Instant::now(),
            receipts: 0,
            last: None,
            color: std::env::var_os("NO_COLOR").is_none_or(|s| s.is_empty()),
        };
        Ok(screen)
    }

    // Two free columns on the right mirror the left margin. The last one
    // also keeps a full line from wrapping in terminals with automatic margins.
    fn canvas(&self) -> Canvas {
        let (cols, rows) = self.size;
        Canvas {
            width: if cols == 0 {
                78
            } else {
                usize::from(cols).saturating_sub(2).max(1)
            },
            height: if rows == 0 { 24 } else { usize::from(rows) },
            color: self.color,
        }
    }

    fn flush_frame(&mut self) -> Result<(), Failure> {
        while self.written < self.pending.len() {
            match self.terminal.write(&self.pending[self.written..]) {
                Ok(0) => return Err(io_error(io::ErrorKind::WriteZero)),
                Ok(n) => self.written += n,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) =>
                {
                    return Ok(());
                }
                Err(e) => return Err(io_error(e)),
            }
        }
        self.pending.clear();
        self.written = 0;
        Ok(())
    }

    // A PTY may only accept a fraction of a frame. Drain it as soon as
    // space is available, without delaying input or restarting the clock.
    fn wait_for_input(&mut self, tick: usize) -> Result<(), Failure> {
        let stdin = io::stdin();
        let deadline = (tick as u128 + 1) * paint::FRAME_MS;
        loop {
            let timeout = deadline.saturating_sub(self.start.elapsed().as_millis());
            if timeout == 0 {
                return Ok(());
            }
            let mut fds = [
                PollFd::new(stdin.as_fd(), PollFlags::POLLIN),
                PollFd::new(self.terminal.as_fd(), PollFlags::POLLOUT),
            ];
            let count = if self.pending.is_empty() { 1 } else { 2 };
            match poll(&mut fds[..count], timeout as u16) {
                Ok(0) | Err(nix::errno::Errno::EINTR) => return Ok(()),
                Err(e) => return Err(io_error(e)),
                Ok(_) if fds[0].any() == Some(true) => return Ok(()),
                Ok(_) => self.flush_frame()?,
            }
            if self.pending.is_empty() && self.last.is_none() {
                return Ok(());
            }
        }
    }

    fn update(
        &mut self,
        s: &Session,
        id: &str,
        live: bool,
        apply: &mut impl FnMut(Change, usize) -> Result<Reply, Failure>,
    ) -> Result<bool, Failure> {
        let size = termios::tcgetwinsize(io::stdout()).map_err(io_error)?;
        // A terminal notification can write to the same display via stderr.
        // Repaint once the channel has returned its delivery receipt.
        let reset = (size.ws_col, size.ws_row) != self.size || self.receipts != s.receipts.len();
        // The intro plays once per screen. Later frames only matter while a
        // driver works: the clock, spinners and the signal in the logo move.
        let tick = (self.start.elapsed().as_millis() / paint::FRAME_MS) as usize;
        let moving = live || tick < paint::INTRO || matches!(self.ui.page, Page::Session(_));
        let stamp = (
            s.history.len(),
            if moving { tick } else { paint::INTRO },
            live,
        );

        // Finish a partial escape sequence before drawing another frame.
        // Skip stale frames but still handle keys and plan replacements.
        self.flush_frame()?;
        self.ui.layout(s)?;
        // Input belongs to the displayed request, even if redraw skips
        // directly from an open card to a replacement.
        if let Page::Question(Some(key)) = &self.ui.page
            && self.ui.prompt.is_some()
            && s.show(key).is_none()
        {
            self.ui.prompt = None;
            self.ui.line.clear();
        }
        if self.pending.is_empty() && (reset || self.last != Some(stamp)) {
            let mut output = Vec::new();
            if reset {
                output.extend_from_slice(b"\x1b[2J");
                self.previous.clear();
                self.size = (size.ws_col, size.ws_row);
                self.receipts = s.receipts.len();
            }
            let rows = self.ui.draw(s, id, live, self.canvas(), tick, self.open)?;
            for (i, line) in rows.iter().enumerate() {
                if self.previous.get(i) != Some(line) {
                    write!(output, "\x1b[{};1H{line}\x1b[K", i + 1).map_err(io_error)?;
                }
            }
            // Some terminals reveal the hardware cursor during updates.
            // Park it in the empty left margin, even while the editor draws its own caret.
            if !output.is_empty() {
                output.extend_from_slice(b"\x1b[?25l\x1b[H");
            }

            self.pending = output;
            self.flush_frame()?;
            self.previous = rows;
            self.last = Some(stamp);
        }

        if self.ui.role != Mode::Watch && !s.state.begun() {
            return Ok(true);
        }

        if self.ui.role == Mode::Watch {
            self.wait_for_input(tick)?;
        }
        let mut keys = [0; 512];
        let n = match io::stdin().read(&mut keys) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => return Ok(true),
            result => result.map_err(io_error)?,
        };
        if n != 0 {
            self.last = None;
        } else if self.ui.escape != Escape::None {
            if self.ui.escape == Escape::Start {
                self.ui.back();
                self.last = None;
            }
            self.ui.escape = Escape::None;
        }
        for (index, &key) in keys[..n].iter().enumerate() {
            if key == 3 && self.ui.role != Mode::Watch {
                // A PTY without a foreground group delivers Ctrl+C as data.
                raise(Signal::SIGINT).map_err(io_error)?;
                break;
            }
            let was_following = matches!(self.ui.page, Page::Graph) && self.ui.follow;
            if !self.ui.key(key, s, id, live, apply) {
                return Ok(false);
            }
            if self.ui.takeover.is_some() || matches!(self.ui.page, Page::Retry(_)) && key == b'R' {
                break;
            }
            // An Enter in the same read as g or a task selection must
            // operate on the graph we just opened.
            if index + 1 < n
                && !was_following
                && matches!(self.ui.page, Page::Graph)
                && self.ui.follow
            {
                self.ui.focus(
                    s,
                    &s.summary(
                        id,
                        live,
                        crate::app::now().map_err(crate::app::Error::Runtime)?,
                    ),
                );
            }
        }
        Ok(true)
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let restored = termios::tcsetattr(io::stdin(), OptionalActions::Now, &self.saved);
        let leave = b"\x1b[0m\x1b[?25h\x1b[?1049l";
        if let Err(e) = self.terminal.write_all(leave)
            && e.kind() == io::ErrorKind::WouldBlock
        {
            // The terminal cannot display the last frame. Discard the
            // pending screen bytes to leave room for cursor restoration.
            if termios::tcflush(&self.terminal, termios::QueueSelector::OFlush).is_ok() {
                let _ = self.terminal.write_all(leave);
            }
        }
        if let Err(e) = restored {
            let _ = writeln!(self.terminal, "Autopilot · {e}");
        }
    }
}

#[derive(Default)]
enum Page {
    #[default]
    Graph,
    Queue,
    Overview,
    Plan {
        expanded: bool,
    },
    Details,
    Session(Box<session::Transcript>),
    Help,
    Question(Option<String>),
    Error(String),
    Preview(String, Box<crate::app::queue::Add>, usize),
    Retry(Box<RetryProposal>),
}

enum Prompt {
    Command(usize),
    Text(String),
}

#[derive(Default, PartialEq)]
enum Escape {
    #[default]
    None,
    Start,
    Sequence,
}

enum Message {
    Answer(String),
    Info(String),
}

#[derive(Default)]
struct Browser {
    writable: bool,
    role: Mode,
    takeover: Option<Vec<String>>,
    follow: bool,
    graphs: Vec<Graph>,
    plan: std::cell::OnceCell<plan::Layout>,
    revision: Option<usize>,
    task: usize,
    queue_scroll: usize,
    return_to_queue: bool,
    page: Page,
    selected: String,
    folded: Names,
    scroll: usize,
    prompt: Option<Prompt>,
    line: Vec<u8>,
    message: Option<Message>,
    escape: Escape,
}

impl Browser {
    // Draw and navigate the same set of tabs, including the different
    // starting pages for a queue and a direct workflow.
    fn tabs(&self) -> Vec<(u8, &'static str, bool)> {
        let graph = (b'g', "Граф", matches!(self.page, Page::Graph));
        let mut tabs = if self.revision.is_some() {
            vec![(b'o', "Очередь", matches!(self.page, Page::Queue)), graph]
        } else {
            vec![graph, (b'o', "Сводка", matches!(self.page, Page::Overview))]
        };
        if matches!(self.page, Page::Session(_)) {
            let index = tabs.iter().position(|t| t.0 == b'g').unwrap();
            tabs.insert(index + 1, (b'\r', "Сессия", true));
        }
        tabs.extend([
            (b'f', "План", matches!(self.page, Page::Plan { .. })),
            (b'd', "Детали", matches!(self.page, Page::Details)),
            (b'?', "Вопросы", matches!(self.page, Page::Question(_))),
        ]);

        tabs.retain(|&(key, _, _)| self.available(key));
        match self.page {
            Page::Help => tabs.push((b'h', "Помощь", true)),
            Page::Retry(_) => tabs.push((b'R', "Повтор", true)),
            Page::Preview(..) => tabs.push((b'+', "Предпросмотр", true)),
            Page::Error(_) => tabs.push((b'!', "Ошибка", true)),
            _ => {}
        }

        tabs
    }

    fn available(&self, key: u8) -> bool {
        match key {
            b'g' => !self.graphs.is_empty(),
            b'd' => self
                .graphs
                .get(self.task)
                .is_some_and(|g| !g.rows.is_empty()),
            _ => true,
        }
    }

    fn adjacent_tab(&self, next: bool) -> u8 {
        let tabs = self.tabs();
        let at = tabs.iter().position(|(_, _, active)| *active).unwrap();
        let offset = if next { 1 } else { tabs.len() - 1 };

        tabs[(at + offset) % tabs.len()].0
    }

    fn layout(&mut self, s: &Session) -> Result<(), Failure> {
        let revision = s.plan.queue.as_ref().map(|q| q.revision);
        let first = self.graphs.is_empty() && self.revision.is_none();
        if !first && self.revision == revision {
            return Ok(());
        }

        let graphs =
            Graph::layout(&s.plan, &self.folded).map_err(|e| Failure::execution("watch", e))?;
        let current = self.graphs.get(self.task);
        let index = current.and_then(|g| {
            graphs.iter().position(|next| {
                next.id == g.id
                    && next.generation == g.generation
                    && (!matches!(self.page, Page::Session(_))
                        || next.steps.contains(&self.selected))
            })
        });

        if first
            && !self.follow
            && let Some(index) = graphs.iter().position(|g| g.steps.contains(&self.selected))
        {
            self.task = index;
            self.page = Page::Graph;
        } else if let Some(index) = index {
            self.task = index;
        } else {
            self.prompt = None;
            self.line.clear();
            self.message = None;
            self.select_task(self.task.min(graphs.len().saturating_sub(1)));
            if revision.is_some() && (!first || graphs.len() != 1) {
                self.page = Page::Queue;
            }
        }

        self.revision = revision;
        self.graphs = graphs;
        self.plan.take();
        Ok(())
    }

    fn select_task(&mut self, index: usize) {
        self.task = index;
        self.follow = true;
        self.selected.clear();
        self.scroll = 0;
    }

    fn adjacent_task(&mut self, next: bool) {
        let index = if next {
            self.task + 1
        } else {
            self.task.saturating_sub(1)
        };

        if index != self.task && index < self.graphs.len() {
            self.select_task(index);
            self.message = None;
        }
    }

    fn back(&mut self) {
        if self.prompt.take().is_some() {
            self.line.clear();
        } else {
            self.page = match self.page {
                Page::Graph | Page::Queue if self.revision.is_some() => Page::Queue,
                Page::Details | Page::Session(_) => Page::Graph,
                _ if self.return_to_queue || self.graphs.is_empty() => Page::Queue,
                _ => Page::Graph,
            };
            self.scroll = 0;
            self.message = None;
        }
    }

    fn key(
        &mut self,
        mut key: u8,
        s: &Session,
        id: &str,
        live: bool,
        apply: &mut impl FnMut(Change, usize) -> Result<Reply, Failure>,
    ) -> bool {
        if key == 3 || key == 4 {
            return false;
        }

        if key == 27 {
            if self.escape == Escape::Start {
                self.back();
            }
            self.escape = Escape::Start;
            return true;
        }

        let mut switching_tabs = false;
        match self.escape {
            Escape::Start if matches!(key, b'[' | b'O') => {
                self.escape = Escape::Sequence;
                return true;
            }
            Escape::Start => {
                self.escape = Escape::None;
                self.back();
            }
            Escape::Sequence => {
                if !(0x40..=0x7e).contains(&key) {
                    return true;
                }
                self.escape = Escape::None;
                key = match key {
                    b'A' if self.prompt.is_none() => b'k',
                    b'B' if self.prompt.is_none() => b'j',
                    b'C' | b'D' if self.prompt.is_none() => {
                        switching_tabs = true;
                        self.adjacent_tab(key == b'C')
                    }
                    _ => return true,
                };
            }
            Escape::None => {}
        }

        if !self.writable && matches!(key, b'R' | b'p' | b':' | b'a' | b'r' | b't') {
            self.message = Some(Message::Info("Только чтение вне каталога проекта".into()));
            return true;
        }
        if self.prompt.is_some() {
            match key {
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
                        .and_then(|(command, revision)| {
                            if let Change::Add { mut add, .. } = command {
                                let Reply::Edited(change) = apply(
                                    Change::Add {
                                        add: add.clone(),
                                        preview: true,
                                    },
                                    revision,
                                )?
                                else {
                                    return Err(Failure::request("Нет предпросмотра очереди"));
                                };
                                add.confirmation = change.confirmation().map(str::to_owned);
                                self.page = Page::Preview(
                                    super::changes::revision(&change),
                                    Box::new(add),
                                    revision,
                                );
                                self.scroll = 0;
                                self.message = None;
                                Ok(None)
                            } else {
                                apply(command, revision).map(Some)
                            }
                        });
                    match result {
                        Ok(None) => (),
                        Ok(Some(reply)) => self.result(Ok(reply)),
                        Err(e) => self.result(Err(e)),
                    }
                }
                32.. => self.line.push(key),
                _ => {}
            }
            return true;
        }

        if matches!(self.page, Page::Queue | Page::Graph | Page::Details) {
            self.return_to_queue = matches!(self.page, Page::Queue);
        }

        match key {
            b'R' if matches!(self.page, Page::Graph) && !self.selected.is_empty() => {
                self.follow = false;
                self.message = None;
                self.scroll = 0;
                match apply(
                    Change::Retry {
                        step: self.selected.clone(),
                        confirmation: None,
                    },
                    0,
                ) {
                    Ok(Reply::Retry(p)) => self.page = Page::Retry(p),
                    Ok(Reply::Question(q)) => {
                        self.page = Page::Question(Some(q.request.request_id))
                    }
                    other => self.result(other),
                }
            }
            b'\r' | b'\n' if let Page::Retry(p) = &self.page => {
                if self.role == Mode::Watch {
                    self.takeover = Some(super::observation::confirm_args(p, id));
                    self.back();
                } else {
                    let cmd = p.confirm();
                    self.back();
                    self.result(apply(cmd, 0));
                }
            }
            b'y' if matches!(self.page, Page::Preview(..)) => {
                let Page::Preview(_, add, revision) =
                    std::mem::replace(&mut self.page, Page::Queue)
                else {
                    unreachable!()
                };
                self.result(apply(
                    Change::Add {
                        add: *add,
                        preview: false,
                    },
                    revision,
                ));
            }
            b'q' => return false,
            b'j' | b'k' if matches!(self.page, Page::Queue) => self.adjacent_task(key == b'j'),
            b'\r' | b'\n' if matches!(self.page, Page::Queue) && !self.graphs.is_empty() => {
                self.page = Page::Graph;
                self.follow = true;
                self.scroll = 0;
                self.message = None;
            }
            b'j' | b'k' if matches!(self.page, Page::Graph) => {
                let rows = &self.graphs[self.task].rows;
                let at = rows.iter().position(|n| n.id == self.selected).unwrap_or(0);
                if let Some(node) = rows.get(if key == b'j' {
                    at + 1
                } else {
                    at.saturating_sub(1)
                }) {
                    self.selected = node.id.clone();
                    self.follow = false;
                    self.message = None;
                }
            }
            b'j' | b'k' => {
                self.scroll = if key == b'j' {
                    self.scroll + 1
                } else {
                    self.scroll.saturating_sub(1)
                };
                if let Page::Session(view) = &mut self.page {
                    view.scroll(self.scroll);
                }
            }
            b'[' | b']' | b'G' | b'\r' | b'\n' if let Page::Session(view) = &mut self.page => {
                view.navigate(key, &s.step(&self.selected));
            }
            b'\r' | b'\n' if let Page::Plan { expanded } = &mut self.page => {
                *expanded = !*expanded;
                self.scroll = 0;
            }
            b'\r' | b'\n' if matches!(self.page, Page::Graph) && !self.selected.is_empty() => {
                self.follow = false;
                if s.plan.is_call(&self.selected) {
                    if !self.folded.remove(&self.selected) {
                        self.folded.insert(self.selected.clone());
                    }
                    match Graph::layout(&s.plan, &self.folded) {
                        Ok(graphs) => self.graphs = graphs,
                        Err(message) => self.page = Page::Error(message),
                    }
                } else {
                    self.page = Page::Session(Box::default());
                    self.scroll = 0;
                }
            }
            b'p' if live && s.answerable() => {
                let cmd = if s.state.paused() {
                    Change::Resume
                } else {
                    Change::Pause
                };
                self.result(apply(cmd, 0));
            }
            b':' => {
                self.prompt = Some(Prompt::Command(
                    s.plan.queue.as_ref().map_or(0, |q| q.revision),
                ))
            }
            b't' | b'a' | b'r' => {
                if let Page::Question(Some(request)) = &self.page
                    && let Some(question) = s.show(request)
                {
                    if key == b't'
                        && matches!(question.request.kind, crate::app::RequestKind::Question)
                    {
                        self.prompt = Some(Prompt::Text(request.clone()));
                    } else if key != b't'
                        && matches!(
                            question.request.kind,
                            crate::app::RequestKind::Approval { .. }
                        )
                    {
                        let decision = if key == b'a' { "--approve" } else { "--reject" };
                        self.line = format!("answer {request} {decision}").into_bytes();
                        self.prompt = Some(Prompt::Command(0));
                    }
                }
            }
            _ => {
                self.page = match key {
                    b'g' if self.available(key) => {
                        if !switching_tabs {
                            self.follow = true;
                        }
                        Page::Graph
                    }
                    b'f' => Page::Plan { expanded: false },
                    b'd' if self.available(key) => {
                        self.follow = false;
                        Page::Details
                    }
                    b'o' if self.revision.is_some() => Page::Queue,
                    b'o' => Page::Overview,
                    b'h' => Page::Help,
                    b'?' => {
                        let mut keys = s.state.requests().keys().filter(|_| s.answerable());
                        let next = if let Page::Question(Some(last)) = &self.page {
                            s.replacement_question(last)
                                .map(|q| &q.request_id)
                                .or_else(|| keys.clone().find(|k| *k > last))
                        } else {
                            None
                        };

                        Page::Question(next.or_else(|| keys.next()).cloned())
                    }
                    _ => return true,
                };
                self.scroll = 0;
                self.message = None;
            }
        }
        true
    }

    fn result(&mut self, result: Result<Reply, Failure>) {
        self.message = match result {
            Ok(Reply::Answer(request, _)) => {
                self.back();
                self.follow = true;
                Some(Message::Answer(request))
            }
            Ok(Reply::Edited(change)) => Some(Message::Info(format!(
                "Очередь обновлена · версия {}",
                change.after().revision
            ))),
            Ok(_) => None,
            Err(e) if e.code == "stale_request" && matches!(self.page, Page::Question(Some(_))) => {
                Some(Message::Info(e.message))
            }
            Err(e) => {
                self.scroll = 0;
                self.page = Page::Error(format!("{} · {}", e.code, e.message));
                Some(Message::Info("Ошибка · Esc назад".into()))
            }
        };
    }

    fn parse(
        &self,
        prompt: Prompt,
        line: &str,
        s: &Session,
        id: &str,
    ) -> Result<(Change, usize), Failure> {
        let revision = match prompt {
            Prompt::Text(request) => {
                let answer = crate::app::Answer::Text(line.into());
                return Ok((
                    Change::Answer {
                        request,
                        read: Box::new(move || Ok(answer)),
                    },
                    0,
                ));
            }
            Prompt::Command(revision) => revision,
        };

        let args = shlex::split(line).ok_or_else(|| Failure::request("Незакрытая кавычка"))?;
        let mut argv: Vec<_> = std::iter::once("autopilot".into())
            .chain(args.into_iter().map(std::ffi::OsString::from))
            .collect();
        // The prompt accepts changes and answers only. It has no simulation menu.
        let mut cmd = super::help::parse(&mut argv, &[])
            .map_err(|e| Failure::syntax(line.split_whitespace().next().unwrap_or(""), &argv, e))?
            .command;
        match &mut cmd {
            Command::Add { dry_run: false, .. } | Command::Move { .. } | Command::Remove { .. }
                if s.plan.queue.is_some() => {}
            Command::Saved(Control::Answer {
                request,
                run,
                decision,
            }) => {
                if !matches!(&self.page, Page::Question(Some(key)) if key == request)
                    || run.as_deref().is_some_and(|r| r != id)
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
        Ok((cmd.change()?.1, revision))
    }
}
