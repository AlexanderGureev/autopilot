use serde_json::{Value, json};

use super::runs::{Entry, Scope};

pub(crate) struct Reading {
    pub status: Result<Value, String>,
    pub size: Result<u64, String>,
}

// A successful status includes the owner's comparison of replay and the
// index. The cursor identifies precisely the revision that was replayed.
pub(crate) fn state(entry: &Entry, status: &Value) -> Result<String, String> {
    let a = &entry.address;
    let state = status["state"].as_str().ok_or("Нет состояния в сводке")?;
    if status["runId"] != a.id
        || status["workspace"] != a.workspace
        || status["build"] != json!(a.build)
        || status["cursor"] != entry.version
        || (entry.closed && state == "queued")
        || status["active"] != (!entry.closed && state != "queued")
        || match &a.scope {
            Scope::Direct(name) => status["workflow"] != *name,
            Scope::Git(g) => status["target"] != json!(g),
            Scope::Local => status["queueWorkspace"] != "local",
        }
    {
        return Err("Сводка владельца расходится с индексом или ревизия изменилась".into());
    }

    Ok(state.into())
}

pub(crate) fn list(
    workspace: &str,
    entries: &[Entry],
    mut inspect: impl FnMut(&Entry) -> Reading,
) -> Value {
    let mut runs = Vec::new();
    for entry in entries.iter().filter(|e| e.address.workspace == workspace) {
        let a = &entry.address;
        let reading = inspect(entry);
        let state = reading.status.and_then(|s| state(entry, &s));
        let mut row = json!({
            "runId": a.id, "build": a.build, "closed": entry.closed,
            "state": state.as_ref().ok(), "sizeBytes": reading.size.as_ref().ok()
        });
        match &a.scope {
            Scope::Direct(name) => row["workflow"] = json!(name),
            Scope::Git(g) => {
                row["queueWorkspace"] = json!("git");
                row["branch"] = json!(g.branch);
                row["base"] = json!(g.base);
            }
            Scope::Local => row["queueWorkspace"] = json!("local"),
        }

        let errors: Vec<_> = state.err().into_iter().chain(reading.size.err()).collect();
        if !errors.is_empty() {
            row["reason"] = json!(errors.join(". "));
        }
        runs.push(row);
    }

    json!({"workspace": workspace, "runs": runs})
}
