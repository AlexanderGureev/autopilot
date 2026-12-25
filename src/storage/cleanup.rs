use std::fs::{File, TryLockError};
use std::io::ErrorKind;
use std::path::PathBuf;

use rusqlite::{Connection, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use super::materials::Manifest;
use super::{
    Binding, Database, acquire, acquire_at, available, check_materials, complete, decode, digest,
    directory, entries, error, file, refused, rename, valid_id,
};
use crate::app::cleanup::{Checked, Error, Results, Snapshot, Store, Target, Trees};
use crate::app::runs::{Entry, Scope};
use crate::message::{Message, msg};

#[derive(Serialize, Deserialize)]
struct Receipt {
    entry: Entry,
    files: Manifest,
    #[serde(flatten)]
    results: Results,
}

pub(crate) struct Guard {
    _access: Option<File>,
    state: File,
    receipt: Receipt,
    checksum: Vec<u8>,
}

fn pending(db: &Connection) -> Result<Vec<Target>, Message> {
    let mut query = db
        .prepare("SELECT id,receipt,digest FROM cleanups ORDER BY id")
        .map_err(error)?;
    let mut rows = query.query([]).map_err(error)?;
    let mut targets = Vec::new();
    while let Some(row) = rows.next().map_err(error)? {
        let id: String = row.get(0).map_err(error)?;
        let checksum: Vec<u8> = row.get(2).map_err(error)?;
        let Receipt { entry, results, .. } = decode(row.get(1).map_err(error)?, checksum.clone())?;
        if !valid_id(&id) || entry.address.id != id || !entry.closed {
            return Err(error(msg!("The removal receipt is damaged")));
        }
        targets.push(Target {
            entry,
            receipt: Some(checksum),
            results,
        });
    }
    Ok(targets)
}

fn staged(id: &str) -> String {
    format!(".clean-{id}")
}

fn jobs(entry: &Entry) -> bool {
    matches!(entry.address.scope, Scope::Local)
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
        let id = &binding.address.id;
        binding.materials.verify()?;
        let state = File::open(directory()?).map_err(error)?;
        rename(&state, &staged(id), id)?;
        state.sync_all().map_err(error)
    }

    fn targets(&self) -> Result<Vec<Target>, Message> {
        let Some(db) = &self.connection else {
            return Ok(Vec::new());
        };
        complete(db)?;
        // A simultaneous commit must appear exactly once, on one side of
        // the boundary. Release the snapshot before inspecting directories.
        let tx = db.unchecked_transaction().map_err(error)?;
        let saved = entries(&tx, None)?;
        let receipts = pending(&tx)?;
        tx.commit().map_err(error)?;
        check_materials(db, &saved)?;

        let mut targets: Vec<_> = saved
            .into_iter()
            .map(|entry| Target {
                entry,
                receipt: None,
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
        let state = File::open(&dir).map_err(error)?;
        let db = self.connection.as_ref().ok_or_else(|| error("no runs"))?;
        let access_name = format!("{id}.access");
        let (access, name, files, trees) = if let Some(checksum) = &target.receipt {
            let path = dir.join(&access_name);
            let access = match path.symlink_metadata() {
                Err(e) if e.kind() == ErrorKind::NotFound => None,
                _ => {
                    let lock = file(&path, false)?;
                    exclusive(&lock, id)?;
                    Some(lock)
                }
            };
            let text = db.query_row(
                "SELECT receipt FROM cleanups WHERE id=?1 AND digest=?2 AND NOT EXISTS(SELECT 1 FROM runs WHERE id=?1)",
                params![id, checksum], |r| r.get(0)).map_err(error)?;
            let saved: Receipt = decode(text, checksum.clone())?;
            let name = staged(id);
            let trees = inspect(&dir.join(&name)).map_err(Error::Request)?;
            let files = Manifest::scan(&state, &name, id, jobs(entry), &self.hashes, &[])
                .map_err(refused)?;
            if saved.entry != *entry || !files.subset(&saved.files) {
                return Err(Error::Storage(msg!(
                    "The remaining materials were changed or replaced"
                )));
            }
            (access, name, files, trees)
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

            let trees = inspect(&dir.join(id)).map_err(Error::Request)?;
            let files = Manifest::scan(&state, id, id, jobs(entry), &self.hashes, &trees.excluded)
                .map_err(refused)?;
            binding.materials.verify()?;
            (Some(binding.access), id.clone(), files, trees)
        };

        let receipt = Receipt {
            entry: entry.clone(),
            results: results.clone(),
            files,
        };
        let snapshot = Snapshot {
            bytes: receipt.files.bytes(),
            digest: digest(&serde_json::to_string(&receipt).map_err(error)?),
        };
        let checksum = target
            .receipt
            .clone()
            .unwrap_or_else(|| snapshot.digest.clone());
        Ok(Checked {
            snapshot,
            trees,
            path: dir.join(name),
            guard: Guard {
                _access: access,
                state,
                receipt,
                checksum,
            },
        })
    }

    fn commit(&mut self, guard: &Guard) -> Result<PathBuf, Message> {
        let entry = &guard.receipt.entry;
        let id = &entry.address.id;
        let name = staged(id);
        let destination = directory()?.join(&name);
        let text = serde_json::to_string(&guard.receipt).map_err(error)?;
        let state = &guard.state;

        let files =
            Manifest::scan(state, id, id, jobs(entry), &self.hashes, &[]).map_err(refused)?;
        if files != guard.receipt.files {
            return Err(error(msg!("The materials changed before the removal")));
        }
        // Withdraw the name reversibly before committing the evidence.
        rename(state, id, &name)?;
        let mut save = || -> Result<(), Message> {
            state.sync_all().map_err(error)?;
            let db = self.connection.as_mut().ok_or("no runs")?;
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(error)?;
            ensure_saved(&tx, entry)?;
            tx.execute(
                "INSERT INTO cleanups(id,receipt,digest) VALUES (?1,?2,?3)",
                params![id, text, guard.checksum],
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
            rename(state, &name, id).map_err(|other| Message::joined(". ", [e.clone(), other]))?;
            state.sync_all().map_err(error)?;
            return Err(e);
        }
        Ok(destination)
    }

    fn finish(&mut self, guard: &Guard) -> Result<(), Message> {
        let entry = &guard.receipt.entry;
        let id = &entry.address.id;
        let db = self.connection.as_ref().ok_or("no runs")?;
        let name = staged(id);
        let access = format!("{id}.access");
        let files = Manifest::scan(&guard.state, &name, id, jobs(entry), &self.hashes, &[])
            .map_err(refused)?;
        if files != guard.receipt.files {
            return Err(error(msg!("The remaining materials have changed")));
        }

        files
            .remove(&guard.state, &name, &access)
            .map_err(refused)?;
        if db
            .execute(
                "DELETE FROM cleanups WHERE id=?1 AND digest=?2",
                params![id, guard.checksum],
            )
            .map_err(error)?
            != 1
        {
            return Err(error(msg!("The removal receipt has changed")));
        }
        Ok(())
    }
}
