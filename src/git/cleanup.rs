use std::fs;
use std::io::{self, Error};
use std::path::Path;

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
) -> Result<(), Message> {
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
    let listing = read(&["worktree", "list", "--porcelain", "-z"])?;
    for path in listing
        .split('\0')
        .filter_map(|s| s.strip_prefix("worktree "))
    {
        if Path::new(path).starts_with(materials) || Path::new(path).starts_with(&original) {
            return Err(Message::sentences([
                msg!("A worktree is still registered."),
                problem(),
            ]));
        }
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

    // After commit the exact marker set is covered by the receipt. Some
    // of those files can already be gone, including the matching pairs.
    if !recovery {
        markers(materials, id).map_err(|_| problem())?;
    }
    Ok(())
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
    use rustix::fs::{Mode, OFlags, openat};
    use std::io::Read;

    if !valid_assignment(assignment) || !receipt::is_digest(name) || !object(oid) {
        return Err("invalid reference marker".into());
    }
    let dir = receipt::FLAGS | OFlags::DIRECTORY;
    let mut folder = rustix::fs::open(root, dir, Mode::empty()).map_err(super::error)?;
    for part in ["work", assignment, "refs"] {
        folder = openat(&folder, part, dir, Mode::empty()).map_err(super::error)?;
    }
    let (file, _) = receipt::regular(&folder.into(), name).map_err(super::error)?;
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

fn markers(root: &Path, id: &str) -> io::Result<()> {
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
            if !file.file_type()?.is_file() {
                return Err(invalid());
            }

            if name == "author.reserved" {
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
            if !(slot == "author" || slot.starts_with("integration-") || slot.starts_with("copy-"))
                || !owner
                    .split_once(':')
                    .is_some_and(|(d, i)| d.parse::<u64>().is_ok() && i.parse::<u64>().is_ok())
                || !object(head)
                || !object(commit)
            {
                return Err(invalid());
            }
        }
    }
    Ok(())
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
                return Err("unsafe reference markers".into());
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
