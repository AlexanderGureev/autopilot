use std::fs::{self, File};
use std::io;
use std::path::Path;

use rusqlite::Connection;

use super::{Database, directory, entries, error, open_access, valid_id};
use crate::app::materials;
use crate::message::Message;

fn discard_creation(db: &Connection, state: &Path, name: &str, id: &str) -> Result<(), Message> {
    let access = state.join(format!("{id}.access"));
    if matches!(access.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound) {
        return Ok(());
    }
    let lock = open_access(&access, false)?;
    match lock.try_lock() {
        Ok(()) => (),
        Err(std::fs::TryLockError::WouldBlock) => return Ok(()),
        Err(e) => return Err(error(e)),
    }
    if !entries(db, Some(id))?.is_empty() {
        return Ok(());
    }

    remove_run(state, name, &format!("{id}.access")).map_err(error)
}

fn check_dir(dir: &Path) -> io::Result<bool> {
    let meta = match dir.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if !meta.is_dir() {
        return Err(io::Error::other(format!(
            "invalid materials directory {}",
            dir.display()
        )));
    }
    for part in super::MATERIALS {
        match dir.join(part).symlink_metadata() {
            Ok(meta) if meta.is_dir() => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Ok(_) => {
                return Err(io::Error::other(format!(
                    "invalid materials directory {part}"
                )));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

pub(super) fn run_size(dir: &Path, excluded: &[std::path::PathBuf]) -> io::Result<u64> {
    if !check_dir(dir)? {
        return Ok(0);
    }

    let mut total = materials::tree_size(dir)?;
    for rel in excluded {
        let excluded_bytes = materials::tree_size(&dir.join(rel))?;
        total = total.saturating_sub(excluded_bytes);
    }
    Ok(total)
}

pub(super) fn remove_run(state: &Path, name: &str, access: &str) -> io::Result<()> {
    materials::remove_tree(&state.join(name))?;
    match fs::remove_file(state.join(access)) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    File::open(state)?.sync_all()
}

impl Database {
    // A writer can disappear after staging documents but before the first
    // SQLite commit. Remove leftover .new-<id> directories with no run row.
    pub(super) fn discard_interrupted(db: &Connection, state: &Path) -> Result<(), Message> {
        for item in fs::read_dir(state).map_err(error)? {
            let item = item.map_err(error)?;
            let name = item.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(id) = name.strip_prefix(".new-").filter(|id| valid_id(id)) else {
                continue;
            };
            if let Err(e) = discard_creation(db, state, name, id) {
                crate::app::diagnostic(format_args!(
                    "cannot clean temporary materials {}: {}",
                    item.path().display(),
                    e.english()
                ));
            }
        }
        Ok(())
    }

    pub fn size(&self, id: &str) -> Result<u64, Message> {
        let dir = directory()?.join(id);
        if !check_dir(&dir).map_err(error)? {
            return Ok(0);
        }
        materials::tree_size(&dir).map_err(error)
    }
}
