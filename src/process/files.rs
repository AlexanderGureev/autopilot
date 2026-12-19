use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::app::materials::{artifacts, copy};
use rustix::fs::{Mode, OFlags, mkdirat, open, openat};

use crate::app::{Action, Map, Material};

use crate::app::receipt::{FLAGS, key, regular};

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
        let receipt = crate::app::receipt::attempt_dir(store.parent().unwrap(), &action.attempt_id)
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
                crate::app::diagnostic(format_args!("remove {}: {e}", path.display()));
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
