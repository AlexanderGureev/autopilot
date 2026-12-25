use std::fs;
use std::io;
use std::path::Path;

use crate::app::{
    Binding, Document, Error, Source, materials,
    sources::{Inventory, Record},
};
use crate::message::Message;

pub(crate) fn read(folder: &str, source: &Source, store: &Path) -> Result<Inventory, Error> {
    let root = std::env::current_dir().map_err(Error::io)?;
    let dir = materials::source_directory(&root, folder, Some(store))
        .map_err(|e| Error::Request(Message::from(e).within(folder)))?
        .ok_or_else(|| Error::Request(format!("{folder}: source directory not found").into()))?;
    let text = source
        .inputs
        .values()
        .any(|b| matches!(b, Binding::From { from } if from == "text"));
    let mut items = Inventory {
        provenance: format!("project:{folder}"),
        ..Default::default()
    };

    for entry in fs::read_dir(&dir).map_err(|e| Error::Io(e.to_string().into()))? {
        let entry = entry.map_err(|e| Error::Io(e.to_string().into()))?;
        let file_name = entry.file_name();
        let entry_path = entry.path();
        let meta = entry_path.symlink_metadata();
        if meta.as_ref().is_ok_and(|m| m.is_dir()) {
            continue;
        }
        let Some(key) = file_name.to_str() else {
            // Valid keys never contain a slash, so the escaped diagnostic
            // cannot hide a real file or be selected as one.
            let path = format!("{folder}/{file_name:?}");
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
            let mut bytes = Vec::new();
            let (hash, meta) = if text {
                materials::snapshot(&root, &path, &mut bytes)?
            } else {
                materials::snapshot(&root, &path, io::sink())?
            };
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
