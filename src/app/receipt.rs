// Publish an immutable action receipt before acknowledging its effect to the
// engine. Both adapters use the same checksum, no-clobber and fsync rules.
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use rustix::fs::{AtFlags, FileType, Mode, OFlags, openat, statat};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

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
        return Err(io::Error::other("не обычный файл"));
    }

    let file = File::from(openat(dir, name, FLAGS, Mode::empty())?);
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.dev() != stat.st_dev as u64
        || meta.ino() != stat.st_ino
    {
        return Err(io::Error::other("файл подменён"));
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

    let invalid = || io::Error::other("Не подтверждена принадлежность квитанции попытки");
    let (owner, address): (String, Address) =
        decode(Path::new("result"), data).map_err(|_| invalid())?;
    if owner != run || key(&address.attempt) != expected_key {
        return Err(invalid());
    }
    Ok(())
}
