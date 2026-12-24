// Publish an immutable action receipt before acknowledging its effect to the
// engine. Both adapters use the same checksum, no-clobber and fsync rules.
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use rustix::fs::{AtFlags, FileType, Mode, OFlags, openat, statat};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

use crate::message::msg;

pub(crate) const FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK);

// Reject special files before opening them. Recheck the opened
// descriptor as the entry can change between statat and openat.
pub(crate) fn regular(
    dir: &File,
    name: impl AsRef<std::ffi::OsStr>,
) -> io::Result<(File, fs::Metadata)> {
    let name = name.as_ref();
    let stat = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile || stat.st_nlink != 1 {
        return Err(msg!("not a regular file").into());
    }

    let file = File::from(openat(dir, name, FLAGS, Mode::empty())?);
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.dev() != stat.st_dev as u64
        || meta.ino() != stat.st_ino
    {
        return Err(msg!("the file was replaced").into());
    }
    Ok((file, meta))
}

pub(crate) fn identity(path: &Path) -> io::Result<String> {
    let m = path.symlink_metadata()?;
    if !m.is_dir() {
        return Err(io::Error::other(format!(
            "not an owned directory: {}",
            path.display()
        )));
    }

    Ok(format!("{}:{}", m.dev(), m.ino()))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    for byte in bytes {
        write!(s, "{byte:02x}").unwrap();
    }
    s
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

// Names derived from a digest are lowercase everywhere, so a case-insensitive
// file system cannot give one material two names.
pub(crate) fn is_digest(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn key(value: &str) -> String {
    digest(value.as_bytes())
}

pub(crate) fn attempt_dir(root: &Path, attempt: &str) -> std::path::PathBuf {
    root.join("attempts").join(key(attempt))
}

pub(crate) fn publish(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let data = serde_json::to_string(value)?;
    publish_file(path, |file| {
        serde_json::to_writer(file, &(digest(data.as_bytes()), data))?;
        Ok(())
    })
}

pub(crate) fn publish_file(
    path: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("missing receipt directory"))?;
    if !dir.try_exists()? {
        fs::create_dir_all(dir)?;
    }

    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    write(file.as_file_mut())?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path)?;
    File::open(dir)?.sync_all()
}

pub(crate) fn read<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    let read = || -> io::Result<_> {
        let dir = File::from(rustix::fs::open(
            path.parent().unwrap(),
            FLAGS | OFlags::DIRECTORY,
            Mode::empty(),
        )?);
        let (mut file, before) = regular(&dir, path.file_name().unwrap())?;
        let mut data = Vec::new();
        file.read_to_end(&mut data)?;
        let after = file.metadata()?;
        if (before.ctime(), before.ctime_nsec()) != (after.ctime(), after.ctime_nsec()) {
            return Err(io::Error::other("receipt changed while reading"));
        }
        Ok(data)
    };
    let data = match read() {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };

    decode(path, &data).map(Some)
}

fn decode<T: DeserializeOwned>(path: &Path, data: &[u8]) -> io::Result<T> {
    let (checksum, text): (String, String) = serde_json::from_slice(data)?;
    if digest(text.as_bytes()) != checksum {
        return Err(io::Error::other(format!(
            "damaged receipt {}",
            path.display()
        )));
    }

    Ok(serde_json::from_str(&text)?)
}

// A JSON value accepted at a port must retain its full nesting budget and
// number representation inside a receipt, an action and the journal. Store
// it as an independent JSON document, just like an inline workflow input.
pub(super) fn pack(value: &mut serde_json::Value) -> Result<(), String> {
    *value = serde_json::to_string(value)
        .map_err(|e| e.to_string())?
        .into();
    Ok(())
}

pub(super) fn unpack(value: &mut serde_json::Value) -> Result<(), String> {
    *value = crate::core::json_value(value.as_str().ok_or("invalid stored JSON value")?)?;
    Ok(())
}

pub(super) type Convert = fn(&mut serde_json::Value) -> Result<(), String>;

pub(super) fn convert_outcome(
    outcome: &mut super::Outcome,
    convert: Convert,
) -> Result<(), String> {
    if let super::Outcome::Completed { outputs, .. } = outcome {
        outputs.values_mut().try_for_each(convert)?;
    }
    Ok(())
}

pub(super) fn convert_turn(turn: &mut super::Turn, convert: Convert) -> Result<(), String> {
    if let super::Turn::Repair {
        previous_outputs, ..
    } = turn
    {
        for output in previous_outputs.values_mut() {
            convert(&mut output.value)?;
        }
    }
    Ok(())
}

impl super::Event {
    pub(super) fn convert_outputs(&mut self, convert: Convert) -> Result<(), String> {
        if let Self::Finished { outcome, .. } | Self::Reconciled { outcome, .. } = self {
            convert_outcome(outcome, convert)?;
        }
        Ok(())
    }
}

pub(crate) fn publish_result(dir: &Path, run: &str, event: &super::Event) -> Result<(), String> {
    let mut saved = event.clone();
    saved.convert_outputs(pack)?;
    publish(&dir.join("result"), &(run, saved)).map_err(|e| e.to_string())
}

pub(crate) fn process_result(
    dir: &Path,
    run: &str,
    attempt: &str,
) -> Result<Option<super::Event>, String> {
    let Some((id, result)) = read::<(String, super::Event)>(&dir.join("result"))
        .map_err(|e| format!("reconcile {attempt}: {e}"))?
    else {
        return Ok(None);
    };
    if id != run {
        return Err("wrong run in process receipt".into());
    }
    if let super::Event::Finished {
        attempt_id,
        mut outcome,
        diagnostics,
    } = result
        && attempt_id == attempt
    {
        convert_outcome(&mut outcome, unpack)?;
        return Ok(Some(super::Event::Reconciled {
            attempt_id,
            outcome,
            diagnostics,
        }));
    }
    Err("wrong result receipt".into())
}

// A process can die before publishing its result. Bind the freshly created
// directory to the run and attempt before exposing it to the executor.
pub(crate) fn attempt_owner(run: &str, key: &str, device: u64, inode: u64) -> String {
    format!("{run}\n{key}\n{device}:{inode}\n")
}

// Read just the material's address. Event types, outcomes and diagnostics
// are private to the owner and are not needed to identify a foreign receipt.
pub(crate) fn verify_attempt(data: &[u8], run: &str, expected_key: &str) -> io::Result<()> {
    #[derive(serde::Deserialize)]
    struct Address {
        #[serde(rename = "attemptId")]
        attempt: String,
    }

    let invalid = || io::Error::from(msg!("The owner of the attempt receipt is not confirmed"));
    let (owner, address): (String, Address) =
        decode(Path::new("result"), data).map_err(|_| invalid())?;
    if owner != run || key(&address.attempt) != expected_key {
        return Err(invalid());
    }
    Ok(())
}
