//! The run in a few lines for a person at a terminal: after the screen closes and
//! on ap status. The owner needs the outcome, the open decisions and the command
//! to go on with. Attempts, checksums and paths are in the same status outside a
//! terminal or with --json.
use unicode_width::UnicodeWidthStr;

use super::frame::{progress, step_time};
use super::paint::*;
use super::voice::headline;
use crate::app::{
    delivery::Handover,
    view::{RunState, Summary, independent},
};
use crate::cli::observation::{hint, stats};
use crate::locale::{Locale, tr};

const ISSUES: usize = 6;

pub(in crate::cli) fn card(locale: &Locale, data: &Summary, values: &str) -> String {
    let canvas = Canvas::terminal();
    let mut blocks = vec![vec![outcome(locale, data, canvas)]];

    if !values.is_empty() {
        blocks.push(values.lines().map(str::to_owned).collect());
    }
    blocks.push(running(data, canvas));
    blocks.push(issues(locale, data, canvas));
    if asking(data) {
        let command = read(data, &["watch"]);
        let text = if data.unknown.is_empty() {
            tr!(locale, "To answer open {command} and press ?", command)
        } else {
            tr!(
                locale,
                "Check the effects before retrying. Open {command} and press ?",
                command
            )
        };
        blocks.push(paragraph(&text, canvas));
    } else if data.state != RunState::Succeeded && !working(data) || !data.unknown.is_empty() {
        blocks.push(paragraph(&locale.text(&data.advice.resolution), canvas));
    }
    if let Some(result) = &data.git_result
        && result.complete
        && result.branch_warning.is_some()
    {
        let text = tr!(
            locale,
            "The branch {branch} may have moved since the start. Save the result as a branch of its own and merge it separately.",
            branch = result.comparison.branch()
        );
        blocks.push(paragraph(&text, canvas));
    }
    blocks.push(commands(locale, data, canvas));

    blocks.retain(|rows| !rows.is_empty());
    let blocks: Vec<_> = blocks.iter().map(|rows| rows.join("\n")).collect();
    format!("\n{}\n\n", blocks.join("\n\n"))
}

fn paragraph(text: &str, canvas: Canvas) -> Vec<String> {
    let rows = wrap(text, canvas.width.saturating_sub(4).max(1));
    rows.iter().map(|row| format!("  {row}")).collect()
}

fn outcome(locale: &Locale, data: &Summary, canvas: Canvas) -> String {
    let (color, mark, word) = progress(locale, data.progress.kind);
    let steps = &data.counts.steps;
    let mut line = canvas.line();
    line.spaces(2);
    line.put(color, &format!("{mark} {word}"));
    if steps.total > 0 {
        let total = tr!(
            locale,
            "of {total} step" | "of {total} steps",
            total = steps.total
        );
        line.spaces(3);
        line.put(PLAIN, &format!("{} {total}", steps.ready()));
    }
    if let Some(ms) = data.duration_ms.get() {
        line.spaces(3);
        line.put(MUTED, &step_time(locale, Some(ms), false));
    }
    line.finish()
}

// The question is read and answered on the screen. An approved withdrawal waits
// for a command instead, and the advice names it.
fn asking(data: &Summary) -> bool {
    data.counts.requests > 0 && data.approved_replacements.is_none()
}

// The driver needs nobody, so there is nothing to advise.
fn working(data: &Summary) -> bool {
    data.live && data.state == RunState::Running
}

fn running(data: &Summary, canvas: Canvas) -> Vec<String> {
    if !data.live {
        return Vec::new();
    }

    let names = data.executors.iter().map(|a| &a.address.node_id);
    let names: Vec<_> = names.take(ISSUES).collect();
    let row = |name: &&String| {
        let mut line = canvas.line();
        line.spaces(2);
        line.put(ORANGE, "●");
        line.spaces(2);
        line.put(PLAIN, name);
        line.finish()
    };
    names.iter().map(row).collect()
}

fn issues(locale: &Locale, data: &Summary, canvas: Canvas) -> Vec<String> {
    let rows: Vec<_> = data
        .attention
        .iter()
        .filter_map(|item| {
            let p = &item.progress;
            let path = p.node_id.as_deref().or(p.job_id.as_deref())?;
            let name = match data.jobs.as_slice() {
                [job] => path.strip_prefix(&format!("{}/", job.job_id)),
                _ => None,
            };
            let mut why = if p.request_id.is_some() {
                tr!(locale, "Owner decision")
            } else {
                let reason = p.reason.as_ref().map(|r| locale.text(r));
                reason.and_then(|r| headline(&r)).unwrap_or_default()
            };
            if data.unknown.contains_key(path) {
                why = format!("{why} · {}", tr!(locale, "effect unknown"));
            }
            let (color, mark, _) = progress(locale, p.kind);
            Some((color, mark, name.unwrap_or(path), why))
        })
        .collect();
    let width = rows.iter().map(|r| r.2.width()).max().unwrap_or_default();

    let mut lines = Vec::new();
    for (color, mark, name, why) in rows.iter().take(ISSUES) {
        let mut line = canvas.line();
        line.spaces(2);
        line.put(color, mark);
        line.spaces(2);
        line.column(width.min(32), PLAIN, name);
        line.spaces(3);
        line.put(MUTED, why);
        lines.push(line.finish());
    }
    if rows.len() > ISSUES {
        let more = tr!(locale, "{n} more", n = rows.len() - ISSUES);
        lines.push(format!("  …  {more}"));
    }
    lines
}

fn short(args: &[String]) -> String {
    let command = hint(args);
    command
        .strip_prefix("autopilot ")
        .map_or_else(|| command.clone(), |rest| format!("ap {rest}"))
}

// The queue is the current run of its project. A direct run has to be named.
fn read(data: &Summary, words: &[&str]) -> String {
    let mut args: Vec<String> = words.iter().map(|word| (*word).into()).collect();
    if data.advice.queue_workspace.is_none() {
        args.extend(["--run".into(), data.run_id.clone().unwrap_or_default()]);
    }
    short(&args)
}

// A command is copied as a whole, so it is never cut to the width of the window.
fn commands(locale: &Locale, data: &Summary, canvas: Canvas) -> Vec<String> {
    let mut rows = Vec::new();
    if data.state == RunState::Cancelled {
        rows.push((
            tr!(locale, "Next"),
            format!(
                "ap clean --run {}",
                data.run_id.as_deref().unwrap_or_default()
            ),
        ));
    }
    let advice = [&data.advice.next_read, &data.advice.next_step];
    if data.state != RunState::Succeeded && !working(data) && !asking(data) {
        for args in advice.into_iter().flatten() {
            rows.push((tr!(locale, "Next"), short(args)));
        }
    }

    let mut committed = false;
    if let Some(result) = &data.git_result
        && let Some(handover) = result.handover()
    {
        committed = true;
        rows.push((tr!(locale, "Result"), stats(locale, &result.comparison)));
        rows.push(match handover {
            Handover::Merge(command) => {
                let branch = result.comparison.branch();
                (tr!(locale, "Merge into {branch}", branch), command.into())
            }
            Handover::Save(command) => (tr!(locale, "Save"), command.into()),
        });
    }
    for (job, version) in independent(&data.jobs) {
        if let Some(sha) = &version.candidate_sha {
            committed = true;
            rows.push((
                tr!(locale, "Result"),
                format!("{job} · {}", stats(locale, &version.comparison)),
            ));
            rows.push((tr!(locale, "Save"), format!("git branch NAME {sha}")));
        }
    }

    let mut owners: Vec<_> = data.artifacts.iter().map(|a| a.job_id.as_str()).collect();
    owners.dedup();
    if let [job] = owners.as_slice() {
        rows.push((tr!(locale, "Result"), read(data, &["inspect", job])));
    }
    if committed || owners.len() > 1 || data.state != RunState::Succeeded {
        rows.push((tr!(locale, "Details"), read(data, &["watch"])));
    }

    let width = rows.iter().map(|(name, _)| name.width()).max();
    let mut previous = "";
    rows.iter()
        .map(|(name, command)| {
            let label = if name == previous { "" } else { name };
            previous = name;
            let mut line = Canvas {
                width: usize::MAX,
                ..canvas
            }
            .line();
            line.spaces(2);
            line.column(width.unwrap_or_default() + 3, MUTED, label);
            line.put(PLAIN, command);
            line.finish()
        })
        .collect()
}
