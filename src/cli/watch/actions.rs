//! One stretch of tool activity between messages in a single attempt.
use std::collections::BTreeMap;

use super::preview;

#[derive(Clone, Copy)]
struct Tool<'a> {
    name: &'a str,
    target: &'a str,
}

impl Tool<'_> {
    fn title(self) -> String {
        preview::tool(format!("{} {}", self.name, self.target).trim_end())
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
        let (count, name) = match name {
            "$" => (&mut self.commands, "$"),
            "Bash" | "run_command" => (&mut self.commands, "Запуск команды"),
            "read_file" | "Read" => (&mut self.reads, "Чтение файла"),
            "Grep" | "Glob" | "grep_search" => (&mut self.searches, "Поиск"),
            "write_file" | "Write" => (&mut self.edits, "Запись файла"),
            "Edit" | "update" => (&mut self.edits, "Изменение файла"),
            "add" => (&mut self.edits, "Добавление файла"),
            "delete" => (&mut self.edits, "Удаление файла"),
            other => (&mut self.other, other),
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

    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        for (n, forms) in [
            (
                self.reads,
                ["чтение файла", "чтения файлов", "чтений файлов"],
            ),
            (self.searches, ["поиск", "поиска", "поисков"]),
            (self.commands, ["команда", "команды", "команд"]),
            (self.edits, ["правка", "правки", "правок"]),
            (self.other, ["вызов", "вызова", "вызовов"]),
            (self.errors, ["ошибка", "ошибки", "ошибок"]),
        ] {
            if n == 0 {
                continue;
            }
            parts.push(counted(n, forms));
        }
        if parts.is_empty() {
            return "Результаты предыдущих действий".into();
        }
        parts.join(" · ")
    }

    pub fn detail(&self, live: bool) -> Option<String> {
        if live && self.pending.len() == 1 {
            return self
                .pending
                .values()
                .next()
                .map(|tool| format!("Сейчас  {}", tool.title()));
        }
        if let Some(tool) = self.last_error {
            return Some(format!("× {}", tool.title()));
        }
        if self.reads + self.searches + self.commands + self.edits + self.other == 1 {
            return self
                .single
                .filter(|tool| !tool.target.is_empty())
                .map(Tool::title);
        }
        None
    }
}

pub(super) fn counted(n: usize, forms: [&str; 3]) -> String {
    let word = match (n % 10, n % 100) {
        (_, 11..=14) => forms[2],
        (1, _) => forms[0],
        (2..=4, _) => forms[1],
        _ => forms[2],
    };
    format!("{n} {word}")
}
