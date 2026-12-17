use super::paint::{BOLD, Line, MUTED};

// Marks that the agent CLIs show in their own terminal screens: the spark of
// Claude Code and the prompt of Codex CLI. Both render at text size in any
// monospace font. Executors without a mark keep their plain name.
pub(super) struct Mark {
    // The first frame stands still. All of them cycle while the agent works.
    frames: &'static [&'static str],
    // Frames of 80 ms per step of the cycle.
    pace: usize,
    // A brand colour. None follows the terminal foreground.
    color: Option<u8>,
}

static CLAUDE: Mark = Mark {
    frames: &["✻", "✽", "✻", "✶", "✢", "✶"],
    pace: 2,
    color: Some(173),
};

static CODEX: Mark = Mark {
    frames: &[">_", "> "],
    pace: 6,
    color: None,
};

// Every mark takes the same slot, so the names after it line up.
pub(super) const SLOT: usize = 3;

pub(super) fn mark(executor: &str) -> Option<&'static Mark> {
    match executor {
        "claude" => Some(&CLAUDE),
        "codex" => Some(&CODEX),
        _ => None,
    }
}

impl Mark {
    pub fn put(&self, line: &mut Line, working: Option<usize>, quiet: bool) {
        let frame = working.map_or(0, |tick| tick / self.pace % self.frames.len());
        let style = match self.color {
            Some(n) => format!("38;5;{n}"),
            None if quiet => MUTED.to_owned(),
            None => BOLD.to_owned(),
        };

        line.cell(SLOT, |cell| cell.put(&style, self.frames[frame]));
    }

    // The agent name takes the brand colour while the agent is in focus.
    pub fn style(&self) -> String {
        self.color.map_or(BOLD.to_owned(), |n| format!("38;5;{n}"))
    }
}
