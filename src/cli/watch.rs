mod actions;
mod card;
mod frame;
pub(super) mod graph;
mod marks;
mod pages;
pub(super) mod paint;
mod preview;
mod queue;
mod session;
mod view;
mod voice;

use super::terminal::{Display, interactive, report, terminal};
use std::io::{self, Write};
use std::os::fd::AsFd;
use std::time::Instant;

use nix::poll::{PollFd, PollFlags, poll};
use nix::sys::signal::{Signal, raise};
use rustix::termios::{self, OptionalActions, SpecialCodeIndex};
use signal_hook::{consts::signal::*, iterator::Signals};

use super::{Command, Control, Failure};
use crate::app::control::{
    Approval, Change, Host, Intake, Operator, Reader, Reply, Request, RetryProposal,
};
use crate::app::{Monitor, Names, Session, activity::Open};
use crate::locale::{Locale, tr};
use crate::message::{Message, msg};
pub(super) use card::card;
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
    locale: &'a Locale,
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
                match Screen::open(locale, mode, open) {
                    Ok(mut view) => {
                        if let Some(step) = selected.take() {
                            view.ui.selected = step;
                            view.ui.follow = false;
                            view.ui.track = false;
                        }
                        screen = Some(view);
                    }
                    Err(e) => report(&format!("Autopilot · {}\n", locale.text(&e.message))),
                }
            } else if !s.state.begun() {
                crate::app::diagnostic(super::plan::render(locale, &s.plan, false));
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
            let mut blocks = vec![view.ui.result_rows(s, view.canvas()).join("\n")];
            // A final answer can close the graph before the next repaint.
            if view.last.is_none()
                && let Some(Note::Answer(request)) = &view.ui.message
            {
                blocks.push(super::answer(
                    locale,
                    request,
                    id,
                    s.answer_result(true, request),
                    true,
                ));
            }
            if let Page::Reading { intake, .. } = &view.ui.page {
                blocks.push(tr!(
                    locale,
                    "The queue was closed before source {name} was read. Nothing was added.",
                    name = intake.source()
                ));
            }

            drop(screen.take());
            for block in blocks.iter().filter(|text| !text.is_empty()) {
                report(&format!("\n{}\n", block.trim_end()));
            }
            return Monitor::Batch;
        }

        match view.update(s, id, true, &mut |cmd, rev| apply(id, cmd, rev)) {
            Ok(true) => {
                return Monitor::Terminal {
                    output: !view.display.ready() || view.last.is_none(),
                };
            }
            Ok(false) => {
                drop(screen.take());
                match detach(id) {
                    Ok(()) => monitor = Monitor::Background,
                    Err(e) => {
                        let error = Message::from(e);
                        let text = tr!(locale, "Could not detach · {error}", error);
                        report(&format!("{text}\n"));
                    }
                }
            }
            Err(e) => {
                drop(screen.take());
                report(&format!("Autopilot · {}\n", locale.text(&e.message)));
            }
        }
        monitor
    }
}

pub(super) fn watch<H: Host>(
    locale: &Locale,
    mut reader: Reader<H::Database>,
    writable: bool,
    host: &H,
    takeover: impl Fn(Vec<String>, Option<usize>) -> io::Result<Option<u8>>,
    open: Open,
) -> Result<bool, Failure> {
    let mut signals = Signals::new([SIGINT, SIGTERM, SIGHUP]).map_err(io_error)?;
    let mut view = Screen::open(locale, Mode::Watch, open)?;
    view.ui.writable = writable;
    let id = reader.id.clone();

    while signals.pending().next().is_none() {
        host.collect_answers();
        let live = reader.refresh()?;
        if view.ui.cleanup && !live {
            if reader.session.state.result() == &crate::app::Status::Cancelled {
                return Ok(true);
            }
            return Err(Failure::request(msg!(
                "Cancellation incomplete. Check ap status --run {id}",
                id
            )));
        }
        if !view.update(&reader.session, &id, live, &mut |cmd, rev| {
            observed(host, &id, cmd, rev, None)
        })? {
            break;
        }
        if let Some(action) = view.ui.takeover.take() {
            // The observer owns its access lock and terminal directly.
            // Only a confirmed retry needs a detachable foreground driver.
            let mut ui = std::mem::take(&mut view.ui);
            drop(view);
            let args = match action {
                Takeover::Retry(args) => args,
                Takeover::Resume { request, cursor } => {
                    // This observer will not return. Release shared access
                    // before the new driver can offer cancellation with cleanup.
                    drop(reader);
                    let args = vec!["resume".into(), "--run".into(), id.clone()];
                    let result = takeover(args, Some(cursor));
                    let reason = match result {
                        Ok(None | Some(0 | 3 | 4)) => break,
                        Ok(Some(code)) => msg!("The driver exited with code {code}", code),
                        Err(e) => Message::from(e),
                    };
                    return Err(Failure::execution(
                        "watch",
                        msg!(
                            "Answer {request} is recorded. Check the run with ap watch --run {id}. {reason}",
                            request,
                            id,
                            reason
                        ),
                    ));
                }
            };
            let Some(code) = takeover(args, None).map_err(io_error)? else {
                break;
            };
            if code == 2 {
                ui.message = Some(Note::Info(tr!(
                    locale,
                    "Check the updated state and open the proposal again with R"
                )));
            } else if code != 0 || !reader.refresh()? {
                break;
            }
            view = Screen::open(locale, Mode::Watch, open)?;
            view.ui = ui;
        }
    }
    Ok(false)
}

pub(super) fn confirm_retry(
    locale: &Locale,
    p: &RetryProposal,
    id: &str,
) -> Result<Option<usize>, Failure> {
    let mut signals = Signals::new([SIGINT, SIGTERM, SIGHUP]).map_err(io_error)?;
    let saved = termios::tcgetattr(io::stdin()).map_err(io_error)?;
    let mut raw = saved.clone();
    raw.make_raw();
    termios::tcsetattr(io::stdin(), OptionalActions::Now, &raw).map_err(io_error)?;
    let stdin = io::stdin();
    let result: io::Result<Option<usize>> = (|| {
        let mut selected = 0;
        let text = super::observation::proposal(locale, p, id);
        writeln!(
            io::stdout(),
            "{}\r\n{}\r\nEnter  {}    Esc  {}\r",
            text.replace('\n', "\r\n"),
            super::observation::choices(locale, p, selected),
            tr!(locale, "confirm"),
            tr!(locale, "cancel")
        )?;
        loop {
            if signals.pending().next().is_some() {
                return Ok(None);
            }
            let typed = |limit: u16| -> io::Result<Vec<u8>> {
                let mut fds = [PollFd::new(stdin.as_fd(), PollFlags::POLLIN)];
                match poll(&mut fds, limit) {
                    // Resizing the window interrupts the wait, not the question.
                    Ok(0) | Err(nix::errno::Errno::EINTR) => return Ok(Vec::new()),
                    Ok(_) => {}
                    Err(e) => return Err(e.into()),
                }
                // Past the buffer of the standard input. It would hide the rest
                // of the keys from the next poll.
                let mut keys = [0; 64];
                let count = rustix::io::read(&stdin, &mut keys)?;
                Ok(if count == 0 {
                    vec![4]
                } else {
                    keys[..count].to_vec()
                })
            };
            let keys = typed(100)?;
            for (at, key) in keys.iter().enumerate() {
                match key {
                    3 | 4 => return Ok(None),
                    b'\r' | b'\n' => return Ok(Some(selected)),
                    b'1' | b'2' if p.session_choices.len() > 1 => {
                        selected = usize::from(key - b'1');
                        writeln!(
                            io::stdout(),
                            "{}\r",
                            super::observation::choices(locale, p, selected)
                        )?;
                    }
                    // An arrow begins like Esc, and its rest can come later.
                    27 if at + 1 == keys.len() && typed(50)?.is_empty() => return Ok(None),
                    27 => break,
                    _ => {}
                }
            }
        }
    })();
    termios::tcsetattr(io::stdin(), OptionalActions::Now, &saved).map_err(io_error)?;
    result.map_err(io_error)
}

struct Screen {
    display: Display,
    open: Open,
    ui: Browser,
    previous: Vec<String>,
    size: (u16, u16),
    start: Instant,
    receipts: usize,
    last: Option<(usize, usize, bool)>,
    color: bool,
    signals: Signals,
}

impl Screen {
    fn open(locale: &Locale, role: Mode, open: Open) -> Result<Self, Failure> {
        let driver = role != Mode::Watch;
        let signals = Signals::new([SIGINT, SIGTERM, SIGHUP]).map_err(io_error)?;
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
            display: Display::new(terminal, saved),
            open,
            ui: Browser {
                locale: locale.clone(),
                writable: driver,
                role,
                follow: true,
                track: true,
                ..Browser::default()
            },
            previous: Vec::new(),
            size: (0, 0),
            start: Instant::now(),
            receipts: 0,
            last: None,
            color: paint::colored(),
            signals,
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

    // A PTY may only accept a fraction of a frame. Drain it as soon as
    // space is available, without delaying input or restarting the clock.
    fn wait_for_input(&mut self, tick: usize) -> Result<(), Failure> {
        let deadline = (tick as u128 + 1) * paint::FRAME_MS;
        loop {
            let timeout = deadline.saturating_sub(self.start.elapsed().as_millis());
            if timeout == 0 {
                return Ok(());
            }
            if self.display.wait(timeout as u16).map_err(io_error)? {
                return Ok(());
            }
            if self.display.ready() && self.last.is_none() {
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
        let moving = live
            || tick < paint::INTRO
            || matches!(self.ui.page, Page::Session(_) | Page::Reading { .. });
        let stamp = (
            s.history.len(),
            if moving { tick } else { paint::INTRO },
            live,
        );

        // Finish a partial escape sequence before drawing another frame.
        // Skip stale frames but still handle keys and plan replacements.
        self.ui.layout(s)?;
        if matches!(self.ui.page, Page::Stop) && !s.can_stop(live) {
            self.ui.back();
            self.last = None;
        }
        let changed = self.ui.refresh_question(s, live);
        // Read ahead before showing a new confirmation. Bytes left behind
        // by a full read, or typed while output was blocked, predate it.
        let mut keys = [0; 512];
        let read = |keys: &mut [u8]| match rustix::io::read(io::stdin(), keys) {
            Err(rustix::io::Errno::INTR) => Ok(0),
            result => result.map_err(io_error),
        };
        let queued = if self.ui.confirming()
            && (changed || reset || self.last.is_none() || !self.display.ready())
        {
            read(&mut keys)?
        } else {
            0
        };
        self.display.flush().map_err(io_error)?;
        if self.display.ready() && (reset || self.last != Some(stamp)) {
            let mut output = Vec::new();
            if reset {
                output.extend_from_slice(b"\x1b[2J");
                self.previous.clear();
                self.size = (size.ws_col, size.ws_row);
                self.receipts = s.receipts.len();
                self.ui.reviewed = 0;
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

            self.display.send(output).map_err(io_error)?;
            self.previous = rows;
            self.last = Some(stamp);
        }

        if self.ui.role != Mode::Watch && !s.state.begun() {
            return Ok(true);
        }

        if queued == 0 && self.ui.role == Mode::Watch {
            self.wait_for_input(tick)?;
        }
        let n = if queued == 0 {
            read(&mut keys)?
        } else {
            queued
        };
        let mut shown = queued == 0 && self.display.ready() && self.last.is_some();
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
            let confirming =
                self.ui.confirming() && !matches!(self.ui.prompt, Some(Prompt::Command(_)));
            if confirming
                && (!shown || self.ui.more)
                && matches!(key, b'\r' | b'\n' | b'a' | b'r' | b':' | b'y')
            {
                continue;
            }
            if !self.ui.key(key, s, id, live, apply) {
                return Ok(false);
            }
            if self.ui.refresh_question(s, live) || !confirming && self.ui.confirming() {
                shown = false;
            }
            if matches!(self.ui.page, Page::Cancel)
                || self.ui.cleanup
                || self.ui.takeover.is_some()
                || matches!(self.ui.page, Page::Retry(..)) && key == b'R'
            {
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

        // The keys go first. A reply that comes after Esc or a stop is late.
        if matches!(self.ui.page, Page::Reading { .. }) && self.ui.escape == Escape::None {
            let stopped = self.ui.role != Mode::Watch
                && matches!(
                    s.state.mode(),
                    crate::app::Mode::Stopped | crate::app::Mode::Abandon
                );
            if stopped || self.signals.pending().next().is_some() {
                self.ui.back();
                self.last = None;
            } else if self.ui.receive(apply) {
                self.last = None;
            }
        }
        Ok(true)
    }
}

#[derive(Default)]
enum Page {
    #[default]
    Graph,
    Queue,
    Session(Box<session::Transcript>),
    Help,
    Stop,
    Cancel,
    Question(Option<String>),
    Error(String),
    Preview(String, Box<crate::app::queue::Add>, usize),
    Switch(String, Box<crate::app::control::SwitchRequest>, String),
    Reading {
        intake: Box<Intake>,
        revision: usize,
        back: Box<Page>,
    },
    Retry(Box<RetryProposal>, usize),
}

impl Page {
    // The page under a reading, which Esc returns to.
    fn shown(&self) -> &Self {
        match self {
            Self::Reading { back, .. } => back,
            page => page,
        }
    }

    fn shown_mut(&mut self) -> &mut Self {
        match self {
            Self::Reading { back, .. } => back,
            page => page,
        }
    }
}

enum Prompt {
    Command(usize),
    Text(String),
    Decision { approve: bool },
}

#[derive(Default, PartialEq)]
enum Escape {
    #[default]
    None,
    Start,
    Sequence,
}

enum Note {
    Answer(String),
    Info(String),
}

enum Takeover {
    Retry(Vec<String>),
    Resume { request: String, cursor: usize },
}

// The run, its records and receipts, the driver and the second of the clock.
type Stamp = (String, usize, usize, bool, u64);

#[derive(Default)]
struct Browser {
    locale: Locale,
    writable: bool,
    role: Mode,
    takeover: Option<Takeover>,
    cleanup: bool,
    follow: bool,
    track: bool,
    graphs: Vec<Graph>,
    voices: voice::Voices,
    summary: Option<(Stamp, crate::app::view::Summary)>,
    revision: Option<usize>,
    layout_groups: crate::app::Map<Option<usize>>,
    layout_nodes: Names,
    task: usize,
    queue_scroll: usize,
    return_to_queue: bool,
    page: Page,
    selected: String,
    folded: Names,
    scroll: usize,
    approval: Option<Approval>,
    reselect: bool,
    reviewed: usize,
    more: bool,
    prompt: Option<Prompt>,
    line: Vec<u8>,
    message: Option<Note>,
    escape: Escape,
}

impl Browser {
    fn confirming(&self) -> bool {
        matches!(self.page, Page::Stop | Page::Switch(..) | Page::Retry(..))
            || self.resume_cursor().is_some()
    }

    fn resume_cursor(&self) -> Option<usize> {
        self.approval.as_ref()?.resume
    }

    fn refresh_question(&mut self, s: &Session, live: bool) -> bool {
        if matches!(self.page, Page::Question(None)) && s.answerable() {
            self.page = Page::Question(s.state.requests().keys().next().cloned());
        }
        let mut next = None;
        if let Page::Question(Some(key)) = &self.page {
            if self.writable {
                next = s.approval(key, live);
            }
            if self.approval != next || !s.answerable() || !s.state.requests().contains_key(key) {
                self.prompt = None;
                self.line.clear();
            }
        }
        if self.approval == next {
            return false;
        }
        // An Enter prepared for an ordinary approval must never choose
        // continuation when the other questions disappear.
        self.reselect =
            matches!((&self.approval, &next), (Some(a), Some(b)) if a.request == b.request);
        if self.reselect {
            self.message = None;
        }
        self.approval = next;
        self.scroll = 0;
        self.reviewed = 0;
        true
    }

    fn layout(&mut self, s: &Session) -> Result<(), Failure> {
        let revision = s.plan.queue.as_ref().map(|q| q.revision);
        let groups: crate::app::Map<Option<usize>> = s
            .plan
            .nodes
            .iter()
            .filter_map(|(id, step)| {
                step.foreach
                    .as_ref()
                    .map(|g| (id.clone(), g.members.as_ref().map(Vec::len)))
            })
            .collect();
        let nodes: Names = s.plan.nodes.keys().cloned().collect();
        let first = self.graphs.is_empty() && self.revision.is_none();
        if !first
            && self.revision == revision
            && self.layout_groups == groups
            && self.layout_nodes == nodes
        {
            return Ok(());
        }

        let graphs =
            Graph::layout(&s.plan, &self.folded).map_err(|e| Failure::execution("watch", e))?;
        let current = self.graphs.get(self.task);
        let index = current.and_then(|g| graphs.iter().position(|next| next.id == g.id));

        if first
            && !self.follow
            && let Some(index) = graphs.iter().position(|g| g.steps.contains(&self.selected))
        {
            self.task = index;
            self.page = Page::Graph;
        } else if let (Some(previous), Some(index)) = (current, index)
            && previous.generation == graphs[index].generation
            && (!matches!(self.page.shown(), Page::Session(_))
                || graphs[index].steps.contains(&self.selected))
        {
            self.task = index;
        } else {
            // A replacement invalidates the old details, but keeps the job ID.
            self.prompt = None;
            self.line.clear();
            self.message = None;
            self.select_task(
                index.unwrap_or_else(|| self.task.min(graphs.len().saturating_sub(1))),
            );
            if revision.is_some() && (!first || graphs.len() != 1) {
                *self.page.shown_mut() = Page::Queue;
            }
        }

        self.revision = revision;
        self.layout_groups = groups;
        self.layout_nodes = nodes;
        self.graphs = graphs;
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

        self.track = false;
        if index != self.task && index < self.graphs.len() {
            self.select_task(index);
            self.message = None;
        }
    }

    fn back(&mut self) {
        if let Some(prompt) = self.prompt.take() {
            self.line.clear();
            if !matches!(prompt, Prompt::Decision { .. }) || self.resume_cursor().is_none() {
                return;
            }
        }
        self.page = match &mut self.page {
            Page::Reading { back, .. } => std::mem::take(&mut **back),
            Page::Graph | Page::Queue if self.revision.is_some() => Page::Queue,
            Page::Session(_) => Page::Graph,
            _ if self.return_to_queue || self.graphs.is_empty() => Page::Queue,
            _ => Page::Graph,
        };
        self.scroll = 0;
        self.message = None;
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

        match self.escape {
            Escape::Start if matches!(key, b'[' | b'O') => {
                self.escape = Escape::Sequence;
                return true;
            }
            Escape::Start => {
                self.escape = Escape::None;
                let cancel_input = self.prompt.is_some() && self.confirming();
                self.back();
                if cancel_input {
                    return true;
                }
            }
            Escape::Sequence => {
                if !(0x40..=0x7e).contains(&key) {
                    return true;
                }
                self.escape = Escape::None;
                key = match key {
                    b'A' if self.prompt.is_none() => b'k',
                    b'B' if self.prompt.is_none() => b'j',
                    // Right goes down to the step, left goes back up.
                    b'C' if matches!(self.page, Page::Queue | Page::Graph)
                        && self.prompt.is_none() =>
                    {
                        b'\r'
                    }
                    b'D' if self.prompt.is_none() => {
                        self.back();
                        return true;
                    }
                    _ => return true,
                };
            }
            Escape::None => {}
        }

        if matches!(self.page, Page::Reading { .. }) {
            return key != b'q';
        }

        let answering = matches!(key, b'\r' | b'\n') && matches!(self.page, Page::Question(_));
        if !self.writable
            && (answering || matches!(key, b'R' | b'p' | b's' | b'c' | b':' | b'a' | b'r'))
        {
            let note = tr!(self.locale, "Read only outside the project directory");
            self.message = Some(Note::Info(note));
            return true;
        }
        if self.prompt.is_some() {
            let decision = matches!(self.prompt, Some(Prompt::Decision { .. }));
            let empty = matches!(self.prompt, Some(Prompt::Text(_))) && self.line.is_empty();
            match key {
                b'\r' | b'\n' if empty => {}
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
                        .and_then(|line| self.parse(prompt, line, s, id));
                    match result {
                        Ok((Change::Switch { request, .. }, revision)) => {
                            match apply(
                                Change::Switch {
                                    request: request.clone(),
                                    preview: true,
                                    confirmation: None,
                                },
                                revision,
                            ) {
                                Ok(Reply::Switched(result)) => {
                                    let text = super::changes::switched(&self.locale, &result);
                                    self.page = Page::Switch(text, request, result.confirmation);
                                    self.reviewed = 0;
                                    self.scroll = 0;
                                    self.message = None;
                                }
                                other => self.result(other),
                            }
                        }
                        Ok((Change::Add { add, .. }, revision)) => {
                            self.add(add, true, revision, apply);
                        }
                        Ok((command, revision)) => self.result(apply(command, revision)),
                        Err(e) => self.result(Err(e)),
                    }
                }
                32.. if !decision => self.line.push(key),
                _ => {}
            }
            return true;
        }

        if matches!(self.page, Page::Stop) {
            match key {
                b'q' => return false,
                b'\r' | b'\n' => {
                    self.back();
                    self.result(apply(Change::Stop, 0));
                }
                b'j' | b'k' => return self.navigation(key, s, id, apply),
                _ => {}
            }
            return true;
        }
        if matches!(self.page, Page::Cancel) {
            if matches!(key, b'1' | b'2') {
                let clean = key == b'2';
                self.back();
                let result = apply(Change::Cancel { clean }, 0);
                self.cleanup = clean && result.is_ok();
                self.result(result);
            } else if key == b'q' {
                self.back();
            }
            return true;
        }
        if matches!(self.page, Page::Queue | Page::Graph) {
            self.return_to_queue = matches!(self.page, Page::Queue);
            if !live && !s.closed() && matches!(key, b'p' | b's' | b'c') {
                let command = match key {
                    b'c' => "cancel",
                    _ if s.state.mode() == crate::app::Mode::Abandon => "cancel",
                    b's' => "stop",
                    b'p' if s.state.mode() == crate::app::Mode::Normal => "pause",
                    _ => "resume",
                };
                self.message = Some(Note::Info(format!("ap {command} --run {id}")));
                return true;
            }
            if live && s.answerable() {
                use crate::app::Mode as RunMode;
                let action = match (key, s.state.mode()) {
                    (b'p', RunMode::Normal) => Change::Pause,
                    (b'p', RunMode::Paused) => Change::Resume,
                    (b's', _) if s.can_stop(live) => {
                        self.page = Page::Stop;
                        self.scroll = 0;
                        self.reviewed = 0;
                        self.message = None;
                        return true;
                    }
                    (b'c', _) => {
                        self.page = Page::Cancel;
                        self.scroll = 0;
                        self.message = None;
                        return true;
                    }
                    _ => return self.navigation(key, s, id, apply),
                };
                self.result(apply(action, 0));
                return true;
            }
        }
        self.navigation(key, s, id, apply)
    }

    fn navigation(
        &mut self,
        key: u8,
        s: &Session,
        id: &str,
        apply: &mut impl FnMut(Change, usize) -> Result<Reply, Failure>,
    ) -> bool {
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
                    Ok(Reply::Retry(p)) => {
                        self.reviewed = 0;
                        self.page = Page::Retry(p, 0);
                    }
                    Ok(Reply::Question(q)) => {
                        self.page = Page::Question(Some(q.request.request_id))
                    }
                    other => self.result(other),
                }
            }
            b'1' | b'2' if let Page::Retry(p, selected) = &mut self.page => {
                if p.session_choices.len() > 1 {
                    *selected = usize::from(key - b'1');
                }
            }
            b'\r' | b'\n' if let Page::Retry(p, selected) = &self.page => {
                if self.role == Mode::Watch {
                    self.takeover = Some(Takeover::Retry(super::observation::confirm_args(
                        p, id, *selected,
                    )));
                    self.back();
                } else {
                    let cmd = p.confirm(*selected);
                    self.back();
                    self.result(apply(cmd, 0));
                }
            }
            b'y' if let Page::Switch(_, request, token) = &self.page => {
                let cmd = Change::Switch {
                    request: request.clone(),
                    preview: false,
                    confirmation: Some(token.clone()),
                };
                self.back();
                self.result(apply(cmd, 0));
            }
            b'y' if let Page::Preview(_, add, revision) = &self.page => {
                let (add, revision) = (*add.clone(), *revision);
                self.add(add, false, revision, apply);
            }
            b'q' => return false,
            b'j' | b'k' if matches!(self.page, Page::Queue) => self.adjacent_task(key == b'j'),
            b'\r' | b'\n' if matches!(self.page, Page::Queue) && !self.graphs.is_empty() => {
                self.page = Page::Graph;
                self.follow = true;
                self.track = false;
                self.scroll = 0;
                self.message = None;
            }
            b'\r' | b'\n' if let Page::Question(Some(request)) = &self.page => {
                if let Some(shown) = &self.approval
                    && shown.resume.is_some()
                    && !self.reselect
                {
                    self.result(apply(
                        Change::Decide {
                            shown: shown.clone(),
                            approve: true,
                        },
                        0,
                    ));
                } else if s
                    .show(request)
                    .is_some_and(|q| matches!(q.request.kind, crate::app::RequestKind::Question))
                {
                    self.prompt = Some(Prompt::Text(request.clone()));
                }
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
                    self.track = false;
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
            b'\r' | b'\n' if matches!(self.page, Page::Graph) && !self.selected.is_empty() => {
                self.follow = false;
                self.track = false;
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
            b':' => {
                self.prompt = Some(Prompt::Command(
                    s.plan.queue.as_ref().map_or(0, |q| q.revision),
                ))
            }
            b'a' | b'r' => {
                if self.approval.is_some() {
                    self.scroll = 0;
                    self.prompt = Some(Prompt::Decision {
                        approve: key == b'a',
                    });
                }
            }
            _ => {
                self.page = match key {
                    b'g' if !self.graphs.is_empty() => {
                        self.follow = true;
                        self.track = true;
                        Page::Graph
                    }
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

    fn add(
        &mut self,
        add: crate::app::queue::Add,
        preview: bool,
        revision: usize,
        apply: &mut impl FnMut(Change, usize) -> Result<Reply, Failure>,
    ) {
        let change = Change::Add {
            add: add.clone(),
            preview,
        };
        match apply(change, revision) {
            Ok(Reply::Reading(intake)) => {
                self.page = Page::Reading {
                    intake,
                    revision,
                    back: Box::new(std::mem::take(&mut self.page)),
                };
                self.scroll = 0;
                self.message = None;
            }
            result => self.added(add, revision, result),
        }
    }

    // True when the source has answered and the page has changed.
    fn receive(&mut self, apply: &mut impl FnMut(Change, usize) -> Result<Reply, Failure>) -> bool {
        let Page::Reading { intake, .. } = &mut self.page else {
            return false;
        };
        match intake.poll() {
            Ok(false) => return false,
            Err(e) => self.result(Err(e.into())),
            Ok(true) => {
                let Page::Reading {
                    intake, revision, ..
                } = std::mem::replace(&mut self.page, Page::Queue)
                else {
                    unreachable!()
                };
                let add = intake.add.clone();
                let result = apply(Change::Import(intake), revision);
                self.added(add, revision, result);
            }
        }
        true
    }

    fn added(
        &mut self,
        mut add: crate::app::queue::Add,
        revision: usize,
        result: Result<Reply, Failure>,
    ) {
        if let Ok(Reply::Edited(change)) = &result
            && let Some(token) = change.confirmation()
        {
            add.confirmation = Some(token.into());
            let text = super::changes::revision(&self.locale, change);
            self.page = Page::Preview(text, Box::new(add), revision);
            self.scroll = 0;
            self.message = None;
            return;
        }
        self.page = Page::Queue;
        self.result(result);
    }

    fn result(&mut self, result: Result<Reply, Failure>) {
        self.message = match result {
            Ok(Reply::Continue { request, cursor }) => {
                self.takeover = Some(Takeover::Resume { request, cursor });
                None
            }
            Ok(Reply::Answer(request, _)) => {
                self.back();
                self.follow = true;
                Some(Note::Answer(request))
            }
            Ok(Reply::Switched(result)) => Some(Note::Info(if result.recorded {
                tr!(self.locale, "Agent switch recorded")
            } else {
                tr!(self.locale, "No new switch recorded")
            })),
            Ok(Reply::Edited(change)) => Some(Note::Info(tr!(
                self.locale,
                "The queue is updated · version {n}",
                n = change.after().revision
            ))),
            Ok(_) => None,
            Err(e) if e.code == "stale_request" && matches!(self.page, Page::Question(Some(_))) => {
                Some(Note::Info(self.locale.text(&e.message)))
            }
            Err(e) => {
                self.scroll = 0;
                let text = self.locale.text(&e.message);
                self.page = Page::Error(format!("{} · {text}", e.code));
                None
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
        use crate::app::Answer;
        let (request, answer) = match prompt {
            Prompt::Text(request) => (request, Answer::Text(line.into())),
            Prompt::Decision { approve } => {
                let shown = self.approval.clone().ok_or_else(Failure::stale)?;
                return Ok((Change::Decide { shown, approve }, 0));
            }
            Prompt::Command(revision) => return self.command(revision, line, s, id),
        };
        Ok((
            Change::Answer {
                request,
                read: Box::new(move || Ok(answer)),
            },
            0,
        ))
    }

    fn command(
        &self,
        revision: usize,
        line: &str,
        s: &Session,
        id: &str,
    ) -> Result<(Change, usize), Failure> {
        let args =
            shlex::split(line).ok_or_else(|| Failure::request(msg!("A quote is not closed")))?;
        let mut argv: Vec<_> = std::iter::once("autopilot".into())
            .chain(args.into_iter().map(std::ffi::OsString::from))
            .collect();
        // The prompt accepts changes and answers only. It has no simulation menu.
        let mut cmd = super::help::parse(&self.locale, &mut argv, &[])
            .map_err(|e| Failure::syntax(line.split_whitespace().next().unwrap_or(""), &argv, e))?
            .command;
        match &mut cmd {
            Command::Saved(Control::Switch { run, .. })
                if run.as_deref().is_none_or(|r| r == id) => {}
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
                    return Err(Failure::request(msg!(
                        "Press Enter to answer or give --file PATH"
                    )));
                }
                *run = Some(id.into());
            }
            _ => return Err(Failure::request(msg!("See autopilot get watch"))),
        }
        Ok((cmd.change()?.1, revision))
    }
}
