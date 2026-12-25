use rustix::fs::{Mode, OFlags, open, openat};
use sha2::{Digest, Sha256};
use std::fs::{File, Metadata};
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path};

use super::{
    Error, Map, Plan, Resolved,
    receipt::{Convert, FLAGS, convert_outcome, convert_turn, hex, pack, regular, unpack},
};
use crate::message::{Message, msg};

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

pub(crate) fn artifacts(store: &Path) -> io::Result<File> {
    let flags = FLAGS | OFlags::DIRECTORY;
    let root = open(store.parent().unwrap(), flags, Mode::empty())?;
    Ok(File::from(openat(root, "artifacts", flags, Mode::empty())?))
}

fn source(workspace: &Path, relative: &str) -> io::Result<(File, std::fs::Metadata)> {
    let flags = FLAGS | OFlags::DIRECTORY;
    let mut dir = File::from(open(workspace, flags, Mode::empty())?);
    let invalid = || io::Error::other("expected a regular file relative to project root");
    let mut parts = Path::new(relative).components().peekable();
    while let Some(part) = parts.next() {
        let name = match part {
            Component::Normal(name) => name,
            Component::CurDir => continue,
            _ => return Err(invalid()),
        };
        if parts.peek().is_none() {
            return regular(&dir, name);
        }
        dir = File::from(openat(dir, name, flags, Mode::empty())?);
    }
    Err(invalid())
}

pub(crate) fn snapshot(
    workspace: &Path,
    relative: &str,
    dest: impl Write,
) -> io::Result<(String, Metadata)> {
    let (file, before) = source(workspace, relative)?;
    let version = copy(file, dest)?;
    let (_, after) = source(workspace, relative)?;

    unchanged(&before, &after)?;
    Ok((version, before))
}

pub(crate) fn unchanged(before: &Metadata, after: &Metadata) -> io::Result<()> {
    if !after.is_file()
        || after.nlink() != 1
        || before.ino() != after.ino()
        || before.dev() != after.dev()
        || before.len() != after.len()
        || before.ctime() != after.ctime()
        || before.ctime_nsec() != after.ctime_nsec()
        || before.modified()? != after.modified()?
    {
        return Err(io::Error::other("artifact changed while reading"));
    }
    Ok(())
}

// Compare only the paths named by the merge, even across an owner question.
pub(crate) fn conflict_version(dir: &Path, paths: &[String]) -> Result<String, String> {
    let mut hash = Sha256::new();
    for path in paths {
        match snapshot(dir, path, io::sink()) {
            Ok((digest, meta)) => {
                hash.update([1]);
                hash.update(digest);
                hash.update((meta.mode() & 0o111).to_le_bytes());
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => hash.update([0]),
            Err(e) => return Err(format!("{path}: {e}")),
        }
    }
    Ok(hex(&hash.finalize()))
}

// The run directory and the inode both have to match before recovery can
// remove an interrupted write. Never infer ownership from a random prefix.
pub(crate) fn pending_name(dir: u64, device: u64, inode: u64) -> String {
    format!(".pending-{dir}-{device}-{inode}")
}

fn temporary(store: &Path) -> io::Result<tempfile::NamedTempFile> {
    let dir = artifacts(store)?.metadata()?;
    let file = tempfile::NamedTempFile::new_in(store)?;
    let meta = file.as_file().metadata()?;
    let path = store.join(pending_name(dir.ino(), meta.dev(), meta.ino()));
    let file = file.persist_noclobber(&path)?;
    Ok(tempfile::NamedTempFile::from_parts(
        file,
        tempfile::TempPath::try_from_path(path)?,
    ))
}

pub(crate) fn save(workspace: &Path, store: &Path, relative: &str) -> io::Result<String> {
    let temp = temporary(store)?;
    let (version, _) = snapshot(workspace, relative, temp.as_file())?;
    temp.as_file().sync_all()?;
    // An input with the same digest can still be rolled back before its CAS.
    let dir = artifacts(store)?;
    dir.lock_shared()?;
    match temp.persist_noclobber(store.join(&version)) {
        Ok(_) => dir.sync_all()?,
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
            verify_file(&dir, &version, io::sink())?;
        }
        Err(e) => return Err(e.error),
    }
    Ok(version)
}

// Several inputs can have identical bytes but different source paths.
// Publish one copy per digest and recheck each original at the commit.
#[derive(Default)]
pub(crate) struct Staged {
    pub files: Map<tempfile::NamedTempFile>,
    originals: Vec<(String, Metadata)>,
}

impl Staged {
    fn capture(&mut self, root: &str, relative: &str, dest: &File) -> io::Result<(String, u64)> {
        let (hash, meta) = snapshot(Path::new(root), relative, dest)?;
        let size = meta.len();
        self.originals.push((relative.to_owned(), meta));
        Ok((hash, size))
    }

    pub(crate) fn check_sources(&self, workspace: &str) -> Result<(), super::WriteError> {
        for (path, before) in &self.originals {
            source(Path::new(workspace), path)
                .and_then(|(_, after)| unchanged(before, &after))
                .map_err(|e| {
                    super::WriteError::Conflict(
                        format!("{path}: changed before commit: {e}").into(),
                    )
                })?;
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
    ) -> impl Iterator<Item = (&'a str, &'a str, &'a super::Material, &'a str)> {
        let graphs = self
            .queue
            .iter()
            .flat_map(|q| q.jobs.iter().map(|j| &j.job_id).chain(q.audits.keys()))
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
                outputs.iter().filter_map(move |(name, material)| {
                    Some((id, name.as_str(), material, material.artifact.as_deref()?))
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
            required.extend(
                document
                    .map(|s| &s.revision)
                    .into_iter()
                    .chain(materials.filter_map(|m| m.artifact.as_ref()))
                    .cloned(),
            );
            if let Some(report) = a.work.as_ref().and_then(|w| w.report.as_ref()) {
                required.extend(report.artifacts.values().cloned());
            }
        }
        for change in self.record.changes.values() {
            if let Status::Succeeded { outputs } = change {
                required.extend(outputs.values().filter_map(|m| m.artifact.clone()));
            }
        }
        if matches!(self.state.result(), Status::Succeeded { .. }) {
            required.extend(
                plan.exported(self.state)
                    .map(|(_, _, _, hash)| hash.to_owned()),
            );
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
                    Some(values) if input.value.is_null() => {
                        values.get(key).ok_or("missing assigned input")?.clone()
                    }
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
                        self.inputs[key].as_str().unwrap(),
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

                let file = temporary(store).map_err(|e| e.to_string())?;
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
                .is_some_and(|(job, _)| documents.contains(job))
            {
                continue;
            }
            if previous.is_some_and(|p| p.input_artifacts.get(key) == Some(hash)) {
                continue;
            }
            let file = temporary(store).map_err(|e| e.to_string())?;
            let (saved, _) = staged
                .capture(
                    &self.workspace,
                    self.inputs[key].as_str().unwrap(),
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
                let mut file = temporary(store).map_err(|e| e.to_string())?;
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
    Ok(verify_file(&artifacts(store)?, hash, io::sink())?.len())
}

pub(crate) fn verify_file(dir: &File, hash: &str, dest: impl Write) -> io::Result<Metadata> {
    if !super::receipt::is_digest(hash) {
        return Err(io::Error::other("invalid artifact digest"));
    }
    let (file, meta) = regular(dir, hash)?;
    if copy(file, dest)? != hash {
        return Err(io::Error::other("damaged artifact"));
    }
    Ok(meta)
}

fn read_value(store: &Path, hash: &str) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    verify_file(&artifacts(store)?, hash, &mut bytes)?;
    Ok(bytes)
}

// The program of a job may empty its directory. Its owner is written next to
// it. Builds up to 1.5.0 wrote it inside.
fn owner_file(path: &Path) -> std::path::PathBuf {
    let mut name = path.file_name().unwrap().to_owned();
    name.push(".owner");
    path.with_file_name(name)
}

fn owner(path: &Path, run: &str, job: &str) -> io::Result<String> {
    let identity = super::receipt::identity(path)?;
    let mut saved: Option<(String, String, String)> = super::receipt::read(&owner_file(path))?;
    if saved.is_none() {
        saved = super::receipt::read(&path.join(".autopilot-owner"))?;
    }
    if saved != Some((run.into(), job.into(), identity.clone())) {
        return Err(msg!("The job directory was replaced").into());
    }
    Ok(identity)
}

pub(super) fn local(
    root: &Path,
    job: &str,
    generation: usize,
    previous: Option<&str>,
) -> io::Result<(String, String)> {
    use rustix::fs::{RenameFlags, mkdirat, renameat_with};
    let work = root.join("work");
    let dir = open(&work, FLAGS | OFlags::DIRECTORY, Mode::empty())?;
    let name = format!("{job}-{generation}");
    let path = work.join(&name);
    let run = root.file_name().unwrap().to_str().unwrap();

    if previous.is_none() && !path.try_exists()? {
        // An interrupted creation leaves an empty directory or a mark of one.
        // No program has seen either of them.
        let draft = format!(".new-{name}");
        for stale in [
            std::fs::remove_dir(work.join(&draft)),
            std::fs::remove_file(owner_file(&path)),
        ] {
            stale.or_else(|e| match e.kind() {
                io::ErrorKind::NotFound => Ok(()),
                _ => Err(e),
            })?;
        }
        mkdirat(&dir, &draft, Mode::RWXU)?;
        let identity = super::receipt::identity(&work.join(&draft))?;
        super::receipt::publish(&owner_file(&path), &(run, &name, identity))?;
        renameat_with(&dir, &draft, &dir, &name, RenameFlags::NOREPLACE)?;
        File::from(dir).sync_all()?;
    }

    let identity = owner(&path, run, &name).map_err(|e| {
        msg!(
            "Restore the job directory {path}: {error}",
            path = path.display(),
            error = Message::from(e)
        )
    })?;
    if previous.is_some_and(|expected| identity != expected) {
        return Err(msg!(
            "The job directory {path} was replaced",
            path = path.display()
        )
        .into());
    }
    Ok((path.display().to_string(), identity))
}

pub(super) fn check_local(root: &Path, run: &str, queue: bool) -> io::Result<()> {
    if std::fs::read_dir(root.join("git"))?
        .next()
        .transpose()?
        .is_some()
    {
        return Err(io::Error::other("unexpected repository materials"));
    }
    for item in std::fs::read_dir(root.join("work"))? {
        if !queue {
            return Err(io::Error::other("unexpected job directory"));
        }
        let item = item?;
        let name = item
            .file_name()
            .into_string()
            .map_err(|_| io::Error::other("invalid job name"))?;
        let path = item.path();
        if let Some(draft) = name.strip_prefix(".new-") {
            if draft.contains('-') && std::fs::read_dir(&path)?.next().is_none() {
                continue;
            }
        } else if let Some(job) = name.strip_suffix(".owner") {
            // The mark is published before its directory gets a name.
            let saved: Option<(String, String, String)> = super::receipt::read(&path)?;
            if saved.is_some_and(|(owner, name, _)| owner == run && name == job) {
                continue;
            }
        }
        owner(&path, run, &name)?;
    }
    Ok(())
}

// An absent archive is legal for specs. An absent files source is not.
// Only absence of a path component counts, never a failed check after open.
pub(crate) fn source_directory(
    root: &Path,
    folder: &str,
    store: Option<&Path>,
) -> io::Result<Option<File>> {
    let flags = FLAGS | OFlags::DIRECTORY;
    let mut dir = File::from(open(root, flags, Mode::empty())?);
    for component in folder.split('/') {
        match openat(&dir, component, flags, Mode::empty()) {
            Ok(next) => dir = File::from(next),
            Err(rustix::io::Errno::NOENT) => return Ok(None),
            Err(e) => return Err(e.into()),
        }
    }
    if let Some(store) = store
        && root.join(folder).canonicalize()?.starts_with(store)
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
    use rustix::fs::Dir;
    let mut docs = super::sources::Documents::default();
    for folder in dirs {
        let mut scan = || -> io::Result<()> {
            let Some(dir) = source_directory(root, folder, store)? else {
                return Ok(());
            };
            for entry in Dir::read_from(&dir)? {
                let entry = entry?;
                let Ok(name) = entry.file_name().to_str() else {
                    let path = format!("{folder}/{}", entry.file_name().to_string_lossy());
                    if selected(&path) {
                        docs.problems.insert(path, "expected UTF-8 name".into());
                    }
                    continue;
                };
                if name == "." || name == ".." {
                    continue;
                }
                let path = format!("{folder}/{name}");
                if !selected(&path) {
                    continue;
                }
                let mut data = Vec::new();
                match snapshot(root, &path, &mut data)
                    .and_then(|(_, m)| Ok((String::from_utf8(data).map_err(io::Error::other)?, m)))
                {
                    Ok((text, m)) => {
                        if m.mode() & 0o100 != 0 {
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
