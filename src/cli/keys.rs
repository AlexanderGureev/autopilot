// The short labels also drive the footer. The expanded table is checked
// against the guide and used in both help and the interactive display.
use crate::locale::{Locale, tr};
use crate::message::{Message, msg};

pub(super) struct Key(pub &'static str, Message, Message);

impl Key {
    pub fn label(&self, locale: &Locale) -> String {
        locale.text(&self.1)
    }

    pub fn purpose(&self, locale: &Locale) -> String {
        locale.text(&self.2)
    }
}

pub(super) const SELECT: Key = Key(
    "↑↓",
    msg!("Select"),
    msg!("Select a job or a step, scroll the text"),
);
pub(super) const OPEN: Key = Key(
    "Enter",
    msg!("Open"),
    msg!(
        "Open the graph of a job, then the session of a step. On a group, collapse or expand it. Also →"
    ),
);
pub(super) const BACK: Key = Key(
    "Esc",
    msg!("Back"),
    msg!("Go one level up, cancel the input or the reading of a source. Also ←"),
);
pub(super) const LOCATE: Key = Key(
    "g",
    msg!("Now"),
    msg!("Go to the active step and follow it"),
);
pub(super) const QUESTION: Key = Key(
    "?",
    msg!("Reply"),
    msg!("Open the question, again for the next one"),
);
pub(super) const TOOLS: Key = Key(
    "Enter",
    msg!("Details"),
    msg!("In an agent session show or hide single calls"),
);
pub(super) const PREVIOUS: Key = Key(
    "[ ]",
    msg!("Attempt"),
    msg!("In a session choose a neighbouring attempt"),
);
pub(super) const FOLLOW: Key = Key(
    "G",
    msg!("To the end"),
    msg!("In a session return to the end of the last attempt"),
);
pub(super) const HELP: Key = Key("h", msg!("Help"), msg!("Open the help"));
pub(super) const REPLY: Key = Key(
    "Enter",
    msg!("Reply"),
    msg!("Type and send an answer, or confirm one retry with resume when offered"),
);
pub(super) const APPROVE: Key = Key(
    "a",
    msg!("Approve"),
    msg!("Select approval, including resume if shown. Enter confirms"),
);
pub(super) const REJECT: Key = Key(
    "r",
    msg!("Reject"),
    msg!("Reject the version shown. Enter confirms"),
);
pub(super) const PAUSE: Key = Key(
    "p",
    msg!("Pause"),
    msg!("Suspend or continue the dispatch of new steps"),
);
pub(super) const INTERRUPT: Key = Key(
    "s",
    msg!("Stop"),
    msg!("Review a stop. Enter interrupts current steps, Esc goes back"),
);
pub(super) const CANCEL: Key = Key(
    "c",
    msg!("Cancel"),
    msg!("Choose permanent cancellation with or without cleanup"),
);
pub(super) const RETRY: Key = Key(
    "R",
    msg!("Retry"),
    msg!(
        "Open the step’s question or retry proposal. Choose a session with 1 or 2, then press Enter to confirm"
    ),
);
pub(super) const COMMAND: Key = Key(
    ":",
    msg!("Command"),
    msg!("Enter switch, a queue command or a file answer"),
);
pub(super) const CONFIRM: Key = Key(
    "y",
    msg!("Confirm"),
    msg!("Confirm the previewed addition or switch"),
);
pub(super) const SUBMIT: Key = Key(
    "Enter",
    msg!("Send"),
    msg!("Send the answer or the command"),
);
pub(super) const STOP: Key = Key("Ctrl+C", msg!("Stop"), msg!("Stop with a chance to resume"));
pub(super) const DETACH: Key = Key(
    "q",
    msg!("Detach"),
    msg!("Continue in the background and free the terminal. Return to the view with ap watch"),
);
pub(super) const CLOSE: Key = Key(
    "q",
    msg!("Quit"),
    msg!("Close the view. For an observer Ctrl+C also leaves the work active"),
);

pub(super) const VIEW: &[Key] = &[
    SELECT, OPEN, BACK, LOCATE, QUESTION, TOOLS, PREVIOUS, FOLLOW, HELP,
];
pub(super) const CONTROL: &[Key] = &[
    REPLY, APPROVE, REJECT, PAUSE, INTERRUPT, CANCEL, RETRY, COMMAND,
];
pub(super) const QUEUE: &[Key] = &[
    Key(
        ":add 010",
        msg!("Add"),
        msg!("Preview an addition, jobs may be dispatched at once"),
    ),
    CONFIRM,
    Key(
        ":move J2 --first",
        msg!("Raise"),
        msg!("Raise the priority"),
    ),
    Key(
        ":remove J2",
        msg!("Remove"),
        msg!("Remove a job without consumers"),
    ),
    Key(
        ":answer ID --file PATH",
        msg!("Reply"),
        msg!("Answer an open question from a file"),
    ),
];
pub(super) const DRIVER: &[Key] = &[STOP, DETACH];
pub(super) const WATCH: &[Key] = &[CLOSE];

pub(super) fn table(locale: &Locale) -> String {
    let mut rows = Vec::new();
    for (mode, bindings) in [
        (tr!(locale, "View"), VIEW),
        (tr!(locale, "Control from the project"), CONTROL),
        (tr!(locale, "Commands"), QUEUE),
        (tr!(locale, "Driver"), DRIVER),
        (tr!(locale, "Observer"), WATCH),
    ] {
        for k in bindings {
            rows.push(format!("| {mode} | `{}` | {} |", k.0, k.purpose(locale)));
        }
    }
    rows.join("\n")
}
