use std::fs::{File, TryLockError};
use std::io::ErrorKind;
use std::path::PathBuf;

use rusqlite::{Connection, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use super::materials::{remove_run, run_size};
use super::{
    Binding, Database, acquire, acquire_at, available, check_materials, complete, directory,
    entries, error, open_access, rename, valid_id,
};
use crate::app::cleanup::{Checked, Error, Results, Snapshot, Store, Target, Trees};
use crate::app::runs::Entry;
use crate::message::{Message, msg};

#[derive(Serialize, Deserialize)]
struct Receipt {
    entry: Entry,
    #[serde(flatten)]
    results: Results,
}

pub(crate) struct Guard {
    _access: Option<File>,
    _binding: Option<super::Binding>,
    receipt: Receipt,
}

fn pending(db: &Connection) -> Result<Vec<Target>, Message> {
    let mut query = db
        .prepare("SELECT id,receipt FROM cleanups ORDER BY id")
        .map_err(error)?;
    let mut rows = query.query([]).map_err(error)?;
    let mut targets = Vec::new();
    while let Some(row) = rows.next().map_err(error)? {
        let id: String = row.get(0).map_err(error)?;
        let text: String = row.get(1).map_err(error)?;
        let Receipt { entry, results } = serde_json::from_str(&text).map_err(error)?;
        if !valid_id(&id)
            || entry.address.id != id
            || !entry.closed
            || entry.version == 0
            || entry.created <= 0
            || !std::path::Path::new(&entry.address.workspace).is_absolute()
            || !entry.address.build.valid()
        {
            return Err(error(msg!("The removal receipt is damaged")));
        }
        targets.push(Target {
            entry,
            recovery: true,
            results,
        });
    }
    Ok(targets)
}

fn staged(id: &str) -> String {
    format!(".clean-{id}")
}

fn exclusive(access: &File, id: &str) -> Result<(), Error> {
    match access.try_lock() {
        Ok(()) => Ok(()),
        Err(TryLockError::WouldBlock) => Err(Error::Request(msg!(
            "The run is in use by a driver or a reader. Wait for release and retry ap clean --run {id}",
            id
        ))),
        Err(e) => Err(Error::Storage(error(e))),
    }
}

fn ensure_saved(db: &Connection, entry: &Entry) -> Result<(), Message> {
    let id = &entry.address.id;
    if entries(db, Some(id))?.first() != Some(entry) {
        return Err(error(msg!("The run or its revision has changed")));
    }
    available(db, id)
}

impl Store for Database {
    type Guard = Guard;
    type Staged = Binding;

    // A crash after staging but before commit leaves a *saved* run.
    // Only ordinary access restores its original name. A history listing
    // and a cleanup preview never perform recovery on the user's behalf.
    fn interrupted(&self, entry: &Entry) -> Result<Option<(PathBuf, Binding)>, Message> {
        let dir = directory()?;
        let id = &entry.address.id;
        let name = staged(id);
        let path = dir.join(&name);
        if !matches!(dir.join(id).symlink_metadata(), Err(e) if e.kind() == ErrorKind::NotFound)
            || !path.try_exists().map_err(error)?
        {
            return Ok(None);
        }

        let binding = acquire_at(entry.address.clone(), false, None, path.clone())?;
        binding.access.try_lock().map_err(error)?;
        ensure_saved(self.connection.as_ref().ok_or("no runs")?, entry)?;
        Ok(Some((path, binding)))
    }

    fn restore(&self, binding: Binding) -> Result<(), Message> {
        let dir = directory()?;
        let id = &binding.address.id;
        rename(&dir.join(staged(id)), &dir.join(id))?;
        File::open(&dir).and_then(|f| f.sync_all()).map_err(error)
    }

    fn targets(&self) -> Result<Vec<Target>, Message> {
        let Some(db) = &self.connection else {
            return Ok(Vec::new());
        };
        complete(db)?;
        let tx = db.unchecked_transaction().map_err(error)?;
        let saved = entries(&tx, None)?;
        let receipts = pending(&tx)?;
        tx.commit().map_err(error)?;
        check_materials(db, &saved)?;

        let mut targets: Vec<_> = saved
            .into_iter()
            .map(|entry| Target {
                entry,
                recovery: false,
                results: Results::default(),
            })
            .collect();
        targets.extend(receipts);
        Ok(targets)
    }

    fn lock(
        &mut self,
        target: &Target,
        results: &Results,
        inspect: impl FnOnce(&std::path::Path) -> Result<Trees, Message>,
    ) -> Result<Checked<Guard>, Error> {
        let entry = &target.entry;
        let id = &entry.address.id;
        let dir = directory()?;
        let db = self.connection.as_ref().ok_or_else(|| error("no runs"))?;
        let access_name = format!("{id}.access");
        let (access, binding, path, trees, bytes) = if target.recovery {
            let access_path = dir.join(&access_name);
            let access = match access_path.symlink_metadata() {
                Err(e) if e.kind() == ErrorKind::NotFound => None,
                _ => {
                    let lock = open_access(&access_path, false)?;
                    exclusive(&lock, id)?;
                    Some(lock)
                }
            };
            let text: String = db
                .query_row(
                    "SELECT receipt FROM cleanups WHERE id=?1 AND NOT EXISTS(SELECT 1 FROM runs WHERE id=?1)",
                    [id],
                    |r| r.get(0),
                )
                .map_err(error)?;
            let saved: Receipt = serde_json::from_str(&text).map_err(error)?;
            if saved.entry != *entry {
                return Err(Error::Storage(msg!("The removal receipt is damaged")));
            }
            let path = dir.join(staged(id));
            let trees = inspect(&path).map_err(Error::Request)?;
            let bytes = run_size(&path, &[]).map_err(error)?;
            (access, None, path, trees, bytes)
        } else {
            let binding = acquire(entry.address.clone())?;
            exclusive(&binding.access, id)?;
            ensure_saved(db, entry)?;
            match dir.join(staged(id)).symlink_metadata() {
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(Error::Storage(error(e))),
                Ok(_) => {
                    return Err(Error::Storage(msg!(
                        "The path for removing materials is taken"
                    )));
                }
            }

            let path = dir.join(id);
            let trees = inspect(&path).map_err(Error::Request)?;
            let bytes = run_size(&path, &trees.excluded).map_err(error)?;
            (None, Some(binding), path, trees, bytes)
        };

        let receipt = Receipt {
            entry: entry.clone(),
            results: results.clone(),
        };
        Ok(Checked {
            snapshot: Snapshot { bytes },
            trees,
            path,
            guard: Guard {
                _access: access,
                _binding: binding,
                receipt,
            },
        })
    }

    fn commit(&mut self, guard: &Guard) -> Result<PathBuf, Message> {
        let entry = &guard.receipt.entry;
        let id = &entry.address.id;
        let dir = directory()?;
        let source = dir.join(id);
        let destination = dir.join(staged(id));
        let text = serde_json::to_string(&guard.receipt).map_err(error)?;

        // Withdraw the name reversibly before committing the removal receipt.
        rename(&source, &destination)?;
        let mut save = || -> Result<(), Message> {
            File::open(&dir).and_then(|f| f.sync_all()).map_err(error)?;
            let db = self.connection.as_mut().ok_or("no runs")?;
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(error)?;
            ensure_saved(&tx, entry)?;
            tx.execute(
                "INSERT INTO cleanups(id,receipt) VALUES (?1,?2)",
                params![id, text],
            )
            .map_err(error)?;

            tx.execute("DELETE FROM deliveries WHERE run=?1", [id])
                .map_err(error)?;
            let deleted = tx
                .execute("DELETE FROM history WHERE run=?1", [id])
                .map_err(error)?;
            if deleted != entry.version
                || tx
                    .execute("DELETE FROM runs WHERE id=?1", [id])
                    .map_err(error)?
                    != 1
            {
                return Err(error(msg!("The history has changed")));
            }
            tx.commit().map_err(error)
        };

        if let Err(e) = save() {
            rename(&destination, &source)
                .map_err(|other| Message::joined(". ", [e.clone(), other]))?;
            File::open(&dir).and_then(|f| f.sync_all()).map_err(error)?;
            return Err(e);
        }
        Ok(destination)
    }

    fn finish(&mut self, guard: &Guard) -> Result<(), Message> {
        let id = &guard.receipt.entry.address.id;
        let dir = directory()?;
        let db = self.connection.as_ref().ok_or("no runs")?;
        remove_run(&dir, &staged(id), &format!("{id}.access")).map_err(error)?;
        if db
            .execute("DELETE FROM cleanups WHERE id=?1", [id])
            .map_err(error)?
            != 1
        {
            return Err(error(msg!("The removal receipt has changed")));
        }
        Ok(())
    }
}
