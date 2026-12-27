use super::{
    Add, Artifact, AuditResult, Error, Example, Gallery, Job, Outputs, Requirements, Status,
    bad_reply, changed, materials, occupied,
};
use crate::app::environment;
use crate::app::receipt;
use crate::app::runs::{self, Entry, Scope};
use crate::app::{Map, Sources};
use crate::message::{Message, msg};
use serde_json::Value;
use std::ffi::OsString;
use std::fs::{self, DirBuilder};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

fn metadata_env(strip_path: bool, extra: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    let mut env = environment::offline();
    if strip_path {
        env.retain(|(name, _)| name != "PATH");
    }
    for name in ["TERM", "NO_COLOR", "AUTOPILOT_LANG"] {
        if let Some(value) = std::env::var_os(name) {
            env.push((name.into(), value));
        }
    }
    env.extend(extra.iter().map(|&(k, v)| (k.into(), v.into())));
    env
}

fn verify_clients(
    root: &Path,
    clients: &[String],
    expected_files: Option<&[(&str, &str)]>,
) -> Result<(), Error> {
    if clients.is_empty() {
        return Ok(());
    }
    let bin_dir = root.join("bin");
    match bin_dir.symlink_metadata() {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => {
            let client = &clients[0];
            return Err(Error::Request(msg!(
                "Local simulator {client} at {path} must be a regular executable file, not a link.",
                client,
                path = bin_dir.join(client).display()
            )));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let client = &clients[0];
            return Err(Error::Request(msg!(
                "Local simulator {client} is missing at {path}. Restore the original demo files instead of using a system client.",
                client,
                path = bin_dir.join(client).display()
            )));
        }
        Err(e) => return Err(Error::io(e)),
    }

    for client in clients {
        let path = bin_dir.join(client);
        let meta = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(Error::Request(msg!(
                    "Local simulator {client} is missing at {path}. Restore the original demo files instead of using a system client.",
                    client,
                    path = path.display()
                )));
            }
            Err(e) => return Err(Error::io(e)),
        };
        if !meta.is_file() {
            return Err(Error::Request(msg!(
                "Local simulator {client} at {path} must be a regular executable file, not a link.",
                client,
                path = path.display()
            )));
        }
        if rustix::fs::access(&path, rustix::fs::Access::EXEC_OK).is_err() {
            return Err(Error::Request(msg!(
                "Local simulator {client} at {path} is not executable. Restore permissions instead of using a system client.",
                client,
                path = path.display()
            )));
        }
        if let Some(files) = expected_files {
            let rel = format!("bin/{client}");
            let Some((_, body)) = files.iter().find(|(name, _)| *name == rel) else {
                return Err(Error::Request(msg!(
                    "Local simulator {client} is missing at {path}. Restore the original demo files instead of using a system client.",
                    client,
                    path = path.display()
                )));
            };
            if meta.permissions().mode() & 0o7777 != materials::file_mode(body)
                || meta.len() != body.len() as u64
                || fs::read(&path).map_err(Error::io)? != body.as_bytes()
            {
                return Err(Error::Request(msg!(
                    "Local simulator {client} at {path} was changed. Restore the original demo files instead of using a system client.",
                    client,
                    path = path.display()
                )));
            }
        }
    }
    Ok(())
}

fn canonical_path(path: &Path) -> io::Result<PathBuf> {
    let mut current = PathBuf::new();
    let mut on_disk = true;
    for part in path.components() {
        match part {
            Component::RootDir => current.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                current.pop();
                if on_disk {
                    current = current.canonicalize()?;
                }
            }
            Component::Normal(name) => {
                current.push(name);
                if on_disk {
                    match current.canonicalize() {
                        Ok(real) => current = real,
                        Err(e) if e.kind() == io::ErrorKind::NotFound => on_disk = false,
                        Err(e) => return Err(e),
                    }
                }
            }
            Component::Prefix(_) => current.push(part),
        }
    }
    Ok(current)
}

fn cache_root() -> Result<PathBuf, Error> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| Error::io(io::Error::other("expected absolute HOME")))?;
    let home_real = home.canonicalize().map_err(Error::io)?;
    let state = crate::app::local("state/autopilot").map_err(Error::io)?;
    let data = crate::app::local("share/autopilot").map_err(Error::io)?;
    let separate = |candidate: &Path| {
        let target = candidate.join("autopilot");
        !target.starts_with(&state)
            && !state.starts_with(&target)
            && !target.starts_with(&data)
            && !data.starts_with(&target)
    };
    if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        let resolved = canonical_path(&xdg).map_err(Error::io)?;
        if separate(&resolved) {
            return Ok(resolved);
        }
    }
    let fallback = canonical_path(&home_real.join(".cache")).map_err(Error::io)?;
    if separate(&fallback) {
        return Ok(fallback);
    }
    Err(Error::Request(msg!(
        "Choose separate XDG cache, data and state directories."
    )))
}

fn ensure_dir_no_symlinks(base: &Path, parts: &[&str]) -> io::Result<PathBuf> {
    let mut current = base.to_path_buf();
    for part in parts {
        current.push(part);
        match current.symlink_metadata() {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => {
                return Err(io::Error::other(format!(
                    "{}: expected a directory without symlinks",
                    current.display()
                )));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                match DirBuilder::new().mode(0o700).create(&current) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                        if !current.symlink_metadata()?.is_dir() {
                            return Err(io::Error::other(format!(
                                "{}: expected a directory without symlinks",
                                current.display()
                            )));
                        }
                    }
                    Err(e) => return Err(e),
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok(current)
}

fn prepare_tools_dir(
    name: &str,
    root: &Path,
    tools: &[String],
    clients: &[String],
    strict: bool,
) -> Result<Option<PathBuf>, Error> {
    let mut resolved = Vec::with_capacity(tools.len());
    for tool in tools {
        if clients.iter().any(|c| c == tool) {
            return Err(Error::Request(msg!(
                "Local simulator {client} at {path} does not have exclusive priority in the demo environment.",
                client = tool,
                path = root.join("bin").join(tool).display()
            )));
        }
        match runs::executable(&root.to_string_lossy(), name, tool) {
            Ok(path) => resolved.push((tool.as_str(), path)),
            Err(_) if strict => {
                return Err(Error::MissingTool(msg!(
                    "Install {tool} on PATH to run {name}.",
                    tool,
                    name
                )));
            }
            Err(_) => {}
        }
    }
    if resolved.is_empty() {
        return Ok(None);
    }
    resolved.sort_unstable();

    let key = resolved
        .iter()
        .map(|(tool, path)| format!("{tool}={path}"))
        .collect::<Vec<_>>()
        .join("\n");
    let digest = receipt::digest(key.as_bytes());
    let base = cache_root()?;
    fs::create_dir_all(&base).map_err(Error::io)?;
    let dir =
        ensure_dir_no_symlinks(&base, &["autopilot", "demo-tools", &digest]).map_err(Error::io)?;

    for (tool, abs_path) in resolved {
        let escaped = abs_path.replace('\'', "'\\''");
        let body = format!("#!/bin/sh\nexec '{escaped}' \"$@\"\n");
        let target = dir.join(tool);
        let check = || -> io::Result<()> {
            let meta = target.symlink_metadata()?;
            if meta.is_file()
                && meta.permissions().mode() & 0o7777 == 0o755
                && fs::read(&target)? == body.as_bytes()
            {
                return Ok(());
            }
            Err(io::Error::other(format!(
                "{}: unexpected demo tool wrapper",
                target.display()
            )))
        };
        match target.symlink_metadata() {
            Ok(_) => check().map_err(Error::io)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let mut temp = tempfile::Builder::new()
                    .prefix(".tool-")
                    .tempfile_in(&dir)
                    .map_err(Error::io)?;
                temp.write_all(body.as_bytes()).map_err(Error::io)?;
                temp.as_file()
                    .set_permissions(fs::Permissions::from_mode(0o755))
                    .map_err(Error::io)?;
                temp.as_file().sync_all().map_err(Error::io)?;
                match temp.persist_noclobber(&target) {
                    Ok(_) => {}
                    Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
                        check().map_err(Error::io)?;
                    }
                    Err(e) => return Err(Error::io(e.error)),
                }
            }
            Err(e) => return Err(Error::io(e)),
        }
    }
    Ok(Some(dir))
}

fn tool_only_env(
    name: &str,
    root: &Path,
    requirements: &Requirements,
    extra: &[(&str, &str)],
) -> Result<Vec<(OsString, OsString)>, Error> {
    if requirements.clients.is_empty() {
        return Ok(metadata_env(false, extra));
    }
    let mut env = metadata_env(true, extra);
    if let Some(dir) = prepare_tools_dir(
        name,
        root,
        &requirements.tools,
        &requirements.clients,
        false,
    )? {
        env.push(("PATH".into(), dir.into_os_string()));
    }
    Ok(env)
}

fn client_env(
    name: &str,
    root: &Path,
    requirements: &Requirements,
    expected_files: Option<&[(&str, &str)]>,
    extra: &[(&str, &str)],
) -> Result<Vec<(OsString, OsString)>, Error> {
    if requirements.clients.is_empty() {
        return Ok(metadata_env(false, extra));
    }
    verify_clients(root, &requirements.clients, expected_files)?;
    let bin_dir = root.join("bin");
    let mut paths = vec![bin_dir.as_path()];
    let tools_dir =
        prepare_tools_dir(name, root, &requirements.tools, &requirements.clients, true)?;
    if let Some(dir) = &tools_dir {
        paths.push(dir.as_path());
    }
    let child_path =
        std::env::join_paths(paths).map_err(|e| Error::Runtime(e.to_string().into()))?;
    for client in &requirements.clients {
        let expected = bin_dir.join(client);
        let matches: Vec<_> = std::env::split_paths(&child_path)
            .map(|dir| dir.join(client))
            .filter(|p| {
                p.symlink_metadata().is_ok_and(|m| m.is_file())
                    && rustix::fs::access(p, rustix::fs::Access::EXEC_OK).is_ok()
            })
            .collect();
        if !bin_dir.is_absolute() || matches != [expected.clone()] {
            return Err(Error::Request(msg!(
                "Local simulator {client} at {path} does not have exclusive priority in the demo environment.",
                client,
                path = expected.display()
            )));
        }
    }
    let mut env = metadata_env(true, extra);
    env.push(("PATH".into(), child_path));
    Ok(env)
}

// Compare the entire tree, including unexpected entries and empty folders.
// Check each component before descending into it.
fn intact(root: &Path, files: &[(&str, &str)], allow_git: bool) -> Result<(), Error> {
    fn visit(
        root: &Path,
        path: &Path,
        files: &[(&str, &str)],
        allow_git: bool,
    ) -> io::Result<usize> {
        let meta = path.symlink_metadata()?;
        let relative = path.strip_prefix(root).unwrap();
        if relative == Path::new(".git") {
            return if allow_git && meta.is_dir() {
                Ok(0)
            } else {
                Err(io::Error::other(path.display().to_string()))
            };
        }
        if meta.is_dir()
            && files
                .iter()
                .any(|(name, _)| Path::new(name).starts_with(relative))
        {
            let mut count = 0;
            for entry in fs::read_dir(path)? {
                count += visit(root, &entry?.path(), files, allow_git)?;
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

    if visit(root, root, files, allow_git).is_ok_and(|count| count == files.len()) {
        Ok(())
    } else {
        Err(occupied(root))
    }
}

impl Gallery<'_> {
    pub(super) fn metadata_env(&self, example: &Example) -> Vec<(OsString, OsString)> {
        metadata_env(example.has_clients(), example.env())
    }

    pub(super) fn tool_only_env(
        &self,
        example: &Example,
        root: &Path,
        requirements: &Requirements,
    ) -> Result<Vec<(OsString, OsString)>, Error> {
        tool_only_env(example.name, root, requirements, example.env())
    }

    pub(super) fn client_env(
        &self,
        example: &Example,
        root: &Path,
        requirements: &Requirements,
        expected_files: Option<&[(&str, &str)]>,
    ) -> Result<Vec<(OsString, OsString)>, Error> {
        client_env(
            example.name,
            root,
            requirements,
            expected_files,
            example.env(),
        )
    }

    pub(super) fn read_env(
        &self,
        example: &Example,
        entry: &Entry,
    ) -> Result<Vec<(OsString, OsString)>, Error> {
        if matches!(entry.address.scope, Scope::Git(_)) {
            self.tool_only_env(
                example,
                Path::new(&entry.address.workspace),
                &example.requirements(),
            )
        } else {
            Ok(self.metadata_env(example))
        }
    }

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

    pub(super) fn originals(
        &self,
        example: &Example,
        entry: &Entry,
        clients: &[String],
    ) -> Result<Sources, Error> {
        let root = Path::new(&entry.address.workspace);
        let card;
        let previous;
        let files = if entry.address.build == self.build {
            example.files
        } else {
            // Compare with the original files of the release that owns the run.
            let env = self.metadata_env(example);
            card = self.json(root, Some(entry), &["get", "examples", example.name], &env)?;
            previous = card["data"]["files"]
                .as_object()
                .ok_or_else(changed)?
                .iter()
                .map(|(name, value)| Ok((name.as_str(), value.as_str().ok_or_else(changed)?)))
                .collect::<Result<Vec<_>, Error>>()?;
            &previous
        };
        verify_clients(root, clients, Some(files))?;
        let repo = example.repository();
        intact(root, files, repo.is_some())?;
        if let Some(repo) = repo {
            self.host.verify_git(root, &repo, files)?;
        }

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
    pub(super) fn checked_plan(
        &self,
        example: &Example,
        entry: &Entry,
        requirements: &Requirements,
    ) -> Result<Value, Error> {
        let sources = self.originals(example, entry, &requirements.clients)?;
        let a = &entry.address;
        let root = Path::new(&a.workspace);
        let env = self.tool_only_env(example, root, requirements)?;
        let mut plan = self.json(root, Some(entry), &["plan"], &env)?;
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
        let repo = example.repository();
        let clients = example.requirements().clients;
        Ok(match root.symlink_metadata() {
            Ok(_) => {
                verify_clients(root, &clients, Some(example.files))?;
                intact(root, example.files, repo.is_some())?;
                if let Some(repo) = repo {
                    self.host.verify_git(root, &repo, example.files)?;
                }
                false
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                self.host.create(root, example.files).map_err(Error::io)?;
                if let Err(err) = verify_clients(root, &clients, Some(example.files)) {
                    let _ = fs::remove_dir_all(root);
                    return Err(err);
                }
                if let Some(repo) = repo
                    && let Err(err) = self.host.init_git(root, &repo)
                {
                    let _ = fs::remove_dir_all(root);
                    return Err(err);
                }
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
        let repo = example.repository();
        let requirements = example.requirements();
        let env = self.tool_only_env(example, root, &requirements)?;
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
                let mut reply = match self.json(root, None, &args, &env) {
                    // Another project may have held the SQLite writer. Only
                    // reconsider a refused write with an unchanged queue and
                    // intact local inputs. Never replay an unknown outcome.
                    Err(Error::Conflict(_))
                        if !(self.interrupted)() && self.current(example)? == before =>
                    {
                        verify_clients(root, &requirements.clients, Some(example.files))?;
                        intact(root, example.files, repo.is_some())?;
                        if let Some(repo) = repo {
                            self.host.verify_git(root, &repo, example.files)?;
                        }
                        self.json(root, None, &args, &env)?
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
            intact(root, example.files, repo.is_some())?;
            fs::remove_dir_all(root).map_err(Error::io)?;
        }
        result?;
        current.ok_or_else(changed)
    }

    pub fn failure_reason(
        &self,
        example: &Example,
        entry: &Entry,
        id: &str,
    ) -> Result<Option<String>, Error> {
        let a = &entry.address;
        let reply = self.json(
            Path::new(&a.workspace),
            Some(entry),
            &["inspect", id, "--run", &a.id],
            &self.read_env(example, entry)?,
        )?;
        Ok(reply["data"]["nodes"][id]["state"]["reason"]
            .as_str()
            .map(str::to_owned))
    }

    pub fn outputs(
        &self,
        example: &Example,
        entry: &Entry,
        status: &Status,
    ) -> Result<Outputs, Error> {
        let a = &entry.address;
        let root = Path::new(&a.workspace);
        let env = self.read_env(example, entry)?;
        let mut outputs = Outputs::default();
        let mut reusable = false;
        let mut resources = Map::new();
        for job in &status.jobs {
            let id = &job.job_id;
            let inspected =
                match self.json(root, Some(entry), &["inspect", id, "--run", &a.id], &env) {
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
            let is_git_delivery = status.git_result.is_some()
                || job.accepted.is_some()
                || data["delivery"].is_object();
            if !is_git_delivery && status.state == super::RunState::Succeeded {
                for (step, node) in nodes {
                    let review = &node["review"];
                    review_highlights(step, review, &mut outputs.highlights);
                    if let Some(used) = node["planned"]["resources"]
                        .as_array()
                        .filter(|v| !v.is_empty())
                    {
                        resources.insert(
                            step.clone(),
                            used.iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(", "),
                        );
                    }
                    let attempts = node["attemptIds"].as_array().ok_or_else(changed)?;
                    if attempts.len() > 1
                        && (review.is_null() || status.counts.retries.contains_key(step))
                    {
                        let first = attempts[0].as_str().ok_or_else(changed)?;
                        let previous = self.json(
                            root,
                            Some(entry),
                            &["inspect", "--attempt", first, "--run", &a.id],
                            &env,
                        )?;
                        if let Some(message) = previous["data"]["outcome"]["message"].as_str() {
                            outputs.highlights.push(msg!(
                                "First attempt · {step} · {message}",
                                step,
                                message
                            ));
                        }
                        if review.is_null() {
                            outputs.highlights.push(msg!(
                                "Attempts · {step} × {n}",
                                step,
                                n = attempts.len()
                            ));
                        }
                    }
                }
            }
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
                                sha256: digest.to_owned(),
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
                    } else if !is_git_delivery || !matches!(name.as_str(), "base" | "commit") {
                        let text = match value {
                            Value::String(text) => text.clone(),
                            other => other.to_string(),
                        };
                        outputs.text.push(text.into());
                    }
                }
            }
        }
        if status.state == super::RunState::Succeeded
            && status.jobs.iter().any(|j| !j.after.is_empty())
        {
            let events = self.text(
                root,
                Some(entry),
                &["events", "--run", &a.id, "--json"],
                &env,
            )?;
            dispatch_highlights(&events, &status.jobs, &resources, &mut outputs.highlights)?;
        }
        for audit in &status.audits {
            let id = &audit.job_id;
            let inspected =
                match self.json(root, Some(entry), &["inspect", id, "--run", &a.id], &env) {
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
            let state = data["result"]["status"]
                .as_str()
                .unwrap_or("unknown")
                .to_owned();
            let mut messages = Vec::new();
            if let Some(nodes) = data["nodes"].as_object() {
                for (step, node) in nodes {
                    if step == id
                        || step.ends_with("/@base")
                        || node["planned"]["internalTo"].is_string()
                    {
                        continue;
                    }
                    if let Some(message) = node["message"].as_str().filter(|m| !m.is_empty()) {
                        messages.push(message.to_owned());
                    } else if let Some(reason) =
                        node["state"]["reason"].as_str().filter(|m| !m.is_empty())
                    {
                        messages.push(reason.to_owned());
                    }
                }
            }
            outputs.audits.push(AuditResult {
                job_id: id.clone(),
                group: audit.group.clone(),
                state,
                messages,
            });
        }
        if reusable && status.state == super::RunState::Succeeded {
            outputs.text.push(msg!(
                "Repeat in the same directory to see which steps reuse results."
            ));
        }
        Ok(outputs)
    }
}

// The same review appears on the author and its reviewers.
fn review_highlights(step: &str, review: &Value, text: &mut Vec<Message>) {
    if review["author"].as_str() == Some(step) {
        if let Some(feedback) = review["repair"]["repair"].as_array() {
            for issue in feedback {
                if let (Some(check), Some(message)) =
                    (issue["nodeId"].as_str(), issue["message"].as_str())
                {
                    text.push(msg!(
                        "↩ {check} requested a fix · {message}",
                        check,
                        message
                    ));
                }
            }
        }
        if let Some(checks) = review["verdicts"].as_object() {
            let passed = checks
                .iter()
                .filter(|(_, v)| v["accepted"] == true)
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>();
            if !passed.is_empty() {
                text.push(msg!(
                    "✓ Checks passed · {steps}",
                    steps = passed.join(" + ")
                ));
            }
        }
    }
}

// Priority order can differ from the first dispatch of each job.
fn dispatch_highlights(
    events: &str,
    jobs: &[Job],
    resources: &Map<String>,
    text: &mut Vec<Message>,
) -> Result<(), Error> {
    let label = |job: &Job| job.source.as_ref().map_or(&job.job_id, |s| &s.key).clone();
    let mut pending: Map<_> = jobs.iter().map(|j| (j.job_id.clone(), label(j))).collect();
    let mut links = Vec::new();
    for job in jobs {
        for dependency in &job.after {
            if let Some(parent) = pending.get(dependency) {
                links.push(format!("{} ← {parent}", label(job)));
            }
        }
    }
    let mut groups = Vec::new();
    for line in events.lines() {
        let record: Value = serde_json::from_str(line).map_err(bad_reply)?;
        let mut batch = Vec::new();
        for action in record["data"]["actions"].as_array().ok_or_else(changed)? {
            if action["type"] == "start"
                && let Some(mut name) = action["jobId"].as_str().and_then(|job| pending.remove(job))
            {
                if let Some(used) = action["nodeId"].as_str().and_then(|id| resources.get(id)) {
                    name.push_str(&format!(" ({used})"));
                }
                batch.push(name);
            }
        }
        if !batch.is_empty() {
            groups.push(batch.join(" + "));
        }
    }

    if !links.is_empty() {
        text.push(msg!("Dependencies · {links}", links = links.join(", ")));
    }
    if !groups.is_empty() {
        text.push(msg!("Start order · {jobs}", jobs = groups.join(" → ")));
    }
    Ok(())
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
