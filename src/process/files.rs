use std::fs::{self, DirBuilder, File};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use crate::app::materials::{copy, remove_tree};
use crate::app::receipt::{self, key, regular};
use crate::app::{Action, Map, Material};

pub(super) fn new_attempt(root: &Path, attempt: &str) -> io::Result<PathBuf> {
    let attempts = root.join("attempts");
    if !attempts.symlink_metadata()?.is_dir() {
        return Err(io::Error::other("invalid attempts directory"));
    }
    let dir = attempts.join(key(attempt));
    DirBuilder::new().mode(0o700).create(&dir)?;
    Ok(dir)
}

#[derive(Default)]
pub(super) struct Copies {
    paths: Vec<PathBuf>,
}

fn write_receipt(receipt: &Path, paths: &[PathBuf]) -> io::Result<()> {
    let parent = receipt.parent().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut file, paths)?;
    file.as_file().sync_all()?;
    file.persist(receipt)?;
    File::open(parent)?.sync_all()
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
            let files: Vec<_> = material
                .files()
                .map(|(index, _, hash)| (index, hash.to_owned()))
                .collect();
            for (index, hash) in files {
                let port = index.map_or_else(|| port.clone(), |i| format!("{port}/{i}"));
                let relative = format!(
                    ".autopilot-{node}-{kind}-{}",
                    key(&format!("{port}/{hash}"))
                );
                let path = workspace.join(&relative);
                match path.symlink_metadata() {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Ok(_) => {
                        return Err(io::Error::new(
                            io::ErrorKind::AlreadyExists,
                            format!("copy target already exists: {}", path.display()),
                        ));
                    }
                    Err(e) => return Err(e),
                }

                let (src, _) = regular(&store.join(&hash))
                    .map_err(|e| io::Error::other(format!("artifact {hash} unavailable: {e}")))?;

                let temp = tempfile::Builder::new()
                    .prefix(".autopilot-")
                    .tempfile_in(workspace)?;
                self.paths.push(temp.path().to_owned());
                write_receipt(receipt, &self.paths)?;
                if copy(src, temp.as_file())? != hash {
                    return Err(io::Error::other(format!("artifact {hash} changed")));
                }
                temp.as_file().sync_all()?;

                self.paths.push(path.clone());
                write_receipt(receipt, &self.paths)?;
                if let Err(e) = temp.persist_noclobber(&path) {
                    self.paths.pop();
                    let _ = write_receipt(receipt, &self.paths);
                    return Err(e.error);
                }
                match index {
                    None => material.value = relative.into(),
                    Some(i) => material.value[i] = relative.into(),
                }
            }
        }

        Ok(())
    }
}

impl Drop for Copies {
    fn drop(&mut self) {
        for path in &self.paths {
            if let Err(e) = fs::remove_file(path)
                && e.kind() != io::ErrorKind::NotFound
            {
                crate::app::diagnostic(format_args!("remove {}: {e}", path.display()));
            }
        }
    }
}

pub(super) fn recover_copies(dir: &Path, workspace: &Path) -> io::Result<()> {
    let file = dir.join("copies");
    let reader = match regular(&file) {
        Ok((reader, _)) => reader,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut copies = Copies::default();
    let paths: Vec<PathBuf> = serde_json::from_reader(reader)?;
    for path in paths {
        if path.parent() != Some(workspace)
            || !path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(".autopilot-"))
        {
            return Err(io::Error::other("invalid copy receipt"));
        }
        copies.paths.push(path);
    }
    Ok(())
}

// The reservation is a sibling of the program's log directory so that a
// program managing its own files cannot accidentally replace or erase it.
pub(super) fn prepare_artifacts(
    directory: &Path,
    workspace: &Path,
    identity: &str,
    name: &str,
) -> io::Result<()> {
    let path = workspace.join(name);
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
        Err(e) => return Err(e),
    }

    let marker = directory.with_extension("artifacts");
    receipt::publish(&marker, &(name, identity))?;
    if let Err(e) = DirBuilder::new().mode(0o700).create(path) {
        fs::remove_file(marker)?;
        return Err(e);
    }
    Ok(())
}

// A failed cleanup leaves the admission open and the result receipt intact.
// Recovery can finish the removal before handing that result to the engine.
pub(super) fn cleanup_artifacts(directory: &Path, workspace: &Path, name: &str) -> io::Result<()> {
    let marker = directory.with_extension("artifacts");
    let path = workspace.join(name);
    let Some((reserved, identity)) = receipt::read::<(String, String)>(&marker)? else {
        // The PID is recorded only after successful preparation. Before
        // that a collision may have prevented us from ever owning the path.
        match directory.join("pid").symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
            Ok(_) => {}
        }
        return match path.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
            Ok(_) => Err(io::Error::other(format!(
                "missing reservation for {}",
                path.display()
            ))),
        };
    };
    if reserved != name || receipt::identity(workspace)? != identity {
        return Err(io::Error::other("workspace or reservation changed"));
    }

    remove_tree(&path)?;
    fs::remove_file(marker)
}
