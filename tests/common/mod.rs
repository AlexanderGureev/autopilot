use std::fs::{self, File};
use std::io::{Read, Seek};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;
use tempfile::TempDir;

pub struct Sandbox {
    pub root: TempDir,
    pub home: TempDir,
}

pub struct Invocation {
    pub child: Child,
    stdout: File,
    stderr: File,
}

impl Sandbox {
    pub fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("workflows")).unwrap();
        Self {
            root,
            home: tempfile::tempdir().unwrap(),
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
            .current_dir(self.root.path())
            .stdin(Stdio::null())
            .stdout(stdout.try_clone().unwrap())
            .stderr(stderr.try_clone().unwrap())
            .spawn()
            .unwrap();

        Invocation {
            child,
            stdout,
            stderr,
        }
    }

    pub fn cli(&self, args: &[&str], code: i32) -> Value {
        let mut flags = args.to_vec();
        flags.push("--json");
        let result = self.start(&flags).wait(code);

        let envelope: Value = serde_json::from_str(&result).unwrap();
        assert_eq!(envelope["command"], args[0]);
        assert_eq!(envelope["version"], 1);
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
    pub fn wait(self, code: i32) -> String {
        self.streams(code).0
    }

    pub fn streams(mut self, code: i32) -> (String, String) {
        let started = Instant::now();

        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }

            if started.elapsed() > Duration::from_secs(15) {
                self.child.kill().unwrap();
                self.child.wait().unwrap();
                panic!("CLI timed out");
            }

            std::thread::sleep(Duration::from_millis(5));
        };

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
