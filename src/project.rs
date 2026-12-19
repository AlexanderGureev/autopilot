pub(crate) mod files;

use std::fs;
use std::io;
use std::path::Path;

use crate::app::{Error, Map, Project, QueueWorkspace, Sources};

fn read(path: &Path) -> Result<String, Error> {
    fs::read_to_string(path).map_err(|e| Error::Io(format!("{}: {e}", path.display())))
}

pub(crate) fn queue_workspace() -> Result<QueueWorkspace, Error> {
    let project = read(Path::new("autopilot.toml"))?;
    Ok(Project::read(&project)
        .map_err(Error::Project)?
        .execution
        .queue_workspace)
}

pub(crate) fn sources() -> Result<Sources, Error> {
    let project = read(Path::new("autopilot.toml"))?;
    let mut workflows = Map::new();

    let entries = match fs::read_dir("workflows") {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(Sources { project, workflows });
        }
        Err(e) => return Err(Error::Io(format!("workflows: {e}"))),
    };

    for entry in entries {
        let path = entry
            .map_err(|e| Error::Io(format!("workflows: {e}")))?
            .path();

        if path.extension().is_some_and(|ext| ext == "toml") {
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .ok_or_else(|| Error::Project("expected UTF-8 workflow name".into()))?;
            workflows.insert(name.into(), read(&path)?);
        }
    }

    Ok(Sources { project, workflows })
}
