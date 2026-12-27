mod gallery;
mod screen;
pub(crate) use gallery::demo;
use std::fmt::Write;

use serde_json::{Value, json};

use super::manual::Manual;
use crate::locale::{Locale, tr};
use crate::message::{Message, msg};

use crate::app::demo::{self, EXAMPLES};

pub(super) fn demos() -> Value {
    demo::available()
        .map(|e| (e.name, json!(e.requirements())))
        .collect()
}

pub(super) fn names() -> String {
    demo::available()
        .map(|e| e.name)
        .collect::<Vec<_>>()
        .join(", ")
}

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
    let mut about = Manual::new(locale)
        .examples()
        .remove(name)
        .expect("example card");
    if let Some(commands) = e.commands("ap") {
        about.instructions = about
            .instructions
            .replace("{{commands}}", &commands.replace('\n', "\n  "));
    }

    if machine {
        let files: Value = e
            .files
            .iter()
            .map(|(path, body)| (*path, json!(body)))
            .collect();
        return Ok(
            json!({"name":name,"directory":e.directory,"purpose":about.purpose,
            "preview":e.preview(),"instructions":about.instructions,"files":files}),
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
        tr!(locale, "Preview  {command}", command = e.preview())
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
