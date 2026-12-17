// Publish an immutable action receipt before acknowledging its effect to the
// engine. Both adapters use the same checksum, no-clobber and fsync rules.
use std::fs::{self, File};
use std::io;
use std::path::Path;

use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

pub(crate) fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|n| format!("{n:02x}"))
        .collect()
}

pub(crate) fn publish(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("missing receipt directory"))?;
    if !dir.try_exists()? {
        fs::create_dir_all(dir)?;
    }

    let data = serde_json::to_string(value)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(&mut file, &(digest(data.as_bytes()), data))?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path)?;
    File::open(dir)?.sync_all()
}

pub(crate) fn read<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    if path.is_symlink() {
        return Err(io::Error::other(format!(
            "unsafe receipt {}",
            path.display()
        )));
    }
    let data = match fs::read(path) {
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

// A process can die before publishing its result. Bind the freshly created
// directory to the run and attempt before exposing it to the executor.
pub(crate) fn attempt_owner(run: &str, key: &str, device: u64, inode: u64) -> String {
    format!("{run}\n{key}\n{device}:{inode}\n")
}

// Read just the material's address. Event types, outcomes and diagnostics
// are private to the owner and are not needed to identify a foreign receipt.
pub(crate) fn verify_attempt(data: &[u8], run: &str, key: &str) -> io::Result<()> {
    #[derive(serde::Deserialize)]
    struct Address {
        #[serde(rename = "attemptId")]
        attempt: String,
    }

    let invalid = || io::Error::other("Не подтверждена принадлежность квитанции попытки");
    let (owner, address): (String, Address) =
        decode(Path::new("result"), data).map_err(|_| invalid())?;
    if owner != run || digest(address.attempt.as_bytes()) != key {
        return Err(invalid());
    }
    Ok(())
}
