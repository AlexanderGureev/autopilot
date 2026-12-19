use crate::app::WriteCheck;
mod cleanup;
mod materials;

use std::fs::{self, DirBuilder, File, Metadata};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use rustix::fs::{RenameFlags, renameat_with};
use sha2::{Digest, Sha256};

use crate::app::runs::{Address, Entry, Scope, Use};
use crate::app::{Build, Delivery, FORMAT, Map, Plan, Record, Session, Storage, WriteError};

const SCHEMA: &str = "
CREATE TABLE runs (
    created INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT UNIQUE NOT NULL, workspace TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('direct','local','git')), root TEXT NOT NULL, name TEXT NOT NULL, base TEXT, repository_id TEXT,
    build_version TEXT NOT NULL, sha256 TEXT NOT NULL,
    closed INTEGER NOT NULL CHECK(closed IN (0,1)), version INTEGER NOT NULL, summary_digest BLOB NOT NULL,
    plan TEXT NOT NULL, digest BLOB NOT NULL
) STRICT;
CREATE UNIQUE INDEX open_scope ON runs(kind,root,name) WHERE closed=0;
CREATE TABLE history (
    run TEXT REFERENCES runs(id), seq INTEGER, record TEXT NOT NULL, digest BLOB NOT NULL,
    PRIMARY KEY(run, seq)
) STRICT;
CREATE TABLE deliveries (
    run TEXT REFERENCES runs(id), key TEXT, receipt TEXT NOT NULL, digest BLOB NOT NULL,
    PRIMARY KEY(run, key)
) STRICT;
CREATE TABLE cleanups (
    accepted INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT UNIQUE NOT NULL,
    receipt TEXT NOT NULL, digest BLOB NOT NULL
) STRICT;";

const MATERIALS: [&str; 4] = ["attempts", "artifacts", "git", "work"];

pub(crate) struct Database {
    connection: Option<Connection>,
    binding: Option<Binding>,
}

pub(crate) struct Binding {
    address: Address,
    access: File,
    previous: Option<String>,
    materials: Materials,
}

struct Materials {
    paths: Vec<(PathBuf, Metadata)>,
    creating: bool,
}

impl Materials {
    // Long-lived readers and drivers must notice replacement after bind.
    fn verify(&self) -> Result<(), String> {
        for (path, original) in &self.paths {
            let current = path.symlink_metadata().map_err(error)?;
            if (current.dev(), current.ino()) != (original.dev(), original.ino()) {
                return Err(error(format!("materials changed: {}", path.display())));
            }
        }

        Ok(())
    }
}

impl Drop for Materials {
    fn drop(&mut self) {
        if !self.creating {
            return;
        }

        // Roll back only files and empty directories created by this writer.
        for (path, original) in self.paths.iter().rev() {
            let result = path.symlink_metadata().and_then(|current| {
                if (current.dev(), current.ino()) != (original.dev(), original.ino()) {
                    return Err(std::io::Error::other("path changed during creation"));
                }

                if current.is_dir() {
                    fs::remove_dir(path)
                } else {
                    fs::remove_file(path)
                }
            });
            if let Err(e) = result {
                eprintln!("remove {}: {e}", path.display());
            }
        }
    }
}

fn error(e: impl std::fmt::Display) -> String {
    format!("SQLite: {e}")
}

pub(crate) fn directory() -> Result<PathBuf, String> {
    crate::app::local("state/autopilot").map_err(error)
}

fn digest(text: &str) -> Vec<u8> {
    Sha256::digest(text).to_vec()
}

fn decode<T: serde::de::DeserializeOwned>(text: String, checksum: Vec<u8>) -> Result<T, String> {
    if digest(&text) != checksum {
        return Err("SQLite: damaged history or plan".into());
    }

    serde_json::from_str(&text).map_err(error)
}

// Read only the shared contract. Do not even deserialize a foreign plan.
fn entries(db: &Connection, id: Option<&str>) -> Result<Vec<Entry>, String> {
    let mut query = db.prepare(
        "SELECT id,workspace,kind,root,name,build_version,sha256,version,closed,created,summary_digest,base,repository_id
         FROM runs WHERE (?1 IS NULL OR id=?1) ORDER BY created DESC"
    ).map_err(error)?;
    let rows = query
        .query_map([id], |r| {
            let workspace: String = r.get(1)?;
            let root: String = r.get(3)?;
            let name: String = r.get(4)?;
            let base: Option<String> = r.get(11)?;
            let repo: Option<String> = r.get(12)?;
            let scope = match (r.get::<_, String>(2)?.as_str(), base, repo) {
                ("direct", None, None) if root == workspace && !name.is_empty() => {
                    Scope::Direct(name)
                }
                ("local", None, None) if root == workspace && name.is_empty() => Scope::Local,
                ("git", Some(base), Some(repository_id))
                    if name.starts_with("refs/heads/")
                        && Path::new(&root).is_absolute()
                        && matches!(base.len(), 40 | 64)
                        && base.bytes().all(|b| b.is_ascii_hexdigit()) =>
                {
                    Scope::Git(crate::app::Target {
                        repository: root,
                        repository_id,
                        branch: name,
                        base,
                    })
                }
                _ => return Err(rusqlite::Error::InvalidQuery),
            };
            let address = Address {
                id: r.get(0)?,
                workspace,
                scope,
                build: Build {
                    version: r.get(5)?,
                    sha256: r.get(6)?,
                },
            };
            let entry = Entry {
                address,
                version: r.get::<_, u32>(7)? as usize,
                closed: r.get(8)?,
                created: r.get(9)?,
            };
            Ok((entry, r.get::<_, Vec<u8>>(10)?))
        })
        .map_err(error)?;

    rows.map(|row| {
        let (entry, expected) = row.map_err(error)?;
        let a = &entry.address;
        if entry.version == 0
            || entry.created <= 0
            || !valid_id(&a.id)
            || !Path::new(&a.workspace).is_absolute()
            || digest(&serde_json::to_string(&entry).map_err(error)?) != expected
        {
            return Err(error("damaged run index"));
        }
        Ok(entry)
    })
    .collect()
}

fn available(db: &Connection, id: &str) -> Result<(), String> {
    if db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM cleanups WHERE id=?1)",
            [id],
            |r| r.get::<_, bool>(0),
        )
        .map_err(error)?
    {
        return Err(error("Незавершённое удаление этого ID"));
    }
    Ok(())
}

fn valid_id(id: &str) -> bool {
    id.split_once('-').is_some_and(|(time, pid)| {
        [time, pid]
            .iter()
            .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
    })
}

fn preparing(id: &str) -> String {
    format!(".new-{id}")
}

fn rename(state: &File, from: &str, to: &str) -> Result<(), String> {
    renameat_with(state, from, state, to, RenameFlags::NOREPLACE).map_err(error)
}

// A run ID becomes visible only after its first commit and disappears
// before the deletion commits. Even an empty published queue needs a row.
fn check_materials(db: &Connection, index: &[Entry]) -> Result<(), String> {
    let known: std::collections::BTreeSet<_> = index
        .iter()
        .map(|entry| entry.address.id.as_str())
        .collect();

    for item in fs::read_dir(directory()?).map_err(error)? {
        let item = item.map_err(error)?;
        let name = item.file_name();
        let Some(id) = name.to_str().filter(|s| valid_id(s) && !known.contains(s)) else {
            continue;
        };

        if !item.file_type().map_err(error)?.is_dir() {
            return Err(error(format!("unsafe materials {}", item.path().display())));
        }

        // Publication or cleanup may have raced the original index snapshot.
        let saved: bool = db
            .query_row("SELECT EXISTS(SELECT 1 FROM runs WHERE id=?1)", [id], |r| {
                r.get(0)
            })
            .map_err(error)?;
        if !saved {
            match item.path().symlink_metadata() {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(error(e)),
                Ok(_) => return Err(error(format!("run index missing for materials {id}"))),
            }
        }
    }
    Ok(())
}

fn file(path: &Path, new: bool) -> Result<File, String> {
    let f = File::options()
        .read(true)
        .write(new)
        .create_new(new)
        .mode(0o600)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)
        .map_err(error)?;
    let metadata = f.metadata().map_err(error)?;
    if !metadata.is_file() || metadata.nlink() != 1 {
        return Err(error(format!("unsafe file {}", path.display())));
    }
    Ok(f)
}

// The access file is never replaced. Its shared flock spans selection,
// exec and observation, independent of the driver lease and SQLite.
fn acquire(address: Address) -> Result<Binding, String> {
    let dir = directory()?.join(&address.id);
    acquire_at(address, false, None, dir)
}

fn acquire_at(
    address: Address,
    creating: bool,
    previous: Option<String>,
    dir: PathBuf,
) -> Result<Binding, String> {
    let state = directory()?;
    let id = &address.id;
    if !valid_id(id) {
        return Err(error("invalid run ID"));
    }

    let path = state.join(format!("{id}.access"));
    let mut lock = file(&path, creating)?;
    let mut materials = Materials {
        paths: vec![(path, lock.metadata().map_err(error)?)],
        creating,
    };
    lock.try_lock_shared().map_err(error)?;

    for path in std::iter::once(dir.clone()).chain(MATERIALS.map(|part| dir.join(part))) {
        if creating {
            DirBuilder::new().mode(0o700).create(&path).map_err(error)?;
        }

        let meta = path.symlink_metadata().map_err(|e| {
            if path == dir && e.kind() == std::io::ErrorKind::NotFound {
                error("Каталог материалов отсутствует")
            } else {
                error(e)
            }
        })?;
        if !meta.is_dir() {
            return Err(error(format!("unsafe materials {}", path.display())));
        }
        materials.paths.push((path, meta));
    }

    let identities: Vec<_> = materials
        .paths
        .iter()
        .map(|(_, m)| (m.dev(), m.ino()))
        .collect();
    let marker = serde_json::to_vec(&(id, &address.build, identities)).map_err(error)?;
    if creating {
        lock.write_all(&marker).map_err(error)?;
        lock.sync_all().map_err(error)?;
        for path in [dir, state] {
            File::open(path).and_then(|f| f.sync_all()).map_err(error)?;
        }
    } else {
        let mut data = Vec::new();
        lock.read_to_end(&mut data).map_err(error)?;
        if data != marker {
            return Err(error(format!("wrong materials directory for {id}")));
        }
    }

    Ok(Binding {
        address,
        access: lock,
        previous,
        materials,
    })
}

// Check the shared header without allowing SQLite to recover a foreign journal.
pub(crate) fn check_format() -> Result<(), String> {
    use std::os::unix::fs::FileExt;
    let path = directory()?.join("runs.sqlite3");
    if path.is_symlink() {
        return Err(error("unexpected link to runs.sqlite3"));
    }
    if path.try_exists().map_err(error)? {
        let mut raw = [0; 4];
        file(&path, false)?
            .read_exact_at(&mut raw, 60)
            .map_err(error)?;
        let version = u32::from_be_bytes(raw);
        if version != FORMAT {
            return Err(format!(
                "incompatible SQLite format {version}, expected {FORMAT}. Сохраните старую установку и состояние отдельно, см. docs/guide.md"
            ));
        }
    }
    Ok(())
}

impl Database {
    pub fn open(usage: Use) -> Result<Self, String> {
        let dir = directory()?;
        let path = dir.join("runs.sqlite3");
        check_format()?;
        if !path.try_exists().map_err(error)? {
            if dir.try_exists().map_err(error)? {
                for item in std::fs::read_dir(&dir).map_err(error)? {
                    let path = item.map_err(error)?.path();
                    if path.extension().is_some_and(|s| s == "access")
                        || path
                            .file_name()
                            .and_then(std::ffi::OsStr::to_str)
                            .is_some_and(valid_id)
                    {
                        return Err(error("runs.sqlite3 missing alongside saved runs"));
                    }
                }
            }
            if usage != Use::Create {
                return Ok(Self {
                    connection: None,
                    binding: None,
                });
            }

            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)
                .map_err(error)?;
            let temp = tempfile::NamedTempFile::new_in(&dir).map_err(error)?;
            let db = Connection::open(temp.path()).map_err(error)?;
            db.execute_batch(SCHEMA).map_err(error)?;
            db.pragma_update(None, "user_version", FORMAT)
                .map_err(error)?;
            drop(db);

            if let Err(e) = temp.persist_noclobber(&path)
                && e.error.kind() != std::io::ErrorKind::AlreadyExists
            {
                return Err(error(e));
            }
        }

        let flags = if matches!(usage, Use::Read | Use::Preview) {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        } else {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        };
        let db = Connection::open_with_flags(path, flags | OpenFlags::SQLITE_OPEN_NOFOLLOW)
            .map_err(error)?;
        let version: u32 = db
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(error)?;
        if version != FORMAT {
            return Err(format!(
                "incompatible SQLite format {version}, expected {FORMAT}"
            ));
        }

        let check: String = db
            .query_row("PRAGMA quick_check", [], |r| r.get(0))
            .map_err(error)?;
        if check != "ok" {
            return Err(error(check));
        }

        // quick_check does not detect history or receipts whose run was
        // lost. Such a database cannot prove that any build is unused.
        let damaged: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)
             OR EXISTS(SELECT 1 FROM deliveries WHERE run IS NULL)",
                [],
                |r| r.get(0),
            )
            .map_err(error)?;
        if damaged {
            return Err(error("damaged run index or incomplete history"));
        }

        Ok(Self {
            connection: Some(db),
            binding: None,
        })
    }

    pub fn release(&mut self) {
        self.binding = None;
    }
}

impl crate::app::control::Registry for Database {
    type Access = File;
    type Driver = File;

    // Listing individual runs tolerates a gap in one private history.
    // Creation and collection still require a complete database.
    fn index(&self) -> Result<Vec<Entry>, String> {
        if let Some(db) = &self.connection {
            let incomplete: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM runs r WHERE
                   (SELECT count(*) FROM history WHERE run=r.id) != r.version
                   OR (SELECT min(seq) FROM history WHERE run=r.id) != 1
                   OR (SELECT max(seq) FROM history WHERE run=r.id) != r.version)",
                    [],
                    |r| r.get(0),
                )
                .map_err(error)?;
            if incomplete {
                return Err(error("incomplete history"));
            }
        }
        self.catalog()
    }

    fn catalog(&self) -> Result<Vec<Entry>, String> {
        let Some(db) = &self.connection else {
            return Ok(Vec::new());
        };

        let index = entries(db, None)?;
        check_materials(db, &index)?;
        Ok(index)
    }

    fn bind(&mut self, entry: &Entry) -> Result<&File, String> {
        let binding = self.binding.insert(acquire(entry.address.clone())?);
        let db = self.connection.as_ref().ok_or("unknown run")?;
        let now = binding.entry(db)?;
        if now.created != entry.created || now.version < entry.version {
            return Err(error("run changed during selection"));
        }
        Ok(&binding.access)
    }

    // A crash between the first SQLite commit and rename leaves a real
    // session. Only ordinary access can publish it, never a history preview.
    fn recover_creation(&self, entry: &Entry) -> Result<(), String> {
        if entry.version != 1 {
            return Ok(());
        }

        let dir = directory()?;
        let id = &entry.address.id;
        let path = dir.join(preparing(id));
        if !path.try_exists().map_err(error)? {
            return Ok(());
        }

        let binding = acquire_at(entry.address.clone(), false, None, path)?;
        binding.access.try_lock().map_err(error)?;
        if binding.entry(self.connection.as_ref().ok_or("no runs")?)? != *entry {
            return Err(error("run changed during publication"));
        }

        binding.publish()
    }

    fn create(
        &mut self,
        id: &str,
        plan: &Plan,
        build: Build,
        previous: Option<String>,
    ) -> Result<(), String> {
        let address = Address {
            id: id.into(),
            workspace: plan.workspace.clone(),
            scope: plan.scope(),
            build,
        };
        let db = self.connection.as_ref().ok_or("no runs")?;
        available(db, id)?;
        Self::discard_interrupted(db, &directory()?)?;
        let dir = directory()?.join(preparing(id));
        self.binding = Some(acquire_at(address, true, previous, dir)?);
        Ok(())
    }

    fn driver(&self, id: &str) -> Result<Option<File>, String> {
        let binding = bound(&self.binding, id)?;
        let dir = directory()?;
        let path = if binding.materials.creating {
            dir.join(preparing(id))
        } else {
            dir.join(id)
        };
        driver(&path)
    }

    fn refresh(&self, id: &str, session: &mut Session) -> Result<bool, String> {
        // Observe the lease before the last event, which precedes its release.
        let active = live(id)?;
        if self.version(id)? != session.history.len() {
            *session = self.load(id)?;
        } else if session.pending_receipts() {
            session.receipts = self.receipts(id)?;
        }
        Ok(active)
    }
}

impl Database {
    fn receipts(&self, id: &str) -> Result<Map<Delivery>, String> {
        let db = self.connection.as_ref().ok_or("no runs")?;
        let mut receipts = Map::new();
        let mut query = db
            .prepare("SELECT key,receipt,digest FROM deliveries WHERE run=?1")
            .map_err(error)?;
        let mut rows = query.query([id]).map_err(error)?;
        while let Some(row) = rows.next().map_err(error)? {
            receipts.insert(
                row.get(0).map_err(error)?,
                decode(row.get(1).map_err(error)?, row.get(2).map_err(error)?)?,
            );
        }
        Ok(receipts)
    }

    pub fn load(&self, id: &str) -> Result<Session, String> {
        let db = self.connection.as_ref().ok_or("unknown run")?;
        let binding = bound(&self.binding, id)?;
        let tx = db.unchecked_transaction().map_err(error)?;
        let entry = binding.entry(&tx)?;
        let (text, checksum): (String, Vec<u8>) = tx
            .query_row("SELECT plan,digest FROM runs WHERE id=?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .map_err(error)?;

        let mut plan: Stored<Plan> = decode(text, checksum)?;
        let mut records: Vec<Stored<Record>> = Vec::new();
        {
            let mut query = tx
                .prepare("SELECT seq,record,digest FROM history WHERE run=?1 ORDER BY seq")
                .map_err(error)?;
            let mut rows = query.query([id]).map_err(error)?;
            while let Some(row) = rows.next().map_err(error)? {
                if row.get::<_, i64>(0).map_err(error)? != records.len() as i64 + 1 {
                    return Err(error("history gap"));
                }
                records.push(decode(
                    row.get(1).map_err(error)?,
                    row.get(2).map_err(error)?,
                )?);
            }
        }

        if entry.version != records.len() || !entry.address.matches(&plan.data) {
            return Err(error("incomplete history or wrong plan"));
        }
        let receipts = self.receipts(id)?;
        tx.commit().map_err(error)?;

        let store = directory()?.join(id).join("artifacts");
        plan.data.restore_inputs(&store, plan.references)?;
        let mut active = &plan.data;
        for record in &mut records {
            if let crate::app::Event::Revise { plan, .. } = &mut record.data.event {
                plan.restore_inputs(&store, std::mem::take(&mut record.references))?;
                active = plan;
            } else if !record.references.is_empty() {
                return Err(error("unexpected input references"));
            }
            for (key, value) in assigned_inputs(&mut record.data.actions) {
                *value = active
                    .inputs
                    .get(key)
                    .ok_or("missing assigned input")?
                    .clone();
            }
        }
        let records = records.into_iter().map(|r| r.data).collect();
        let mut session = Session::restore(plan.data, records)?;
        if entry.closed != session.closed() || !entry.address.matches(&session.plan) {
            return Err(error("index disagrees with replay"));
        }
        session.build = Some(entry.address.build);
        session.receipts = receipts;
        Ok(session)
    }
}

fn bound<'a>(binding: &'a Option<Binding>, id: &str) -> Result<&'a Binding, String> {
    let binding = binding
        .as_ref()
        .filter(|b| b.address.id == id)
        .ok_or_else(|| error("run not acquired"))?;
    binding.materials.verify()?;

    Ok(binding)
}

impl Binding {
    fn publish(&self) -> Result<(), String> {
        let id = &self.address.id;
        let state = File::open(directory()?).map_err(error)?;
        self.materials.verify()?;
        rename(&state, &preparing(id), id)?;
        state.sync_all().map_err(error)
    }

    fn entry(&self, db: &Connection) -> Result<Entry, String> {
        entries(db, Some(&self.address.id))?
            .pop()
            .filter(|e| e.address == self.address)
            .ok_or_else(|| error("unknown run or owner changed"))
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Stored<T> {
    data: T,
    references: Map<String>,
}

// A material sourced from an input already has its address in the plan.
// Rehydrate it before replay instead of nesting a second copy in the action.
fn assigned_inputs(
    actions: &mut [crate::app::Intent],
) -> impl Iterator<Item = (&str, &mut serde_json::Value)> {
    actions
        .iter_mut()
        .filter_map(|intent| match intent {
            crate::app::Intent::Start(a) => Some(&mut a.inputs),
            _ => None,
        })
        .flat_map(|ports| ports.values_mut())
        .filter_map(|m| Some((m.source.strip_prefix("input.")?, &mut m.value)))
}

impl Storage for Database {
    fn read(&self, id: &str) -> Result<Session, String> {
        self.load(id)
    }

    fn version(&self, id: &str) -> Result<usize, String> {
        let db = self.connection.as_ref().ok_or("no runs")?;
        Ok(bound(&self.binding, id)?.entry(db)?.version)
    }

    fn receipt(&mut self, run: &str, key: &str, delivery: &Delivery) -> Result<(), String> {
        let db = self.connection.as_mut().ok_or("storage is read only")?;
        let binding = bound(&self.binding, run)?;
        let text = serde_json::to_string(delivery).map_err(error)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(error)?;
        binding.entry(&tx)?;
        tx.execute(
            "INSERT INTO deliveries(run,key,receipt,digest) VALUES (?1,?2,?3,?4)",
            params![run, key, text, digest(&text)],
        )
        .map_err(error)?;
        tx.commit().map_err(error)
    }

    fn append(
        &mut self,
        id: &str,
        plan: &Plan,
        version: usize,
        record: &Record,
        closed: bool,
        check: WriteCheck<'_>,
    ) -> Result<(), WriteError> {
        let db = self
            .connection
            .as_mut()
            .ok_or_else(|| "storage is read only".to_string())?;
        let binding = bound(&self.binding, id)?;
        let a = &binding.address;
        if !a.matches(plan) {
            return Err(error("plan changed scope").into());
        }

        let store = directory()?
            .join(if version == 0 {
                preparing(id)
            } else {
                id.into()
            })
            .join("artifacts");
        // Refuse the issue before the journal makes it visible. Copies are
        // checked again at handoff, including changes after this boundary.
        if version > 0
            && let Some(q) = &plan.queue
        {
            let mut checked = crate::app::Names::new();
            for intent in &record.actions {
                let crate::app::Intent::Start(a) = intent else {
                    continue;
                };
                let document = q
                    .jobs
                    .iter()
                    .find(|j| j.job_id == a.job_id)
                    .and_then(|job| job.source.as_ref())
                    .filter(|s| s.document.is_some());
                let previous = match &a.turn {
                    crate::app::Turn::Repair {
                        previous_outputs, ..
                    } => Some(previous_outputs.values()),
                    _ => None,
                };
                let materials = a.inputs.values().chain(previous.into_iter().flatten());
                for hash in document
                    .map(|s| &s.revision)
                    .into_iter()
                    .chain(materials.filter_map(|m| m.artifact.as_ref()))
                {
                    if checked.insert(hash.clone()) {
                        crate::app::materials::verify(&store, hash)
                            .map_err(|e| error(format!("artifact {hash}: {e}")))?;
                    }
                }
            }
        }

        let mut staged = Map::new();
        let mut saved = Stored {
            data: record.clone(),
            references: Map::new(),
        };
        if let crate::app::Event::Revise { plan: next, .. } = &mut saved.data.event {
            saved.references = next.stage_inputs(Some(plan), &store, &mut staged)?;
        }
        for (_, value) in assigned_inputs(&mut saved.data.actions) {
            value.take();
        }
        let data = serde_json::to_string(&saved).map_err(error)?;
        let initial = if version == 0 {
            let mut data = plan.clone();
            let references = data.stage_inputs(None, &store, &mut staged)?;
            let text = serde_json::to_string(&Stored { data, references }).map_err(error)?;
            Some(text)
        } else {
            None
        };

        for file in staged.values() {
            file.as_file().sync_all().map_err(error)?;
        }
        // Acquire the commit lock before the last cancellation check.
        // Otherwise a busy reader could delay COMMIT past an interrupt.
        let behavior = match &check {
            WriteCheck::Scope(validate) => {
                // Do not wait behind another writer with an already checked
                // branch and catalog. Git and files are probed outside SQLite.
                validate()?;
                db.busy_timeout(std::time::Duration::ZERO).map_err(error)?;
                TransactionBehavior::Immediate
            }
            WriteCheck::Interrupt(_) => TransactionBehavior::Exclusive,
            WriteCheck::None => TransactionBehavior::Immediate,
        };
        // Serialize only publication of new files for this run. Keep the
        // lease through rollback so no other writer can adopt a losing file.
        let _publication;
        let mut published = Materials {
            paths: Vec::new(),
            creating: true,
        };
        if !staged.is_empty() {
            let dir = crate::app::materials::artifacts(&store).map_err(error)?;
            dir.try_lock().map_err(|e| match e {
                std::fs::TryLockError::WouldBlock => {
                    WriteError::Conflict("Идёт запись материалов запуска".into())
                }
                std::fs::TryLockError::Error(e) => WriteError::Storage(error(e)),
            })?;
            _publication = dir;
            for (hash, file) in staged {
                crate::app::materials::publish(&store, file, &hash, Some(&mut published.paths))
                    .map_err(error)?;
            }
        }

        let tx = db.transaction_with_behavior(behavior).map_err(|e| {
            if matches!(check, WriteCheck::Scope(_))
                && e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)
            {
                WriteError::Conflict(
                    "Очередь занята записью, проверьте состав перед повтором".into(),
                )
            } else {
                WriteError::Storage(error(e))
            }
        })?;
        let created = if version == 0 {
            available(&tx, id)?;
            let last: Option<String> = tx.query_row(
                "SELECT id FROM runs WHERE kind=?1 AND root=?2 AND name=?3 ORDER BY created DESC LIMIT 1",
                a.key(), |r| r.get(0)
            ).optional().map_err(error)?;
            if !binding.materials.creating || last != binding.previous {
                return Err(WriteError::Conflict("Сохранённая версия изменилась".into()));
            }

            let (kind, root, name) = a.key();
            let (base, repo) = match &a.scope {
                Scope::Git(g) => (Some(&g.base), Some(&g.repository_id)),
                _ => (None, None),
            };
            let text = initial.unwrap();
            tx.execute(
                "INSERT INTO runs(id,workspace,kind,root,name,build_version,sha256,closed,version,summary_digest,plan,digest,base,repository_id)
                VALUES (?1,?2,?3,?4,?5,?6,?7,?8,0,x'',?9,?10,?11,?12)",
                params![id,a.workspace,kind,root,name,a.build.version,a.build.sha256,closed,text,digest(&text),base,repo],
            ).map_err(error)?;
            tx.last_insert_rowid()
        } else {
            binding.entry(&tx)?.created
        };

        let entry = Entry {
            address: a.clone(),
            version: version + 1,
            closed,
            created,
        };
        let checksum = digest(&serde_json::to_string(&entry).map_err(error)?);
        if tx.execute(
            "UPDATE runs SET version=version+1,closed=?3,summary_digest=?4 WHERE id=?1 AND version=?2",
            params![id,version as i64,closed,checksum],
        ).map_err(error)? != 1 {
            return Err(WriteError::Conflict("Сохранённая версия изменилась".into()));
        }

        tx.execute(
            "INSERT INTO history(run,seq,record,digest) VALUES (?1,?2,?3,?4)",
            params![id, (version + 1) as i64, data, digest(&data)],
        )
        .map_err(error)?;
        if let WriteCheck::Interrupt(interrupted) = check
            && interrupted()
        {
            tx.rollback().map_err(error)?;
            return Err(WriteError::Interrupted);
        }
        tx.commit().map_err(error)?;
        published.creating = false;

        if version == 0 {
            // From here on rollback must never discard the saved materials.
            // Keep the shared access lock and the driver's directory inode
            // across publication, before returning any actions to Runtime.
            let binding = self.binding.as_mut().unwrap();
            binding.materials.creating = false;
            binding
                .publish()
                .map_err(|e| format!("{e}. Проверьте ap status --run {id}"))?;
            self.binding = Some(acquire(entry.address)?);
        }

        Ok(())
    }
}

// The driver holds the run directory itself. The separate .access file
// remains shared by drivers, controllers and readers for the whole session.
fn driver(path: &Path) -> Result<Option<File>, String> {
    let file = File::options()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_DIRECTORY)
        .open(path)
        .map_err(error)?;

    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(e) => Err(error(e)),
    }
}

pub(crate) fn live(id: &str) -> Result<bool, String> {
    Ok(driver(&directory()?.join(id))?.is_none())
}
