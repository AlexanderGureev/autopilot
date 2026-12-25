use std::path::{Path, PathBuf};

use super::view::{Artifact, Summary, independent};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    Build, Map, history, materials,
    runs::{Entry, Scope},
};
use crate::message::{Message, msg};

pub(crate) struct Target {
    pub entry: Entry,
    pub receipt: Option<Vec<u8>>,
    pub results: Results,
}

// Every accepted commit that loses its service ref. The history that names
// them is gone before the refs, so the receipt keeps the whole list. A receipt
// of an earlier build has only the commit of the series.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Results {
    #[serde(rename = "result")]
    series: Option<String>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    independent: Map<String>,
}

impl Results {
    fn of(summary: &Summary) -> Self {
        let result = summary.git_result.as_ref();
        Self {
            series: result.and_then(|r| r.result_sha.clone()),
            independent: independent(&summary.jobs)
                .filter_map(|(job, v)| Some((job.into(), v.candidate_sha.clone()?)))
                .collect(),
        }
    }

    fn preserve(&self) -> Option<Message> {
        let series = self.series.iter().map(|sha| {
            msg!(
                "The service refs will be removed. The result may become unreachable. Before cleaning run git branch NAME {sha}",
                sha
            )
        });
        let independent = self.independent.iter().map(|(job, sha)| {
            msg!(
                "The independent commit of {job} may become unreachable. Before cleaning run git branch NAME {sha}",
                job,
                sha
            )
        });
        let lines: Vec<_> = series.chain(independent).collect();
        (!lines.is_empty()).then(|| Message::joined("\n", lines))
    }
}

#[derive(PartialEq)]
pub(crate) struct Snapshot {
    pub bytes: u64,
    pub digest: Vec<u8>,
}

pub(crate) struct Checked<G> {
    pub snapshot: Snapshot,
    pub path: PathBuf,
    pub guard: G,
}

pub(crate) enum Error {
    Request(Message),
    Storage(Message),
}

impl From<Message> for Error {
    fn from(reason: Message) -> Self {
        Self::Storage(reason)
    }
}

impl Error {
    fn reason(self) -> Message {
        match self {
            Self::Request(reason) | Self::Storage(reason) => reason,
        }
    }
}

pub(crate) trait Store {
    type Guard;
    type Staged;

    fn interrupted(&self, entry: &Entry) -> Result<Option<(PathBuf, Self::Staged)>, Message>;
    fn restore(&self, staged: Self::Staged) -> Result<(), Message>;

    fn targets(&self) -> Result<Vec<Target>, Message>;
    fn lock(&mut self, target: &Target, results: &Results) -> Result<Checked<Self::Guard>, Error>;
    fn commit(&mut self, guard: &Self::Guard) -> Result<PathBuf, Message>;
    fn finish(&mut self, guard: &Self::Guard) -> Result<(), Message>;
}

pub(crate) struct Request<'a> {
    pub workspace: &'a str,
    pub run: Option<&'a str>,
    pub dry_run: bool,
}

pub(crate) enum Check<'a> {
    Reopen,
    Saved(&'a Summary),
    Recovery,
}

type CheckGit = fn(&Path, &str, &super::Target, &Path, Check<'_>) -> Result<(), Message>;

fn check_materials(
    entry: &Entry,
    path: &Path,
    phase: Check<'_>,
    git: CheckGit,
) -> Result<(), Message> {
    let address = &entry.address;
    if let Scope::Git(target) = &address.scope {
        return git(
            Path::new(&address.workspace),
            &address.id,
            target,
            path,
            phase,
        );
    }

    // After commit the receipt covers the exact set, including partial removals.
    if matches!(phase, Check::Recovery) {
        return Ok(());
    }
    materials::check_local(path, &address.id, matches!(address.scope, Scope::Local))
        .map_err(|e| Message::from(e).within(msg!("Local materials {id}", id = &address.id)))
}

pub(crate) fn reopen(store: &impl Store, entry: &Entry, git: CheckGit) -> Result<(), Message> {
    if let Some((path, staged)) = store.interrupted(entry)? {
        check_materials(entry, &path, Check::Reopen, git)?;
        store.restore(staged)?;
    }
    Ok(())
}

#[derive(Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Removal {
    pub workspace: String,
    pub dry_run: bool,
    pub runs: Vec<Row>,
    pub skipped: Vec<Skipped>,
    pub builds: Vec<Build>,
}

#[derive(Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Row {
    pub run_id: String,
    pub build: Build,
    pub artifacts: Vec<Artifact>,
    pub size_bytes: u64,
    pub recovery: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preserve: Option<Message>,
}

#[derive(Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Skipped {
    pub run_id: String,
    pub reason: Message,
}

struct Candidate {
    target: Target,
    artifacts: Vec<Artifact>,
    results: Results,
    snapshot: Snapshot,
}

impl Candidate {
    fn row(&self) -> Row {
        let a = &self.target.entry.address;
        Row {
            run_id: a.id.clone(),
            build: a.build.clone(),
            artifacts: self.artifacts.clone(),
            size_bytes: self.snapshot.bytes,
            recovery: self.target.receipt.is_some(),
            preserve: self.results.preserve(),
        }
    }
}

pub(crate) fn clean<S: Store>(
    store: &mut S,
    request: Request<'_>,
    status: impl Fn(&mut S, &Entry) -> Result<Summary, Message>,
    git: CheckGit,
    release: fn(&Path, &str, &super::Target, &Path) -> Result<(), Message>,
    builds: impl Fn(Option<&[&str]>) -> Vec<Build>,
    confirm: impl FnOnce(&Removal) -> Result<bool, Error>,
) -> Result<(u8, Removal), Error> {
    let Request {
        workspace,
        run,
        dry_run,
    } = request;
    let check = |store: &mut S, target: &Target| {
        let entry = &target.entry;
        let mut summary;
        let (artifacts, results, phase) = if target.receipt.is_none() {
            if !entry.closed {
                return Err(Error::Request(msg!("The run is not closed")));
            }

            summary = status(store, entry)?;
            history::state(entry, &summary)?;
            let results = Results::of(&summary);
            (
                std::mem::take(&mut summary.artifacts),
                results,
                Check::Saved(&summary),
            )
        } else {
            (Vec::new(), target.results.clone(), Check::Recovery)
        };

        let checked = store.lock(target, &results)?;
        check_materials(entry, &checked.path, phase, git).map_err(Error::Request)?;
        Ok((checked, artifacts, results))
    };

    let mut plan = Vec::new();
    let mut skipped = Vec::new();
    for target in store.targets()? {
        let a = &target.entry.address;
        if a.workspace != workspace || run.is_some_and(|id| id != a.id) {
            continue;
        }

        match check(store, &target) {
            Ok((checked, artifacts, results)) => plan.push(Candidate {
                artifacts,
                results,
                target,
                snapshot: checked.snapshot,
            }),
            Err(e) if run.is_some() => return Err(e),
            Err(e) => skipped.push(Skipped {
                run_id: a.id.clone(),
                reason: e.reason(),
            }),
        }
    }

    if run.is_some() && plan.is_empty() {
        return Err(Error::Request(msg!("Unknown run ID in this workspace")));
    }
    let mut result = Removal {
        workspace: workspace.into(),
        dry_run,
        runs: Vec::new(),
        skipped,
        builds: Vec::new(),
    };
    if plan.is_empty() {
        return Ok((0, result));
    }

    if dry_run || run.is_none() {
        let ids: Vec<_> = plan
            .iter()
            .map(|p| p.target.entry.address.id.as_str())
            .collect();
        let mut preview = result.clone();
        preview.runs = plan.iter().map(Candidate::row).collect();
        preview.builds = builds(Some(&ids));
        if dry_run {
            return Ok((0, preview));
        }

        if !confirm(&preview)? {
            return Ok((4, result));
        }
    }

    let mut removed = Vec::new();
    let mut failures = Vec::new();
    let mut changed = false;
    for candidate in &plan {
        let target = &candidate.target;
        let entry = &target.entry;
        let id = &entry.address.id;
        let checked = match check(store, target) {
            Ok((c, artifacts, results))
                if c.snapshot == candidate.snapshot
                    && artifacts == candidate.artifacts
                    && results == candidate.results =>
            {
                c
            }
            outcome => {
                let reason = outcome
                    .err()
                    .unwrap_or_else(|| Error::Request(msg!("The materials have changed")));
                if run.is_some() {
                    return Err(reason);
                }
                result.skipped.push(Skipped {
                    run_id: id.clone(),
                    reason: reason.reason(),
                });
                continue;
            }
        };

        let mut delete = || -> Result<(), Message> {
            let path = if target.receipt.is_none() {
                let path = store.commit(&checked.guard)?;
                changed = true;
                check_materials(entry, &path, Check::Recovery, git)?;
                path
            } else {
                checked.path.clone()
            };
            if let Scope::Git(target) = &entry.address.scope {
                release(Path::new(&entry.address.workspace), id, target, &path)?;
            }
            store.finish(&checked.guard)
        };
        match delete() {
            Ok(()) => removed.push(candidate.row()),
            Err(reason) => failures.push(Message::joined(" — ", [id.as_str().into(), reason])),
        }
    }

    if changed || !removed.is_empty() {
        result.builds = builds(None);
    }
    if !failures.is_empty() {
        let completed: Vec<_> = removed.iter().map(|r| r.run_id.as_str()).collect();
        let skipped: Vec<_> = result
            .skipped
            .iter()
            .map(|r| Message::joined(" — ", [r.run_id.as_str().into(), r.reason.clone()]))
            .collect();
        return Err(Error::Storage(msg!(
            "Finished [{completed}]. Not finished {failures}. Skipped [{skipped}]. Check ap clean --dry-run",
            completed = completed.join(", "),
            failures = Message::joined(", ", failures),
            skipped = Message::joined(", ", skipped),
        )));
    }

    result.runs = removed;
    Ok((0, result))
}
