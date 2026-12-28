//! One stretch of tool activity between messages in a single attempt.
use std::collections::BTreeMap;

use super::preview;
use crate::locale::{Locale, tr};
use crate::message::{Message, msg};

#[derive(Clone, Copy)]
struct Tool<'a> {
    name: &'a str,
    target: &'a str,
}

impl Tool<'_> {
    fn title(self, locale: &Locale) -> String {
        let name = match self.name {
            "Bash" | "run_command" => tr!(locale, "Run command"),
            "read_file" | "Read" => tr!(locale, "Read file"),
            "Grep" | "Glob" | "grep_search" => tr!(locale, "Search"),
            "write_file" | "Write" => tr!(locale, "Write file"),
            "Edit" | "edit_file" | "update" => tr!(locale, "Edit file"),
            "add" => tr!(locale, "Add file"),
            "delete" => tr!(locale, "Delete file"),
            other => other.into(),
        };
        preview::tool(locale, format!("{name} {}", self.target).trim_end())
    }
}

#[derive(Default)]
pub(super) struct Actions<'a> {
    pending: BTreeMap<&'a str, Tool<'a>>,
    commands: usize,
    reads: usize,
    searches: usize,
    edits: usize,
    other: usize,
    errors: usize,
    single: Option<Tool<'a>>,
    last_error: Option<Tool<'a>>,
}

impl<'a> Actions<'a> {
    pub fn start(&mut self, id: Option<&'a str>, name: &'a str, target: &'a str) {
        let count = match name {
            "$" | "Bash" | "run_command" => &mut self.commands,
            "read_file" | "Read" => &mut self.reads,
            "Grep" | "Glob" | "grep_search" => &mut self.searches,
            "write_file" | "Write" | "Edit" | "edit_file" | "update" | "add" | "delete" => {
                &mut self.edits
            }
            _ => &mut self.other,
        };
        let tool = Tool { name, target };
        // Some streams announce the same call as pending and then running.
        if let Some(id) = id
            && self.pending.insert(id, tool).is_some()
        {
            return;
        }
        *count += 1;
        self.single = Some(tool);
    }

    pub fn finish(&mut self, id: Option<&str>, success: Option<bool>) {
        let tool = match id {
            Some(key) => self.pending.remove(key),
            None => {
                // An unkeyed result makes the set of active calls ambiguous.
                self.pending.clear();
                None
            }
        };
        // The start can be outside the visible window. Never invent a call
        // from output or attribute its failure to the most recent start.
        if success == Some(false) {
            self.errors += 1;
            self.last_error = tool;
        }
    }

    pub fn errors(&self) -> usize {
        self.errors
    }

    pub fn summary(&self, locale: &Locale) -> String {
        let counts = [
            (
                self.reads,
                msg!("{n} file read" | "{n} file reads", n = self.reads),
            ),
            (
                self.searches,
                msg!("{n} search" | "{n} searches", n = self.searches),
            ),
            (
                self.commands,
                msg!("{n} command" | "{n} commands", n = self.commands),
            ),
            (self.edits, msg!("{n} edit" | "{n} edits", n = self.edits)),
            (self.other, msg!("{n} call" | "{n} calls", n = self.other)),
            (
                self.errors,
                msg!("{n} error" | "{n} errors", n = self.errors),
            ),
        ];
        let parts: Vec<_> = counts
            .into_iter()
            .filter(|(n, _)| *n > 0)
            .map(|(_, text)| text)
            .collect();
        if parts.is_empty() {
            return tr!(locale, "Results of earlier actions");
        }
        locale.text(&Message::joined(" · ", parts))
    }

    pub fn detail(&self, locale: &Locale, live: bool) -> Option<String> {
        if live && self.pending.len() == 1 {
            return self
                .pending
                .values()
                .next()
                .map(|tool| tr!(locale, "Now  {tool}", tool = tool.title(locale)));
        }
        if let Some(tool) = self.last_error {
            return Some(format!("× {}", tool.title(locale)));
        }
        if self.reads + self.searches + self.commands + self.edits + self.other == 1 {
            return self
                .single
                .filter(|tool| !tool.target.is_empty())
                .map(|tool| tool.title(locale));
        }
        None
    }
}
