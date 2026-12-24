//! A trusted program lists the assignments. Filters, pages and the order are
//! its own business. Its whole reply is checked before any record is used.
use std::collections::btree_map::Entry;
use std::io;

use serde::de::IgnoredAny;
use serde_json::{Map, Value};

use crate::app::{
    Error, protocol, receipt, runs,
    sources::{Inventory, Reading, Record, Start},
};

pub(crate) fn read(name: &str, argv: &[String], start: Start<'_>) -> Result<Reading, Error> {
    let root = crate::app::control::workspace()?;
    let program =
        runs::executable(&root, name, &argv[0]).map_err(|e| Error::MissingTool(e.into()))?;
    let program = start(&program, &argv[1..]).map_err(|e| match e.kind() {
        // The file is there, its interpreter is not.
        io::ErrorKind::NotFound => Error::MissingTool(format!("{name}: {:?}: {e}", argv[0]).into()),
        _ => Error::io(e).within(name),
    })?;
    Ok(Reading::Running {
        name: name.into(),
        program,
        parse,
    })
}

// Names of fields and values come from outside. A reason never repeats them.
fn exact(object: &Map<String, Value>, place: &str, fields: [&str; 2]) -> Result<(), String> {
    if let Some(field) = fields.iter().find(|field| !object.contains_key(**field)) {
        return Err(format!("{place}: missing field {field}"));
    }
    if object.len() != fields.len() {
        let [first, second] = fields;
        return Err(format!(
            "{place}: unexpected field, expected {first} and {second}"
        ));
    }
    Ok(())
}

fn repeated(path: &[Value]) -> String {
    let mut place = String::from("reply");
    for part in path {
        match part {
            Value::String(s) if matches!(s.as_str(), "version" | "items" | "key" | "text") => {
                place.push_str(&format!(".{s}"));
            }
            Value::Number(n) => place.push_str(&format!("[{n}]")),
            _ => break,
        }
    }
    format!("{place}: duplicate field")
}

fn parse(name: &str, reply: &[u8]) -> Result<Inventory, String> {
    let text = std::str::from_utf8(reply)
        .map_err(|e| format!("expected UTF-8 at byte {}", e.valid_up_to()))?;
    let root = protocol::json_located(text, 0, repeated).map_err(|reason| {
        match serde_json::from_str::<IgnoredAny>(text) {
            Err(e) => format!("expected one JSON document: {e}"),
            Ok(_) => reason,
        }
    })?;

    let Value::Object(mut root) = root else {
        return Err("reply: expected object".into());
    };
    exact(&root, "reply", ["version", "items"])?;
    if root["version"].as_u64() != Some(1) {
        return Err("reply.version: expected integer 1".into());
    }
    let Some(Value::Array(items)) = root.remove("items") else {
        return Err("reply.items: expected array".into());
    };

    let mut inventory = Inventory {
        provenance: format!("external:{name}"),
        ..Default::default()
    };
    for (index, item) in items.into_iter().enumerate() {
        let place = format!("reply.items[{index}]");
        let Value::Object(mut item) = item else {
            return Err(format!("{place}: expected object"));
        };
        exact(&item, &place, ["key", "text"])?;
        let (Some(Value::String(key)), Some(Value::String(text))) =
            (item.remove("key"), item.remove("text"))
        else {
            return Err(format!("{place}: expected strings key and text"));
        };
        if key.is_empty() || key.contains('\0') {
            return Err(format!("{place}.key: expected nonempty string without NUL"));
        }
        let Entry::Vacant(slot) = inventory.items.entry(key.clone()) else {
            return Err(format!("{place}.key: duplicate record"));
        };
        slot.insert(Record {
            place: index,
            revision: receipt::digest(text.as_bytes()),
            fields: [("key".into(), key.into()), ("text".into(), text.into())].into(),
            ..Default::default()
        });
    }
    Ok(inventory)
}
