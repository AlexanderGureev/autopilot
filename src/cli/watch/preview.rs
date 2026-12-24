// Only shorten the display. The feed, expanded view and logs keep the
// original invocation, including the shell's quoting and environment.
use crate::locale::{Locale, tr};

pub(super) fn tool(locale: &Locale, text: &str) -> String {
    let Some(command) = text.strip_prefix("$ ") else {
        return excerpt(locale, text);
    };
    let words = shlex::split(command);
    let mut body = match words.as_deref() {
        Some([shell, flag, script])
            if matches!(
                shell.rsplit('/').next(),
                Some("sh" | "bash" | "zsh" | "dash" | "ksh")
            ) && matches!(flag.as_str(), "-c" | "-lc")
                && !script.trim().is_empty() =>
        {
            script.trim_start()
        }
        _ => command,
    };
    while let Some(rest) = after_assignments(body) {
        body = rest;
    }
    format!("$ {}", excerpt(locale, body))
}

// Skip only a complete leading group of simple assignments followed by
// another command. Keep ambiguous quoting, substitutions and redirects.
fn after_assignments(script: &str) -> Option<&str> {
    let args = script
        .strip_prefix("export")
        .and_then(|s| s.strip_prefix([' ', '\t']))
        .unwrap_or(script);
    let (prefix, tail) = args.split_at(args.find([';', '\n', '&'])?);
    let rest = tail
        .strip_prefix("&&")
        .or_else(|| tail.strip_prefix([';', '\n']))?
        .trim_start();
    if rest.is_empty()
        || !prefix.contains('=')
        || prefix.contains(['(', ')', '`', '<', '>', '|', '#'])
    {
        return None;
    }

    let vars = shlex::split(prefix)?;
    let assignment = |word: &String| {
        word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty()
                && name.bytes().enumerate().all(|(i, b)| {
                    b == b'_' || b.is_ascii_alphabetic() || i > 0 && b.is_ascii_digit()
                })
        })
    };
    (!vars.is_empty() && vars.iter().all(assignment)).then_some(rest)
}

// Keep the first paragraph of a long report visible next to the verdict.
// The complete Markdown stays available in the expanded transcript.
pub(super) fn message(locale: &Locale, text: &str) -> String {
    let text = text.trim();
    let end = text.char_indices().nth(480).map(|(i, _)| i);
    let Some(end) = end else { return text.into() };
    let sample = &text[..end];
    let stop = sample
        .find("\n\n")
        .filter(|&i| i >= 80)
        .or_else(|| sample.rfind(char::is_whitespace).filter(|&i| i >= end / 2))
        .unwrap_or(end);
    let more = tr!(locale, "Enter — in full");
    format!("{}…  [{more}]", text[..stop].trim_end())
}

fn excerpt(locale: &Locale, text: &str) -> String {
    const LIMIT: usize = 96;
    let mut lines = text.trim_end().split('\n');
    let line = lines.next().unwrap_or_default();
    let hidden = lines.count();
    let mut short = match line.char_indices().nth(LIMIT) {
        Some((i, _)) => format!("{}…", &line[..i]),
        None => line.to_owned(),
    };
    if hidden > 0 {
        let lines = tr!(locale, "+{n} line" | "+{n} lines", n = hidden);
        short.push_str(&format!("  … {lines}"));
    }
    short
}
