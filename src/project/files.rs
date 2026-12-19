use crate::app::{
    Binding, Document, Error, Source, materials,
    receipt::FLAGS,
    sources::{Inventory, Record},
};
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, open, openat, statat};
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

fn directory(root: &Path, relative: &str, store: &Path) -> io::Result<File> {
    let flags = FLAGS | OFlags::DIRECTORY;
    let mut dir = File::from(open(root, flags, Mode::empty())?);
    for name in relative.split('/') {
        dir = File::from(openat(dir, name, flags, Mode::empty())?);
    }
    if root.join(relative).canonicalize()?.starts_with(store) {
        return Err(io::Error::other("cannot import from Autopilot storage"));
    }
    Ok(dir)
}

pub(crate) fn read(source: &Source, store: &Path) -> Result<Inventory, Error> {
    let root = std::env::current_dir().map_err(Error::io)?;
    let folder = &source.directory;
    let dir =
        directory(&root, folder, store).map_err(|e| Error::Request(format!("{folder}: {e}")))?;
    let text = source
        .inputs
        .values()
        .any(|b| matches!(b,Binding::From{from} if from=="text"));
    let mut items = Inventory {
        provenance: format!("project:{folder}"),
        ..Default::default()
    };

    for entry in Dir::read_from(&dir).map_err(|e| Error::Io(e.to_string()))? {
        let entry = entry.map_err(|e| Error::Io(e.to_string()))?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name == "." || name == ".." {
            continue;
        }
        let stat = statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW);
        if stat
            .as_ref()
            .is_ok_and(|s| FileType::from_raw_mode(s.st_mode) == FileType::Directory)
        {
            continue;
        }
        let Some(key) = name.to_str() else {
            // Valid keys never contain a slash, so the escaped diagnostic
            // cannot hide a real file or be selected as one.
            let path = format!("{folder}/{name:?}");
            items.items.insert(
                path.clone(),
                Record {
                    problem: Some(format!("{path}: expected UTF-8 name")),
                    ..Default::default()
                },
            );
            continue;
        };
        let path = format!("{folder}/{key}");
        let mut item = Record::default();
        let mut inspect = || -> io::Result<()> {
            let stat = stat?;
            let mut bytes = Vec::new();
            let (hash, meta) = if text {
                materials::snapshot(&root, &path, &mut bytes)?
            } else {
                materials::snapshot(&root, &path, io::sink())?
            };
            if meta.dev() != stat.st_dev as u64 || meta.ino() != stat.st_ino {
                return Err(io::Error::other("file replaced while reading"));
            }
            item.revision = hash;
            item.document = Some(Document {
                path: path.clone(),
                size: meta.len(),
            });
            item.fields.insert("path".into(), key.into());
            item.fields.insert("file".into(), path.clone().into());
            if text {
                let value = String::from_utf8(bytes).map_err(|_| {
                    io::Error::other("text requires UTF-8, use file for binary documents")
                })?;
                item.fields.insert("text".into(), value.into());
            }
            Ok(())
        };
        if let Err(e) = inspect() {
            item.problem = Some(format!("{path}: {e}"));
        }
        items.items.insert(key.into(), item);
    }
    Ok(items)
}
