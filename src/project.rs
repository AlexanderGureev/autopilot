use std::fs;
use std::io;
use std::path::Path;

use crate::app::{Catalog, Map};

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

pub(crate) fn load() -> Result<Catalog, String> {
    let project = read(Path::new("autopilot.toml"))?;
    let mut workflows = Map::new();

    let entries = match fs::read_dir("workflows") {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Catalog::read(&project, &workflows);
        }
        Err(e) => return Err(format!("workflows: {e}")),
    };

    for entry in entries {
        let path = entry.map_err(|e| format!("workflows: {e}"))?.path();

        if path.extension().is_some_and(|ext| ext == "toml") {
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .ok_or("expected UTF-8 workflow name")?;
            workflows.insert(name.into(), read(&path)?);
        }
    }

    Catalog::read(&project, &workflows)
}
