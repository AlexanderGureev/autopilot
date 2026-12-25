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
    pub trees: Trees,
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
    fn lock(
        &mut self,
        target: &Target,
        results: &Results,
        inspect: impl FnOnce(&Path) -> Result<Trees, Message>,
    ) -> Result<Checked<Self::Guard>, Error>;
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

#[derive(Clone, PartialEq, Default)]
pub(crate) struct Trees {
    pub worktrees: Vec<Worktree>,
    pub excluded: Vec<PathBuf>,
    pub registered: Vec<PathBuf>,
    pub saved: Vec<PathBuf>,
}

#[derive(Clone, PartialEq, Serialize, JsonSchema)]
pub(crate) struct Worktree {
    pub path: PathBuf,
    pub changes: Vec<String>,
    #[serde(skip)]
    pub fingerprint: String,
    #[serde(skip)]
    pub bytes: u64,
}

type CheckGit = fn(&Path, &str, &super::Target, &Path, Check<'_>) -> Result<Trees, Message>;
pub(crate) struct Git {
    pub check: CheckGit,
    pub dispose: fn(&Path, &super::Target, &Worktree, Option<&Path>) -> Result<(), Message>,
    pub release: fn(&Path, &str, &super::Target, &Path) -> Result<(), Message>,
}

fn check_materials(
    entry: &Entry,
    path: &Path,
    phase: Check<'_>,
    git: CheckGit,
) -> Result<Trees, Message> {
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
        return Ok(Trees::default());
    }
    materials::check_local(path, &address.id, matches!(address.scope, Scope::Local))
        .map(|_| Trees::default())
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<Row>,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worktrees: Vec<Worktree>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub unknown: Map<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub next_command: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub saved: Vec<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preserve: Option<Message>,
}

#[derive(Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Skipped {
    pub run_id: String,
    pub reason: Message,
}

#[derive(PartialEq)]
struct Evidence {
    artifacts: Vec<Artifact>,
    unknown: Map<String>,
    results: Results,
    snapshot: Snapshot,
    trees: Trees,
}

struct Candidate {
    target: Target,
    evidence: Evidence,
}

impl Candidate {
    fn risky(&self) -> bool {
        let e = &self.evidence;
        self.target.receipt.is_none()
            && (e.results != Results::default()
                || !e.artifacts.is_empty()
                || !e.unknown.is_empty()
                || e.trees.worktrees.iter().any(|t| !t.changes.is_empty()))
    }

    fn row(&self) -> Row {
        let a = &self.target.entry.address;
        let e = &self.evidence;
        Row {
            run_id: a.id.clone(),
            build: a.build.clone(),
            artifacts: e.artifacts.clone(),
            unknown: e.unknown.clone(),
            worktrees: e.trees.worktrees.clone(),
            size_bytes: e.snapshot.bytes + e.trees.worktrees.iter().map(|t| t.bytes).sum::<u64>(),
            recovery: self.target.receipt.is_some(),
            preserve: e.results.preserve(),
            next_command: Vec::new(),
            saved: e.trees.saved.clone(),
        }
    }

    fn pending(&self) -> Row {
        let mut row = self.row();
        row.next_command.push("clean".into());
        if self.risky() {
            row.next_command
                .extend(["--run".into(), row.run_id.clone()]);
        }
        row
    }
}

pub(crate) enum Decision {
    Pending,
    Keep,
    Delete,
    Save(Vec<Destination>),
}

#[derive(PartialEq)]
pub(crate) struct Destination {
    pub path: PathBuf,
    parent: String,
}

impl Trees {
    pub fn destination(&self, path: &Path, others: &[Destination]) -> Result<Destination, Error> {
        let bad = || {
            Error::Request(msg!(
                "Choose a free path outside storage and all worktrees. Check {path}",
                path = path.display().to_string()
            ))
        };
        let parent = path.parent().ok_or_else(bad)?;
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        let parent = parent.canonicalize().map_err(|_| bad())?;
        if parent.ancestors().any(|dir|!matches!(dir.join(".git").symlink_metadata(), Err(e) if e.kind()==std::io::ErrorKind::NotFound)){
            return Err(bad());
        }
        let path = parent.join(path.file_name().ok_or_else(bad)?);
        if !matches!(path.symlink_metadata(), Err(e) if e.kind()==std::io::ErrorKind::NotFound)
            || self
                .registered
                .iter()
                .chain(others.iter().map(|d| &d.path))
                .any(|p| path.starts_with(p) || p.starts_with(&path))
        {
            return Err(bad());
        }
        Ok(Destination {
            path,
            parent: super::receipt::identity(&parent).map_err(|_| bad())?,
        })
    }
}

pub(crate) fn clean<S: Store>(
    store: &mut S,
    request: Request<'_>,
    status: impl Fn(&mut S, &Entry) -> Result<Summary, Message>,
    git: Git,
    builds: impl Fn(Option<&[&str]>) -> Vec<Build>,
    confirm: impl FnOnce(&Removal, Option<&Trees>) -> Result<Decision, Error>,
) -> Result<(u8, Removal), Error> {
    let Request {
        workspace,
        run,
        dry_run,
    } = request;
    let check = |store: &mut S, target: &Target| {
        let entry = &target.entry;
        let id = &entry.address.id;
        let mut summary;
        let (artifacts, unknown, results, phase) = if target.receipt.is_none() {
            if !entry.closed {
                return Err(Error::Request(msg!(
                    "Run {id} is open and can still continue. To cancel and clean use ap cancel --run {id} --clean",
                    id
                )));
            }

            summary = status(store, entry)?;
            history::state(entry, &summary)?;
            let results = Results::of(&summary);
            (
                std::mem::take(&mut summary.artifacts),
                std::mem::take(&mut summary.unknown),
                results,
                Check::Saved(&summary),
            )
        } else {
            (
                Vec::new(),
                Map::new(),
                target.results.clone(),
                Check::Recovery,
            )
        };

        let Checked {
            guard,
            snapshot,
            trees,
            path,
        } = store.lock(target, &results, |path| {
            check_materials(entry, path, phase, git.check)
        })?;
        Ok((
            guard,
            path,
            Evidence {
                artifacts,
                unknown,
                results,
                snapshot,
                trees,
            },
        ))
    };

    let mut plan = Vec::new();
    let mut result = Removal {
        workspace: workspace.into(),
        dry_run,
        runs: Vec::new(),
        pending: Vec::new(),
        skipped: Vec::new(),
        builds: Vec::new(),
    };
    for target in store.targets()? {
        let a = &target.entry.address;
        if a.workspace != workspace || run.is_some_and(|id| id != a.id) {
            continue;
        }
        match check(store, &target) {
            Ok((_, _, evidence)) => {
                let candidate = Candidate { target, evidence };
                if candidate.risky() {
                    result.pending.push(candidate.pending());
                    if run.is_none() {
                        continue;
                    }
                }
                plan.push(candidate);
            }
            Err(e) if run.is_some() => return Err(e),
            Err(e) => result.skipped.push(Skipped {
                run_id: a.id.clone(),
                reason: e.reason(),
            }),
        }
    }
    if run.is_some() && plan.is_empty() {
        return Err(Error::Request(msg!("Unknown run ID in this workspace")));
    }
    let mut save = Vec::new();
    if dry_run || run.is_none() || !result.pending.is_empty() {
        let mut preview = result.clone();
        preview.runs = plan
            .iter()
            .filter(|p| !p.risky())
            .map(Candidate::row)
            .collect();
        let ids: Vec<_> = preview.runs.iter().map(|r| r.run_id.as_str()).collect();
        if !ids.is_empty() {
            preview.builds = builds(Some(&ids));
        }
        if dry_run {
            return Ok((0, preview));
        }
        if !plan.is_empty() {
            let single = run.map(|_| &plan[0].evidence.trees);
            match confirm(&preview, single)? {
                Decision::Pending => {
                    result
                        .pending
                        .extend(plan.iter().filter(|p| !p.risky()).map(Candidate::pending));
                    return Ok((3, result));
                }
                Decision::Keep => return Ok((4, result)),
                Decision::Save(destinations) => save = destinations,
                Decision::Delete => {}
            }
            if run.is_some() {
                result.pending.clear();
            }
        }
    }

    let mut removed = Vec::new();
    let mut failures = Vec::new();
    let mut changed = false;
    for candidate in &plan {
        let target = &candidate.target;
        let entry = &target.entry;
        let id = &entry.address.id;
        let (guard, path) = match check(store, target) {
            Ok((guard, path, evidence)) if evidence == candidate.evidence => (guard, path),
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

        let trees = &candidate.evidence.trees;
        let dirty = |t: &&Worktree| !t.changes.is_empty();
        if !save.is_empty() && save.len() != trees.worktrees.iter().filter(dirty).count() {
            return Err(Error::Request(msg!("The materials have changed")));
        }
        for (i, d) in save.iter().enumerate() {
            if trees.destination(&d.path, &save[..i])? != *d {
                return Err(Error::Request(msg!("The materials have changed")));
            }
        }
        let mut row = candidate.row();
        let mut completed = Vec::new();
        let delete = || -> Result<(), Message> {
            if let Scope::Git(scope) = &entry.address.scope {
                let root = Path::new(workspace);
                for (tree, d) in trees.worktrees.iter().filter(dirty).zip(&save) {
                    (git.dispose)(root, scope, tree, Some(&d.path))?;
                    row.saved.push(d.path.clone());
                    completed.push(d.path.display().to_string());
                }
                for tree in &trees.worktrees {
                    if !save.is_empty() && !tree.changes.is_empty() {
                        continue;
                    }
                    (git.dispose)(root, scope, tree, None)?;
                    completed.push(tree.path.display().to_string());
                }
            }
            let path = if target.receipt.is_none() {
                let path = store.commit(&guard)?;
                changed = true;
                check_materials(entry, &path, Check::Recovery, git.check)?;
                path
            } else {
                path
            };
            if let Scope::Git(target) = &entry.address.scope {
                (git.release)(Path::new(&entry.address.workspace), id, target, &path)?;
            }
            store.finish(&guard)
        };
        match delete() {
            Ok(()) => removed.push(row),
            Err(reason) => failures.push(Message::joined(" — ", [id.as_str().into(), msg!("Worktrees saved or removed [{paths}]. Check remaining work with ap clean --run {id} --dry-run",paths=completed.join(", "),id), reason])),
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
    Ok((if result.pending.is_empty() { 0 } else { 3 }, result))
}
