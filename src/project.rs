use std::fs;
use std::io;
use std::path::Path;

use crate::app::{Catalog, Error, Map};

fn read(path: &Path) -> Result<String, Error> {
    fs::read_to_string(path).map_err(|e| Error::Io(format!("{}: {e}", path.display())))
}

pub(crate) fn load() -> Result<Catalog, Error> {
    let project = read(Path::new("autopilot.toml"))?;
    let mut workflows = Map::new();

    let entries = match fs::read_dir("workflows") {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Catalog::read(&project, &workflows).map_err(Error::Project);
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

    Catalog::read(&project, &workflows).map_err(Error::Project)
}
