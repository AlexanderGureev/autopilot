use sha2::{Digest, Sha256};
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

use super::{
    Error, Map, Plan, Resolved,
    receipt::{Convert, convert_outcome, convert_turn, hex, pack, regular, unpack},
};
use crate::message::msg;

pub(crate) fn file_mode(body: &str) -> u32 {
    if body.starts_with("#!") { 0o755 } else { 0o644 }
}

pub(crate) fn copy(mut source: impl Read, mut dest: impl Write) -> io::Result<String> {
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 65536];

    loop {
        let size = source.read(&mut buffer)?;
        if size == 0 {
            break;
        }

        hash.update(&buffer[..size]);
        dest.write_all(&buffer[..size])?;
    }

    Ok(hex(&hash.finalize()))
}

// Measure regular file bytes under a path without following symlinks.
pub(crate) fn tree_size(path: &Path) -> io::Result<u64> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    if meta.is_file() {
        return Ok(meta.len());
    }
    if !meta.is_dir() {
        return Ok(0);
    }

    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Ok(0),
        Err(e) => return Err(e),
    };
    let mut total = 0u64;
    for entry in entries {
        let entry = entry?;
        total = total.saturating_add(tree_size(&entry.path())?);
    }
    Ok(total)
}

// Remove a file, symlink or directory tree without following symlinks.
// Read-only directories created by tools or package caches are made writable first.
pub(crate) fn remove_tree(path: &Path) -> io::Result<()> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if !meta.is_dir() {
        return fs::remove_file(path);
    }

    if meta.permissions().mode() & 0o700 != 0o700 {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    for entry in fs::read_dir(path)? {
        remove_tree(&entry?.path())?;
    }
    fs::remove_dir(path)
}

pub(crate) fn relative_file(relative: &str) -> io::Result<()> {
    let mut seen = false;
    for part in Path::new(relative).components() {
        match part {
            Component::Normal(_) => seen = true,
            Component::CurDir => {}
            _ => return Err(io::Error::other("expected relative path without '..'")),
        }
    }
    if !seen || relative.contains('\0') {
        return Err(io::Error::other("expected a relative file name"));
    }
    Ok(())
}

fn resolve_regular(workspace: &Path, relative: &str) -> io::Result<PathBuf> {
    relative_file(relative)?;
    let mut current = workspace.to_path_buf();
    let mut parts = Path::new(relative).components().peekable();
    while let Some(part) = parts.next() {
        if part == Component::CurDir {
            continue;
        }
        current.push(part);
        let meta = current.symlink_metadata()?;
        if parts.peek().is_some() {
            if !meta.is_dir() {
                return Err(io::Error::other("expected a directory without symlinks"));
            }
        } else if !meta.is_file() {
            return Err(msg!("not a regular file").into());
        }
    }
    Ok(current)
}

pub(crate) fn snapshot(
    workspace: &Path,
    relative: &str,
    dest: impl Write,
) -> io::Result<(String, Metadata)> {
    let path = resolve_regular(workspace, relative)?;
    let file = File::open(&path)?;
    let meta = file.metadata()?;
    let version = copy(file, dest)?;
    Ok((version, meta))
}

// Compare only the paths named by the merge, even across an owner question.
pub(crate) fn conflict_version(dir: &Path, paths: &[String]) -> Result<String, String> {
    let mut hash = Sha256::new();
    for path in paths {
        match snapshot(dir, path, io::sink()) {
            Ok((digest, meta)) => {
                hash.update([1]);
                hash.update(digest);
                hash.update((meta.permissions().mode() & 0o111).to_le_bytes());
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => hash.update([0]),
            Err(e) => return Err(format!("{path}: {e}")),
        }
    }
    Ok(hex(&hash.finalize()))
}

pub(crate) fn save(workspace: &Path, store: &Path, relative: &str) -> io::Result<String> {
    let temp = tempfile::NamedTempFile::new_in(store)?;
    let (version, _) = snapshot(workspace, relative, temp.as_file())?;
    publish(store, temp, &version)?;
    Ok(version)
}

pub(super) fn transfer(source: &Path, store: &Path, hash: &str) -> io::Result<()> {
    let temp = tempfile::NamedTempFile::new_in(store)?;
    verify_file(source, hash, temp.as_file())?;
    publish(store, temp, hash)
}

fn publish(store: &Path, temp: tempfile::NamedTempFile, version: &str) -> io::Result<()> {
    temp.as_file().sync_all()?;
    let dir = File::open(store)?;
    dir.lock_shared()?;
    match temp.persist_noclobber(store.join(version)) {
        Ok(_) => dir.sync_all()?,
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
            verify_file(store, version, io::sink())?;
        }
        Err(e) => return Err(e.error),
    }
    Ok(())
}

// Several inputs can have identical bytes but different source paths.
// Publish one copy per digest and recheck workspace sources before commit.
#[derive(Default)]
pub(crate) struct Staged {
    pub files: Map<tempfile::NamedTempFile>,
    originals: Vec<(String, String)>,
}

impl Staged {
    fn capture(&mut self, root: &str, relative: &str, dest: &File) -> io::Result<(String, u64)> {
        let (hash, meta) = snapshot(Path::new(root), relative, dest)?;
        self.originals.push((relative.to_owned(), hash.clone()));
        Ok((hash, meta.len()))
    }

    pub(crate) fn check_sources(&self, workspace: &str) -> Result<(), super::WriteError> {
        for (path, expected) in &self.originals {
            match snapshot(Path::new(workspace), path, io::sink()) {
                Ok((actual, _)) if actual == *expected => {}
                Ok(_) => {
                    return Err(super::WriteError::Conflict(
                        format!("{path}: changed before commit").into(),
                    ));
                }
                Err(e) => {
                    return Err(super::WriteError::Conflict(
                        format!("{path}: changed before commit: {e}").into(),
                    ));
                }
            }
        }
        Ok(())
    }
}

impl Plan {
    // Closure, status, inspect and clean use the same graph exports.
    // Intermediate step outputs stay private to each job or audit.
    pub(super) fn exported<'a>(
        &'a self,
        state: &'a super::State,
    ) -> impl Iterator<Item = (&'a str, &'a str, Option<usize>, u64, &'a str)> {
        let graphs = self
            .queue
            .iter()
            .flat_map(|q| q.owners().map(|(id, _, _)| id))
            .filter_map(|id| Some((id.as_str(), state.status(id)?)));
        let direct = self
            .queue
            .is_none()
            .then_some((self.job_id.as_str(), state.result()));

        graphs
            .chain(direct)
            .filter_map(|(id, status)| match status {
                super::Status::Succeeded { outputs } => Some((id, outputs)),
                _ => None,
            })
            .flat_map(|(id, outputs)| {
                outputs.iter().flat_map(move |(name, material)| {
                    material.files().map(move |(index, version, hash)| {
                        (id, name.as_str(), index, version, hash)
                    })
                })
            })
    }
}

impl super::Commit<'_> {
    // A process receipt proves what the program returned. Before publishing
    // success we also need the bytes of each accepted or exported artifact.
    pub(crate) fn materials(&self) -> super::Names {
        use super::{Intent, Status, Turn};
        let plan = &self.before.plan;
        let mut required: super::Names = plan.input_artifacts.values().cloned().collect();
        if let super::Event::Revise { plan, .. } = &self.record.event {
            required.extend(plan.input_artifacts.values().cloned());
        }
        let retry = match &self.record.event {
            super::Event::Retry { attempt_id, .. } => self.before.state.assigned(attempt_id),
            _ => None,
        };
        let issued = self
            .record
            .actions
            .iter()
            .filter_map(|intent| match intent {
                Intent::Start(a) => Some(a.as_ref()),
                Intent::Stop { .. } => None,
            });
        for a in issued.chain(retry) {
            let document = plan
                .queue
                .as_ref()
                .and_then(|q| q.jobs.iter().find(|j| j.job_id == a.job_id))
                .and_then(|job| job.source.as_ref())
                .filter(|s| s.document.is_some());
            let previous = match &a.turn {
                Turn::Repair {
                    previous_outputs, ..
                } => Some(previous_outputs.values()),
                _ => None,
            };
            let materials = a.inputs.values().chain(previous.into_iter().flatten());
            required.extend(document.map(|s| s.revision.clone()));
            required.extend(materials.flat_map(|m| m.files().map(|(_, _, hash)| hash.to_owned())));
            if let Some(report) = a.work.as_ref().and_then(|w| w.report.as_ref()) {
                required.extend(report.artifacts.values().cloned());
            }
        }
        for change in self.record.changes.values() {
            if let Status::Succeeded { outputs } = change {
                required.extend(
                    outputs
                        .values()
                        .flat_map(|m| m.files().map(|(_, _, hash)| hash.to_owned())),
                );
            }
        }
        if matches!(self.state.result(), Status::Succeeded { .. }) {
            required.extend(plan.exported(self.state).map(|(.., hash)| hash.to_owned()));
        }
        required
    }
}

impl super::Record {
    pub(crate) fn stage(
        &mut self,
        previous: &Plan,
        store: &Path,
        staged: &mut Staged,
    ) -> Result<Map<String>, super::WriteError> {
        self.event.convert_outputs(pack)?;
        decision_values(&mut self.changes, &mut self.actions, None)?;
        match &mut self.event {
            super::Event::Revise { plan, .. } => plan.stage_inputs(Some(previous), store, staged),
            _ => Ok(Map::new()),
        }
    }

    pub(crate) fn restore<'a>(
        &'a mut self,
        previous: &'a Plan,
        store: &Path,
        references: Map<String>,
    ) -> Result<&'a Plan, String> {
        self.event.convert_outputs(unpack)?;
        let active: &Plan = match &mut self.event {
            super::Event::Revise { plan, .. } => {
                plan.restore_inputs(store, references)?;
                plan
            }
            _ if references.is_empty() => previous,
            _ => return Err("unexpected input references".into()),
        };
        decision_values(&mut self.changes, &mut self.actions, Some(&active.inputs))?;
        Ok(active)
    }
}

fn decision_values(
    changes: &mut Map<super::Status>,
    actions: &mut [super::Intent],
    inputs: Option<&super::Values>,
) -> Result<(), String> {
    let convert: Convert = if inputs.is_some() { unpack } else { pack };
    for status in changes.values_mut() {
        if let super::Status::Succeeded { outputs } = status {
            for value in outputs.values_mut() {
                convert(&mut value.value)?;
            }
        }
    }
    for intent in actions {
        let super::Intent::Start(action) = intent else {
            continue;
        };
        for input in action.inputs.values_mut() {
            // Assignment values already have a single address in their
            // plan revision. Do not persist a second copy in each action.
            if let Some(key) = input.source.strip_prefix("input.") {
                input.value = match inputs {
                    None => serde_json::Value::Null,
                    Some(values) if input.value.is_null() => crate::core::input_at(values, key)
                        .ok_or("missing assigned input")?
                        .clone(),
                    Some(_) => return Err("unexpected assigned input value".into()),
                };
            } else {
                convert(&mut input.value)?;
            }
        }
        action
            .assignment
            .outputs
            .values_mut()
            .try_for_each(convert)?;
        convert_turn(&mut action.turn, convert)?;
        if let Some(report) = action.work.as_mut().and_then(|w| w.report.as_mut()) {
            report.outputs.values_mut().try_for_each(convert)?;
        }
        for item in &mut action.recovery {
            if let crate::core::Evidence::Attempt { outcome, turn, .. } = item {
                convert_outcome(outcome, convert)?;
                convert_turn(turn, convert)?;
            }
        }
    }
    Ok(())
}

impl Plan {
    fn convert_literals(&mut self, convert: Convert) -> Result<(), String> {
        for step in self.nodes.values_mut() {
            for input in step.inputs.values_mut() {
                if let Resolved::Literal { value, .. } = input {
                    convert(value)?;
                }
            }
            if let Some(super::Condition::Equal { eq, .. }) = &mut step.when {
                convert(eq)?;
            }
        }
        for definition in self.definitions.values_mut() {
            let contract = &mut definition.contract;
            contract.outputs.values_mut().try_for_each(convert)?;
            for inputs in contract.inputs.values_mut() {
                match inputs {
                    super::InputSchema::Single(schema) => convert(schema)?,
                    super::InputSchema::Intersection { schemas, .. } => {
                        schemas.iter_mut().try_for_each(convert)?
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn inspect_inputs(mut self) -> Result<Self, Error> {
        for step in self.nodes.values() {
            let contract = &self.definitions[&step.uses].contract;
            for (port, binding) in &step.inputs {
                if let Resolved::From { from } = binding
                    && let Some(key) = from.strip_prefix("input.")
                    && contract.inputs[port].artifact()
                    && !self.input_artifacts.contains_key(key)
                {
                    let (hash, _) = snapshot(
                        Path::new(&self.workspace),
                        crate::core::input_at(&self.inputs, key)
                            .unwrap()
                            .as_str()
                            .unwrap(),
                        io::sink(),
                    )
                    .map_err(|e| {
                        Error::Request(format!("{from}: expected artifact file, {e}").into())
                    })?;
                    self.input_artifacts.insert(key.into(), hash);
                }
            }
        }
        Ok(self)
    }

    pub(crate) fn stage_inputs(
        &mut self,
        previous: Option<&Plan>,
        store: &Path,
        staged: &mut Staged,
    ) -> Result<Map<String>, super::WriteError> {
        let mut documents = super::Names::new();
        if let Some(q) = &self.queue {
            for job in &q.jobs {
                let Some(origin) = &job.source else { continue };
                let Some(doc) = &origin.document else {
                    continue;
                };
                documents.insert(job.job_id.clone());
                let old = previous
                    .and_then(|p| p.queue.as_ref())
                    .and_then(|q| q.producer(&origin.name, &origin.key));
                if old.is_some_and(|old| old.source.as_ref() == Some(origin)) {
                    continue;
                }

                let file = tempfile::NamedTempFile::new_in(store).map_err(|e| e.to_string())?;
                let (hash, size) = if q.target.is_some()
                    && let Some(edition) = q.editions.get(&job.job_id)
                {
                    // The input is a blob of the pinned base. The user's checkout
                    // may already have advanced or switched branches.
                    let bytes = edition.text.as_bytes();
                    file.as_file().write_all(bytes).map_err(|e| e.to_string())?;
                    (super::receipt::digest(bytes), bytes.len() as u64)
                } else {
                    staged
                        .capture(&self.workspace, &doc.path, file.as_file())
                        .map_err(|e| format!("{}: {e}", doc.path))?
                };
                if hash != origin.revision || size != doc.size {
                    return Err(super::WriteError::Conflict(
                        format!("{}: changed before commit", doc.path).into(),
                    ));
                }
                staged.files.insert(hash, file);
            }
        }
        for (key, hash) in &self.input_artifacts {
            if key
                .split_once('/')
                .is_some_and(|(job, port)| documents.contains(job) && !port.contains('/'))
            {
                continue;
            }
            if previous.is_some_and(|p| p.input_artifacts.get(key) == Some(hash)) {
                continue;
            }
            let file = tempfile::NamedTempFile::new_in(store).map_err(|e| e.to_string())?;
            let (saved, _) = staged
                .capture(
                    &self.workspace,
                    crate::core::input_at(&self.inputs, key)
                        .unwrap()
                        .as_str()
                        .unwrap(),
                    file.as_file(),
                )
                .map_err(|e| format!("input.{key}: {e}"))?;
            if saved != *hash {
                return Err(super::WriteError::Conflict(
                    format!("input.{key}: artifact changed before commit").into(),
                ));
            }
            staged.files.insert(hash.clone(), file);
        }

        let mut references = Map::new();
        for (key, value) in &mut self.inputs {
            let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
            const INLINE_BYTES: usize = 4096;
            if bytes.len() < INLINE_BYTES {
                // Decode each JSON input at its original depth, independently
                // of the envelope surrounding a saved plan or queue revision.
                *value = String::from_utf8(bytes)
                    .expect("serialized JSON is UTF-8")
                    .into();
                continue;
            }
            let hash = super::receipt::digest(&bytes);
            if previous.is_none_or(|p| p.inputs.get(key) != Some(value)) {
                let mut file = tempfile::NamedTempFile::new_in(store).map_err(|e| e.to_string())?;
                file.write_all(&bytes).map_err(|e| e.to_string())?;
                staged.files.insert(hash.clone(), file);
            }
            references.insert(key.clone(), hash);
        }
        for key in references.keys() {
            self.inputs.remove(key);
        }
        self.convert_literals(pack)?;
        Ok(references)
    }

    pub(crate) fn restore_inputs(
        &mut self,
        store: &Path,
        references: Map<String>,
    ) -> Result<(), String> {
        for (name, pkg) in &self.packages {
            if !super::is_commit_oid(&pkg.commit) || !super::receipt::is_digest(&pkg.sha256) {
                return Err(format!("package {name}: invalid commit or package digest"));
            }
        }
        for (name, definition) in &self.definitions {
            if let Some(pkg) = &definition.package
                && !self.packages.contains_key(pkg)
            {
                return Err(format!("{name}: missing package metadata for {pkg}"));
            }
            if definition.operation.reusable()
                && !definition
                    .operation
                    .pin()
                    .is_some_and(super::receipt::is_digest)
            {
                return Err(format!("{name}: missing or invalid program digest"));
            }
        }
        self.convert_literals(unpack)?;
        for value in self.inputs.values_mut() {
            unpack(value)?;
        }

        for (key, hash) in references {
            let bytes = read_value(store, &hash).map_err(|e| format!("input.{key}: {e}"))?;
            let value =
                crate::core::json_value(std::str::from_utf8(&bytes).map_err(|e| e.to_string())?)?;
            if self.inputs.insert(key, value).is_some() {
                return Err("duplicate stored input".into());
            }
        }
        Ok(())
    }
}

pub(crate) fn verify(store: &Path, hash: &str) -> io::Result<u64> {
    Ok(verify_file(store, hash, io::sink())?.len())
}

pub(crate) fn verify_file(store: &Path, hash: &str, dest: impl Write) -> io::Result<Metadata> {
    if !super::receipt::is_digest(hash) {
        return Err(io::Error::other("invalid artifact digest"));
    }
    let (file, meta) = regular(&store.join(hash))?;
    if copy(file, dest)? != hash {
        return Err(io::Error::other("damaged artifact"));
    }
    Ok(meta)
}

fn read_value(store: &Path, hash: &str) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    verify_file(store, hash, &mut bytes)?;
    Ok(bytes)
}

pub(super) fn local(
    root: &Path,
    job: &str,
    generation: usize,
    previous: Option<&str>,
) -> io::Result<(String, String)> {
    let work = root.join("work");
    let path = work.join(format!("{job}-{generation}"));

    if previous.is_none() && !path.try_exists()? {
        if !work.symlink_metadata()?.is_dir() {
            return Err(io::Error::other("invalid work directory"));
        }
        fs::create_dir(&path)?;
    }

    let identity = super::receipt::identity(&path)
        .map_err(|_| msg!("Restore the job directory {path}", path = path.display()))?;
    if previous.is_some_and(|expected| identity != expected) {
        return Err(msg!(
            "The job directory {path} was replaced",
            path = path.display()
        )
        .into());
    }
    Ok((path.display().to_string(), identity))
}

pub(super) fn check_local(root: &Path, queue: bool) -> io::Result<()> {
    if fs::read_dir(root.join("git"))?
        .next()
        .transpose()?
        .is_some()
    {
        return Err(io::Error::other("unexpected repository materials"));
    }
    if !queue
        && fs::read_dir(root.join("work"))?
            .next()
            .transpose()?
            .is_some()
    {
        return Err(io::Error::other("unexpected job directory"));
    }
    Ok(())
}

// An absent archive is legal for specs. An absent files source is not.
pub(crate) fn source_directory(
    root: &Path,
    folder: &str,
    store: Option<&Path>,
) -> io::Result<Option<PathBuf>> {
    let invalid = || io::Error::other("expected a directory relative to project root");
    if folder.is_empty() || folder.contains('\0') {
        return Err(invalid());
    }
    let mut dir = root.to_path_buf();
    let mut seen = false;
    for part in Path::new(folder).components() {
        let name = match part {
            Component::Normal(name) => name,
            Component::CurDir => continue,
            _ => return Err(invalid()),
        };
        seen = true;
        dir.push(name);
        match dir.symlink_metadata() {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(io::Error::other("expected a directory")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    if !seen {
        return Err(invalid());
    }
    if let Some(store) = store
        && dir.canonicalize()?.starts_with(store)
    {
        return Err(io::Error::other("cannot import from Autopilot storage"));
    }
    Ok(Some(dir))
}

// A live worktree must be inspected literally, without Git attributes or filters.
pub(crate) fn documents(
    root: &Path,
    dirs: &[&str],
    store: Option<&Path>,
    selected: impl Fn(&str) -> bool,
) -> Result<super::sources::Documents, String> {
    let mut docs = super::sources::Documents::default();
    for folder in dirs {
        let mut scan = || -> io::Result<()> {
            let Some(dir) = source_directory(root, folder, store)? else {
                return Ok(());
            };
            for entry in fs::read_dir(&dir)? {
                let entry = entry?;
                let file_name = entry.file_name();
                let Some(name) = file_name.to_str() else {
                    let path = format!("{folder}/{}", file_name.to_string_lossy());
                    if selected(&path) {
                        docs.problems.insert(path, "expected UTF-8 name".into());
                    }
                    continue;
                };
                let path = format!("{folder}/{name}");
                if !selected(&path) {
                    continue;
                }
                let mut data = Vec::new();
                match snapshot(root, &path, &mut data)
                    .and_then(|(_, m)| Ok((String::from_utf8(data).map_err(io::Error::other)?, m)))
                {
                    Ok((text, m)) => {
                        if m.permissions().mode() & 0o100 != 0 {
                            docs.executable.insert(path.clone());
                        }
                        docs.files.insert(path, text);
                    }
                    Err(e) => {
                        docs.problems.insert(path, e.to_string());
                    }
                }
            }
            Ok(())
        };
        scan().map_err(|e| format!("{folder}: {e}"))?;
    }
    Ok(docs)
}
