use std::fmt::Write;

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

// Indexed colours read on dark and light themes. The default foreground stays
// the main text colour, so the screen follows the terminal palette.
pub(super) const PLAIN: &str = "0";
pub(super) const BOLD: &str = "1";
pub(super) const MUTED: &str = "38;5;245";
pub(super) const FAINT: &str = "38;5;240";
pub(super) const ORANGE: &str = "38;5;202";
pub(super) const STRONG: &str = "1;38;5;202";
pub(super) const GOLD: &str = "38;5;214";
pub(super) const SPARK: &str = "38;5;221";
pub(super) const GREEN: &str = "38;5;36";
pub(super) const RED: &str = "38;5;203";
pub(super) const BLUE: &str = "38;5;75";
pub(super) const VIOLET: &str = "38;5;141";

pub(in crate::cli) fn colored() -> bool {
    std::env::var_os("NO_COLOR").is_none_or(|s| s.is_empty())
}

pub(super) fn clean(text: &str) -> String {
    crate::cli::observation::visible(text)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn cut(text: &str, width: usize) -> usize {
    let mut used = 0;
    for (i, c) in text.char_indices() {
        used += c.width().unwrap_or_default();
        if used > width {
            return i;
        }
    }
    text.len()
}

pub(in crate::cli) fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for raw in text.split('\n') {
        let line = clean(raw);
        let mut rest = line.as_str();
        while !rest.is_empty() {
            let end = cut(rest, width);
            if end == 0 || end == rest.len() {
                break;
            }

            let split = rest[..end]
                .rfind(' ')
                .filter(|i| *i > end / 2)
                .unwrap_or(end);
            lines.push(rest[..split].to_owned());
            rest = rest[split..].trim_start();
        }
        lines.push(rest.into());
    }
    lines
}

#[derive(Clone, Copy)]
pub(super) struct Canvas {
    pub width: usize,
    pub height: usize,
    pub color: bool,
}

impl Canvas {
    // The terminal outside the screen. Two columns on the right stay free.
    pub fn terminal() -> Self {
        let size = rustix::termios::tcgetwinsize(std::io::stdout());
        let cols = size.map_or(0, |s| usize::from(s.ws_col));
        Self {
            width: if cols == 0 {
                78
            } else {
                cols.saturating_sub(2).max(1)
            },
            height: 24,
            color: colored(),
        }
    }

    pub fn line(self) -> Line {
        Line {
            text: String::new(),
            left: self.width,
            color: self.color,
        }
    }
}

pub(super) struct Line {
    text: String,
    pub left: usize,
    color: bool,
}

impl Line {
    pub fn spaces(&mut self, count: usize) {
        let n = count.min(self.left);
        self.text.extend(std::iter::repeat_n(' ', n));
        self.left -= n;
    }

    pub fn put(&mut self, style: &str, text: &str) {
        if self.left == 0 || text.is_empty() {
            return;
        }

        let text = clean(text);
        let truncated = text.width() > self.left;
        let end = if truncated {
            cut(&text, self.left - 1)
        } else {
            text.len()
        };
        let s = &text[..end];

        if self.color && style != PLAIN {
            write!(self.text, "\x1b[{style}m").unwrap();
        }
        self.text.push_str(s);
        if truncated {
            self.text.push('…');
        }
        if self.color && style != PLAIN {
            self.text.push_str("\x1b[0m");
        }
        self.left = self.left.saturating_sub(s.width() + usize::from(truncated));
    }

    // Fills exactly `width` cells, truncating whatever `fill` writes.
    pub fn cell(&mut self, width: usize, fill: impl FnOnce(&mut Line)) {
        let extra = self.left.saturating_sub(width);
        self.left -= extra;
        fill(self);
        self.spaces(self.left);
        self.left = extra;
    }

    pub fn column(&mut self, width: usize, style: &str, text: &str) {
        self.cell(width, |line| line.put(style, text));
    }

    // Keeps a right-aligned block intact and gives the rest of the line to
    // `fill`, two cells apart. A block that leaves no room for the left side
    // is dropped.
    pub fn sides(&mut self, right: &[(&str, &str)], fill: impl FnOnce(&mut Line)) {
        let width: usize = right.iter().map(|(_, text)| text.width()).sum();
        if width + 12 > self.left {
            fill(self);
            return;
        }

        self.cell(self.left - width, |line| {
            let gap = if width > 0 { 2 } else { 0 };
            line.cell(line.left - gap, fill);
        });
        for (style, text) in right {
            self.put(style, text);
        }
    }

    pub fn finish(self) -> String {
        self.text
    }
}

// The mark from docs/assets/logo.svg, two pixels per character cell. A cell is
// a little taller than two columns, so a round mark takes fewer rows of pixels.
// `#` is the body, `o` the signal dot. Digits and `a` trace the cut-out graph:
// the frame at which a passing signal reaches that pixel.
const MARK: [&str; 10] = [
    "..###3###..",
    ".####4####.",
    "####556####",
    "##34###788#",
    "012####9ooa",
    "012####9ooa",
    "##34###788#",
    "####556####",
    ".#########.",
    "..#######..",
];

pub(super) const LOGO_WIDTH: usize = 11;
pub(super) const LOGO_ROWS: usize = MARK.len() / 2;

// Frames of 80 ms. The intro paints the mark along its diagonal, then the
// signal enters on the left, forks around the graph and joins at the dot.
pub(super) const FRAME_MS: u128 = 80;
pub(super) const INTRO: usize = 13;
const CYCLE: usize = 26;
const TRAIL: [u8; 5] = [229, 221, 214, 208, 166];
const FLARE: [u8; 5] = [229, 221, 214, 208, 202];
const PULSE: [u8; 8] = [202, 208, 214, 220, 220, 214, 208, 202];

#[derive(Clone, Copy)]
pub(super) enum Motion {
    Intro(usize),
    Flow(usize),
    Pulse(usize),
    Still(u8),
}

#[derive(Clone, Copy, PartialEq)]
enum Ink {
    Body,
    Tint(u8),
}

fn pixel(x: usize, y: usize, motion: Motion) -> Option<Ink> {
    let cell = MARK[y].as_bytes()[x];
    let tint = |palette: &[u8], age: usize| palette.get(age).map(|&n| Ink::Tint(n));

    match (cell, motion) {
        (b'.', _) => None,
        (b'#' | b'o', Motion::Intro(frame)) => {
            let front = 2 * frame;
            let depth = x + y;
            if depth > front {
                None
            } else if cell == b'o' {
                Some(tint(&FLARE, (front - depth) / 2).unwrap_or(Ink::Tint(202)))
            } else {
                Some(tint(&TRAIL[..3], front - depth).unwrap_or(Ink::Body))
            }
        }
        (b'#', _) => Some(Ink::Body),
        (b'o', Motion::Flow(frame)) => {
            let age = (frame % CYCLE).checked_sub(9);
            Some(age.and_then(|n| tint(&FLARE, n)).unwrap_or(Ink::Tint(202)))
        }
        (b'o', Motion::Pulse(frame)) => Some(Ink::Tint(PULSE[frame / 2 % PULSE.len()])),
        (b'o', Motion::Still(n)) => Some(Ink::Tint(n)),
        (step, Motion::Flow(frame)) => {
            let at = (step as char).to_digit(11)? as usize;
            (frame % CYCLE)
                .checked_sub(at)
                .and_then(|age| tint(&TRAIL, age))
        }
        _ => None,
    }
}

pub(super) fn logo(line: &mut Line, row: usize, motion: Motion) {
    let motion = if line.color { motion } else { Motion::Still(0) };

    for x in 0..LOGO_WIDTH {
        let top = pixel(x, 2 * row, motion);
        let bottom = pixel(x, 2 * row + 1, motion);
        let fg = |ink| match ink {
            Ink::Body => PLAIN.to_owned(),
            Ink::Tint(n) => format!("38;5;{n}"),
        };

        match (top, bottom) {
            (None, None) => line.spaces(1),
            (Some(ink), None) => line.put(&fg(ink), "▀"),
            (None, Some(ink)) => line.put(&fg(ink), "▄"),
            (Some(a), Some(b)) if a == b || !line.color => line.put(&fg(a), "█"),
            (Some(Ink::Body), Some(Ink::Tint(n))) => line.put(&format!("48;5;{n}"), "▀"),
            (Some(Ink::Tint(n)), Some(Ink::Body)) => line.put(&format!("48;5;{n}"), "▄"),
            (Some(Ink::Tint(a)), Some(Ink::Tint(b))) => {
                line.put(&format!("38;5;{a};48;5;{b}"), "▀")
            }
            (Some(Ink::Body), Some(Ink::Body)) => unreachable!(),
        }
    }
}
