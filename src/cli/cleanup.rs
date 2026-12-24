use std::fmt::Write;
use std::io::{self, IsTerminal, Read, Write as _};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;

use crate::app::cleanup::Removal;
use crate::locale::{Locale, tr};
use crate::message::msg;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use signal_hook::{consts::SIGINT, low_level};

use super::observation::{single_line, size};
use crate::app::cleanup::Error;

pub(crate) fn render(locale: &Locale, data: &Removal, preview: bool) -> String {
    let dir = single_line(&data.workspace);
    let mut text = tr!(locale, "Workspace  {dir}", dir);
    text.push('\n');
    let runs = &data.runs;

    for row in runs {
        if preview && let Some(warning) = &row.preserve {
            writeln!(text, "{}", locale.text(warning)).unwrap();
        }
        if preview {
            let files = &row.artifacts;
            for file in files {
                let name = format!("{}.{}", file.job_id, file.name);
                let lost = tr!(locale, "Result {name} will be lost", name);
                writeln!(text, "{lost}  SHA-256 {}", file.sha256).unwrap();
            }
        }
        let action = match (preview, row.recovery) {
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
    if runs.is_empty() {
        writeln!(text, "{}", tr!(locale, "There are no runs to remove.")).unwrap();
    }
    text
}

pub(crate) fn confirm(locale: &Locale, plan: &Removal) -> Result<bool, Error> {
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        return Err(Error::Request(msg!(
            "Cleaning everything needs a terminal. Check ap clean --dry-run or remove one run with ap clean --run ID"
        )));
    }

    fn ask(locale: &Locale, plan: &Removal) -> io::Result<bool> {
        let (interrupt, writer) = UnixStream::pair()?;
        let signal = low_level::pipe::register(SIGINT, writer)?;
        let mut input = io::stdin().lock();
        let mut prompt = io::stderr().lock();
        write!(
            prompt,
            "{}{} ",
            render(locale, plan, true),
            tr!(locale, "Remove all of this for good? Type yes [no]")
        )?;
        prompt.flush()?;

        let mut events = [
            PollFd::new(input.as_fd(), PollFlags::POLLIN),
            PollFd::new(interrupt.as_fd(), PollFlags::POLLIN),
        ];
        let ready = poll(&mut events, PollTimeout::NONE);
        low_level::unregister(signal);
        if ready == Err(nix::errno::Errno::EINTR)
            || ready? != 1
            || !events[0].any().unwrap_or(false)
        {
            return Ok(false);
        }

        let mut answer = [0; 5];
        let count = input.read(&mut answer)?;
        Ok(&answer[..count] == b"yes\n")
    }

    ask(locale, plan).map_err(|e| Error::Storage(e.into()))
}
