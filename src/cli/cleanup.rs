use std::fmt::Write;
use std::io::{self, IsTerminal, Read, Write as _};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;

use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use serde_json::Value;
use signal_hook::{consts::SIGINT, low_level};

use super::observation::{single_line, size};
use crate::app::cleanup::Error;

pub(super) fn render(data: &Value, preview: bool) -> String {
    let workspace = single_line(data["workspace"].as_str().unwrap());
    let mut text = format!("Рабочая папка  {workspace}\n");
    let runs = data["runs"].as_array().unwrap();

    for row in runs {
        if preview && let Some(warning) = row["preserve"].as_str() {
            writeln!(text, "{warning}").unwrap();
        }
        if preview && let Some(files) = row["artifacts"].as_array() {
            for file in files {
                writeln!(
                    text,
                    "Будет утрачен результат {}.{}  SHA-256 {}",
                    file["jobId"].as_str().unwrap(),
                    file["name"].as_str().unwrap(),
                    file["sha256"].as_str().unwrap()
                )
                .unwrap();
            }
        }
        let action = match (preview, row["recovery"] == true) {
            (true, false) => "Удалить",
            (true, true) => "Удалить остатки",
            (false, false) => "Удалён",
            (false, true) => "Удалены остатки",
        };
        writeln!(
            text,
            "{action}  {}  v{}  {}",
            row["runId"].as_str().unwrap(),
            row["build"]["version"].as_str().unwrap(),
            size(row)
        )
        .unwrap();
    }

    for row in data["skipped"].as_array().unwrap() {
        let reason = single_line(row["reason"].as_str().unwrap());
        writeln!(
            text,
            "Пропущен  {}  {reason}",
            row["runId"].as_str().unwrap()
        )
        .unwrap();
    }

    for build in data["builds"].as_array().unwrap() {
        let action = if preview {
            "Можно освободить"
        } else {
            "Освобождена сборка"
        };
        writeln!(
            text,
            "{action}  v{}  SHA-256 {}",
            build["version"].as_str().unwrap(),
            build["sha256"].as_str().unwrap()
        )
        .unwrap();
    }
    if runs.is_empty() {
        text.push_str("Нет запусков для удаления.\n");
    }
    text
}

pub(crate) fn confirm(plan: &Value) -> Result<bool, Error> {
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        return Err(Error::Request("Для общей очистки нужен терминал. Проверьте ap clean --dry-run или удалите один запуск через ap clean --run ID".into()));
    }

    fn ask(plan: &Value) -> io::Result<bool> {
        let (interrupt, writer) = UnixStream::pair()?;
        let signal = low_level::pipe::register(SIGINT, writer)?;
        let mut input = io::stdin().lock();
        let mut prompt = io::stderr().lock();
        write!(
            prompt,
            "{}Необратимо удалить перечисленное? Введите yes [нет] ",
            render(plan, true)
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

    ask(plan).map_err(|e| Error::Storage(e.to_string()))
}
