use crate::app::{
    Binding, Document, Error, Source, materials,
    sources::{Inventory, Record},
};
use crate::message::Message;
use rustix::fs::{AtFlags, Dir, FileType, statat};
use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

pub(crate) fn read(source: &Source, store: &Path) -> Result<Inventory, Error> {
    let root = std::env::current_dir().map_err(Error::io)?;
    let folder = &source.directory;
    let dir = materials::source_directory(&root, folder, Some(store))
        .map_err(|e| Error::Request(Message::from(e).within(folder.as_str())))?
        .ok_or_else(|| Error::Request(format!("{folder}: source directory not found").into()))?;
    let text = source
        .inputs
        .values()
        .any(|b| matches!(b,Binding::From{from} if from=="text"));
    let mut items = Inventory {
        provenance: format!("project:{folder}"),
        ..Default::default()
    };

    for entry in Dir::read_from(&dir).map_err(|e| Error::Io(e.to_string().into()))? {
        let entry = entry.map_err(|e| Error::Io(e.to_string().into()))?;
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
