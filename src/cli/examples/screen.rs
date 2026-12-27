use crate::app::Error;
use crate::cli::terminal::{Display, terminal};
use crate::cli::watch::paint::{colored, wrap};
use nix::poll::{PollFd, PollFlags, poll};
use rustix::termios::{self, OptionalActions};
use std::io;
use std::os::fd::AsFd;
use std::sync::atomic::{AtomicBool, Ordering};
use unicode_width::UnicodeWidthStr;

pub(super) struct Screen<'a> {
    display: Display,
    stopped: &'a AtomicBool,
    pub scroll: usize,
    pub follow: bool,
    last: String,
}

#[derive(PartialEq)]
pub(super) enum Key {
    PageUp,
    PageDown,
    Up,
    Down,
    Enter,
    Esc,
    Delete,
    Char(char),
    Refresh,
}

fn byte(timeout: u16) -> io::Result<Option<u8>> {
    let input = io::stdin();
    let mut fds = [PollFd::new(input.as_fd(), PollFlags::POLLIN)];
    match poll(&mut fds, timeout) {
        Ok(0) | Err(nix::errno::Errno::EINTR) => Ok(None),
        Ok(_) => {
            let mut b = [0];
            if rustix::io::read(input, &mut b)? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            Ok(Some(b[0]))
        }
        Err(e) => Err(e.into()),
    }
}

fn read() -> io::Result<Key> {
    Ok(match byte(400)? {
        None => Key::Refresh,
        Some(13 | 10) => Key::Enter,
        Some(8 | 127) => Key::Delete,
        Some(27) => match byte(30)? {
            Some(b'[' | b'O') => match byte(30)? {
                Some(b'A') => Key::Up,
                Some(b'B') => Key::Down,
                Some(n @ (b'5' | b'6')) if byte(30)? == Some(b'~') => {
                    if n == b'5' {
                        Key::PageUp
                    } else {
                        Key::PageDown
                    }
                }
                Some(b'D') => Key::Esc,
                _ => Key::Refresh,
            },
            _ => Key::Esc,
        },
        Some(first) => {
            let mut bytes = vec![first];
            while bytes.len() < 4 && std::str::from_utf8(&bytes).is_err() {
                let Some(next) = byte(30)? else { break };
                bytes.push(next);
            }
            std::str::from_utf8(&bytes)
                .ok()
                .and_then(|s| s.chars().next())
                .map_or(Key::Refresh, Key::Char)
        }
    })
}

// Keep each key with its label when a narrow terminal needs another row.
fn controls(hints: &str, width: usize) -> Vec<String> {
    let mut rows = Vec::new();
    for line in hints.lines() {
        let mut row = String::new();
        for label in line.split("   ") {
            if !row.is_empty() {
                if row.width() + 3 + label.width() > width {
                    rows.extend(wrap(&row, width));
                    row.clear();
                } else {
                    row.push_str("   ");
                }
            }
            row.push_str(label);
        }
        rows.extend(wrap(&row, width));
    }
    rows
}

impl<'a> Screen<'a> {
    pub fn open(stopped: &'a AtomicBool) -> Result<Self, Error> {
        let output = terminal().map_err(Error::io)?;
        let saved = termios::tcgetattr(io::stdin()).map_err(|e| Error::io(e.into()))?;
        let mut raw = saved.clone();
        raw.make_raw();
        termios::tcsetattr(io::stdin(), OptionalActions::Now, &raw)
            .map_err(|e| Error::io(e.into()))?;
        Ok(Self {
            display: Display::new(output, saved),
            stopped,
            scroll: 0,
            follow: true,
            last: String::new(),
        })
    }

    pub fn columns() -> Result<usize, Error> {
        termios::tcgetwinsize(io::stdout())
            .map(|s| usize::from(s.ws_col))
            .map_err(|e| Error::io(e.into()))
    }

    pub fn key(
        &mut self,
        heading: &str,
        text: &str,
        hints: &str,
        select: bool,
    ) -> Result<Key, Error> {
        let size = termios::tcgetwinsize(io::stdout()).map_err(|e| Error::io(e.into()))?;
        let width = usize::from(size.ws_col).saturating_sub(3).max(2);
        let height = usize::from(size.ws_row).max(3);
        let mut header = wrap(heading, width);
        let mut footer = controls(hints, width);
        let mut body = wrap(text, width);
        if select && header.len() + footer.len() + body.len() > height {
            footer.push("↕ PgUp/PgDn".into());
        }
        if header.len() + footer.len() + 1 >= height {
            header.truncate(1);
            body.append(&mut footer);
            footer.push("↕ PgUp/PgDn".into());
        }
        let room = height - header.len() - footer.len();
        if select
            && self.follow
            && let Some(selected) = body.iter().position(|line| line.starts_with("› "))
        {
            let end = (selected + 2.min(room)).min(body.len());
            if selected < self.scroll {
                self.scroll = if selected <= 1 { 0 } else { selected };
            } else if end > self.scroll + room {
                self.scroll = end.saturating_sub(room);
            }
        }
        let max = body.len().saturating_sub(room);
        self.scroll = self.scroll.min(max);
        let skip = self.scroll;
        let mut frame = String::from("\x1b[H\x1b[2J");
        let color = colored();
        let mut row = 0;
        let mut line = |s: &str, style: &str| {
            row += 1;
            frame.push_str(&format!("\x1b[{row};2H\x1b[{style}m{s}\x1b[0m"));
        };
        for s in &header {
            line(s, if color { "1;38;5;202" } else { "1" });
        }
        for i in 0..room {
            let s = body.get(i + skip).map_or("", String::as_str);
            let style = if select && s.starts_with("› ") {
                if color { "1;38;5;232;48;5;221" } else { "1;7" }
            } else {
                "0"
            };
            line(s, style);
        }
        for s in &footer {
            line(s, "1");
        }
        if max > 0 {
            let mark = if skip == 0 {
                "↓"
            } else if skip == max {
                "↑"
            } else {
                "↕"
            };
            frame.push_str(&format!("\x1b[1;{}H{mark}", width + 2));
        }
        self.display.flush().map_err(Error::io)?;
        if self.last != frame && self.display.ready() {
            self.display
                .send(frame.as_bytes().to_vec())
                .map_err(Error::io)?;
            self.last = frame;
        }
        while !self.display.ready() && !self.stopped.load(Ordering::Relaxed) {
            if self.display.wait(400).map_err(Error::io)? {
                break;
            }
        }
        if self.stopped.load(Ordering::Relaxed) {
            return Err(Error::Interrupted);
        }
        let key = read().map_err(Error::io)?;
        self.display.flush().map_err(Error::io)?;
        match key {
            Key::Char('\x03') => {
                self.stopped.store(true, Ordering::Relaxed);
                return Err(Error::Interrupted);
            }
            Key::Char('q') | Key::Esc => return Ok(key),
            Key::Enter if !self.display.ready() => return Ok(Key::Refresh),
            Key::Up if !select => self.scroll = skip.saturating_sub(1),
            Key::Down if !select => self.scroll = (skip + 1).min(max),
            Key::PageUp => {
                self.follow = false;
                self.scroll = skip.saturating_sub(room);
            }
            Key::PageDown => {
                self.follow = false;
                self.scroll = (skip + room).min(max);
            }
            _ => return Ok(key),
        }
        Ok(Key::Refresh)
    }
}
