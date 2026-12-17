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

use super::{Database, bound, directory, error};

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

impl Database {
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
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let mut file = File::from(openat(dir, name, flags, Mode::empty())?);
    let before = file.metadata()?;
    if !before.is_file() || before.nlink() != 1 || before.dev() != dir.metadata()?.dev() {
        return Err(io::Error::other("Проверьте тип файла и жёсткие ссылки"));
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
        sha256: hash
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    })
}

fn known(path: &Path, mark: &Mark) -> bool {
    let hash = |name: &str| name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit());
    let Some(name) = path.to_str() else {
        return false;
    };
    let parts: Vec<_> = name.split('/').collect();
    match (parts.as_slice(), mark) {
        ([part], Mark::Directory(..)) => super::MATERIALS.contains(part),
        (["attempts", id], Mark::Directory(..)) => hash(id),
        (
            [
                "attempts",
                id,
                "stdout" | "stderr" | "activity" | "pid" | "result" | "unstarted" | "copies"
                | "schema.json" | "owner",
            ],
            Mark::File { .. },
        ) => hash(id),
        (["artifacts", key], Mark::File { sha256, .. }) => key == sha256,
        // Git validates its own receipts, worktree markers and registrations.
        (["git", _] | ["work", _, ..], _) => true,
        _ => false,
    }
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

            if !known(path, &mark) {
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
                // Earlier format-5 builds only published a result. The scan
                // has already verified its checksum, run ID and attempt key.
                None => self.paths.contains_key(&path.join("result")),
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
