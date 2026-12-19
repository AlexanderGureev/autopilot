use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, openat, statat, unlinkat};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{Build, Database, MATERIALS, bound, directory, entries, error, file, valid_id};
use rusqlite::Connection;
use std::fs;

const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW);

// Look up every component relative to an open directory. In particular a
// link swapped in during enumeration must never redirect a descent.
fn walk(
    dir: &File,
    parent: &Path,
    visit: &mut impl FnMut(&File, &Path, FileType, u64) -> io::Result<()>,
) -> io::Result<()> {
    for item in Dir::read_from(dir)? {
        let item = item?;
        let name = OsStr::from_bytes(item.file_name().to_bytes());
        if name == "." || name == ".." {
            continue;
        }

        let path = parent.join(name);
        let stat = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
        let kind = FileType::from_raw_mode(stat.st_mode);
        visit(dir, &path, kind, stat.st_size as u64)?;

        if kind == FileType::Directory {
            let child = File::from(openat(dir, name, DIRECTORY, Mode::empty())?);
            if child.metadata()?.dev() != dir.metadata()?.dev() {
                return Err(io::Error::other("Другая файловая система в материалах"));
            }
            walk(&child, &path, visit)?;
        }
    }
    Ok(())
}

fn discard_creation(
    db: &Connection,
    root: &File,
    state: &Path,
    name: &str,
    id: &str,
) -> Result<(), String> {
    let access = format!("{id}.access");
    let mut lock = file(&state.join(&access), false)?;
    match lock.try_lock() {
        Ok(()) => (),
        Err(std::fs::TryLockError::WouldBlock) => return Ok(()),
        Err(e) => return Err(error(e)),
    }
    if !entries(db, Some(id))?.is_empty() {
        return Ok(());
    }

    let mut marker = Vec::new();
    lock.read_to_end(&mut marker).map_err(error)?;
    let (owner, _, saved): (String, Build, Vec<(u64, u64)>) =
        serde_json::from_slice(&marker).map_err(error)?;
    let manifest = Manifest::scan(root, name, id).map_err(error)?;
    let meta = lock.metadata().map_err(error)?;
    if owner != id
        || saved.len() != MATERIALS.len() + 2
        || saved[0] != (meta.dev(), meta.ino())
        || !matches!(manifest.access, Some(Mark::File{device,inode,..}) if (device,inode)==saved[0])
    {
        return Err(error("wrong creation owner"));
    }

    // A previous recovery may already have removed a subset of directories.
    // Validate the remaining names against the original receipt by position.
    for (path, mark) in &manifest.paths {
        if path.components().count() > 1 {
            if !path.starts_with("artifacts") || !matches!(mark, Mark::File { .. }) {
                return Err(error("unexpected files in interrupted creation"));
            }
            continue;
        }
        let index = if path.as_os_str().is_empty() {
            1
        } else {
            MATERIALS
                .iter()
                .position(|name| path == Path::new(name))
                .ok_or("unknown folder")?
                + 2
        };
        let (device, inode) = saved[index];
        if mark != &Mark::Directory(device, inode) {
            return Err(error("wrong staging directory"));
        }
    }
    manifest.remove(root, name, &access).map_err(error)
}

impl Database {
    // A writer can disappear after syncing staged documents but before the
    // first SQLite commit. Only the creator's locked access receipt identifies
    // these directories. A committed run is recovered by recover_creation.
    pub(super) fn discard_interrupted(db: &Connection, state: &Path) -> Result<(), String> {
        let root = File::open(state).map_err(error)?;
        for item in fs::read_dir(state).map_err(error)? {
            let item = item.map_err(error)?;
            let name = item.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(id) = name.strip_prefix(".new-").filter(|id| valid_id(id)) else {
                continue;
            };
            if let Err(e) = discard_creation(db, &root, state, name, id) {
                eprintln!(
                    "Не удалось подтвердить временные материалы {}: {e}",
                    item.path().display()
                );
            }
        }
        Ok(())
    }

    pub fn size(&self, id: &str) -> Result<u64, String> {
        let dir = directory()?.join(id);
        if matches!(dir.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound) {
            return Ok(0);
        }

        let binding = bound(&self.binding, id)?;
        let root = File::from(rustix::fs::open(&dir, DIRECTORY, Mode::empty()).map_err(error)?);
        let mut bytes = 0u64;

        walk(&root, Path::new(""), &mut |_, _, kind, len| {
            if kind == FileType::RegularFile {
                bytes = bytes
                    .checked_add(len)
                    .ok_or_else(|| io::Error::other("Слишком большой размер материалов"))?;
            }
            Ok(())
        })
        .map_err(error)?;
        binding.materials.verify()?;

        Ok(bytes)
    }
}

#[derive(Serialize, Deserialize, PartialEq)]
enum Mark {
    Directory(u64, u64),
    File {
        device: u64,
        inode: u64,
        changed: (i64, i64),
        length: u64,
        sha256: String,
    },
}

fn folder(dir: &File) -> io::Result<Mark> {
    let meta = dir.metadata()?;
    Ok(Mark::Directory(meta.dev(), meta.ino()))
}

fn regular(dir: &File, name: &OsStr, attempt: Option<(&str, &str)>) -> io::Result<Mark> {
    let (mut file, before) = crate::app::receipt::regular(dir, name)?;
    if before.dev() != dir.metadata()?.dev() {
        return Err(io::Error::other("Проверьте устройство файла"));
    }

    let mut hash = Sha256::new();
    let mut buffer = [0; 65536];
    let mut data = Vec::new();
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        if attempt.is_some() {
            data.extend_from_slice(&buffer[..n]);
        }
    }

    if let Some((run, key)) = attempt {
        crate::app::receipt::verify_attempt(&data, run, key)?;
    }

    let meta = file.metadata()?;
    let changed = (meta.ctime(), meta.ctime_nsec());
    if changed != (before.ctime(), before.ctime_nsec()) {
        return Err(io::Error::other("Файл изменился во время проверки"));
    }
    Ok(Mark::File {
        device: meta.dev(),
        inode: meta.ino(),
        changed,
        length: meta.len(),
        sha256: crate::app::receipt::hex(&hash.finalize()),
    })
}

fn known(path: &Path, mark: &Mark, parent: &File) -> io::Result<bool> {
    let hash = |name: &str| name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit());
    let Some(name) = path.to_str() else {
        return Ok(false);
    };
    let parts: Vec<_> = name.split('/').collect();
    Ok(match (parts.as_slice(), mark) {
        ([part], Mark::Directory(..)) => super::MATERIALS.contains(part),
        (["attempts", id], Mark::Directory(..)) => hash(id),
        (
            [
                "attempts",
                id,
                "stdout" | "stderr" | "activity" | "pid" | "result" | "pending" | "released"
                | "started" | "ready" | "copies" | "schema.json" | "owner",
            ],
            Mark::File { .. },
        ) => hash(id),
        (
            ["artifacts", key],
            Mark::File {
                sha256,
                device,
                inode,
                ..
            },
        ) => {
            key == sha256
                || *key
                    == crate::app::materials::pending_name(
                        parent.metadata()?.ino(),
                        *device,
                        *inode,
                    )
        }
        // Git validates its own receipts, worktree markers and registrations.
        (["git", _] | ["work", _, ..], _) => true,
        _ => false,
    })
}

#[derive(Serialize, Deserialize, PartialEq, Default)]
pub(super) struct Manifest {
    access: Option<Mark>,
    paths: BTreeMap<PathBuf, Mark>,
}

impl Manifest {
    pub fn scan(state: &File, name: &str, id: &str) -> io::Result<Self> {
        let mut files = Self::default();
        match regular(state, format!("{id}.access").as_ref(), None) {
            Ok(mark) => files.access = Some(mark),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }

        let root = match openat(state, name, DIRECTORY, Mode::empty()) {
            Ok(fd) => File::from(fd),
            Err(rustix::io::Errno::NOENT) => return Ok(files),
            Err(e) => return Err(e.into()),
        };
        if files.access.is_none() || root.metadata()?.dev() != state.metadata()?.dev() {
            return Err(io::Error::other(
                "Не подтверждён владелец каталога материалов",
            ));
        }

        files.paths.insert(PathBuf::new(), folder(&root)?);
        let saved = name == id;
        walk(&root, Path::new(""), &mut |dir, path, kind, _| {
            let name = path.file_name().unwrap();
            let mark = match kind {
                FileType::Directory => {
                    folder(&File::from(openat(dir, name, DIRECTORY, Mode::empty())?))?
                }
                FileType::RegularFile => {
                    let attempt = if saved && path.starts_with("attempts") && name == "result" {
                        let key = path
                            .parent()
                            .and_then(Path::file_name)
                            .and_then(OsStr::to_str)
                            .ok_or_else(|| io::Error::other("Неизвестная попытка"))?;
                        Some((id, key))
                    } else {
                        None
                    };
                    regular(dir, name, attempt)?
                }
                _ => {
                    return Err(io::Error::other(
                        "Проверьте ссылку или особый файл в материалах",
                    ));
                }
            };

            if !known(path, &mark, dir)? {
                return Err(io::Error::other(
                    "Неизвестные материалы. Проверьте файлы и git worktree list",
                ));
            }
            files.paths.insert(path.to_owned(), mark);
            Ok(())
        })?;

        // After commit the receipt already identifies the exact files and
        // either proof may have been unlinked by an interrupted cleanup.
        if saved {
            files.check_attempts(id)?;
        }
        Ok(files)
    }

    fn check_attempts(&self, id: &str) -> io::Result<()> {
        let unconfirmed = || io::Error::other("Не подтверждена принадлежность каталога попытки");
        for (path, mark) in &self.paths {
            let Mark::Directory(device, inode) = mark else {
                continue;
            };
            if path.parent() != Some(Path::new("attempts")) {
                continue;
            }

            let valid = match self.paths.get(&path.join("owner")) {
                Some(Mark::File { sha256, .. }) => {
                    let key = path
                        .file_name()
                        .and_then(OsStr::to_str)
                        .ok_or_else(unconfirmed)?;
                    let owner = crate::app::receipt::attempt_owner(id, key, *device, *inode);
                    *sha256 == crate::app::receipt::digest(owner.as_bytes())
                }
                _ => false,
            };
            if !valid {
                return Err(unconfirmed());
            }
        }
        Ok(())
    }

    pub fn bytes(&self) -> u64 {
        self.paths
            .values()
            .map(|mark| match mark {
                Mark::Directory(..) => 0,
                Mark::File { length, .. } => *length,
            })
            .sum()
    }

    pub fn subset(&self, expected: &Self) -> bool {
        (self.access.is_none() || self.access == expected.access)
            && self
                .paths
                .iter()
                .all(|(path, mark)| expected.paths.get(path) == Some(mark))
    }

    // Use only names found by the fresh scan, never paths decoded from SQLite.
    // Open and verify each parent before unlinking its child. An unexpected
    // entry prevents removal of its directory, even after the last scan.
    pub fn remove(&self, state: &File, name: &str, access: &str) -> io::Result<()> {
        if !self.paths.is_empty() {
            let root = File::from(openat(state, name, DIRECTORY, Mode::empty())?);
            self.remove_children(&root, Path::new(""))?;
            remove_one(state, name.as_ref(), &self.paths[Path::new("")])?;
            state.sync_all()?;
        }
        if let Some(mark) = &self.access {
            remove_one(state, access.as_ref(), mark)?;
            state.sync_all()?;
        }
        Ok(())
    }

    fn remove_children(&self, dir: &File, parent: &Path) -> io::Result<()> {
        if self.paths[parent] != folder(dir)? {
            return Err(io::Error::other("Подменён каталог материалов"));
        }
        for (path, mark) in self
            .paths
            .iter()
            .filter(|(p, _)| p.parent() == Some(parent))
        {
            let name = path.file_name().unwrap();
            if matches!(mark, Mark::Directory(..)) {
                let child = File::from(openat(dir, name, DIRECTORY, Mode::empty())?);
                self.remove_children(&child, path)?;
            }
            remove_one(dir, name, mark)?;
        }
        dir.sync_all()
    }
}

fn remove_one(parent: &File, name: &OsStr, expected: &Mark) -> io::Result<()> {
    let (mark, flags) = match expected {
        Mark::Directory(..) => (
            folder(&File::from(openat(parent, name, DIRECTORY, Mode::empty())?))?,
            AtFlags::REMOVEDIR,
        ),
        Mark::File { .. } => (regular(parent, name, None)?, AtFlags::empty()),
    };
    if mark != *expected {
        return Err(io::Error::other("Подмена или изменение материалов"));
    }
    unlinkat(parent, name, flags)?;
    Ok(())
}
