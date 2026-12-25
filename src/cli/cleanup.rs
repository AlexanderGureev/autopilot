use std::fmt::Write;
use std::io::{self, IsTerminal, Read, Write as _};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;

use crate::app::cleanup::{Decision, Removal, Trees};
use crate::locale::{Locale, tr};
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use signal_hook::{consts::SIGINT, low_level};

use super::observation::{single_line, size};
use crate::app::cleanup::Error;

pub(crate) fn render(locale: &Locale, data: &Removal, preview: bool) -> String {
    let dir = single_line(&data.workspace);
    let mut text = tr!(locale, "Workspace  {dir}", dir);
    text.push('\n');
    let runs = &data.runs;

    for row in runs.iter().chain(&data.pending) {
        let pending = !row.next_command.is_empty();
        let preview = preview || pending;
        if pending {
            let command = format!("ap {}", row.next_command.join(" "));
            writeln!(
                text,
                "{}",
                tr!(locale, "Decision needed in a terminal · {command}", command)
            )
            .unwrap();
        }
        for path in &row.saved {
            writeln!(
                text,
                "{}",
                tr!(
                    locale,
                    "Saved worktree · {path}",
                    path = single_line(&path.display().to_string())
                )
            )
            .unwrap();
        }
        if preview {
            for tree in &row.worktrees {
                writeln!(text, "{}", single_line(&tree.path.display().to_string())).unwrap();
                for change in &tree.changes {
                    writeln!(text, "  {}", single_line(change)).unwrap();
                }
            }
            for (step, attempt) in &row.unknown {
                let advice = tr!(
                    locale,
                    "Unknown effect at {step}. Check external results and ap inspect --run {id} --attempt {attempt}",
                    step,
                    id = &row.run_id,
                    attempt
                );
                writeln!(text, "{advice}").unwrap();
            }
        }
        if preview && let Some(warning) = &row.preserve {
            writeln!(text, "{}", locale.text(warning)).unwrap();
        }
        if preview {
            let files = &row.artifacts;
            for file in files {
                let name = format!("{}.{}", file.job_id, file.label());
                let lost = tr!(locale, "Result {name} will be lost", name);
                writeln!(text, "{lost}  v{}  SHA-256 {}", file.version, file.sha256).unwrap();
            }
        }
        let action = match (preview, row.recovery) {
            _ if pending => tr!(locale, "Pending decision"),
            (true, false) => tr!(locale, "Delete"),
            (true, true) => tr!(locale, "Remove the leftovers"),
            (false, false) => tr!(locale, "Removed"),
            (false, true) => tr!(locale, "Leftovers removed"),
        };
        writeln!(
            text,
            "{action}  {}  v{}  {}",
            row.run_id,
            row.build.version,
            size(locale, Some(row.size_bytes))
        )
        .unwrap();
    }

    for row in &data.skipped {
        let reason = single_line(&locale.text(&row.reason));
        let skipped = tr!(locale, "Skipped  {id}", id = &row.run_id);
        writeln!(text, "{skipped}  {reason}").unwrap();
    }

    for build in &data.builds {
        let action = if preview {
            tr!(locale, "Can be released")
        } else {
            tr!(locale, "Build released")
        };
        writeln!(
            text,
            "{action}  v{}  SHA-256 {}",
            build.version, build.sha256
        )
        .unwrap();
    }
    if runs.is_empty() && data.pending.is_empty() {
        writeln!(text, "{}", tr!(locale, "There are no runs to remove.")).unwrap();
    }
    text
}

pub(crate) fn confirm(
    locale: &Locale,
    plan: &Removal,
    trees: Option<&Trees>,
    machine: bool,
) -> Result<Decision, Error> {
    if machine || !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        return Ok(Decision::Pending);
    }
    eprint!("{}", render(locale, plan, true));
    let ask = |text: String| read(&text).map_err(|e| Error::Storage(e.into()));
    let mut destinations = Vec::new();
    if let Some(trees) = trees {
        let dirty: Vec<_> = trees
            .worktrees
            .iter()
            .filter(|t| !t.changes.is_empty())
            .collect();
        if !dirty.is_empty() {
            match ask(tr!(
                locale,
                "Keep [default], save changes and clean (save), or delete with changes (delete)?"
            ))?
            .as_str()
            {
                "save" => {
                    for tree in dirty {
                        let path = single_line(&tree.path.display().to_string());
                        let answer = ask(tr!(
                            locale,
                            "Free destination for {path} (empty to keep)",
                            path
                        ))?;
                        if answer.is_empty() {
                            return Ok(Decision::Keep);
                        }
                        let d = trees.destination(answer.as_ref(), &destinations)?;
                        eprintln!("{path} → {}", single_line(&d.path.display().to_string()));
                        destinations.push(d);
                    }
                    eprintln!(
                        "{}",
                        tr!(
                            locale,
                            "Moving worktrees does not preserve other commits or exports."
                        )
                    );
                }
                "delete" => {}
                _ => return Ok(Decision::Keep),
            }
        }
    }
    eprintln!(
        "{}",
        tr!(
            locale,
            "Cleanup removes the run history, exports and service refs. External effects remain."
        )
    );
    let ids = if trees.is_some() {
        &plan.pending
    } else {
        &plan.runs
    };
    let ids = ids
        .iter()
        .map(|r| r.run_id.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    if ask(tr!(
        locale,
        "Clean only these runs permanently [{ids}]? Type yes [no]",
        ids
    ))? != "yes"
    {
        Ok(Decision::Keep)
    } else if destinations.is_empty() {
        Ok(Decision::Delete)
    } else {
        Ok(Decision::Save(destinations))
    }
}

fn read(text: &str) -> io::Result<String> {
    let mut input = io::stdin().lock();
    let mut prompt = io::stderr().lock();
    let (interrupt, writer) = UnixStream::pair()?;

    // Ctrl+C may follow the question at once, so it is caught before asking.
    let signal = low_level::pipe::register(SIGINT, writer)?;
    let asked = write!(prompt, "{text} ").and_then(|()| prompt.flush());
    let ready = asked.and_then(|()| {
        loop {
            let mut events = [
                PollFd::new(input.as_fd(), PollFlags::POLLIN),
                PollFd::new(interrupt.as_fd(), PollFlags::POLLIN),
            ];
            match poll(&mut events, PollTimeout::NONE) {
                // Ctrl+C is in the pipe. Any other signal is not an answer.
                Err(nix::errno::Errno::EINTR) => {}
                Err(e) => break Err(e.into()),
                Ok(_) => break Ok(events[1].any() != Some(true)),
            }
        }
    });
    low_level::unregister(signal);
    if !ready? {
        return Ok(String::new());
    }
    let mut answer = [0; 4096];
    let count = input.read(&mut answer)?;
    Ok(answer[..count]
        .strip_suffix(b"\n")
        .and_then(|s| std::str::from_utf8(s).ok())
        .unwrap_or_default()
        .to_owned())
}
