use std::path::{Path, PathBuf};

use super::view::Artifact;
use schemars::JsonSchema;
use serde::Serialize;

use super::{
    Build, history, materials,
    runs::{Entry, Scope},
};

pub(crate) struct Target {
    pub entry: Entry,
    pub receipt: Option<Vec<u8>>,
    pub result: Option<String>,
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
    Request(String),
    Storage(String),
}

impl From<String> for Error {
    fn from(reason: String) -> Self {
        Self::Storage(reason)
    }
}

impl Error {
    fn reason(self) -> String {
        match self {
            Self::Request(reason) | Self::Storage(reason) => reason,
        }
    }
}

pub(crate) trait Store {
    type Guard;
    type Staged;

    fn interrupted(&self, entry: &Entry) -> Result<Option<(PathBuf, Self::Staged)>, String>;
    fn restore(&self, staged: Self::Staged) -> Result<(), String>;

    fn targets(&self) -> Result<Vec<Target>, String>;
    fn lock(
        &mut self,
        target: &Target,
        result: Option<&str>,
    ) -> Result<Checked<Self::Guard>, Error>;
    fn commit(&mut self, guard: &Self::Guard) -> Result<PathBuf, String>;
    fn finish(&mut self, guard: &Self::Guard) -> Result<(), String>;
}

pub(crate) struct Request<'a> {
    pub workspace: &'a str,
    pub run: Option<&'a str>,
    pub dry_run: bool,
}

pub(crate) enum Check<'a> {
    Reopen,
    Saved(&'a [super::view::Job]),
    Recovery,
}

type CheckGit = fn(&Path, &str, &super::Target, &Path, Check<'_>) -> Result<(), String>;

fn check_materials(
    entry: &Entry,
    path: &Path,
    phase: Check<'_>,
    git: CheckGit,
) -> Result<(), String> {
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
        .map_err(|e| format!("Локальные материалы {}: {e}", address.id))
}

pub(crate) fn reopen(store: &impl Store, entry: &Entry, git: CheckGit) -> Result<(), String> {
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
    pub preserve: Option<String>,
}

#[derive(Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Skipped {
    pub run_id: String,
    pub reason: String,
}

struct Candidate {
    target: Target,
    artifacts: Vec<Artifact>,
    result: Option<String>,
    snapshot: Snapshot,
}

impl Candidate {
    fn row(&self) -> Row {
        let a = &self.target.entry.address;
        let preserve=self.result.as_ref().map(|sha|format!("Служебные ссылки будут удалены. Можно потерять доступ к результату. До очистки выполните git branch ИМЯ {sha}"));
        Row {
            run_id: a.id.clone(),
            build: a.build.clone(),
            artifacts: self.artifacts.clone(),
            size_bytes: self.snapshot.bytes,
            recovery: self.target.receipt.is_some(),
            preserve,
        }
    }
}

pub(crate) fn clean<S: Store>(
    store: &mut S,
    request: Request<'_>,
    status: impl Fn(&mut S, &Entry) -> Result<super::view::Summary, String>,
    git: CheckGit,
    release: fn(&Path, &str, &super::Target, &Path) -> Result<(), String>,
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
        let summary;
        let (artifacts, result, phase) = if target.receipt.is_none() {
            if !entry.closed {
                return Err(Error::Request("Запуск не закрыт".into()));
            }

            summary = status(store, entry)?;
            history::state(entry, &summary)?;
            (
                summary.artifacts,
                summary.git_result.and_then(|r| r.result_sha),
                Check::Saved(&summary.jobs),
            )
        } else {
            (Vec::new(), target.result.clone(), Check::Recovery)
        };

        let checked = store.lock(target, result.as_deref())?;
        check_materials(entry, &checked.path, phase, git).map_err(Error::Request)?;
        Ok((checked, artifacts, result))
    };

    let mut plan = Vec::new();
    let mut skipped = Vec::new();
    for target in store.targets()? {
        let a = &target.entry.address;
        if a.workspace != workspace || run.is_some_and(|id| id != a.id) {
            continue;
        }

        match check(store, &target) {
            Ok((checked, artifacts, result)) => plan.push(Candidate {
                artifacts,
                result,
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
        return Err(Error::Request(
            "Неизвестный ID запуска в этой рабочей папке".into(),
        ));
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
            Ok((c, artifacts, result))
                if c.snapshot == candidate.snapshot
                    && artifacts == candidate.artifacts
                    && result == candidate.result =>
            {
                c
            }
            outcome => {
                let reason = outcome
                    .err()
                    .unwrap_or_else(|| Error::Request("Материалы изменились".into()));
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

        let mut delete = || -> Result<(), String> {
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
            Err(reason) => failures.push(format!("{id} — {reason}")),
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
            .map(|r| format!("{} — {}", r.run_id, r.reason))
            .collect();
        return Err(Error::Storage(format!(
            "Завершены {completed:?}. Не завершены {}. Пропущены {skipped:?}. Проверьте ap clean --dry-run",
            failures.join(", ")
        )));
    }

    result.runs = removed;
    Ok((0, result))
}
