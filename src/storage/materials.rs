use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use rustix::fs::{AtFlags, Dir, FileType, Mode, openat, statat, unlinkat};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    Build, DIRECTORY, Database, Hashes, MATERIALS, bound, directory, entries, error, file, refused,
    valid_id, version,
};
use crate::message::{Message, msg};
use rusqlite::Connection;
use std::fs;

// Look up every component relative to an open directory. In particular a
// link swapped in during enumeration must never redirect a descent.
// The visitor tells whether to descend into a directory.
fn walk(
    dir: &File,
    parent: &Path,
    visit: &mut impl FnMut(&File, &Path, FileType) -> io::Result<bool>,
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
        if visit(dir, &path, kind)? {
            let child = File::from(openat(dir, name, DIRECTORY, Mode::empty())?);
            if child.metadata()?.dev() != dir.metadata()?.dev() {
                return Err(msg!("The materials contain another file system").into());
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
) -> Result<(), Message> {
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
    let manifest =
        Manifest::scan(root, name, id, false, &Hashes::default(), &[]).map_err(refused)?;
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
    manifest.remove(root, name, &access).map_err(refused)
}

impl Database {
    // A writer can disappear after syncing staged documents but before the
    // first SQLite commit. Only the creator's locked access receipt identifies
    // these directories. A committed run is recovered by recover_creation.
    pub(super) fn discard_interrupted(db: &Connection, state: &Path) -> Result<(), Message> {
        let root = File::open(state).map_err(error)?;
        for item in fs::read_dir(state).map_err(error)? {
            let item = item.map_err(error)?;
            let name = item.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(id) = name.strip_prefix(".new-").filter(|id| valid_id(id)) else {
                continue;
            };
            if let Err(e) = discard_creation(db, &root, state, name, id) {
                crate::app::diagnostic(format_args!(
                    "cannot confirm temporary materials {}: {}",
                    item.path().display(),
                    e.english()
                ));
            }
        }
        Ok(())
    }

    pub fn size(&self, id: &str) -> Result<u64, Message> {
        let dir = directory()?.join(id);
        if matches!(dir.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound) {
            return Ok(0);
        }

        let binding = bound(&self.binding, id)?;
        let root = File::from(rustix::fs::open(&dir, DIRECTORY, Mode::empty()).map_err(error)?);
        let mut bytes = 0u64;

        let device = root.metadata().map_err(error)?.dev();
        for name in children(&root).map_err(refused)? {
            let print = &mut Sha256::new();
            bytes = bytes.saturating_add(measure(&root, &name, device, print).map_err(refused)?);
        }
        binding.materials.verify()?;

        Ok(bytes)
    }
}

// Programs fill their own directories with anything: links, sockets, names
// that are not UTF-8. Neither the size nor the removal depends on the kind.
fn children(dir: &File) -> io::Result<Vec<std::ffi::OsString>> {
    let mut names = Vec::new();
    for item in Dir::read_from(dir)? {
        let item = item?;
        let name = OsStr::from_bytes(item.file_name().to_bytes());
        if name != "." && name != ".." {
            names.push(name.to_owned());
        }
    }
    names.sort();
    Ok(names)
}

fn entry(dir: &File, name: &OsStr, device: u64) -> io::Result<(FileType, rustix::fs::Stat)> {
    let stat = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
    if stat.st_dev as u64 != device {
        return Err(msg!("The materials contain another file system").into());
    }
    Ok((FileType::from_raw_mode(stat.st_mode), stat))
}

// The size of everything below, and a print that any later write changes. The
// contents are never read, there can be gigabytes of them.
fn measure(dir: &File, name: &OsStr, device: u64, print: &mut Sha256) -> io::Result<u64> {
    let (kind, stat) = entry(dir, name, device)?;
    print.update((name.len() as u64).to_le_bytes());
    print.update(name.as_bytes());
    print.update(stat.st_ino.to_le_bytes());
    if kind != FileType::Directory {
        print.update(format!(
            "{:o} {} {}.{}",
            stat.st_mode, stat.st_size, stat.st_ctime, stat.st_ctime_nsec
        ));
        return Ok(if kind == FileType::RegularFile {
            stat.st_size as u64
        } else {
            0
        });
    }
    let child = match openat(dir, name, DIRECTORY, Mode::empty()) {
        Ok(child) => File::from(child),
        // A program may close its directory to everyone, itself included.
        Err(rustix::io::Errno::ACCESS) => return Ok(0),
        Err(e) => return Err(e.into()),
    };
    let names = children(&child)?;
    print.update((names.len() as u64).to_le_bytes());
    let mut total = 0u64;
    for name in names {
        total = total.saturating_add(measure(&child, &name, device, print)?);
    }
    Ok(total)
}

fn tree(dir: &File, name: &OsStr, device: u64) -> io::Result<Mark> {
    let (_, stat) = entry(dir, name, device)?;
    let mut print = Sha256::new();
    let length = measure(dir, name, device, &mut print)?;
    Ok(Mark::Tree {
        device,
        inode: stat.st_ino,
        length,
        print: crate::app::receipt::hex(&print.finalize()),
    })
}

// A package cache is often read only, which also forbids to clean it.
fn writable(dir: &File) -> io::Result<()> {
    if dir.metadata()?.mode() & 0o700 != 0o700 {
        rustix::fs::fchmod(dir, Mode::RWXU)?;
    }
    Ok(())
}

// Descend only through open directories and never through a link.
fn remove_tree(dir: &File, name: &OsStr, device: u64) -> io::Result<()> {
    let (kind, _) = entry(dir, name, device)?;
    if kind != FileType::Directory {
        return Ok(unlinkat(dir, name, AtFlags::empty())?);
    }
    let child = match openat(dir, name, DIRECTORY, Mode::empty()) {
        Err(rustix::io::Errno::ACCESS) => {
            rustix::fs::chmodat(dir, name, Mode::RWXU, AtFlags::empty())?;
            openat(dir, name, DIRECTORY, Mode::empty())?
        }
        child => child?,
    };
    let child = File::from(child);
    writable(&child)?;
    for name in children(&child)? {
        remove_tree(&child, &name, device)?;
    }
    Ok(unlinkat(dir, name, AtFlags::REMOVEDIR)?)
}

#[derive(Serialize, Deserialize, PartialEq)]
enum Mark {
    Directory(u64, u64),
    // Anything a program has put into its own directory, taken as a whole.
    Tree {
        device: u64,
        inode: u64,
        length: u64,
        print: String,
    },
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

fn regular(dir: &File, name: &OsStr, hashes: &Hashes) -> io::Result<Mark> {
    let (file, before) = crate::app::receipt::regular(dir, name)?;
    if before.dev() != dir.metadata()?.dev() {
        return Err(msg!("Check the device of the file").into());
    }

    let known = hashes.borrow().get(&version(&before)).cloned();
    let sha256 = match known {
        Some(hash) => hash,
        None => crate::app::materials::copy(&file, io::sink())?,
    };

    let meta = file.metadata()?;
    let changed = (meta.ctime(), meta.ctime_nsec());
    if version(&meta) != version(&before) {
        return Err(msg!("The file changed during the check").into());
    }
    hashes.borrow_mut().insert(version(&meta), sha256.clone());
    Ok(Mark::File {
        device: meta.dev(),
        inode: meta.ino(),
        changed,
        length: meta.len(),
        sha256,
    })
}

fn known(path: &Path, mark: &Mark, parent: &File) -> io::Result<bool> {
    let parts: Vec<_> = path
        .iter()
        .map(|part| part.to_str().unwrap_or_default())
        .collect();
    Ok(match (parts.as_slice(), mark) {
        ([part], Mark::Directory(..)) => super::MATERIALS.contains(part),
        (["attempts", id], Mark::Directory(..)) => crate::app::receipt::is_digest(id),
        // The owner of the directory is confirmed before its entries.
        (["attempts", _, _], _) => true,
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
        // A local queue validates the owners of its job directories.
        (["git", _] | ["work", _, ..], _) => true,
        _ => false,
    })
}

// The files of the application in the directory of an attempt.
const RECORDS: [&str; 12] = [
    "stdout",
    "stderr",
    "activity",
    "pid",
    "result",
    "pending",
    "released",
    "started",
    "ready",
    "copies",
    "schema.json",
    "owner",
];

// The directory of an attempt also belongs to its program. Only the marks of
// the application prove whose it is, with any other files around them.
fn check_attempt(attempts: &File, name: &OsStr, run: &str) -> io::Result<()> {
    use crate::app::receipt;
    let unconfirmed =
        || io::Error::from(msg!("The owner of the attempt directory is not confirmed"));
    let key = name
        .to_str()
        .filter(|key| receipt::is_digest(key))
        .ok_or_else(unconfirmed)?;
    let dir = File::from(openat(attempts, name, DIRECTORY, Mode::empty())?);
    let meta = dir.metadata()?;
    let read = |name: &str| -> io::Result<Option<Vec<u8>>> {
        match receipt::regular(&dir, name) {
            Ok((mut file, _)) => {
                let mut data = Vec::new();
                file.read_to_end(&mut data)?;
                Ok(Some(data))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    };
    let owner = receipt::attempt_owner(run, key, meta.dev(), meta.ino());
    if read("owner")? != Some(owner.into_bytes()) {
        return Err(unconfirmed());
    }
    if let Some(data) = read("result")? {
        receipt::verify_attempt(&data, run, key)?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize, PartialEq, Default)]
pub(super) struct Manifest {
    access: Option<Mark>,
    paths: BTreeMap<PathBuf, Mark>,
}

impl Manifest {
    // The jobs of a local queue work in directories of their own, while a Git
    // queue keeps only its marks there.
    pub fn scan(
        state: &File,
        name: &str,
        id: &str,
        jobs: bool,
        hashes: &Hashes,
        excluded: &[PathBuf],
    ) -> io::Result<Self> {
        let mut files = Self::default();
        match regular(state, format!("{id}.access").as_ref(), hashes) {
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
            return Err(msg!("The owner of the materials directory is not confirmed").into());
        }

        files.paths.insert(PathBuf::new(), folder(&root)?);
        let saved = name == id;
        let device = root.metadata()?.dev();
        walk(&root, Path::new(""), &mut |dir, path, kind| {
            let name = path.file_name().unwrap();
            let parent = path.parent().unwrap();
            // Only Git can release a verified checkout. The commit scan
            // has no exclusions and must find the checkout gone.
            if kind == FileType::Directory && excluded.iter().any(|p| p == path) {
                return Ok(false);
            }
            let job = jobs && parent == Path::new("work");
            let private = parent.parent() == Some(Path::new("attempts"));
            let record = kind == FileType::RegularFile
                && name.to_str().is_some_and(|name| RECORDS.contains(&name))
                && statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?.st_nlink == 1;
            let mark = match kind {
                FileType::Directory if job => tree(dir, name, device)?,
                _ if private && !record => tree(dir, name, device)?,
                FileType::Directory => {
                    // After commit the receipt already identifies the exact
                    // files. An interrupted cleanup may have removed a proof.
                    if parent == Path::new("attempts") && saved {
                        check_attempt(dir, name, id)?;
                    }
                    folder(&File::from(openat(dir, name, DIRECTORY, Mode::empty())?))?
                }
                FileType::RegularFile => regular(dir, name, hashes)?,
                _ => {
                    return Err(msg!("Check the link or special file in the materials").into());
                }
            };

            if !known(path, &mark, dir)? {
                return Err(
                    msg!("Unknown materials. Check the files and git worktree list").into(),
                );
            }
            let descend = matches!(mark, Mark::Directory(..));
            files.paths.insert(path.to_owned(), mark);
            Ok(descend)
        })?;
        Ok(files)
    }

    pub fn bytes(&self) -> u64 {
        self.paths
            .values()
            .map(|mark| match mark {
                Mark::Directory(..) => 0,
                Mark::Tree { length, .. } | Mark::File { length, .. } => *length,
            })
            .sum()
    }

    pub fn subset(&self, expected: &Self) -> bool {
        (self.access.is_none() || self.access == expected.access)
            && self
                .paths
                .iter()
                .all(|(path, mark)| match (expected.paths.get(path), mark) {
                    // A part of the tree may be gone already. An earlier build
                    // has listed the same directory file by file.
                    (
                        Some(
                            Mark::Tree {
                                device: d,
                                inode: i,
                                ..
                            }
                            | Mark::Directory(d, i),
                        ),
                        Mark::Tree { device, inode, .. },
                    ) => (d, i) == (device, inode),
                    (Some(saved), mark) => saved == mark,
                    (None, _) => false,
                })
    }

    // Use only names found by the fresh scan, never paths decoded from SQLite.
    // Open and verify each parent before unlinking its child. An unexpected
    // entry prevents removal of its directory, even after the last scan.
    // The receipt stays until the end, so one write of the parent is enough.
    pub fn remove(&self, state: &File, name: &str, access: &str) -> io::Result<()> {
        if !self.paths.is_empty() {
            let mut folders: BTreeMap<&Path, Vec<(&Path, &Mark)>> = BTreeMap::new();
            for (path, mark) in &self.paths {
                if let Some(parent) = path.parent() {
                    folders.entry(parent).or_default().push((path, mark));
                }
            }
            let root = File::from(openat(state, name, DIRECTORY, Mode::empty())?);
            self.remove_children(&root, Path::new(""), &folders)?;
            remove_one(state, name.as_ref(), &self.paths[Path::new("")])?;
            state.sync_all()?;
        }
        if let Some(mark) = &self.access {
            remove_one(state, access.as_ref(), mark)?;
            state.sync_all()?;
        }
        Ok(())
    }

    fn remove_children(
        &self,
        dir: &File,
        parent: &Path,
        folders: &BTreeMap<&Path, Vec<(&Path, &Mark)>>,
    ) -> io::Result<()> {
        if self.paths[parent] != folder(dir)? {
            return Err(msg!("The materials directory was replaced").into());
        }
        writable(dir)?;
        for (path, mark) in folders.get(parent).into_iter().flatten() {
            let name = path.file_name().unwrap();
            if matches!(mark, Mark::Directory(..)) {
                let child = File::from(openat(dir, name, DIRECTORY, Mode::empty())?);
                self.remove_children(&child, path, folders)?;
            }
            remove_one(dir, name, mark)?;
        }
        Ok(())
    }
}

fn remove_one(parent: &File, name: &OsStr, expected: &Mark) -> io::Result<()> {
    let replaced = || io::Error::from(msg!("The materials were replaced or changed"));
    let stat = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
    let kind = FileType::from_raw_mode(stat.st_mode);
    let found = (stat.st_dev as u64, stat.st_ino);
    match expected {
        Mark::Directory(device, inode) => {
            if kind != FileType::Directory || found != (*device, *inode) {
                return Err(replaced());
            }
            unlinkat(parent, name, AtFlags::REMOVEDIR)?;
        }
        Mark::Tree { device, inode, .. } => {
            if found != (*device, *inode) {
                return Err(replaced());
            }
            remove_tree(parent, name, *device)?;
        }
        // The scan has just read it, and a write would change its version.
        Mark::File {
            device,
            inode,
            changed,
            length,
            ..
        } => {
            let (_, meta) = crate::app::receipt::regular(parent, name)?;
            if version(&meta) != (*device, *inode, *changed, *length) {
                return Err(replaced());
            }
            unlinkat(parent, name, AtFlags::empty())?;
        }
    }
    Ok(())
}
