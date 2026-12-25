use crate::app::{WriteCheck, materials as inputs};
mod cleanup;
mod materials;

use std::cell::RefCell;
use std::fs::{self, DirBuilder, File, Metadata};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use rustix::fs::{Mode, OFlags, RenameFlags, open, openat, renameat_with};
use sha2::{Digest, Sha256};

use crate::app::runs::{Address, Entry, Scope, Use};
use crate::app::{Build, Delivery, FORMAT, Map, Plan, Record, Session, Storage, WriteError};
use crate::message::{Argument, Message, msg};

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

const BUSY: std::time::Duration = std::time::Duration::from_secs(5);
const MATERIALS: [&str; 4] = ["attempts", "artifacts", "git", "work"];
const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::CLOEXEC)
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW);

// One cleanup looks at the same files several times. An unchanged file does
// not have to be read again to know its hash.
type Version = (u64, u64, (i64, i64), u64);
type Hashes = RefCell<std::collections::HashMap<Version, String>>;

pub(crate) struct Database {
    connection: Option<Connection>,
    binding: Option<Binding>,
    hashes: Hashes,
}

pub(crate) struct Binding {
    address: Address,
    access: File,
    previous: Option<String>,
    materials: Materials,
    verified: RefCell<Option<Verified>>,
}

// Proof of the exact prefix applied to the session bound to this connection.
// data_version only detects a commit by another connection. It never proves
// that an earlier record, input or run header is still valid.
struct Verified {
    data_version: i64,
    created: i64,
    version: usize,
    closed: bool,
    checksum: Sha256,
    inputs: crate::app::Names,
}

fn data_version(db: &Connection) -> Result<i64, Message> {
    db.pragma_query_value(None, "data_version", |r| r.get(0))
        .map_err(error)
}

// Every event relies on all the inputs saved so far. A file that has the same
// inode, size and time of change as at its last reading is still the same.
fn verified_file(dir: &File, hash: &str, hashes: &Hashes) -> std::io::Result<Metadata> {
    let (_, meta) = crate::app::receipt::regular(dir, hash)?;
    let known = hashes.borrow().get(&version(&meta)).cloned();
    if known.as_deref() == Some(hash) {
        return Ok(meta);
    }
    let meta = inputs::verify_file(dir, hash, std::io::sink())?;
    hashes.borrow_mut().insert(version(&meta), hash.to_owned());
    Ok(meta)
}

fn version(meta: &Metadata) -> Version {
    let changed = (meta.ctime(), meta.ctime_nsec());
    (meta.dev(), meta.ino(), changed, meta.len())
}

impl Verified {
    fn verify_inputs(&self, store: &Path, hashes: &Hashes) -> Result<(), Message> {
        if self.inputs.is_empty() {
            return Ok(());
        }
        let dir = inputs::artifacts(store).map_err(error)?;
        for hash in &self.inputs {
            verified_file(&dir, hash, hashes).map_err(error)?;
        }
        Ok(())
    }

    fn history(
        &self,
        tx: &Connection,
        entry: &Entry,
    ) -> Result<(Sha256, Vec<Stored<Record>>), Message> {
        let id = &entry.address.id;
        let after = self.version;
        let format: u32 = tx
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(error)?;
        if format != FORMAT {
            return Err(error("database format changed"));
        }
        let mut checksum = if after == 0 {
            self.checksum.clone()
        } else {
            let (text, saved): (String, Vec<u8>) = tx
                .query_row("SELECT plan,digest FROM runs WHERE id=?1", [id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .map_err(error)?;
            if digest(&text) != saved {
                return Err(error("damaged plan"));
            }
            Sha256::new().chain_update(saved)
        };
        let mut records: Vec<Stored<Record>> = Vec::new();
        {
            // The text of the known part has been checked against its digests.
            // Any commit of another run brings us here, so compare only them.
            let mut query = tx
                .prepare(
                    "SELECT seq,CASE WHEN seq>?2 THEN record END,digest
                     FROM history WHERE run=?1 ORDER BY seq",
                )
                .map_err(error)?;
            let mut rows = query.query(params![id, after as i64]).map_err(error)?;
            let mut seq = 0;
            while let Some(row) = rows.next().map_err(error)? {
                seq += 1;
                if row.get::<_, i64>(0).map_err(error)? != seq as i64 {
                    return Err(error("history gap"));
                }
                let saved = row.get_ref(2).map_err(error)?.as_blob().map_err(error)?;
                checksum.update(saved);
                if seq == after && checksum.clone().finalize() != self.checksum.clone().finalize() {
                    return Err(error("verified history changed"));
                }
                if seq > after {
                    let text = row.get_ref(1).map_err(error)?.as_str().map_err(error)?;
                    if digest(text) != saved {
                        return Err(error("damaged history"));
                    }
                    records.push(serde_json::from_str(text).map_err(error)?);
                }
            }
            if entry.version != seq {
                return Err(error("incomplete history"));
            }
        }
        Ok((checksum, records))
    }
}

struct Materials {
    paths: Vec<(PathBuf, Metadata)>,
    creating: bool,
}

impl Materials {
    // Long-lived readers and drivers must notice replacement after bind.
    fn verify(&self) -> Result<(), Message> {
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
                crate::app::diagnostic(format_args!("remove {}: {e}", path.display()));
            }
        }
    }
}

fn error(e: impl Argument) -> Message {
    msg!("Storage: {error}", error = e)
}

// Checks of saved files explain themselves inside an io::Error.
fn refused(e: std::io::Error) -> Message {
    error(Message::from(e))
}

pub(crate) fn directory() -> Result<PathBuf, Message> {
    crate::app::local("state/autopilot").map_err(error)
}

fn digest(text: &str) -> Vec<u8> {
    Sha256::digest(text).to_vec()
}

fn decode<T: serde::de::DeserializeOwned>(text: String, checksum: Vec<u8>) -> Result<T, Message> {
    if digest(&text) != checksum {
        return Err("SQLite: damaged history or plan".into());
    }

    serde_json::from_str(&text).map_err(error)
}

// Read the whole shared database, with the history of every project in it. A
// single run proves itself by its digests, so only a decision about all of them
// pays for this: a new run, a removal and the collection of builds.
fn complete(db: &Connection) -> Result<(), Message> {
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
    Ok(())
}

// Read only the shared contract. Do not even deserialize a foreign plan.
fn entries(db: &Connection, id: Option<&str>) -> Result<Vec<Entry>, Message> {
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

fn available(db: &Connection, id: &str) -> Result<(), Message> {
    if db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM cleanups WHERE id=?1)",
            [id],
            |r| r.get::<_, bool>(0),
        )
        .map_err(error)?
    {
        return Err(error(msg!("The removal of this ID is unfinished")));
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

fn rename(state: &File, from: &str, to: &str) -> Result<(), Message> {
    renameat_with(state, from, state, to, RenameFlags::NOREPLACE).map_err(error)
}

// A run ID becomes visible only after its first commit and disappears
// before the deletion commits. Even an empty published queue needs a row.
fn check_materials(db: &Connection, index: &[Entry]) -> Result<(), Message> {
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
            return Err(error(format!(
                "invalid materials directory {}",
                item.path().display()
            )));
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

fn file(path: &Path, new: bool) -> Result<File, Message> {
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
        return Err(error(format!(
            "unexpected link or non-regular file {}",
            path.display()
        )));
    }
    Ok(f)
}

// The access file is never replaced. Its shared flock spans selection,
// exec and observation, independent of the driver lease and SQLite.
fn acquire(address: Address) -> Result<Binding, Message> {
    let dir = directory()?.join(&address.id);
    acquire_at(address, false, None, dir)
}

fn acquire_at(
    address: Address,
    creating: bool,
    previous: Option<String>,
    dir: PathBuf,
) -> Result<Binding, Message> {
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
                error(msg!("The materials directory is missing"))
            } else {
                error(e)
            }
        })?;
        if !meta.is_dir() {
            return Err(error(format!(
                "invalid materials directory {}",
                path.display()
            )));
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
        verified: RefCell::default(),
    })
}

// Check the shared header without allowing SQLite to recover a foreign journal.
pub(crate) fn check_format() -> Result<(), Message> {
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
            return Err(Message::sentences([
                format!(
                    "{}: incompatible SQLite format {version}, expected {FORMAT}.",
                    path.display()
                )
                .into(),
                msg!("Keep the old installation and state aside, see docs/guide.md"),
            ]));
        }
    }
    Ok(())
}

impl Database {
    pub fn open(usage: Use) -> Result<Self, Message> {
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
                    hashes: Default::default(),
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

        let flags = if matches!(usage, Use::Read | Use::Preview | Use::RetryPreview) {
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
            return Err(format!("incompatible SQLite format {version}, expected {FORMAT}").into());
        }

        Ok(Self {
            connection: Some(db),
            binding: None,
            hashes: Default::default(),
        })
    }

    // Transfer the exact revision just written without selecting "latest"
    // again. The inherited access lock protects it through child startup.
    pub fn committed(&self, id: &str, seq: usize) -> Result<(Entry, &File), Message> {
        let binding = bound(&self.binding, id)?;
        let saved = binding.verified.borrow();
        let verified = saved
            .as_ref()
            .filter(|v| v.version == seq)
            .ok_or("unconfirmed delivery revision")?;
        Ok((
            Entry {
                address: binding.address.clone(),
                version: seq,
                closed: verified.closed,
                created: verified.created,
            },
            &binding.access,
        ))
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
    fn index(&self) -> Result<Vec<Entry>, Message> {
        if let Some(db) = &self.connection {
            complete(db)?;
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

    fn catalog(&self) -> Result<Vec<Entry>, Message> {
        let Some(db) = &self.connection else {
            return Ok(Vec::new());
        };

        let index = entries(db, None)?;
        check_materials(db, &index)?;
        Ok(index)
    }

    fn bind(&mut self, entry: &Entry) -> Result<&File, Message> {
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
    fn recover_creation(&self, entry: &Entry) -> Result<(), Message> {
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
    ) -> Result<(), Message> {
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

    fn driver(&self, id: &str) -> Result<Option<File>, Message> {
        let run = self.run_directory(id)?;

        // Only candidates take this short lock. Once we rule out a driver,
        // no other candidate can take the lease while shared probes drain.
        let election =
            File::from(openat(&run, "attempts", DIRECTORY, Mode::empty()).map_err(error)?);
        election.lock().map_err(error)?;
        if has_driver(&run)? {
            return Ok(None);
        }

        run.lock().map_err(error)?;
        Ok(Some(run))
    }

    fn live(&self, id: &str) -> Result<bool, Message> {
        has_driver(&self.run_directory(id)?)
    }

    fn refresh(&self, id: &str, session: &mut Session) -> Result<bool, Message> {
        // Observe the lease before the last event, which precedes its release.
        let active = self.live(id)?;
        self.sync(id, session)?;
        Ok(active)
    }
}

impl Database {
    fn run_directory(&self, id: &str) -> Result<File, Message> {
        let binding = bound(&self.binding, id)?;
        let dir = directory()?;
        let path = if binding.materials.creating {
            dir.join(preparing(id))
        } else {
            dir.join(id)
        };
        open(path, DIRECTORY, Mode::empty())
            .map(File::from)
            .map_err(error)
    }

    fn receipts(db: &Connection, id: &str) -> Result<Map<Delivery>, Message> {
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

    pub fn load(&self, id: &str) -> Result<Session, Message> {
        let db = self.connection.as_ref().ok_or("unknown run")?;
        let binding = bound(&self.binding, id)?;
        let tx = db.unchecked_transaction().map_err(error)?;
        let entry = binding.entry(&tx)?;
        let (text, checksum): (String, Vec<u8>) = tx
            .query_row("SELECT plan,digest FROM runs WHERE id=?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .map_err(error)?;
        let plan: Stored<Plan> = decode(text, checksum.clone())?;
        if !entry.address.matches(&plan.data) {
            return Err(error("wrong plan"));
        }

        let mut session = Session::new(plan.data);
        session.build = Some(entry.address.build.clone());
        let mut verified = Verified {
            data_version: data_version(&tx)?,
            created: entry.created,
            version: 0,
            closed: false,
            checksum: Sha256::new().chain_update(checksum),
            inputs: Default::default(),
        };
        Self::replay(
            tx,
            &entry,
            &mut session,
            &mut verified,
            plan.references,
            &self.hashes,
        )?;
        binding.verified.replace(Some(verified));
        Ok(session)
    }

    fn replay(
        tx: rusqlite::Transaction<'_>,
        entry: &Entry,
        session: &mut Session,
        verified: &mut Verified,
        initial: Map<String>,
        hashes: &Hashes,
    ) -> Result<(), Message> {
        let id = &entry.address.id;
        let after = session.history.len();
        if entry.version < after
            || entry.created != verified.created
            || after != verified.version
            || session.build.as_ref() != Some(&entry.address.build)
        {
            return Err(error("run changed or history shrank"));
        }
        let (checksum, mut records) = verified.history(&tx, entry)?;
        let receipts = Self::receipts(&tx, id)?;
        let version = data_version(&tx)?;
        tx.commit().map_err(error)?;

        let store = directory()?.join(id).join("artifacts");
        verified.verify_inputs(&store, hashes)?;
        if after == 0 {
            verified.inputs.extend(initial.values().cloned());
            session.plan.restore_inputs(&store, initial)?;
        }
        let mut active = &session.plan;
        for record in &mut records {
            verified.inputs.extend(record.references.values().cloned());
            active = record
                .data
                .restore(active, &store, std::mem::take(&mut record.references))?;
        }

        session.extend(records.into_iter().map(|r| r.data).collect())?;
        if entry.closed != session.closed() || !entry.address.matches(&session.plan) {
            return Err(error("index disagrees with replay"));
        }
        session.restore_deliveries(receipts)?;
        verified.data_version = version;
        verified.checksum = checksum;
        verified.closed = entry.closed;
        verified.version = entry.version;
        Ok(())
    }
}

fn bound<'a>(binding: &'a Option<Binding>, id: &str) -> Result<&'a Binding, Message> {
    let binding = binding
        .as_ref()
        .filter(|b| b.address.id == id)
        .ok_or_else(|| error("run not acquired"))?;
    binding.materials.verify()?;

    Ok(binding)
}

impl Binding {
    fn publish(&self) -> Result<(), Message> {
        let id = &self.address.id;
        let state = File::open(directory()?).map_err(error)?;
        self.materials.verify()?;
        rename(&state, &preparing(id), id)?;
        state.sync_all().map_err(error)
    }

    fn entry(&self, db: &Connection) -> Result<Entry, Message> {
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

impl Storage for Database {
    fn read(&self, id: &str) -> Result<Session, Message> {
        self.load(id)
    }

    fn sync(&self, id: &str, session: &mut Session) -> Result<(), Message> {
        let db = self.connection.as_ref().ok_or("no runs")?;
        let binding = bound(&self.binding, id)?;
        let mut proof = binding.verified.borrow_mut();
        let verified = proof.as_mut().ok_or("unverified session")?;
        if verified.data_version == data_version(db)? {
            return Ok(());
        }

        let tx = db.unchecked_transaction().map_err(error)?;
        let entry = binding.entry(&tx)?;
        Self::replay(tx, &entry, session, verified, Map::new(), &self.hashes)
    }

    fn receipt(&mut self, run: &str, key: &str, delivery: &Delivery) -> Result<(), Message> {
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
        commit: crate::app::Commit<'_>,
        check: WriteCheck<'_>,
    ) -> Result<(), WriteError> {
        let plan = &commit.before.plan;
        let version = commit.before.history.len();
        let record = commit.record;
        let closed = commit.closed();
        let db = self
            .connection
            .as_ref()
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
        let mut required = commit.materials();
        let mut staged = inputs::Staged::default();
        let mut data = record.clone();
        let references = data.stage(plan, &store, &mut staged)?;
        let saved = Stored { data, references };
        let data = serde_json::to_string(&saved).map_err(error)?;
        let mut input_hashes: crate::app::Names = saved.references.into_values().collect();
        let initial = if version == 0 {
            let mut data = plan.clone();
            let references = data.stage_inputs(None, &store, &mut staged)?;
            input_hashes.extend(references.values().cloned());
            let text = serde_json::to_string(&Stored { data, references }).map_err(error)?;
            Some(text)
        } else {
            None
        };

        required.extend(input_hashes.iter().cloned());
        if let Some(verified) = binding.verified.borrow().as_ref() {
            required.extend(verified.inputs.iter().cloned());
        }

        // Finish all long reads before checking the branch and definitions.
        // A staged file that already exists in the store is checked there.
        let publishing = !staged.files.is_empty();
        let mut pending = Vec::new();
        for (hash, file) in std::mem::take(&mut staged.files) {
            if store.join(&hash).try_exists().map_err(error)? {
                required.insert(hash);
                continue;
            }
            file.as_file().sync_all().map_err(error)?;
            let meta = file.as_file().metadata().map_err(error)?;
            if inputs::copy(file.reopen().map_err(error)?, std::io::sink()).map_err(error)? != hash
            {
                return Err(error(format!("damaged staged artifact {hash}")).into());
            }
            required.remove(&hash);
            pending.push((hash, file, meta));
        }

        let mut checked = Vec::with_capacity(required.len() + pending.len());
        if !required.is_empty() {
            let dir = inputs::artifacts(&store).map_err(error)?;
            for hash in required {
                let meta = verified_file(&dir, &hash, &self.hashes)
                    .map_err(|e| error(format!("artifact {hash}: {e}")))?;
                checked.push((store.join(hash), meta));
            }
        }

        // The initial directory is private until after the first commit. Finish
        // staging it before probing Git. On a published run, take the short
        // publication lease only after probing, never while waiting on Git.
        let shared = publishing && version != 0;
        let validate_scope = || -> Result<(), WriteError> {
            if let WriteCheck::Scope(validate) = &check {
                validate()?;
            }
            Ok(())
        };
        if shared {
            validate_scope()?;
        }

        // Keep the publication lease through rollback so a concurrent writer
        // cannot adopt a file that still belongs to a losing proposal.
        let publication;
        let mut published = Materials {
            paths: Vec::new(),
            creating: true,
        };
        if publishing {
            publication = inputs::artifacts(&store).map_err(error)?;
            if shared {
                publication.try_lock().map_err(|e| match e {
                    std::fs::TryLockError::WouldBlock => {
                        WriteError::Conflict(msg!("The run materials are being written"))
                    }
                    std::fs::TryLockError::Error(e) => WriteError::Storage(error(e)),
                })?;
            }
            for (hash, file, meta) in pending {
                inputs::unchanged(&meta, &file.path().symlink_metadata().map_err(error)?)
                    .map_err(error)?;
                let path = store.join(&hash);
                let saved = file.persist_noclobber(&path).map_err(|e| {
                    if e.error.kind() == std::io::ErrorKind::AlreadyExists {
                        WriteError::Conflict(msg!(
                            "Another process has already published material {hash}",
                            hash
                        ))
                    } else {
                        WriteError::Storage(error(e.error))
                    }
                })?;
                let meta = saved.metadata().map_err(error)?;
                published.paths.push((path, meta));
            }
            publication.sync_all().map_err(error)?;
        }
        if !shared {
            validate_scope()?;
        }

        // Acquire the commit lock before the last cancellation and identity
        // checks. A busy reader must not delay COMMIT past either check.
        let behavior =
            if publishing || !checked.is_empty() || matches!(check, WriteCheck::Interrupt(_)) {
                TransactionBehavior::Exclusive
            } else {
                TransactionBehavior::Immediate
            };

        // The base was checked a moment ago. Rather refuse than let it grow old
        // in a queue of writers. Later writes of this client wait as usual.
        let immediate = matches!(check, WriteCheck::Scope(_));
        if immediate {
            db.busy_timeout(std::time::Duration::ZERO).map_err(error)?;
        }
        let started = rusqlite::Transaction::new_unchecked(db, behavior);
        if immediate {
            db.busy_timeout(BUSY).map_err(error)?;
        }
        let tx = started.map_err(|e| {
            if immediate && e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy) {
                WriteError::Conflict(msg!(
                    "The queue is busy with a write, check its contents before a retry"
                ))
            } else {
                WriteError::Storage(error(e))
            }
        })?;
        let change = data_version(&tx)?;
        let mut current_version = false;
        let mut first = None;
        let created = if version == 0 {
            available(&tx, id)?;
            let last: Option<String> = tx.query_row(
                "SELECT id FROM runs WHERE kind=?1 AND root=?2 AND name=?3 ORDER BY created DESC LIMIT 1",
                a.key(), |r| r.get(0)
            ).optional().map_err(error)?;
            if !binding.materials.creating || last != binding.previous {
                return Err(WriteError::Conflict(msg!("The saved version has changed")));
            }

            let (kind, root, name) = a.key();
            let (base, repo) = match &a.scope {
                Scope::Git(g) => (Some(&g.base), Some(&g.repository_id)),
                _ => (None, None),
            };
            let text = initial.unwrap();
            let checksum = digest(&text);
            first = Some(Sha256::new().chain_update(&checksum));
            tx.execute(
                "INSERT INTO runs(id,workspace,kind,root,name,build_version,sha256,closed,version,summary_digest,plan,digest,base,repository_id)
                VALUES (?1,?2,?3,?4,?5,?6,?7,?8,0,x'',?9,?10,?11,?12)",
                params![id,a.workspace,kind,root,name,a.build.version,a.build.sha256,closed,text,checksum,base,repo],
            ).map_err(error)?;
            tx.last_insert_rowid()
        } else {
            let current = binding.entry(&tx)?;
            let proof = binding.verified.borrow();
            let verified = proof.as_ref().ok_or_else(|| error("unverified writer"))?;
            if current.created != verified.created || verified.version != version {
                return Err(error("unconfirmed writer version").into());
            }
            if current.version != version {
                return Err(WriteError::Conflict(msg!("The saved version has changed")));
            }
            if current.closed != verified.closed {
                return Err(error("run state changed without a decision").into());
            }
            // A different run or a late receipt can change data_version.
            // Check our own prefix under the CAS before accepting this write.
            if change != verified.data_version {
                verified.history(&tx, &current)?;
                let receipts = Self::receipts(&tx, id)?;
                commit.before.check_deliveries(&receipts)?;
                // Our own commit does not move the version of this connection.
                // Without a receipt to load, the next look has nothing to do.
                current_version = receipts == commit.before.receipts;
            }
            current.created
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
            return Err(WriteError::Conflict(msg!("The saved version has changed")));
        }

        let record_digest = digest(&data);
        tx.execute(
            "INSERT INTO history(run,seq,record,digest) VALUES (?1,?2,?3,?4)",
            params![id, (version + 1) as i64, data, record_digest],
        )
        .map_err(error)?;
        binding.materials.verify()?;
        staged.check_sources(&plan.workspace)?;
        for (path, before) in checked.iter().chain(&published.paths) {
            inputs::unchanged(before, &path.symlink_metadata().map_err(error)?).map_err(error)?;
        }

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
                .map_err(|e| msg!("{error}. Check ap status --run {id}", error = e, id))?;
            self.binding = Some(acquire(entry.address)?);
        }

        let proof = self.binding.as_mut().unwrap().verified.get_mut();
        if let Some(checksum) = first {
            *proof = Some(Verified {
                data_version: change,
                created,
                version: 0,
                closed: false,
                checksum,
                inputs: Default::default(),
            });
        }
        let verified = proof.as_mut().unwrap();
        if current_version {
            verified.data_version = change;
        }
        verified.version += 1;
        verified.closed = closed;
        verified.checksum.update(record_digest);
        verified.inputs.extend(input_hashes);
        Ok(())
    }
}

// Only a driver holds the run directory exclusively. Shared probes never
// conflict with each other or change the lifetime of the .access lock.
fn has_driver(run: &File) -> Result<bool, Message> {
    match run.try_lock_shared() {
        Ok(()) => {
            run.unlock().map_err(error)?;
            Ok(false)
        }
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(e) => Err(error(e)),
    }
}
