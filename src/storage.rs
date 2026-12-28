use crate::app::{WriteCheck, materials as inputs};
mod cleanup;
mod materials;

use std::cell::RefCell;
use std::fs::{self, DirBuilder, File};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};

use crate::app::runs::{Address, Entry, Scope, Use};
use crate::app::{Build, Delivery, FORMAT, Map, Plan, Record, Session, Storage, WriteError};
use crate::message::{Argument, Message, msg};

const SCHEMA: &str = "
CREATE TABLE runs (
    created INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT UNIQUE NOT NULL, workspace TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('direct','local','git')), root TEXT NOT NULL, name TEXT NOT NULL, base TEXT, repository_id TEXT,
    build_version TEXT NOT NULL, sha256 TEXT NOT NULL,
    closed INTEGER NOT NULL CHECK(closed IN (0,1)), version INTEGER NOT NULL,
    plan TEXT NOT NULL
) STRICT;
CREATE UNIQUE INDEX open_scope ON runs(kind,root,name) WHERE closed=0;
CREATE TABLE history (
    run TEXT NOT NULL REFERENCES runs(id), seq INTEGER NOT NULL, record TEXT NOT NULL,
    PRIMARY KEY(run, seq)
) STRICT;
CREATE TABLE deliveries (
    run TEXT NOT NULL REFERENCES runs(id), key TEXT NOT NULL, receipt TEXT NOT NULL,
    PRIMARY KEY(run, key)
) STRICT;
CREATE TABLE cleanups (
    accepted INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT UNIQUE NOT NULL,
    receipt TEXT NOT NULL
) STRICT;";

const BUSY: std::time::Duration = std::time::Duration::from_secs(5);
const MATERIALS: [&str; 4] = ["attempts", "artifacts", "git", "work"];

pub(crate) struct Database {
    connection: Option<Connection>,
    binding: Option<Binding>,
}

pub(crate) struct Binding {
    address: Address,
    access: File,
    previous: Option<String>,
    creating: bool,
    dir: PathBuf,
    verified: RefCell<Option<Verified>>,
}

impl Drop for Binding {
    fn drop(&mut self) {
        if !self.creating {
            return;
        }
        if let Err(e) = inputs::remove_tree(&self.dir) {
            crate::app::diagnostic(format_args!("remove {}: {e}", self.dir.display()));
        }
        let access = self
            .dir
            .with_file_name(format!("{}.access", self.address.id));
        if let Err(e) = fs::remove_file(&access)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            crate::app::diagnostic(format_args!("remove {}: {e}", access.display()));
        }
    }
}

struct Verified {
    data_version: i64,
    created: i64,
    version: usize,
    closed: bool,
}

fn data_version(db: &Connection) -> Result<i64, Message> {
    db.pragma_query_value(None, "data_version", |r| r.get(0))
        .map_err(error)
}

impl Verified {
    fn history(&self, tx: &Connection, entry: &Entry) -> Result<Vec<Stored<Record>>, Message> {
        let id = &entry.address.id;
        let after = self.version;
        let mut records: Vec<Stored<Record>> = Vec::new();
        let mut query = tx
            .prepare("SELECT seq,record FROM history WHERE run=?1 AND seq>?2 ORDER BY seq")
            .map_err(error)?;
        let mut rows = query.query(params![id, after as i64]).map_err(error)?;
        let mut seq = after;
        while let Some(row) = rows.next().map_err(error)? {
            seq += 1;
            if row.get::<_, i64>(0).map_err(error)? != seq as i64 {
                return Err(error("history gap"));
            }
            let text = row.get_ref(1).map_err(error)?.as_str().map_err(error)?;
            records.push(serde_json::from_str(text).map_err(error)?);
        }
        if entry.version != seq {
            return Err(error("incomplete history"));
        }
        Ok(records)
    }
}

fn error(e: impl Argument) -> Message {
    msg!("Storage: {error}", error = e)
}

pub(crate) fn directory() -> Result<PathBuf, Message> {
    crate::app::local("state/autopilot").map_err(error)
}

fn complete(db: &Connection) -> Result<(), Message> {
    let check: String = db
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .map_err(error)?;
    if check != "ok" {
        return Err(error(check));
    }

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
        "SELECT id,workspace,kind,root,name,build_version,sha256,version,closed,created,base,repository_id
         FROM runs WHERE (?1 IS NULL OR id=?1) ORDER BY created DESC"
    ).map_err(error)?;
    let rows = query
        .query_map([id], |r| {
            let workspace: String = r.get(1)?;
            let root: String = r.get(3)?;
            let name: String = r.get(4)?;
            let base: Option<String> = r.get(10)?;
            let repo: Option<String> = r.get(11)?;
            let scope = match (r.get::<_, String>(2)?.as_str(), base, repo) {
                ("direct", None, None) if root == workspace && !name.is_empty() => {
                    Scope::Direct(name)
                }
                ("local", None, None) if root == workspace && name.is_empty() => Scope::Local,
                ("git", Some(base), Some(repository_id))
                    if name.starts_with("refs/heads/")
                        && Path::new(&root).is_absolute()
                        && !repository_id.is_empty()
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
            Ok(Entry {
                address,
                version: r.get::<_, u32>(7)? as usize,
                closed: r.get(8)?,
                created: r.get(9)?,
            })
        })
        .map_err(error)?;

    rows.map(|row| {
        let entry = row.map_err(error)?;
        let a = &entry.address;
        if entry.version == 0
            || entry.created <= 0
            || !valid_id(&a.id)
            || !Path::new(&a.workspace).is_absolute()
            || !a.build.valid()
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

fn rename(from: &Path, to: &Path) -> Result<(), Message> {
    match to.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(error(e)),
        Ok(_) => {
            return Err(error(format!(
                "destination already exists: {}",
                to.display()
            )));
        }
    }
    fs::rename(from, to).map_err(error)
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

fn open_access(path: &Path, new: bool) -> Result<File, Message> {
    if !new {
        let meta = path.symlink_metadata().map_err(error)?;
        if !meta.is_file() {
            return Err(error(format!(
                "unexpected link or non-regular file {}",
                path.display()
            )));
        }
    }
    File::options()
        .read(true)
        .write(new)
        .create_new(new)
        .mode(0o600)
        .open(path)
        .map_err(error)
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

    let access_path = state.join(format!("{id}.access"));
    let lock = open_access(&access_path, creating)?;
    lock.try_lock_shared().map_err(error)?;
    locked(address, creating, previous, dir, lock)
}

fn locked(
    address: Address,
    creating: bool,
    previous: Option<String>,
    dir: PathBuf,
    lock: File,
) -> Result<Binding, Message> {
    let state = directory()?;
    let access_path = state.join(format!("{}.access", address.id));
    if creating && let Err(e) = DirBuilder::new().mode(0o700).create(&dir) {
        let _ = fs::remove_file(&access_path);
        return Err(error(e));
    }

    let binding = Binding {
        address,
        access: lock,
        previous,
        creating,
        dir: dir.clone(),
        verified: RefCell::default(),
    };

    if creating {
        for part in MATERIALS {
            DirBuilder::new()
                .mode(0o700)
                .create(dir.join(part))
                .map_err(error)?;
        }
        for path in [dir, state] {
            File::open(path).and_then(|f| f.sync_all()).map_err(error)?;
        }
    } else {
        for path in std::iter::once(dir.clone()).chain(MATERIALS.map(|part| dir.join(part))) {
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
        }
    }

    Ok(binding)
}

// Check the shared header without allowing SQLite to recover a foreign journal.
fn check_sqlite_header(path: &Path) -> Result<(), Message> {
    use std::os::unix::fs::FileExt;

    let meta = path.symlink_metadata().map_err(error)?;
    if !meta.is_file() {
        return Err(error(Message::sentences([
            msg!(
                "{path}: unexpected link or non-regular file.",
                path = path.display()
            ),
            msg!("Preserve the state directory and builds. See docs/guide.md"),
        ])));
    }
    let file = File::open(path).map_err(error)?;
    let damaged = || {
        error(Message::sentences([
            msg!(
                "{path}: damaged SQLite header, expected format {format}.",
                path = path.display(),
                format = FORMAT
            ),
            msg!("Preserve the state directory and builds. See docs/guide.md"),
        ]))
    };
    let mut header = [0u8; 100];
    if file.read_exact_at(&mut header, 0).is_err() {
        return Err(damaged());
    }
    let raw_page = u16::from_be_bytes([header[16], header[17]]);
    let page_size: u64 = if raw_page == 1 {
        65536
    } else if (512..=32768).contains(&raw_page) && raw_page.is_power_of_two() {
        u64::from(raw_page)
    } else {
        return Err(damaged());
    };
    let encoding = u32::from_be_bytes([header[56], header[57], header[58], header[59]]);
    let valid = &header[0..16] == b"SQLite format 3\0"
        && matches!(header[18], 1 | 2)
        && matches!(header[19], 1 | 2)
        && header[21] == 64
        && header[22] == 32
        && header[23] == 32
        && matches!(encoding, 1..=3)
        && header[72..92].iter().all(|&b| b == 0)
        && meta.len() >= page_size;
    if !valid {
        return Err(damaged());
    }
    let version = u32::from_be_bytes([header[60], header[61], header[62], header[63]]);
    if version != FORMAT {
        return Err(error(Message::sentences([
            msg!(
                "{path}: incompatible SQLite format {version}, expected {format}.",
                path = path.display(),
                version,
                format = FORMAT
            ),
            msg!("Preserve the state directory and builds. See docs/guide.md"),
        ])));
    }
    Ok(())
}

fn check_leftover_state(dir: &Path) -> Result<(), Message> {
    for item in fs::read_dir(dir).map_err(error)? {
        let path = item.map_err(error)?.path();
        let name = path.file_name().and_then(std::ffi::OsStr::to_str);
        let leftover = path.extension().is_some_and(|s| s == "access")
            || name.is_some_and(|s| {
                valid_id(s)
                    || s.starts_with(".new-")
                    || s.starts_with(".clean-")
                    || matches!(
                        s,
                        "runs.sqlite3-journal" | "runs.sqlite3-wal" | "runs.sqlite3-shm"
                    )
            });
        if leftover {
            return Err(error(Message::sentences([
                msg!(
                    "{path}: runs.sqlite3 is missing alongside saved run materials.",
                    path = path.display()
                ),
                msg!("Preserve the state directory and builds. See docs/guide.md"),
            ])));
        }
    }
    Ok(())
}

fn inspect_environment() -> Result<(crate::app::environment::Kit, bool), Message> {
    let kit = crate::app::environment::Kit::resolve().map_err(error)?;
    let state_exists = match kit.state.symlink_metadata() {
        Ok(meta) if meta.is_dir() => true,
        Ok(_) => {
            return Err(error(Message::sentences([
                msg!("{path}: expected a directory.", path = kit.state.display()),
                msg!("Preserve the state directory and builds. See docs/guide.md"),
            ])));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(error(e)),
    };
    let db_path = kit.state.join("runs.sqlite3");
    let exists = || match db_path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(error(e)),
    };
    let check = |db_exists| {
        if db_exists {
            check_sqlite_header(&db_path)?;
        } else if state_exists {
            check_leftover_state(&kit.state)?;
        }
        kit.check_state(db_exists).map_err(error)?;
        kit.check_builds(db_exists).map_err(error)
    };

    let mut db_exists = state_exists && exists()?;
    if let Err(failure) = check(db_exists) {
        // A concurrent first run publishes the database before its marker
        // and run materials. Validate that database if it just appeared.
        if db_exists || !exists()? {
            return Err(failure);
        }
        db_exists = true;
        check(db_exists)?;
    }
    Ok((kit, db_exists))
}

pub(crate) fn check_environment() -> Result<(), Message> {
    inspect_environment().map(|_| ())
}

impl Database {
    pub fn open(usage: Use) -> Result<Self, Message> {
        let (kit, db_exists) = inspect_environment()?;
        let dir = &kit.state;
        let path = dir.join("runs.sqlite3");
        if !db_exists {
            if usage != Use::Create {
                return Ok(Self {
                    connection: None,
                    binding: None,
                });
            }

            kit.bind().map_err(error)?;
            kit.bind_state().map_err(error)?;
            let temp = tempfile::NamedTempFile::new_in(dir).map_err(error)?;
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
            kit.mark_database().map_err(error)?;
        }

        let flags = if matches!(
            usage,
            Use::Read | Use::Preview | Use::RetryPreview | Use::Switch { preview: true }
        ) {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        } else {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        };
        let db = Connection::open_with_flags(&path, flags | OpenFlags::SQLITE_OPEN_NOFOLLOW)
            .map_err(error)?;
        let version: u32 = db
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(error)?;
        if version != FORMAT {
            return Err(error(Message::sentences([
                msg!(
                    "{path}: incompatible SQLite format {version}, expected {format}.",
                    path = path.display(),
                    version,
                    format = FORMAT
                ),
                msg!("Preserve the state directory and builds. See docs/guide.md"),
            ])));
        }
        if usage == Use::Create {
            kit.bind().map_err(error)?;
            kit.bind_state().map_err(error)?;
            kit.mark_database().map_err(error)?;
        }

        Ok(Self {
            connection: Some(db),
            binding: None,
        })
    }

    // Transfer the exact revision just written without selecting "latest"
    // again. The access lock protects it through child startup.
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
    type Election = File;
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

    fn election(&self, id: &str) -> Result<File, Message> {
        let election = File::open(self.run_path(id)?.join("attempts")).map_err(error)?;
        election.lock().map_err(error)?;
        Ok(election)
    }

    fn driver(&self, id: &str) -> Result<Option<File>, Message> {
        // Once we rule out a driver, no other candidate can take the
        // lease while shared probes drain.
        let _election = self.election(id)?;
        let run = File::open(self.run_path(id)?).map_err(error)?;
        if has_driver(&run)? {
            return Ok(None);
        }

        run.lock().map_err(error)?;
        Ok(Some(run))
    }

    fn live(&self, id: &str) -> Result<bool, Message> {
        let run = File::open(self.run_path(id)?).map_err(error)?;
        has_driver(&run)
    }

    fn refresh(&self, id: &str, session: &mut Session) -> Result<bool, Message> {
        // Observe the lease before the last event, which precedes its release.
        let active = self.live(id)?;
        self.sync(id, session)?;
        Ok(active)
    }

    fn packages_dir(&self, id: &str) -> Result<Option<PathBuf>, Message> {
        Ok(Some(self.run_path(id)?.join("packages")))
    }
}

impl Database {
    fn run_path(&self, id: &str) -> Result<PathBuf, Message> {
        let binding = bound(&self.binding, id)?;
        let dir = directory()?;
        let path = if binding.creating {
            dir.join(preparing(id))
        } else {
            dir.join(id)
        };
        if !path.symlink_metadata().map_err(error)?.is_dir() {
            return Err(error(format!(
                "invalid materials directory {}",
                path.display()
            )));
        }
        Ok(path)
    }

    fn receipts(db: &Connection, id: &str) -> Result<Map<Delivery>, Message> {
        let mut receipts = Map::new();
        let mut query = db
            .prepare("SELECT key,receipt FROM deliveries WHERE run=?1")
            .map_err(error)?;
        let mut rows = query.query([id]).map_err(error)?;
        while let Some(row) = rows.next().map_err(error)? {
            let text: String = row.get(1).map_err(error)?;
            receipts.insert(
                row.get(0).map_err(error)?,
                serde_json::from_str(&text).map_err(error)?,
            );
        }
        Ok(receipts)
    }

    pub fn load(&self, id: &str) -> Result<Session, Message> {
        let db = self.connection.as_ref().ok_or("unknown run")?;
        Self::load_locked(db, bound(&self.binding, id)?)
    }

    fn load_locked(db: &Connection, binding: &Binding) -> Result<Session, Message> {
        let id = &binding.address.id;
        let tx = db.unchecked_transaction().map_err(error)?;
        let entry = binding.entry(&tx)?;
        let text: String = tx
            .query_row("SELECT plan FROM runs WHERE id=?1", [id], |r| r.get(0))
            .map_err(error)?;
        let plan: Stored<Plan> = serde_json::from_str(&text).map_err(error)?;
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
        };
        Self::replay(tx, &entry, &mut session, &mut verified, plan.references)?;
        binding.verified.replace(Some(verified));
        Ok(session)
    }

    fn replay(
        tx: rusqlite::Transaction<'_>,
        entry: &Entry,
        session: &mut Session,
        verified: &mut Verified,
        initial: Map<String>,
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
        let mut records = verified.history(&tx, entry)?;
        let receipts = Self::receipts(&tx, id)?;
        let version = data_version(&tx)?;
        tx.commit().map_err(error)?;

        let store = directory()?.join(id).join("artifacts");
        if after == 0 {
            session.plan.restore_inputs(&store, initial)?;
            session.pinned = session.plan.clone();
            session.initial = session.plan.clone();
        }
        let mut active = &session.pinned;
        for record in &mut records {
            if let crate::app::Event::Begin { run_id } = &record.data.event
                && run_id != id
            {
                return Err(error("history belongs to another run"));
            }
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
        verified.closed = entry.closed;
        verified.version = entry.version;
        Ok(())
    }
}

fn bound<'a>(binding: &'a Option<Binding>, id: &str) -> Result<&'a Binding, Message> {
    binding
        .as_ref()
        .filter(|b| b.address.id == id)
        .ok_or_else(|| error("run not acquired"))
}

impl Binding {
    fn publish(&self) -> Result<(), Message> {
        let id = &self.address.id;
        let dir = directory()?;
        rename(&dir.join(preparing(id)), &dir.join(id))?;
        File::open(&dir).and_then(|f| f.sync_all()).map_err(error)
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

impl Database {
    fn reuse(
        current: &Address,
        target: &Path,
        contract: &crate::app::Contract,
        action: &crate::app::Action,
    ) -> Result<Option<crate::app::Event>, Message> {
        let reader = Self::open(Use::Read)?;
        let db = reader.connection.as_ref().ok_or("no runs")?;
        let state = directory()?;
        for entry in entries(db, None)? {
            let address = &entry.address;
            if !entry.closed
                || address.id == current.id
                || address.workspace != current.workspace
                || address.build != current.build
                || matches!(address.scope, Scope::Git(_))
            {
                continue;
            }
            // The snapshot may outlive clean. A missing lock with a surviving
            // row is damage. An exclusive owner is withdrawing this source.
            let key = &address.id;
            let access = match open_access(&state.join(format!("{key}.access")), false) {
                Ok(access) => access,
                Err(_) if entries(db, Some(key))?.is_empty() => continue,
                Err(e) => return Err(e),
            };
            match access.try_lock_shared() {
                Ok(()) => (),
                Err(std::fs::TryLockError::WouldBlock) => continue,
                Err(e) => return Err(error(e)),
            }
            let Some(saved) = entries(db, Some(key))?.pop() else {
                continue;
            };
            if saved != entry {
                return Err(error("source revision changed"));
            }
            let source = locked(address.clone(), false, None, state.join(key), access)?;
            // Replay releases SQLite before material verification and copying.
            let session = Self::load_locked(db, &source)?;
            if let Some(event) = session
                .transfer(key, &source.dir, target, contract, action)
                .map_err(|e| error(format!("{key}: {e}")))?
            {
                return Ok(Some(event));
            }
        }
        Ok(None)
    }
}

impl Storage for Database {
    fn lookup(
        &self,
        id: &str,
        contract: &crate::app::Contract,
    ) -> Result<Option<crate::app::Lookup>, Message> {
        let binding = bound(&self.binding, id)?;
        let current = binding.address.clone();
        let target = binding.dir.clone();
        let contract = contract.clone();
        Ok(Some(Box::new(move |action| {
            Self::reuse(&current, &target, &contract, action)
        })))
    }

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
        Self::replay(tx, &entry, session, verified, Map::new())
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
            "INSERT INTO deliveries(run,key,receipt) VALUES (?1,?2,?3)",
            params![run, key, text],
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
        let plan = &commit.before.pinned;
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
        required.extend(references.values().cloned());
        let saved = Stored { data, references };
        let data = serde_json::to_string(&saved).map_err(error)?;
        let initial = if version == 0 {
            let mut data = plan.clone();
            let references = data.stage_inputs(None, &store, &mut staged)?;
            required.extend(references.values().cloned());
            let text = serde_json::to_string(&Stored { data, references }).map_err(error)?;
            Some(text)
        } else {
            None
        };

        if version == 0 {
            let mut pin_packages = crate::app::Map::<String>::new();
            if let Some(q) = &plan.queue {
                for (name, pkg) in &q.catalog.packages {
                    pin_packages.insert(name.clone(), pkg.sha256.clone());
                }
            } else {
                for (name, pkg) in &plan.packages {
                    pin_packages.insert(name.clone(), pkg.sha256.clone());
                }
            }
            if !pin_packages.is_empty() {
                let workspace = Path::new(&plan.workspace);
                let _sync_lock = crate::app::packages::open_shared_sync_lock(workspace)
                    .map_err(|e| WriteError::Conflict(e.into()))?;
                let vendor = workspace.join(crate::app::packages::VENDOR_DIR);
                let packages_dir = directory()?.join(preparing(id)).join("packages");
                DirBuilder::new()
                    .mode(0o700)
                    .create(&packages_dir)
                    .map_err(error)?;
                for (name, expected_sha256) in &pin_packages {
                    crate::app::packages::copy_package_verified(
                        &vendor.join(name),
                        &packages_dir.join(name),
                        expected_sha256,
                    )
                    .map_err(|reason| {
                        WriteError::Conflict(
                            format!("package {name}: changed before run creation ({reason})")
                                .into(),
                        )
                    })?;
                }
                let defs = match &record.event {
                    crate::app::Event::Revise { plan, .. } => &plan.definitions,
                    _ => &plan.definitions,
                };
                for (uses, def) in defs {
                    if let Some(pkg) = &def.package
                        && let Some(expected_prog) = def.operation.pin()
                        && let Some(argv) = def.operation.argv()
                    {
                        let pkg_dir = packages_dir.join(pkg);
                        let (actual_prog, _) =
                            inputs::snapshot(&pkg_dir, &argv[0], std::io::sink()).map_err(|e| {
                                WriteError::Conflict(
                                    format!("{uses}: pinned program changed before creation: {e}")
                                        .into(),
                                )
                            })?;
                        if actual_prog != expected_prog {
                            return Err(WriteError::Conflict(
                                format!("{uses}: pinned program changed before creation").into(),
                            ));
                        }
                    }
                }
                File::open(&packages_dir)
                    .and_then(|f| f.sync_all())
                    .map_err(error)?;
            }
        }

        let publishing = !staged.files.is_empty();
        let mut pending = Vec::new();
        for (hash, file) in std::mem::take(&mut staged.files) {
            if store.join(&hash).try_exists().map_err(error)? {
                required.insert(hash);
                continue;
            }
            file.as_file().sync_all().map_err(error)?;
            required.remove(&hash);
            pending.push((hash, file));
        }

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

        // Roll back newly published artifact files if the SQLite commit fails.
        struct Published(Vec<PathBuf>);
        impl Drop for Published {
            fn drop(&mut self) {
                for path in &self.0 {
                    let _ = fs::remove_file(path);
                }
            }
        }
        let publication;
        let mut published = Published(Vec::new());
        if publishing {
            publication = File::open(&store).map_err(error)?;
            if shared {
                publication.try_lock().map_err(|e| match e {
                    std::fs::TryLockError::WouldBlock => {
                        WriteError::Conflict(msg!("The run materials are being written"))
                    }
                    std::fs::TryLockError::Error(e) => WriteError::Storage(error(e)),
                })?;
            }
            for (hash, file) in pending {
                let path = store.join(&hash);
                file.persist_noclobber(&path).map_err(|e| {
                    if e.error.kind() == std::io::ErrorKind::AlreadyExists {
                        WriteError::Conflict(msg!(
                            "Another process has already published material {hash}",
                            hash
                        ))
                    } else {
                        WriteError::Storage(error(e.error))
                    }
                })?;
                published.0.push(path);
            }
            publication.sync_all().map_err(error)?;
        }
        if !shared {
            validate_scope()?;
        }
        staged.check_sources(&plan.workspace)?;
        for hash in &required {
            inputs::verify_file(&store, hash, std::io::sink())
                .map_err(|e| error(format!("artifact {hash}: {e}")))?;
        }

        let behavior =
            if publishing || !required.is_empty() || matches!(check, WriteCheck::Interrupt(_)) {
                TransactionBehavior::Exclusive
            } else {
                TransactionBehavior::Immediate
            };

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
        let mut first = false;
        let created = if version == 0 {
            available(&tx, id)?;
            let last: Option<String> = tx.query_row(
                "SELECT id FROM runs WHERE kind=?1 AND root=?2 AND name=?3 ORDER BY created DESC LIMIT 1",
                a.key(), |r| r.get(0)
            ).optional().map_err(error)?;
            if !binding.creating || last != binding.previous {
                return Err(WriteError::Conflict(msg!("The saved version has changed")));
            }

            let (kind, root, name) = a.key();
            let (base, repo) = match &a.scope {
                Scope::Git(g) => (Some(&g.base), Some(&g.repository_id)),
                _ => (None, None),
            };
            let text = initial.unwrap();
            first = true;
            tx.execute(
                "INSERT INTO runs(id,workspace,kind,root,name,build_version,sha256,closed,version,plan,base,repository_id)
                VALUES (?1,?2,?3,?4,?5,?6,?7,?8,0,?9,?10,?11)",
                params![id,a.workspace,kind,root,name,a.build.version,a.build.sha256,closed,text,base,repo],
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
            if change != verified.data_version {
                verified.history(&tx, &current)?;
                let receipts = Self::receipts(&tx, id)?;
                commit.before.check_deliveries(&receipts)?;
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
        if tx
            .execute(
                "UPDATE runs SET version=version+1,closed=?3 WHERE id=?1 AND version=?2",
                params![id, version as i64, closed],
            )
            .map_err(error)?
            != 1
        {
            return Err(WriteError::Conflict(msg!("The saved version has changed")));
        }

        tx.execute(
            "INSERT INTO history(run,seq,record) VALUES (?1,?2,?3)",
            params![id, (version + 1) as i64, data],
        )
        .map_err(error)?;

        if let WriteCheck::Interrupt(interrupted) = check
            && interrupted()
        {
            tx.rollback().map_err(error)?;
            return Err(WriteError::Interrupted);
        }
        tx.commit().map_err(error)?;
        published.0.clear();

        if version == 0 {
            let binding = self.binding.as_mut().unwrap();
            binding.creating = false;
            binding
                .publish()
                .map_err(|e| msg!("{error}. Check ap status --run {id}", error = e, id))?;
            self.binding = Some(acquire(entry.address)?);
        }

        let proof = self.binding.as_mut().unwrap().verified.get_mut();
        if first {
            *proof = Some(Verified {
                data_version: change,
                created,
                version: 0,
                closed: false,
            });
        }
        let verified = proof.as_mut().unwrap();
        if current_version {
            verified.data_version = change;
        }
        verified.version += 1;
        verified.closed = closed;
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
