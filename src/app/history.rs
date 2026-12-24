use super::{
    Build, QueueWorkspace,
    runs::{Entry, Scope},
    view::{RunState, Summary},
};
use crate::message::{Message, msg};
use schemars::JsonSchema;
use serde::Serialize;

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct History {
    pub workspace: String,
    pub runs: Vec<Row>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Row {
    pub run_id: String,
    pub build: Build,
    pub closed: bool,
    pub state: Option<RunState>,
    pub size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue_workspace: Option<QueueWorkspace>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<Message>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nodes: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempts: Option<usize>,
}

pub(crate) struct Reading {
    pub status: Result<Summary, Message>,
    pub size: Result<u64, Message>,
}

pub(crate) fn state(entry: &Entry, s: &Summary) -> Result<(), Message> {
    let a = &entry.address;
    let queued = s.state == RunState::Queued;
    let last = s.order.iter().rev().find_map(|id| {
        s.jobs
            .iter()
            .find(|j| &j.job_id == id)?
            .accepted
            .as_ref()?
            .candidate_sha
            .as_ref()
    });
    if s.git_result.as_ref().and_then(|r| r.result_sha.as_ref()) != last
        || s.run_id.as_ref() != Some(&a.id)
        || s.advice.workspace != a.workspace
        || s.build.as_ref() != Some(&a.build)
        || s.cursor != entry.version
        || (entry.closed && queued)
        || s.active != (!entry.closed && !queued)
        || match &a.scope {
            Scope::Direct(name) => s.workflow != *name,
            Scope::Git(g) => s.advice.target.as_ref() != Some(g),
            Scope::Local => s.advice.queue_workspace != Some(QueueWorkspace::Local),
        }
    {
        return Err(msg!(
            "The owner summary disagrees with the index, or the revision has changed"
        ));
    }
    Ok(())
}

pub(crate) fn list(
    workspace: &str,
    entries: &[Entry],
    mut inspect: impl FnMut(&Entry) -> Reading,
) -> History {
    let mut runs = Vec::new();
    for entry in entries.iter().filter(|e| e.address.workspace == workspace) {
        let a = &entry.address;
        let reading = inspect(entry);
        let status = reading.status.and_then(|s| {
            state(entry, &s)?;
            Ok(s)
        });
        let mut row = Row {
            run_id: a.id.clone(),
            build: a.build.clone(),
            closed: entry.closed,
            state: status.as_ref().ok().map(|s| s.state),
            size_bytes: reading.size.as_ref().ok().copied(),
            workflow: None,
            queue_workspace: None,
            branch: None,
            base: None,
            reason: None,
            nodes: status.as_ref().ok().map(|s| s.counts.nodes),
            attempts: status.as_ref().ok().map(|s| s.counts.attempts),
        };
        match &a.scope {
            Scope::Direct(name) => row.workflow = Some(name.clone()),
            Scope::Git(g) => {
                row.queue_workspace = Some(QueueWorkspace::Git);
                row.branch = Some(g.branch.clone());
                row.base = Some(g.base.clone())
            }
            Scope::Local => row.queue_workspace = Some(QueueWorkspace::Local),
        }
        let errors: Vec<_> = status.err().into_iter().chain(reading.size.err()).collect();
        if !errors.is_empty() {
            row.reason = Some(Message::joined(". ", errors));
        }
        runs.push(row)
    }
    History {
        workspace: workspace.into(),
        runs,
    }
}
