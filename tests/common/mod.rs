use std::fs::{self, File};
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;
use tempfile::TempDir;

// How long to wait for something that has to happen. Only a hang may exceed it,
// so it must not depend on the speed of a machine. Programs of the fixtures
// that have to be stopped run much longer.
pub const PATIENCE: Duration = Duration::from_secs(60);

pub struct Sandbox {
    pub root: TempDir,
    pub home: TempDir,
    // AUTOPILOT_LANG of the CLI. Without it the interface is English.
    pub language: Option<&'static str>,
}

pub struct Invocation {
    pub child: Child,
    scenario: Option<String>,
    progress: PathBuf,
    stdout: File,
    stderr: File,
}

// Tests name a message by its English text, like the code does.
pub fn russian(message: &str) -> String {
    let catalog = include_str!("../../locales/ru/messages.toml");
    let catalog: toml::Table = toml::from_str(catalog).unwrap();
    catalog[message].as_str().unwrap().into()
}

impl Sandbox {
    pub fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("workflows")).unwrap();
        Self {
            root,
            home: tempfile::tempdir().unwrap(),
            language: None,
        }
    }

    pub fn write(&self, file: &str, contents: &str) {
        fs::write(self.root.path().join(file), contents).unwrap();
    }

    pub fn copy(&self, source: &str) {
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join(source);

        for entry in fs::read_dir(from.join("workflows")).unwrap() {
            let path = entry.unwrap().path();
            self.write(
                &format!("workflows/{}", path.file_name().unwrap().to_str().unwrap()),
                &fs::read_to_string(path).unwrap(),
            );
        }

        self.write(
            "autopilot.toml",
            &fs::read_to_string(from.join("autopilot.toml")).unwrap(),
        );
    }

    pub fn start(&self, args: &[&str]) -> Invocation {
        let stdout = tempfile::tempfile().unwrap();
        let stderr = tempfile::tempfile().unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_autopilot"))
            .args(args)
            .env_clear()
            .env("PATH", self.root.path().join("no-tools"))
            .env("HOME", self.home.path())
            .env("TMPDIR", self.root.path())
            .env("USER", "autopilot-fixture")
            .env("TEST_SECRET", "never-record-901487")
            .env("OPENCODE_PASSWORD", "never-record-901487")
            .envs(self.language.map(|name| ("AUTOPILOT_LANG", name)))
            .current_dir(self.root.path())
            .stdin(Stdio::null())
            .stdout(stdout.try_clone().unwrap())
            .stderr(stderr.try_clone().unwrap())
            .spawn()
            .unwrap();

        Invocation {
            scenario: args
                .starts_with(&["simulate", "--scenario"])
                .then(|| args.join(" ")),
            progress: self.home.path().join(format!("progress-{}", child.id())),
            child,
            stdout,
            stderr,
        }
    }

    #[track_caller]
    pub fn cli(&self, args: &[&str], code: i32) -> Value {
        let mut flags = args.to_vec();
        flags.push("--json");
        let result = self.start(&flags).wait(code);

        let envelope: Value = serde_json::from_str(&result).unwrap();
        assert_eq!(envelope["command"], args[0]);
        assert_eq!(envelope["version"], 2);
        assert_ne!(
            envelope.get("data").is_some(),
            envelope.get("error").is_some()
        );

        if let Some(error) = envelope.get("error") {
            assert!(error["code"].is_string() && error["message"].is_string());
        }

        envelope
    }
}

impl Invocation {
    #[track_caller]
    pub fn wait(self, code: i32) -> String {
        self.streams(code).0
    }

    #[track_caller]
    pub fn wait_until(&mut self, mut ready: impl FnMut(&mut Child) -> bool) {
        let started = Instant::now();
        let mut last_progress = started;
        let mut completed = 0;

        while !ready(&mut self.child) {
            // A run may finish hundreds of Git commands or dozens of agents on
            // a slow runner. Only a fixture of this child can report progress.
            let count = match self.progress.metadata() {
                Ok(meta) => meta.len(),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
                Err(e) => panic!("Cannot read fixture progress: {e}"),
            };

            if count > completed {
                completed = count;
                last_progress = Instant::now();
            }

            // Scenarios compute in memory and only report at exit. Apply the
            // overall deadline without treating silence as a stalled Git fixture.
            let stalled = self.scenario.is_none() && last_progress.elapsed() > PATIENCE;
            if stalled || started.elapsed() > Duration::from_secs(300) {
                self.child.kill().unwrap();
                self.child.wait().unwrap();
                panic!(
                    "{} timed out after {:?}, {completed} operations completed, idle for {:?}",
                    self.scenario.as_deref().unwrap_or("CLI"),
                    started.elapsed(),
                    last_progress.elapsed()
                );
            }

            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[track_caller]
    pub fn wait_for_exit(&mut self) -> ExitStatus {
        self.wait_until(|child| child.try_wait().unwrap().is_some());
        self.child.wait().unwrap()
    }

    #[track_caller]
    pub fn streams(mut self, code: i32) -> (String, String) {
        let status = self.wait_for_exit();
        let mut text = String::new();
        let mut error = String::new();

        self.stdout.rewind().unwrap();
        self.stdout.read_to_string(&mut text).unwrap();
        self.stderr.rewind().unwrap();
        self.stderr.read_to_string(&mut error).unwrap();

        assert!(!text.contains("never-record-901487") && !error.contains("never-record-901487"));
        assert_eq!(status.code(), Some(code), "{error}\n{text}");
        (text, error)
    }
}

pub fn validate(schema: &Value, data: &Value) {
    let validator = jsonschema::validator_for(schema).unwrap();

    if let Err(e) = validator.validate(data) {
        panic!("schema at {}: {e}", e.instance_path());
    }
}
