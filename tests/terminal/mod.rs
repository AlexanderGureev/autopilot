// Simulation has no kernel TTY. Only real descriptors can expose a driver
// exiting at a question, raw Ctrl+C being eaten, or echo left disabled.
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use nix::poll::{PollFd, PollFlags, poll};
use nix::pty::{Winsize, openpty};
use rustix::termios::{LocalModes, tcgetattr};

use super::{Sandbox, until};

struct Terminal {
    child: Child,
    input: File,
    output: File,
}

impl Terminal {
    fn open(dir: &Sandbox, args: &[&str]) -> Self {
        let size = Winsize {
            ws_col: 90,
            ws_row: 30,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let pair = openpty(Some(&size), None).unwrap();
        let output = File::from(pair.slave);
        let child = Command::new(env!("CARGO_BIN_EXE_autopilot"))
            .args(args)
            .current_dir(dir.root.path())
            .env_clear()
            .env("HOME", dir.home.path())
            .env("PATH", "/usr/bin:/bin")
            .env("TERM", "xterm-256color")
            .stdin(output.try_clone().unwrap())
            .stdout(output.try_clone().unwrap())
            .stderr(output.try_clone().unwrap())
            .spawn()
            .unwrap();

        Self {
            child,
            input: pair.master.into(),
            output,
        }
    }

    fn expect(&mut self, text: &str) -> String {
        let mut bytes = Vec::new();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            let mut fds = [PollFd::new(self.input.as_fd(), PollFlags::POLLIN)];
            if poll(&mut fds, 100u16).unwrap() == 0 {
                if self.child.try_wait().unwrap().is_some() {
                    break;
                }
                continue;
            }

            let mut buf = [0; 8192];
            let n = self.input.read(&mut buf).unwrap();
            bytes.extend_from_slice(&buf[..n]);
            let seen = String::from_utf8_lossy(&bytes);
            if seen.contains(text) {
                return seen.into_owned();
            }
        }
        panic!("Expected {text:?} in {:?}", String::from_utf8_lossy(&bytes));
    }

    fn finish(&mut self, code: i32) {
        until(|| self.child.try_wait().unwrap().is_some());
        assert_eq!(self.child.wait().unwrap().code(), Some(code));

        let flags = tcgetattr(&self.output).unwrap().local_modes;
        assert!(flags.contains(LocalModes::ICANON | LocalModes::ECHO));
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if self.child.try_wait().unwrap().is_none() {
            self.child.kill().unwrap();
            self.child.wait().unwrap();
        }
    }
}

pub(super) fn interactive(dir: &Sandbox) {
    dir.write(
        "autopilot.toml",
        r#"
version = 1
[execution]
maxParallel = 2
[operations."build@1"]
kind = "command"
argv = ["/bin/echo", "ok"]
[operations."review@1"]
kind = "external"
argv = ["/usr/bin/perl", "review.pl"]
"#,
    );
    dir.write(
        "workflows/feature.toml",
        r#"
version = 1
[[nodes]]
id = "write"
uses = "build@1"
[[nodes]]
id = "lint"
uses = "build@1"
after = ["write"]
[[nodes]]
id = "check"
uses = "build@1"
after = ["write"]
[[nodes]]
id = "review"
uses = "review@1"
after = ["lint", "check"]
"#,
    );
    dir.write(
        "review.pl",
        r#"
use JSON::PP;
my $request = decode_json(do { local $/; <STDIN> });
print encode_json($request->{answer} eq "ready"
    ? {status => "completed", message => "Accepted"}
    : {status => "blocked", message => "Review now?"});
"#,
    );

    let mut run = Terminal::open(dir, &["run", "--workflow", "feature"]);
    let screen = run.expect("Review now?");
    assert!(screen.contains("Autopilot") && screen.contains("RUN"));
    assert!(screen.contains("├─╮") && screen.contains("├─╯"));
    assert!(screen.contains("/usr/bin/perl") && !screen.contains("history"));

    let mut watch = Terminal::open(dir, &["watch", "--workflow", "feature"]);
    let view = watch.expect("Review now?");
    assert!(view.contains("WATCH") && view.contains("review"));
    watch.input.write_all(b"q").unwrap();
    watch.finish(0);

    // The direct workflow has the graph first, then its overview. Raw
    // arrow sequences must stay out of a typed response.
    run.input.write_all(b"\x1b[C").unwrap();
    run.expect("Требует внимания");
    run.input.write_all(b"\x1b[D").unwrap();
    run.expect("ШАГ");
    run.input.write_all(b"?tre\x1b[Cady\r").unwrap();
    run.expect("✓ Completed");
    run.finish(0);
    assert_eq!(dir.cli(&["status"], 0)["data"]["counts"]["attempts"], 5);

    let mut cancelled = Terminal::open(dir, &["run", "--workflow", "feature"]);
    cancelled.expect("Review now?");
    cancelled.input.write_all(b"\x03").unwrap();
    cancelled.expect("cancelled");
    cancelled.finish(4);
}

// Only a real terminal distinguishes an isolated Esc from an arrow sequence.
// On a closed run no new event can mask a missed redraw after Esc.
pub(super) fn completed_queue(dir: &Sandbox) {
    let mut watch = Terminal::open(dir, &["watch"]);
    let screen = watch.expect("Граф задачи");
    assert!(screen.contains("3 задачи") && screen.contains("030  three"));
    assert!(!screen.contains("architecture"));

    // The logo can finish drawing after the first frame of the queue.
    if !screen.contains("▄███") {
        watch.expect("▄███");
    }

    watch.input.write_all(b"\x1b[B\x1b[C").unwrap();
    let graph = watch.expect("architecture");
    assert!(graph.contains("020  task"), "{graph}");

    // The question tab remains reachable without pending questions.
    watch.input.write_all(b"\x1b[C").unwrap();
    watch.expect("Полный план");
    watch.input.write_all(b"\x1b[C").unwrap();
    watch.expect("Операция");
    watch.input.write_all(b"\x1b[C").unwrap();
    watch.expect("Нет открытых запросов");
    watch.input.write_all(b"\x1b[C").unwrap();
    watch.expect("Граф задачи");
    watch.input.write_all(b"\x1b[D").unwrap();
    watch.expect("Нет открытых запросов");
    watch.input.write_all(b"\x1b[C\x1b[C").unwrap();
    watch.expect("architecture");

    watch.input.write_all(b"\r").unwrap();
    watch.expect("Операция");
    watch.input.write_all(b"\x1b").unwrap();
    watch.expect("architecture");
    watch.input.write_all(b"\x1b").unwrap();
    watch.expect("Граф задачи");

    // Returning to the queue keeps the cursor on the second task.
    watch.input.write_all(b"\r").unwrap();
    watch.expect("architecture");
    watch.input.write_all(b"q").unwrap();

    // Drain the PTY until the alternate screen is restored. Otherwise the
    // last redraw can fill the buffer before the child reads q.
    watch.expect("\x1b[?1049l");
    watch.finish(0);
}

// A simulated executor cannot split writes on live pipes or reveal a watch
// that waits for process exit, mixes attempts or interprets terminal escapes.
pub(super) fn agents(dir: &Sandbox) {
    let mut watch = Terminal::open(dir, &["watch", "--workflow", "two"]);
    watch.expect("Сессия");
    watch.input.write_all(b"k\r").unwrap();
    let codex = watch.expect("cargo check --offline");
    assert!(!codex.contains("piece") && !codex.contains("src/second.rs"));

    assert!(!codex.contains("progress 100"));
    watch.input.write_all(&[b'k'; 30]).unwrap();
    watch.expect("progress 100");

    dir.write("finish-line", "");
    watch.input.write_all(b"G").unwrap();
    watch.expect("piece complete");
    watch.input.write_all(b"\x1b").unwrap();
    watch.expect("ИСПОЛНИТЕЛЬ");

    watch.input.write_all(b"j\r").unwrap();
    let claude = watch.expect("src/second.rs");
    assert!(!claude.contains("piece complete") && !claude.contains("never-record-901487"));
    assert!(claude.contains("Checking ") && !claude.contains("\x1b[2Jproject"));

    watch.input.write_all(b"d").unwrap();
    watch.expect("Операция");
    watch.input.write_all(b"q").unwrap();
    watch.expect("\x1b[?1049l");
    watch.finish(0);
}
