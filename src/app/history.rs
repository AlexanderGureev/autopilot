use std::collections::BTreeSet;

use super::{
    Build, Map, QueueWorkspace, Target,
    runs::{Entry, Scope},
    view::{Artifact, RunState, Summary},
};
use crate::message::{Message, msg};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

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

// Shared facts of status --json read by history and clean. Detail fields
// added, removed or renamed in any build are ignored.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Facts {
    pub run_id: String,
    pub build: Build,
    pub storage_version: u32,
    pub state: RunState,
    pub active: bool,
    pub workflow: String,
    pub cursor: usize,
    pub workspace: String,
    #[serde(default)]
    pub target: Option<Target>,
    #[serde(default)]
    pub queue_workspace: Option<QueueWorkspace>,
    pub counts: Counts,
    pub unknown: Map<String>,
    pub artifacts: Vec<Artifact>,
    pub jobs: Vec<Task>,
    pub audits: Vec<Task>,
    pub order: Vec<String>,
    #[serde(default)]
    pub git_result: Option<Series>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Counts {
    pub nodes: usize,
    pub attempts: usize,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Task {
    pub job_id: String,
    #[serde(default)]
    pub generation: Option<usize>,
    #[serde(default)]
    pub accepted: Option<Accepted>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Accepted {
    pub candidate_sha: Option<String>,
    #[serde(default)]
    pub independent: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Series {
    pub result_sha: Option<String>,
}

impl Facts {
    pub fn tasks(&self) -> impl Iterator<Item = &Task> {
        self.jobs.iter().chain(&self.audits)
    }

    pub fn independent(&self) -> impl Iterator<Item = (&str, &str)> {
        self.tasks().filter_map(|job| {
            let accepted = job.accepted.as_ref().filter(|v| v.independent)?;
            Some((job.job_id.as_str(), accepted.candidate_sha.as_deref()?))
        })
    }

    pub fn from_summary(s: Summary) -> Result<Self, Message> {
        let task = |j: super::view::Job| Task {
            job_id: j.job_id,
            generation: j.generation,
            accepted: j.accepted.map(|a| Accepted {
                candidate_sha: a.candidate_sha,
                independent: a.independent,
            }),
        };
        Ok(Self {
            run_id: s.run_id.ok_or_else(|| {
                msg!("The owner summary disagrees with the index, or the revision has changed")
            })?,
            build: s.build.ok_or_else(|| {
                msg!("The owner summary disagrees with the index, or the revision has changed")
            })?,
            storage_version: s.storage_version,
            state: s.state,
            active: s.active,
            workflow: s.workflow,
            cursor: s.cursor,
            workspace: s.advice.workspace,
            target: s.advice.target,
            queue_workspace: s.advice.queue_workspace,
            counts: Counts {
                nodes: s.counts.nodes,
                attempts: s.counts.attempts,
            },
            unknown: s.unknown,
            artifacts: s.artifacts,
            jobs: s.jobs.into_iter().map(task).collect(),
            audits: s.audits.into_iter().map(task).collect(),
            order: s.order,
            git_result: s.git_result.map(|r| Series {
                result_sha: r.result_sha,
            }),
        })
    }
}

pub(crate) struct Reading {
    pub status: Result<Facts, Message>,
    pub size: Result<u64, Message>,
}

fn valid_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) fn state(entry: &Entry, s: &Facts) -> Result<(), Message> {
    let a = &entry.address;
    let closed = matches!(s.state, RunState::Succeeded | RunState::Cancelled);
    let queued = s.state == RunState::Queued;
    let scope_ok = match &a.scope {
        Scope::Direct(name) => {
            s.workflow == *name && s.queue_workspace.is_none() && s.target.is_none()
        }
        Scope::Local => s.queue_workspace == Some(QueueWorkspace::Local) && s.target.is_none(),
        Scope::Git(g) => {
            s.queue_workspace == Some(QueueWorkspace::Git) && s.target.as_ref() == Some(g)
        }
    };
    let artifacts_ok = s.artifacts.iter().all(|item| {
        !item.job_id.is_empty() && !item.name.is_empty() && super::receipt::is_digest(&item.sha256)
    });
    let unknown_ok = s
        .unknown
        .iter()
        .all(|(step, attempt)| !step.is_empty() && !attempt.is_empty());

    let git_ok = if matches!(a.scope, Scope::Git(_)) {
        let mut seen_tasks = BTreeSet::new();
        let mut tasks_ok = true;
        for task in s.tasks() {
            if task.job_id.is_empty() || !seen_tasks.insert(task.job_id.as_str()) {
                tasks_ok = false;
                break;
            }
            if let Some(accepted) = &task.accepted
                && (task.generation.is_none()
                    || !accepted.candidate_sha.as_deref().is_some_and(valid_oid))
            {
                tasks_ok = false;
                break;
            }
        }
        let mut seen_order = BTreeSet::new();
        let order_ok = s
            .order
            .iter()
            .all(|id| seen_tasks.contains(id.as_str()) && seen_order.insert(id.as_str()));
        let accepted_in_order = s
            .tasks()
            .filter(|t| t.accepted.as_ref().is_some_and(|a| !a.independent))
            .all(|t| seen_order.contains(t.job_id.as_str()));
        let last = s.order.iter().rev().find_map(|id| {
            s.tasks()
                .find(|j| &j.job_id == id)?
                .accepted
                .as_ref()
                .filter(|a| !a.independent)?
                .candidate_sha
                .as_ref()
        });
        tasks_ok
            && order_ok
            && accepted_in_order
            && s.git_result.as_ref().and_then(|r| r.result_sha.as_ref()) == last
    } else {
        s.git_result.is_none() && s.tasks().all(|t| t.accepted.is_none())
    };

    if s.storage_version != super::FORMAT
        || s.run_id != a.id
        || s.workspace != a.workspace
        || s.build != a.build
        || s.cursor != entry.version
        || entry.closed != closed
        || (queued && (entry.closed || matches!(a.scope, Scope::Direct(_))))
        || s.active != (!entry.closed && !queued)
        || !scope_ok
        || !artifacts_ok
        || !unknown_ok
        || !git_ok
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
