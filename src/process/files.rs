use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

use rustix::fs::{AtFlags, FileType, Mode, OFlags, mkdirat, open, openat, statat};
use sha2::{Digest, Sha256};

use crate::app::{Action, Map, Material};

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    for byte in bytes {
        write!(s, "{byte:02x}").unwrap();
    }
    s
}

pub(super) fn key(value: &str) -> String {
    crate::app::receipt::digest(value.as_bytes())
}

pub(super) fn new_attempt(root: &Path, run: &str, attempt: &str) -> io::Result<PathBuf> {
    let key = key(attempt);
    let flags = FLAGS | OFlags::DIRECTORY;
    let base = open(root, flags, Mode::empty())?;
    let attempts = openat(base, "attempts", flags, Mode::empty())?;
    mkdirat(&attempts, &key, Mode::RWXU)?;

    let dir = File::from(openat(attempts, &key, flags, Mode::empty())?);
    let meta = dir.metadata()?;
    let owner = crate::app::receipt::attempt_owner(run, &key, meta.dev(), meta.ino());
    let create = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
    let mut file = File::from(openat(&dir, "owner", create, Mode::RUSR | Mode::WUSR)?);
    file.write_all(owner.as_bytes())?;
    file.sync_all()?;
    dir.sync_all()?;

    Ok(root.join("attempts").join(key))
}

fn copy(mut source: File, mut dest: impl Write) -> io::Result<String> {
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 65536];

    loop {
        let size = source.read(&mut buffer)?;
        if size == 0 {
            break;
        }

        hash.update(&buffer[..size]);
        dest.write_all(&buffer[..size])?;
    }

    Ok(hex(&hash.finalize()))
}

fn artifacts(store: &Path) -> io::Result<File> {
    let flags = FLAGS | OFlags::DIRECTORY;
    let root = open(store.parent().unwrap(), flags, Mode::empty())?;
    Ok(File::from(openat(root, "artifacts", flags, Mode::empty())?))
}

pub(super) fn save(workspace: &Path, store: &Path, relative: &str) -> io::Result<String> {
    let mut path = workspace.to_path_buf();
    let invalid = || io::Error::other(format!("unsafe or changing artifact {relative:?}"));

    for item in Path::new(relative).components() {
        match item {
            Component::Normal(name) => path.push(name),
            Component::CurDir => continue,
            _ => return Err(invalid()),
        }
        if path.symlink_metadata()?.is_symlink() {
            return Err(invalid());
        }
    }

    let open = || {
        File::options()
            .read(true)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
            .open(&path)
    };
    let source = open()?;
    let before = source.metadata()?;
    if !before.is_file() || !path.canonicalize()?.starts_with(workspace) {
        return Err(invalid());
    }

    let dir = artifacts(store)?;
    let temp = tempfile::NamedTempFile::new_in(store)?;
    let version = copy(source, temp.as_file())?;
    temp.as_file().sync_all()?;
    let after = open()?.metadata()?;

    if before.ino() != after.ino()
        || before.dev() != after.dev()
        || before.len() != after.len()
        || before.ctime() != after.ctime()
        || before.ctime_nsec() != after.ctime_nsec()
        || before.modified()? != after.modified()?
        || !path.canonicalize()?.starts_with(workspace)
    {
        return Err(invalid());
    }

    if let Err(e) = temp.persist_noclobber(store.join(&version)) {
        if e.error.kind() != io::ErrorKind::AlreadyExists {
            return Err(e.error);
        }

        let (existing, _) = regular(&dir, &version)?;
        if copy(existing, io::sink())? != version {
            return Err(io::Error::other(format!("artifact {version} changed")));
        }
    }

    dir.sync_all()?;
    Ok(version)
}

#[derive(Default)]
pub(super) struct Copies {
    paths: Vec<(PathBuf, u64, u64)>,
}

impl Copies {
    pub(super) fn prepare(
        &mut self,
        workspace: &Path,
        store: &Path,
        run: &str,
        action: &mut Action,
    ) -> io::Result<()> {
        let node = key(&format!("{run}/{}", action.node_id));
        let receipt = store
            .parent()
            .unwrap()
            .join("attempts")
            .join(key(&action.attempt_id))
            .join("copies");
        if let crate::app::Turn::Repair {
            previous_outputs, ..
        } = &mut action.turn
        {
            self.prepare_ports(
                workspace,
                store,
                &node,
                "previous",
                previous_outputs,
                &receipt,
            )?;
        }

        self.prepare_ports(
            workspace,
            store,
            &node,
            "input",
            &mut action.inputs,
            &receipt,
        )
    }

    fn prepare_ports(
        &mut self,
        workspace: &Path,
        store: &Path,
        node: &str,
        kind: &str,
        ports: &mut Map<Material>,
        receipt: &Path,
    ) -> io::Result<()> {
        for (port, material) in ports {
            let Some(hash) = &material.artifact else {
                continue;
            };
            let relative = format!(
                ".autopilot-{node}-{kind}-{}",
                key(&format!("{port}/{hash}"))
            );
            let path = workspace.join(&relative);
            let (src, _) = regular(&artifacts(store)?, hash)
                .map_err(|e| io::Error::other(format!("artifact {hash} unavailable: {e}")))?;
            // Register inode and both names before publishing the stable
            // input path. An interrupted copy can never occupy that path.
            let temp = tempfile::Builder::new()
                .prefix(".autopilot-")
                .tempfile_in(workspace)?;
            let meta = temp.as_file().metadata()?;
            self.paths
                .push((temp.path().to_owned(), meta.dev(), meta.ino()));
            self.paths.push((path.clone(), meta.dev(), meta.ino()));
            let parent = receipt.parent().unwrap();
            let mut file = tempfile::NamedTempFile::new_in(parent)?;
            serde_json::to_writer(&mut file, &self.paths)?;
            file.as_file().sync_all()?;
            file.persist(receipt)?;
            File::open(parent)?.sync_all()?;

            if copy(src, temp.as_file())? != *hash {
                return Err(io::Error::other(format!("artifact {hash} changed")));
            }
            temp.as_file().sync_all()?;
            temp.persist_noclobber(path)?;
            material.value = relative.into();
        }

        Ok(())
    }
}

impl Drop for Copies {
    fn drop(&mut self) {
        for (path, device, inode) in &self.paths {
            if let Err(e) = path.symlink_metadata().and_then(|metadata| {
                if metadata.dev() == *device && metadata.ino() == *inode {
                    fs::remove_file(path)?;
                }
                Ok(())
            }) && e.kind() != io::ErrorKind::NotFound
            {
                eprintln!("remove {}: {e}", path.display());
            }
        }
    }
}

pub(super) fn recover_copies(dir: &Path, workspace: &Path) -> io::Result<()> {
    let file = dir.join("copies");
    if file.try_exists()? {
        let mut copies = Copies::default();
        let paths: Vec<(PathBuf, u64, u64)> =
            serde_json::from_reader(regular(&attempt(dir)?, "copies")?.0)?;
        for (path, dev, ino) in paths {
            if path.parent() != Some(workspace)
                || !path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(".autopilot-")
            {
                return Err(io::Error::other("invalid copy receipt"));
            }
            copies.paths.push((path, dev, ino));
        }
    }
    Ok(())
}

const FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK);

pub(super) fn attempt(path: &Path) -> io::Result<File> {
    let flags = FLAGS | OFlags::DIRECTORY;
    let parent = path.parent().unwrap();
    let root = open(parent.parent().unwrap(), flags, Mode::empty())?;
    let attempts = openat(root, "attempts", flags, Mode::empty())?;
    Ok(File::from(openat(
        attempts,
        path.file_name().unwrap(),
        flags,
        Mode::empty(),
    )?))
}

// Reject special files before opening them. Recheck the opened
// descriptor as the entry can change between statat and openat.
pub(super) fn regular(dir: &File, name: &str) -> io::Result<(File, fs::Metadata)> {
    let stat = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile || stat.st_nlink != 1 {
        return Err(io::Error::other("не обычный файл"));
    }

    let file = File::from(openat(dir, name, FLAGS, Mode::empty())?);
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(io::Error::other("файл подменён"));
    }
    Ok((file, meta))
}
