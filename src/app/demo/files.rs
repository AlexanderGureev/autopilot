use super::{
    Add, Artifact, Error, Example, Gallery, Job, Outputs, Status, bad_reply, changed, materials,
    occupied,
};
use crate::app::Sources;
use crate::app::runs::Entry;
use crate::message::{Message, msg};
use serde_json::Value;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

// Compare the entire tree, including unexpected entries and empty folders.
// Check each component before descending into it.
fn intact(root: &Path, files: &[(&str, &str)]) -> Result<(), Error> {
    fn visit(root: &Path, path: &Path, files: &[(&str, &str)]) -> io::Result<usize> {
        let meta = path.symlink_metadata()?;
        let relative = path.strip_prefix(root).unwrap();
        if meta.is_dir()
            && files
                .iter()
                .any(|(name, _)| Path::new(name).starts_with(relative))
        {
            let mut count = 0;
            for entry in fs::read_dir(path)? {
                count += visit(root, &entry?.path(), files)?;
            }
            return Ok(count);
        }
        if meta.is_file()
            && let Some((_, body)) = files.iter().find(|(name, _)| Path::new(name) == relative)
            && meta.permissions().mode() & 0o7777 == materials::file_mode(body)
            && meta.len() == body.len() as u64
            && fs::read(path)? == body.as_bytes()
        {
            return Ok(1);
        }
        Err(io::Error::other(path.display().to_string()))
    }

    if visit(root, root, files).is_ok_and(|count| count == files.len()) {
        Ok(())
    } else {
        Err(occupied(root))
    }
}

impl Gallery<'_> {
    pub fn destination(&self, name: &str) -> Result<PathBuf, Error> {
        let path = Path::new(name);
        if !matches!(path.components().next(), Some(Component::Normal(_)))
            || path.file_name() != Some(path.as_os_str())
            || name.contains(['/', '\\', '\0'])
        {
            return Err(Error::Request(msg!(
                "Enter one directory name inside the current directory."
            )));
        }
        Ok(std::env::current_dir().map_err(Error::io)?.join(path))
    }

    pub fn copy(&self, example: &Example, name: &str) -> Result<PathBuf, Error> {
        let path = self.destination(name)?;
        self.host
            .create(&path, example.files)
            .map_err(|e| match e.kind() {
                io::ErrorKind::AlreadyExists => occupied(&path),
                _ => Error::io(e),
            })?;
        Ok(path)
    }

    pub(super) fn originals(&self, example: &Example, entry: &Entry) -> Result<Sources, Error> {
        let root = Path::new(&entry.address.workspace);
        let card;
        let previous;
        let files = if entry.address.build == self.build {
            example.files
        } else {
            // Compare with the original files of the release that owns the run.
            card = self.json(root, Some(entry), &["get", "examples", example.name])?;
            previous = card["data"]["files"]
                .as_object()
                .ok_or_else(changed)?
                .iter()
                .map(|(name, value)| Ok((name.as_str(), value.as_str().ok_or_else(changed)?)))
                .collect::<Result<Vec<_>, Error>>()?;
            &previous
        };
        intact(root, files)?;

        let mut sources = Sources::default();
        for &(name, body) in files {
            if name == "autopilot.toml" {
                sources.project = body.into();
            } else if let Some(graph) = name
                .strip_prefix("workflows/")
                .and_then(|s| s.strip_suffix(".toml"))
            {
                sources.workflows.insert(graph.into(), body.into());
            }
        }
        Ok(sources)
    }

    // A manual add can pin changed definitions even if the owner restores
    // the original files before returning to the gallery.
    pub(super) fn checked_plan(&self, example: &Example, entry: &Entry) -> Result<Value, Error> {
        let sources = self.originals(example, entry)?;
        let a = &entry.address;
        let mut plan = self.json(Path::new(&a.workspace), Some(entry), &["plan"])?;
        if plan["runId"] != a.id {
            return Err(changed());
        }
        if plan["data"]["queue"]["catalog"] != serde_json::to_value(sources).map_err(bad_reply)? {
            return Err(Error::Request(msg!(
                "The saved queue uses different project files. Check ap plan in {path} and cancel with ap cancel --run {id} before repeating.",
                path = &a.workspace,
                id = &a.id
            )));
        }
        Ok(plan["data"].take())
    }

    pub(super) fn prepare_project(&self, example: &Example, root: &Path) -> Result<bool, Error> {
        Ok(match root.symlink_metadata() {
            Ok(_) => {
                intact(root, example.files)?;
                false
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                self.host.create(root, example.files).map_err(Error::io)?;
                true
            }
            Err(e) => return Err(Error::io(e)),
        })
    }

    pub(super) fn prepare_queue(
        &self,
        example: &Example,
        adds: &[Add],
        root: &Path,
        run_id: &mut Option<String>,
    ) -> Result<Entry, Error> {
        let created = self.prepare_project(example, root)?;
        let mut import = || -> Result<(), Error> {
            let mut jobs: Vec<Job> = Vec::new();
            for add in adds {
                if (self.interrupted)() {
                    return Err(Error::Interrupted);
                }
                let ids: Vec<_> = jobs
                    .iter()
                    .filter_map(|job| {
                        Some((job.source.as_ref()?.key.as_str(), job.job_id.as_str()))
                    })
                    .collect();
                let args = add.args(&ids)?;
                let before = self.current(example)?;
                let mut reply = match self.json(root, None, &args) {
                    // Another project may have held the SQLite writer. Only
                    // reconsider a refused write with an unchanged queue and
                    // intact local inputs. Never replay an unknown outcome.
                    Err(Error::Conflict(_))
                        if !(self.interrupted)() && self.current(example)? == before =>
                    {
                        intact(root, example.files)?;
                        self.json(root, None, &args)?
                    }
                    other => other?,
                };
                let id = reply["runId"].as_str().ok_or_else(changed)?;
                if run_id.get_or_insert_with(|| id.into()) != id {
                    return Err(changed());
                }
                jobs = serde_json::from_value(reply["data"]["queue"]["jobs"].take())
                    .map_err(bad_reply)?;
            }
            Ok(())
        };
        let result = import();
        // A killed add may already have committed its first record. Consult
        // the index even when its reply was lost.
        let current = self
            .current(example)?
            .filter(|e| !e.closed && Path::new(&e.address.workspace) == root);
        if let Some(entry) = &current {
            *run_id = Some(entry.address.id.clone());
        } else if created && run_id.is_none() && result.is_err() {
            intact(root, example.files)?;
            fs::remove_dir_all(root).map_err(Error::io)?;
        }
        result?;
        current.ok_or_else(changed)
    }

    pub fn outputs(&self, entry: &Entry, status: &Status) -> Result<Outputs, Error> {
        let a = &entry.address;
        let root = Path::new(&a.workspace);
        let mut outputs = Outputs::default();
        let mut reusable = false;
        for job in &status.jobs {
            let id = &job.job_id;
            let inspected = match self.json(root, Some(entry), &["inspect", id, "--run", &a.id]) {
                Ok(reply) => reply,
                Err(Error::Storage(error)) => {
                    outputs
                        .text
                        .push(msg!("Artifact unavailable. {error}", error).within(id.clone()));
                    continue;
                }
                Err(error) => return Err(error),
            };
            let data = &inspected["data"];
            let nodes = data["nodes"].as_object().ok_or_else(changed)?;
            if nodes
                .values()
                .any(|n| n["diagnostics"]["reuse"]["decision"].is_string())
            {
                reusable = true;
                let mut ran = Vec::new();
                let mut reused = Vec::new();
                for (step, node) in nodes {
                    let diagnostics = &node["diagnostics"];
                    if diagnostics["reuse"]["decision"] == "reused" {
                        reused.push(step.as_str());
                    } else if diagnostics["programStart"] == "confirmed" {
                        ran.push(step.as_str());
                    }
                }
                if !reused.is_empty() {
                    outputs
                        .text
                        .push(msg!("Reused  {steps}", steps = reused.join(", ")));
                }
                if !ran.is_empty() {
                    outputs
                        .text
                        .push(msg!("Ran  {steps}", steps = ran.join(", ")));
                }
            }
            if let Some(items) = data["result"]["outputs"].as_object() {
                for (name, output) in items {
                    let value = &output["value"];
                    if let Some(digest) = output["artifact"].as_str() {
                        let file = data["artifacts"]
                            .as_array()
                            .and_then(|files| {
                                files
                                    .iter()
                                    .find(|f| f["sha256"] == digest && f["name"] == *name)
                            })
                            .ok_or_else(changed)?;
                        let path = file["path"].as_str().ok_or_else(changed)?;
                        let file_name = value.as_str().unwrap_or(name);
                        match artifact(&a.id, path, digest) {
                            Ok(contents) => outputs.files.push(Artifact {
                                name: file_name.to_owned(),
                                path: path.to_owned(),
                                contents,
                            }),
                            Err(e) => outputs.text.push(
                                msg!(
                                    "Artifact unavailable. SHA-256 verification failed. {error}",
                                    error = Message::from(e)
                                )
                                .within(file_name.to_owned()),
                            ),
                        }
                    } else {
                        let text = match value {
                            Value::String(text) => text.clone(),
                            other => other.to_string(),
                        };
                        outputs.text.push(text.into());
                    }
                }
            }
        }
        if reusable && status.state == super::RunState::Succeeded {
            outputs.text.push(msg!(
                "Repeat in the same directory to see which steps reuse results."
            ));
        }
        Ok(outputs)
    }
}

fn artifact(id: &str, path: &str, digest: &str) -> io::Result<Message> {
    let root = crate::app::local("state/autopilot")?;
    let mut bytes = Vec::new();
    let relative = format!("{id}/artifacts/{digest}");
    if root.join(&relative) != Path::new(path)
        || materials::snapshot(&root, &relative, &mut bytes)?.0 != digest
    {
        return Err(io::Error::from(msg!("Damaged artifact")));
    }
    Ok(match String::from_utf8(bytes) {
        Ok(text) => text.into(),
        Err(_) => msg!("Binary artifact. SHA-256 verified."),
    })
}
