use std::fmt::Write;

use serde_json::{Value, json};

use super::manual::Manual;
use crate::locale::{Locale, tr};
use crate::message::{Message, msg};

struct Example {
    name: &'static str,
    directory: &'static str,
    preview: &'static str,
    files: &'static [(&'static str, &'static str)],
}

pub(crate) struct Demo {
    example: &'static str,
    pub directory: &'static str,
    pub key: &'static str,
}

pub(crate) const DEMO: Demo = Demo {
    example: "feature",
    directory: "autopilot-demo",
    key: "010-json.txt",
};

impl Demo {
    pub fn files(&self) -> &'static [(&'static str, &'static str)] {
        let example = EXAMPLES.iter().find(|e| e.name == self.example);
        example.expect("embedded demo").files
    }
}

macro_rules! example {
    ($name:literal, $dir:literal, $preview:literal, $($file:literal),+ $(,)?) => {
        Example {
            name: $name,
            directory: $dir,
            preview: $preview,
            files: &[$(($file, include_str!(concat!("../../", $dir, "/", $file)))),+],
        }
    };
}

const EXAMPLES: &[Example] = &[
    example!(
        "checks",
        "examples/checks",
        "ap plan --workflow checks",
        "autopilot.toml",
        "workflows/checks.toml",
    ),
    example!(
        "feature",
        "examples/feature",
        "ap add 010-json.txt --dry-run",
        "autopilot.toml",
        "bin/agent",
        "tasks/010-json.txt",
        "workflows/feature.toml",
    ),
    example!(
        "developer",
        "examples/developer",
        "ap add --workflow developer --input prompt=Manual --dry-run",
        "autopilot.toml",
        "bin/check",
        "bin/describe",
        "bin/review",
        "prompts/label.txt",
        "spec/actual/010-label.md",
        "workflows/developer.toml",
        "workflows/reviewed.toml",
    ),
    example!(
        "research",
        "examples/research",
        "ap add monday.txt --dry-run",
        "autopilot.toml",
        "bin/analyse",
        "inbox/monday.txt",
        "inbox/tuesday.txt",
        "workflows/research.toml",
    ),
    example!(
        "drawings",
        "examples/drawings",
        "ap add plan.svg --dry-run",
        "autopilot.toml",
        "bin/inventory",
        "inbox/plan.pdf",
        "inbox/plan.svg",
        "inbox/section.pdf",
        "repair/section.pdf",
        "workflows/drawings.toml",
    ),
    example!(
        "documents",
        "examples/documents",
        "ap add --all --dry-run",
        "autopilot.toml",
        "workflows/copy.toml",
        "workflows/summary.toml",
        "bin/summary",
        "bin/prepare",
        "workflows/send.toml",
        "inbox/sample.txt",
    ),
    example!(
        "competitors",
        "examples/competitors",
        "ap plan --workflow competitors --input topic=cli",
        "autopilot.toml",
        "workflows/competitors.toml",
        "bin/competitors",
    ),
    example!(
        "issues",
        "examples/issues",
        "ap add --all --dry-run",
        "autopilot.toml",
        "bin/read-issues",
        "bin/write-note",
        "workflows/fix.toml",
    ),
    example!(
        "report",
        "examples/article",
        "ap plan --workflow report",
        "autopilot.toml",
        "workflows/article.toml",
        "workflows/report-recheck.toml",
        "workflows/report.toml",
        "workflows/submission.toml",
        "bin/export-report",
    ),
    example!(
        "generate",
        "examples/generate",
        "ap add --workflow generate --dry-run",
        ".gitignore",
        "autopilot.toml",
        "workflows/generate.toml",
        "workflows/independent.toml",
        "workflows/review.toml",
        "tools/check",
        "tools/export",
        "tools/generate",
    ),
    example!(
        "analyze",
        "examples/analyze",
        "ap add --workflow analyze --input scope=security --dry-run",
        ".gitignore",
        "autopilot.toml",
        "workflows/analyze.toml",
        "workflows/reports.toml",
        "bin/analyze",
        "bin/prepare",
        "bin/verify",
        "modules/auth.txt",
        "modules/billing.txt",
        "modules/search.txt",
    ),
    example!(
        "implement",
        "examples/implement",
        "ap add SPEC --workflow implement --dry-run",
        "autopilot.toml",
    ),
    example!(
        "publish",
        "examples/specs",
        "ap add 010 --dry-run",
        "autopilot.toml",
        "workflows/publish.toml",
        "workflows/read.toml",
        "bin/label",
        "spec/actual/010-label.md",
    ),
    example!(
        "page",
        "examples/page",
        "ap add 010 --workflow page --dry-run",
        "autopilot.toml",
        "workflows/page.toml",
        "bin/check-page",
        "spec/actual/010-page.md",
    ),
    example!(
        "implement-heavy",
        "examples/development",
        "ap add 009a 010 --workflow implement-heavy --dry-run",
        "autopilot.toml",
        "workflows/implement-heavy.toml",
        "workflows/audit.toml",
        "workflows/report.toml",
        "modules.txt",
        "spec/actual/009a-equipment.md",
        "spec/actual/010-inventory.md",
    ),
    example!(
        "conditions",
        "scenarios",
        "ap plan --workflow conditions",
        "autopilot.toml",
        "workflows/conditions.toml",
        "workflows/review.toml",
        "workflows/pair.toml",
    ),
    example!(
        "packages",
        "examples/packages",
        "ap sync",
        "repos/research/autopilot.toml",
        "repos/research/bin/scan",
        "repos/research/templates/header.txt",
        "repos/research/workflows/scan.toml",
        "repos/format/autopilot.toml",
        "repos/format/bin/wrap",
        "repos/format/templates/frame.txt",
        "repos/format/workflows/wrap.toml",
        "consumer/autopilot.toml",
        "consumer/bin/export",
        "consumer/workflows/brief.toml",
    ),
];

pub(super) fn examples(
    locale: &Locale,
    name: Option<&str>,
    machine: bool,
) -> Result<Value, Message> {
    let mut text = String::new();
    let Some(name) = name else {
        if machine {
            return Ok(EXAMPLES.iter().map(|e| json!(e.name)).collect());
        }

        let manual = Manual::new(locale).examples();
        for e in EXAMPLES {
            let purpose = &manual[e.name].purpose;
            writeln!(text, "{}  ·  {purpose}  ·  {}", e.name, e.directory).unwrap();
        }
        let command = format!("ap get examples {}", EXAMPLES[0].name);
        text.push_str(&tr!(locale, "Card → {command}", command));
        return Ok(json!(text));
    };

    if name == "article" {
        return Err(msg!(
            "article is a separate workflow from examples/article. For two studies and a nested author open ap get examples report"
        ));
    }
    let e = EXAMPLES.iter().find(|e| e.name == name).ok_or_else(|| {
        msg!(
            "Unknown example {name}. See ap get examples",
            name = format!("{name:?}")
        )
    })?;
    let about = &Manual::new(locale).examples()[name];

    if machine {
        let files: Value = e
            .files
            .iter()
            .map(|(path, body)| (*path, json!(body)))
            .collect();
        return Ok(
            json!({"name":name,"directory":e.directory,"purpose":about.purpose,
            "preview":e.preview,"instructions":about.instructions,"files":files}),
        );
    }

    writeln!(
        text,
        "{name}  ·  {}  ·  {}\n{}",
        about.purpose, e.directory, about.instructions
    )
    .unwrap();
    writeln!(
        text,
        "{}",
        tr!(locale, "Preview  {command}", command = e.preview)
    )
    .unwrap();
    for (path, content) in e.files {
        writeln!(text, "\n--- {} ---", tr!(locale, "File {path}", path)).unwrap();
        text.push_str(content);
        if !content.ends_with('\n') {
            text.push('\n');
        }
        writeln!(text, "--- {} ---", tr!(locale, "End of {path}", path)).unwrap();
    }
    Ok(json!(text))
}
