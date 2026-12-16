use std::fs::DirBuilder;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;

use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};

use crate::app::{Delivery, FORMAT, Map, Plan, Record, Session, Storage};

const SCHEMA: &str = "
CREATE TABLE runs (
    id TEXT PRIMARY KEY, root TEXT NOT NULL, workflow TEXT NOT NULL,
    plan TEXT NOT NULL, digest BLOB NOT NULL, version INTEGER NOT NULL
) STRICT;
CREATE TABLE history (
    run TEXT REFERENCES runs(id), seq INTEGER, record TEXT NOT NULL, digest BLOB NOT NULL,
    PRIMARY KEY(run, seq)
) STRICT;
CREATE TABLE deliveries (
    run TEXT REFERENCES runs(id), key TEXT, receipt TEXT NOT NULL, digest BLOB NOT NULL,
    PRIMARY KEY(run, key)
) STRICT;";

pub(crate) struct Database {
    connection: Option<Connection>,
    previous: Option<String>,
}

fn error(e: impl std::fmt::Display) -> String {
    format!("SQLite: {e}")
}

pub(crate) fn directory() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME").ok_or("HOME required for storage")?;
    let path = PathBuf::from(home).join(".local/state/autopilot");

    if !path.is_absolute() {
        return Err("expected absolute HOME".into());
    }

    Ok(path)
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

impl Database {
    pub fn open(write: bool) -> Result<Self, String> {
        let dir = directory()?;
        let path = dir.join("runs.sqlite3");

        if !path.try_exists().map_err(error)? {
            if !write {
                return Ok(Self {
                    connection: None,
                    previous: None,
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

        let flags = if write {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        } else {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        };
        let db = Connection::open_with_flags(path, flags).map_err(error)?;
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

        Ok(Self {
            connection: Some(db),
            previous: None,
        })
    }

    pub fn latest(
        &mut self,
        root: &str,
        workflow: Option<&str>,
    ) -> Result<Option<(String, Session)>, String> {
        let Some(db) = &self.connection else {
            return Ok(None);
        };
        let id: Option<String> = db.query_row(
            "SELECT id FROM runs WHERE root=?1 AND (?2 IS NULL OR workflow=?2) ORDER BY rowid DESC LIMIT 1",
            params![root,workflow], |r| r.get(0)
        ).optional().map_err(error)?;

        self.previous = id.clone();
        id.map(|id| self.load(&id).map(|s| (id, s))).transpose()
    }

    pub fn refresh(&self, id: &str, session: &mut Session) -> Result<(), String> {
        if self.version(id)? != session.history.len() {
            *session = self.load(id)?;
        } else if session.pending_receipts() {
            session.receipts = self.receipts(id)?;
        }
        Ok(())
    }

    fn receipts(&self, id: &str) -> Result<Map<Delivery>, String> {
        let db = self.connection.as_ref().ok_or("no runs")?;
        let mut receipts = Map::new();
        {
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
        }

        Ok(receipts)
    }

    pub fn load(&self, id: &str) -> Result<Session, String> {
        let db = self.connection.as_ref().ok_or("no saved runs")?;
        let tx = db.unchecked_transaction().map_err(error)?;
        let (text, checksum, version): (String, Vec<u8>, i64) = tx
            .query_row(
                "SELECT plan,digest,version FROM runs WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(error)?;

        let plan = decode(text, checksum)?;
        let mut records = Vec::new();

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

        if version == 0 || version != records.len() as i64 {
            return Err(error("incomplete history"));
        }

        let receipts = self.receipts(id)?;
        tx.commit().map_err(error)?;
        let mut session = Session::restore(plan, records)?;
        session.receipts = receipts;
        Ok(session)
    }
}

impl Storage for Database {
    fn read(&self, id: &str) -> Result<Session, String> {
        self.load(id)
    }

    fn version(&self, id: &str) -> Result<usize, String> {
        let db = self.connection.as_ref().ok_or("no runs")?;
        let v: i64 = db
            .query_row("SELECT version FROM runs WHERE id=?1", [id], |r| r.get(0))
            .map_err(error)?;
        usize::try_from(v).map_err(error)
    }

    fn receipt(&mut self, run: &str, key: &str, delivery: &Delivery) -> Result<(), String> {
        let db = self.connection.as_ref().ok_or("storage is read only")?;
        let text = serde_json::to_string(delivery).map_err(error)?;
        db.execute(
            "INSERT INTO deliveries VALUES (?1,?2,?3,?4)",
            params![run, key, text, digest(&text)],
        )
        .map_err(error)?;
        Ok(())
    }

    fn append(
        &mut self,
        id: &str,
        plan: &Plan,
        version: usize,
        record: &Record,
    ) -> Result<(), String> {
        let db = self.connection.as_mut().ok_or("storage is read only")?;
        let version = i64::try_from(version).map_err(error)?;
        let data = serde_json::to_string(record).map_err(error)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(error)?;

        if version == 0 {
            let last: Option<String> = tx
                .query_row(
                    "SELECT id FROM runs WHERE root=?1 AND workflow=?2 ORDER BY rowid DESC LIMIT 1",
                    params![plan.scope(), plan.scope_key()],
                    |r| r.get(0),
                )
                .optional()
                .map_err(error)?;
            if last != self.previous {
                return Err("version conflict".into());
            }

            let text = serde_json::to_string(plan).map_err(error)?;
            tx.execute(
                "INSERT INTO runs VALUES (?1,?2,?3,?4,?5,0)",
                params![id, plan.scope(), plan.scope_key(), text, digest(&text)],
            )
            .map_err(error)?;
        }

        if tx
            .execute(
                "UPDATE runs SET version=version+1 WHERE id=?1 AND version=?2",
                params![id, version],
            )
            .map_err(error)?
            != 1
        {
            return Err("version conflict".into());
        }

        tx.execute(
            "INSERT INTO history VALUES (?1,?2,?3,?4)",
            params![id, version + 1, data, digest(&data)],
        )
        .map_err(error)?;
        tx.commit().map_err(error)
    }
}

// The lease identifies a process responsible for child I/O. It never
// excludes readers or other writers of the journal.
pub(crate) fn driver(id: &str) -> Result<Option<std::fs::File>, String> {
    let path = directory()?.join(format!("{id}.driver"));
    let file = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .map_err(error)?;

    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(e) => Err(error(e)),
    }
}

impl Database {
    pub fn scoped(
        &mut self,
        root: &str,
        workflow: Option<&str>,
    ) -> Result<Option<(String, Session)>, String> {
        if workflow.is_some() {
            return self.latest(root, workflow);
        }
        let Some(db) = &self.connection else {
            return Ok(None);
        };
        let mut query = db
            .prepare("SELECT workflow FROM runs WHERE root=?1 GROUP BY workflow ORDER BY workflow")
            .map_err(error)?;
        let names = query
            .query_map([root], |r| r.get::<_, String>(0))
            .map_err(error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(error)?;
        drop(query);

        let mut options = Vec::new();
        for name in names {
            if let Some((id, s)) = self.latest(root, Some(&name))?
                && !s.closed()
            {
                options.push((id, s));
            }
        }

        match options.len() {
            0 => self.latest(root, None),
            1 => Ok(options.pop()),
            _ => Err(format!(
                "select --run from {:?}",
                options
                    .iter()
                    .map(|(id, s)| (id, &s.plan.workflow))
                    .collect::<Vec<_>>()
            )),
        }
    }
}

pub(crate) fn live(id: &str) -> Result<bool, String> {
    let path = directory()?.join(format!("{id}.driver"));
    if !path.try_exists().map_err(error)? {
        return Ok(false);
    }

    match std::fs::File::open(path).map_err(error)?.try_lock() {
        Ok(()) => Ok(false),
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(e) => Err(error(e)),
    }
}
