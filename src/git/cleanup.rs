use crate::app::cleanup::{Trees, Worktree};
use std::fs;
use std::io::{self, Error};
use std::path::{Path, PathBuf};

use super::{Reservation, git, key};
use crate::app::{Target, cleanup::Check, receipt};
use crate::message::{Message, msg};

// No branch selection, index refresh or worktree pruning. A registration
// still matters if the checkout or its .git file has already disappeared.
pub(crate) fn check(
    root: &Path,
    id: &str,
    target: &Target,
    materials: &Path,
    phase: Check<'_>,
) -> Result<Trees, Message> {
    let recovery = matches!(phase, Check::Recovery);
    let problem = || msg!("Check git worktree list, the service refs and the Git materials");
    let read = |args: &[&str]| git(root, args).map_err(|_| problem());
    let pinned = super::check_base(root, id, target)?;
    if !recovery && !pinned {
        return Err(Message::sentences([
            msg!("Base {base} is lost.", base = &target.base),
            problem(),
        ]));
    }

    let original = materials.with_file_name(id);
    let mut trees = Trees::default();
    let paths = listing(root)?;
    if !recovery {
        for name in ["work", "git"] {
            if !materials
                .join(name)
                .symlink_metadata()
                .is_ok_and(|m| m.is_dir())
            {
                return Err(problem());
            }
        }
        let mut missing = std::collections::BTreeSet::new();
        let slots =
            markers(materials, id, &mut missing).map_err(|e| Message::from(e).within(problem()))?;
        // A move can outlive a failed history commit. Its original marker
        // identifies the surviving registration for display only.
        if !missing.is_empty() {
            for path in &paths {
                if !path.starts_with(materials)
                    && receipt::identity(path).is_ok_and(|owner| missing.contains(&owner))
                {
                    trees.saved.push(path.clone());
                }
            }
        }
        for dir in slots {
            if !matches!(phase, Check::Saved(_)) || paths.iter().filter(|p| p == &&dir).count() != 1
            {
                return Err(format!(
                    "{}: check git worktree list and the registration",
                    dir.display()
                )
                .into());
            }
            let tree = inspect(&dir, target).map_err(|e| {
                e.within(format!(
                    "{}: check git worktree list and status",
                    dir.display()
                ))
            })?;
            trees
                .excluded
                .push(dir.strip_prefix(materials).unwrap().to_owned());
            trees.worktrees.push(tree);
        }
    }
    for path in &paths {
        if (path.starts_with(materials) || path.starts_with(&original))
            && !trees.worktrees.iter().any(|t| t.path == *path)
        {
            return Err(format!(
                "{}: unmatched registration. Check git worktree list",
                path.display()
            )
            .into());
        }
    }
    // Outside registrations constrain move destinations only. Releasing
    // another run in a common cleanup must not invalidate this one.
    if trees.worktrees.iter().any(|t| !t.changes.is_empty()) {
        trees.registered = paths;
        trees.registered.push(
            materials
                .parent()
                .ok_or("missing state directory")?
                .canonicalize()?,
        );
    }

    let refs = references(root, id, materials, recovery)?;
    if let Check::Saved(summary) = phase {
        for job in summary.tasks() {
            let Some(delivery) = &job.accepted else {
                continue;
            };
            let sha = delivery.candidate_sha.as_deref().ok_or_else(problem)?;
            let generation = job.generation.ok_or_else(problem)?;
            let prefix = format!("refs/autopilot/{id}/{}-{generation}/", job.job_id);
            if !object(sha)
                || !refs
                    .iter()
                    .any(|(name, oid)| name.starts_with(&prefix) && oid == sha)
            {
                return Err(msg!(
                    "{job}: no confirmed ref to the accepted commit {sha}",
                    job = &job.job_id,
                    sha
                ));
            }
            read(&["cat-file", "-e", &format!("{sha}^{{commit}}")])?;
        }
    }

    Ok(trees)
}

pub(crate) fn retained(
    root: &Path,
    job: &str,
    generation: usize,
    attempt: &str,
    commit: &str,
) -> Result<(), Message> {
    verify_marker(root, &format!("{job}-{generation}"), &key(attempt), commit)
}

fn verify_marker(root: &Path, assignment: &str, name: &str, oid: &str) -> Result<(), Message> {
    use std::io::Read;

    if !valid_assignment(assignment) || !receipt::is_digest(name) || !object(oid) {
        return Err("invalid reference marker".into());
    }
    let mut folder = root.to_path_buf();
    for part in ["work", assignment, "refs"] {
        folder.push(part);
        if !folder.symlink_metadata().map_err(super::error)?.is_dir() {
            return Err("unexpected symlink in reference markers".into());
        }
    }
    let (file, _) = receipt::regular(&folder.join(name)).map_err(super::error)?;
    let mut marker = String::new();
    file.take(65)
        .read_to_string(&mut marker)
        .map_err(super::error)?;
    if marker != oid {
        return Err(format!("{assignment}: expected reference {oid}").into());
    }
    Ok(())
}

fn valid_assignment(assignment: &str) -> bool {
    assignment
        .strip_prefix(['J', 'M'])
        .is_some_and(|name| name.contains('-') && name.split('-').all(|n| n.parse::<u64>().is_ok()))
}

fn object(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

// A checkout interrupted between its two marks. It leaves at most the reserved
// directory, still empty, so nobody can lose anything with it.
fn unfinished(folder: &Path, reservation: Option<&Reservation>) -> io::Result<bool> {
    for item in fs::read_dir(folder)? {
        let path = item?.path();
        if path == folder.join("author.reserved") {
            continue;
        }
        if path != folder.join("author")
            || reservation
                .is_some_and(|r| !receipt::identity(&path).is_ok_and(|id| id == r.identity))
            || fs::read_dir(&path)?.next().is_some()
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn markers(
    root: &Path,
    id: &str,
    missing: &mut std::collections::BTreeSet<String>,
) -> io::Result<Vec<PathBuf>> {
    let mut slots = Vec::new();
    let invalid = || Error::other("unconfirmed Git materials");
    for item in fs::read_dir(root.join("git"))? {
        let item = item?;
        if !item.file_type()?.is_file() {
            return Err(invalid());
        }
        type Skip = serde::de::IgnoredAny;
        let (run, attempt, _, _) =
            receipt::read::<(String, String, Skip, Skip)>(&item.path())?.ok_or_else(invalid)?;
        if run != id || item.file_name().to_str() != Some(&key(&attempt)) {
            return Err(invalid());
        }
    }

    for item in fs::read_dir(root.join("work"))? {
        let item = item?;
        if !item.file_type()?.is_dir() {
            return Err(invalid());
        }
        let folder = item.path();
        let assignment = item.file_name().into_string().map_err(|_| invalid())?;
        if !valid_assignment(&assignment) {
            return Err(invalid());
        }

        // The author checkout is always reserved before its ownership is
        // recorded. Before commit both files must be present and agree.
        let reservation = receipt::read::<Reservation>(&folder.join("author.reserved"))?;
        match folder.join("author.owned").symlink_metadata() {
            Ok(meta) if meta.is_file() => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if unfinished(&folder, reservation.as_ref())? {
                    continue;
                }
                return Err(invalid());
            }
            _ => return Err(invalid()),
        }
        let reservation = reservation.ok_or_else(invalid)?;

        for file in fs::read_dir(&folder)? {
            let file = file?;
            let path = file.path();
            let name = file.file_name().into_string().map_err(|_| invalid())?;
            if name == "refs" && file.file_type()?.is_dir() {
                for reference in fs::read_dir(path)? {
                    let reference = reference?;
                    if !reference.file_type()?.is_file()
                        || !reference
                            .file_name()
                            .to_str()
                            .is_some_and(receipt::is_digest)
                        || !object(&fs::read_to_string(reference.path())?)
                    {
                        return Err(invalid());
                    }
                }
                continue;
            }
            if file.file_type()?.is_dir() && path.extension().is_none() {
                if path
                    .with_extension("owned")
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_file())
                {
                    slots.push(path);
                    continue;
                }
                if name.starts_with("group-")
                    && let Some(group_res) =
                        receipt::read::<Reservation>(&path.with_extension("reserved"))?
                    && receipt::identity(&path).is_ok_and(|id| id == group_res.identity)
                    && fs::read_dir(&path)?.next().is_none()
                {
                    continue;
                }
                return Err(Error::other(format!(
                    "{}: missing ownership marker",
                    path.display()
                )));
            }
            if !file.file_type()?.is_file() {
                return Err(Error::other(format!(
                    "{}: missing ownership marker",
                    path.display()
                )));
            }

            if name == "author.reserved" {
                continue;
            }
            if let Some(slot) = name.strip_suffix(".reserved")
                && slot.starts_with("group-")
            {
                let group_res = receipt::read::<Reservation>(&path)?.ok_or_else(invalid)?;
                if !group_res
                    .identity
                    .split_once(':')
                    .is_some_and(|(d, i)| d.parse::<u64>().is_ok() && i.parse::<u64>().is_ok())
                    || !object(&group_res.base)
                {
                    return Err(invalid());
                }
                continue;
            }
            if let Some(slot) = name.strip_suffix(".releasing")
                && slot.starts_with("group-")
            {
                let owned = folder.join(format!("{slot}.owned"));
                if !owned.symlink_metadata().is_ok_and(|m| m.is_file())
                    || fs::read_to_string(&path)? != fs::read_to_string(&owned)?
                {
                    return Err(invalid());
                }
                continue;
            }

            let slot = name.strip_suffix(".owned").ok_or_else(invalid)?;
            let marker = fs::read_to_string(path)?;
            if slot == "author"
                && marker
                    != format!(
                        "{}\n{}\n{}",
                        reservation.identity, reservation.base, reservation.base
                    )
            {
                return Err(invalid());
            }
            let (owner, rest) = marker.split_once('\n').ok_or_else(invalid)?;
            let (head, commit) = rest.split_once('\n').ok_or_else(invalid)?;
            if !(slot == "author"
                || slot.starts_with("integration-")
                || slot.starts_with("copy-")
                || slot.starts_with("group-"))
                || !owner
                    .split_once(':')
                    .is_some_and(|(d, i)| d.parse::<u64>().is_ok() && i.parse::<u64>().is_ok())
                || !object(head)
                || !object(commit)
            {
                return Err(invalid());
            }
            if !folder.join(slot).try_exists()? {
                missing.insert(owner.to_owned());
            }
        }
    }
    slots.sort();
    Ok(slots)
}

// A stored marker and the exact direct ref must agree. A foreign name
// in the namespace never expands the set of references we own.
fn references(
    root: &Path,
    id: &str,
    materials: &Path,
    recovery: bool,
) -> Result<super::Map<String>, Message> {
    let prefix = format!("refs/autopilot/{id}/");
    let refs = super::direct_refs(root, &[&prefix])?;
    for (reference, oid) in &refs {
        let (assignment, key) = reference
            .strip_prefix(&prefix)
            .and_then(|s| s.split_once('/'))
            .ok_or("foreign reference")?;
        verify_marker(materials, assignment, key, oid)
            .map_err(|e| e.within(format!("unconfirmed reference {reference}")))?;
    }
    if !recovery {
        for item in fs::read_dir(materials.join("work")).map_err(super::error)? {
            let item = item.map_err(super::error)?;
            let markers = item.path().join("refs");
            if markers.is_symlink() {
                return Err("unexpected symlink in reference markers".into());
            }
            if !markers.try_exists().map_err(super::error)? {
                continue;
            }
            for marker in fs::read_dir(markers).map_err(super::error)? {
                let marker = marker.map_err(super::error)?;
                let reference = format!(
                    "{prefix}{}/{}",
                    item.file_name().to_string_lossy(),
                    marker.file_name().to_string_lossy()
                );
                if !refs.contains_key(&reference) {
                    return Err(format!("missing reference {reference}").into());
                }
            }
        }
    }
    Ok(refs)
}

pub(crate) fn release(
    root: &Path,
    id: &str,
    target: &Target,
    materials: &Path,
) -> Result<(), Message> {
    let pinned = super::check_base(root, id, target)?;
    for (reference, oid) in references(root, id, materials, true)? {
        git(root, &["update-ref", "--no-deref", "-d", &reference, &oid])?;
    }
    if !pinned {
        return Ok(());
    }

    git(
        root,
        &[
            "update-ref",
            "--no-deref",
            "-d",
            &super::base_ref(id),
            &target.base,
        ],
    )?;
    Ok(())
}

// Git can return success with only a partial listing on stdout.
fn complete(output: std::process::Output) -> Result<String, Message> {
    if !output.status.success() || !output.stderr.is_empty() {
        return Err("incomplete Git inspection".into());
    }
    String::from_utf8(output.stdout).map_err(|_| "non-UTF-8 Git paths".into())
}

fn listing(root: &Path) -> Result<Vec<PathBuf>, Message> {
    let text = complete(super::invoke(
        root,
        &["worktree", "list", "--porcelain", "-z"],
    )?)?;
    let entries: Vec<_> = text
        .split('\0')
        .filter_map(|line| line.strip_prefix("worktree ").map(PathBuf::from))
        .collect();
    if entries.is_empty() || !text.ends_with("\0\0") || entries.iter().any(|p| !p.is_absolute()) {
        return Err("incomplete git worktree list".into());
    }
    Ok(entries)
}

fn writable(path: &Path) -> io::Result<()> {
    use rustix::fs::{Access, access};
    access(path, Access::WRITE_OK | Access::EXEC_OK).map_err(|_| {
        Error::other(format!(
            "check write and search permissions on {}",
            path.display()
        ))
    })
}

// Check the worktree tree without following symlinks. Refuse nested
// repositories, special files, and non-writable non-empty directories.
fn inspect_tree(path: &Path, root: &Path) -> io::Result<u64> {
    let meta = path.symlink_metadata()?;
    if meta.is_symlink() {
        return Ok(0);
    }
    if meta.is_file() {
        return Ok(meta.len());
    }
    if !meta.is_dir() {
        return Err(Error::other("special file in worktree"));
    }
    let entries = fs::read_dir(path)?
        .map(|e| e.map(|e| e.path()))
        .collect::<io::Result<Vec<_>>>()?;
    // Git may unregister a checkout even if removing its contents fails.
    if !entries.is_empty() {
        writable(path)?;
    }
    let mut total = 0u64;
    for item in entries {
        if item
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(".git"))
            && (path != root || !item.symlink_metadata()?.is_file())
        {
            return Err(Error::other(format!(
                "nested repository {}",
                item.display()
            )));
        }
        total = total.saturating_add(inspect_tree(&item, root)?);
    }
    Ok(total)
}

fn inspect(dir: &Path, target: &Target) -> Result<Worktree, Message> {
    let marker = dir.with_extension("owned");
    if !marker.symlink_metadata()?.is_file() {
        return Err("missing worktree marker".into());
    }
    let data = fs::read_to_string(marker)?;
    let mut lines = data.lines();
    if lines.next() != Some(&super::identity(dir)?) || !super::registered_slot(dir, target)? {
        return Err("unconfirmed worktree ownership or registration".into());
    }
    let admin = super::unlocked(dir)?;
    writable(dir.parent().ok_or("invalid worktree path")?)?;
    writable(&admin)?;
    writable(admin.parent().ok_or("invalid Git directory")?)?;
    let head = super::head(dir, "HEAD")?;
    if lines.next() != Some(&head) {
        return Err("unexpected worktree HEAD".into());
    }
    let index = admin.join("index");
    if !index.symlink_metadata()?.is_file() {
        return Err("missing worktree index".into());
    }
    let bytes = inspect_tree(dir, dir)?;
    let tracked = complete(super::invoke(dir, &["ls-files", "-v", "--stage", "-z"])?)?;
    for entry in tracked.split_terminator('\0') {
        let (meta, path) = entry.split_once('\t').ok_or("invalid Git index")?;
        let (tag, meta) = meta.split_once(' ').ok_or("invalid index tag")?;
        if tag == "S" || tag.starts_with(|c: char| c.is_ascii_lowercase()) {
            return Err(format!(
                "check assume-unchanged or skip-worktree on {path:?} with git ls-files -v"
            )
            .into());
        }
        super::check_module(dir, meta, path)?;
    }
    let (mut cmd, _) = super::unfiltered(dir)?;
    let status = complete(
        cmd.args([
            "status",
            "--porcelain=v1",
            "--no-renames",
            "--untracked-files=all",
            "--ignored",
            "--ignore-submodules=none",
        ])
        .output()?,
    )?;
    let changes: Vec<_> = status.lines().map(str::to_owned).collect();
    if changes.is_empty() {
        let tmp = tempfile::tempdir()?;
        if !super::unchanged_index(dir, "HEAD")?
            || super::worktree_change(dir, &head, &tmp.path().join("index"), |_| false)?.is_some()
            || !complete(super::invoke(
                dir,
                &[
                    "ls-files",
                    "-z",
                    "--others",
                    "--ignored",
                    "--exclude-standard",
                ],
            )?)?
            .is_empty()
        {
            return Err("Git status does not cover the worktree changes".into());
        }
    }
    Ok(Worktree {
        path: dir.into(),
        changes,
        bytes,
    })
}

pub(crate) fn dispose(
    root: &Path,
    target: &Target,
    tree: &Worktree,
    destination: Option<&Path>,
) -> Result<(), Message> {
    let dir = &tree.path;
    let name = dir.to_str().ok_or("invalid worktree path")?;
    if !listing(root)?.contains(dir) || inspect(dir, target)? != *tree {
        return Err(format!("{name}: worktree changed, check git worktree list and status").into());
    }
    if let Some(dest) = destination {
        if !matches!(dest.symlink_metadata(),Err(e) if e.kind()==io::ErrorKind::NotFound) {
            return Err("destination changed".into());
        }
        git(
            root,
            &[
                "worktree",
                "move",
                name,
                dest.to_str().ok_or("invalid destination")?,
            ],
        )?;
        if !super::registered_slot(dest, target)? || !listing(root)?.contains(&dest.to_owned()) {
            return Err(format!("check moved worktree {}", dest.display()).into());
        }
    } else if tree.changes.is_empty() {
        git(root, &["worktree", "remove", name])?;
    } else {
        git(root, &["worktree", "remove", "--force", name])?;
    }
    Ok(())
}
