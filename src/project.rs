pub(crate) mod external;
pub(crate) mod files;

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use crate::app::{Error, Map, Project, QueueWorkspace, Sources};

fn read(path: &Path) -> Result<String, Error> {
    fs::read_to_string(path).map_err(|e| Error::Io(format!("{}: {e}", path.display()).into()))
}

// Only a new directory is filled, so the files of the owner are never replaced.
pub(crate) fn create(root: &Path, files: &[(&str, &str)]) -> io::Result<()> {
    fs::create_dir(root)?;

    let written = files.iter().try_for_each(|(name, text)| {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        let mode = crate::app::materials::file_mode(text);
        let mut file = fs::File::options()
            .write(true)
            .create_new(true)
            .open(path)?;
        file.write_all(text.as_bytes())?;
        file.set_permissions(fs::Permissions::from_mode(mode))
    });
    if written.is_err() {
        fs::remove_dir_all(root)?;
    }
    written
}

fn configuration() -> Result<String, Error> {
    let (file, _) = crate::app::receipt::regular(Path::new("autopilot.toml"))
        .map_err(|e| Error::Io(format!("autopilot.toml: {e}").into()))?;
    io::read_to_string(file).map_err(|e| Error::Io(format!("autopilot.toml: {e}").into()))
}

pub(crate) fn agents() -> Result<Project, Error> {
    Project::read_agents(&configuration()?).map_err(|e| Error::project(e.into()))
}

pub(crate) fn queue_workspace() -> Result<QueueWorkspace, Error> {
    Ok(Project::read(&configuration()?)
        .map_err(|e| Error::project(e.into()))?
        .execution
        .queue_workspace)
}

pub(crate) fn raw_sources() -> Result<(String, Map<String>), Error> {
    let project = read(Path::new("autopilot.toml"))?;
    let mut workflows = Map::new();

    let entries = match fs::read_dir("workflows") {
        Ok(entries) => Some(entries),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(Error::Io(format!("workflows: {e}").into())),
    };

    if let Some(entries) = entries {
        for entry in entries {
            let path = entry
                .map_err(|e| Error::Io(format!("workflows: {e}").into()))?
                .path();

            if path.extension().is_some_and(|ext| ext == "toml") {
                let name = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .ok_or_else(|| Error::project("expected UTF-8 workflow name".into()))?;
                workflows.insert(name.into(), read(&path)?);
            }
        }
    }

    Ok((project, workflows))
}

pub(crate) fn sources() -> Result<Sources, Error> {
    let (project, workflows) = raw_sources()?;
    crate::app::packages::load_project_sources(Path::new("."), project, workflows)
}

// Git pathspecs compare the stored spelling even on case-insensitive volumes.
// Check existing components once when opening the project, never on replay.
pub(crate) fn check_paths(folders: &crate::app::Names) -> Result<(), Error> {
    if folders.is_empty() {
        return Ok(());
    }
    let root = Path::new(".").canonicalize().map_err(Error::io)?;
    for folder in folders {
        let mut path = root.clone();
        for part in folder.split('/') {
            path.push(part);
            match path.symlink_metadata() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                Err(e) => return Err(Error::io(e)),
                Ok(meta) if meta.is_dir() && path.canonicalize().map_err(Error::io)? == path => (),
                Ok(_) => {
                    return Err(Error::project(
                        format!(
                            "autopilot.toml: {folder}: expected directory with exact spelling, check {}",
                            path.display()
                        )
                        .into(),
                    ));
                }
            }
        }
    }
    Ok(())
}
