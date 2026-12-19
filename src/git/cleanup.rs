use std::fs;
use std::io::{self, Error};
use std::path::Path;

use super::{Reservation, git, key};
use crate::app::{
    receipt,
    runs::{Entry, Scope},
};

// No branch selection, index refresh or worktree pruning. A registration
// still matters if the checkout or its .git file has already disappeared.
pub(crate) fn check(entry: &Entry, materials: &Path, recovery: bool) -> Result<(), String> {
    let a = &entry.address;
    let root = Path::new(&a.workspace);
    let id = &a.id;
    let problem = "Проверьте git worktree list, служебные ссылки и материалы Git";
    if let Scope::Git(target) = &a.scope {
        let read = |args: &[&str]| git(root, args).map_err(|_| problem.to_owned());
        let pinned = super::check_base(root, id, target)?;
        if !recovery && !pinned {
            return Err(format!("Утрачена база {}. {problem}", target.base));
        }

        let original = materials.with_file_name(id);
        let listing = read(&["worktree", "list", "--porcelain", "-z"])?;
        for path in listing
            .split('\0')
            .filter_map(|s| s.strip_prefix("worktree "))
        {
            if Path::new(path).starts_with(materials) || Path::new(path).starts_with(&original) {
                return Err(format!("Осталась регистрация рабочего дерева. {problem}"));
            }
        }

        references(entry, materials, recovery)?;
    }

    // After commit the exact marker set is covered by the receipt. Some
    // of those files can already be gone, including the matching pairs.
    if !recovery {
        markers(materials, id, &a.scope).map_err(|_| problem.to_owned())?;
    }
    Ok(())
}

fn object(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn markers(root: &Path, id: &str, scope: &Scope) -> io::Result<()> {
    let invalid = || Error::other("unconfirmed Git materials");
    for item in fs::read_dir(root.join("git"))? {
        let item = item?;
        if !matches!(scope, Scope::Git(_)) || !item.file_type()?.is_file() {
            return Err(invalid());
        }
        type Skip = serde::de::IgnoredAny;
        let (run, attempt, _, _) =
            receipt::read::<(String, String, Skip, Skip)>(&item.path())?.ok_or_else(invalid)?;
        if run != id || item.file_name().to_str() != Some(&key(&attempt)) {
            return Err(invalid());
        }
    }

    if matches!(scope, Scope::Local) {
        return crate::app::materials::check_local(root, id);
    }
    for item in fs::read_dir(root.join("work"))? {
        let item = item?;
        if !matches!(scope, Scope::Git(_)) || !item.file_type()?.is_dir() {
            return Err(invalid());
        }
        let folder = item.path();
        let assignment = item.file_name().into_string().map_err(|_| invalid())?;
        if !assignment.strip_prefix(['J', 'M']).is_some_and(|name| {
            name.contains('-') && name.split('-').all(|n| n.parse::<u64>().is_ok())
        }) {
            return Err(invalid());
        }

        // The author checkout is always reserved before its ownership is
        // recorded. Before commit both files must be present and agree.
        let reservation =
            receipt::read::<Reservation>(&folder.join("author.reserved"))?.ok_or_else(invalid)?;
        if !folder.join("author.owned").symlink_metadata()?.is_file() {
            return Err(invalid());
        }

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
                            .is_some_and(|s| s.len() == 64 && object(s))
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
    entry: &Entry,
    materials: &Path,
    recovery: bool,
) -> Result<Vec<(String, String)>, String> {
    let a = &entry.address;
    let root = Path::new(&a.workspace);
    let prefix = format!("refs/autopilot/{}/", a.id);
    let mut refs = Vec::new();
    let listing = git(
        root,
        &[
            "for-each-ref",
            "--format=%(refname) %(objectname) %(symref)",
            &prefix,
        ],
    )?;
    for line in listing.lines() {
        let parts: Vec<_> = line.split_whitespace().collect();
        let [reference, oid] = parts.as_slice() else {
            return Err("indirect or malformed reference".into());
        };
        let (assignment, key) = reference
            .strip_prefix(&prefix)
            .and_then(|s| s.split_once('/'))
            .ok_or("foreign reference")?;
        let path = materials
            .join("work")
            .join(assignment)
            .join("refs")
            .join(key);
        if !object(key)
            || key.len() != 64
            || path.is_symlink()
            || fs::read_to_string(path).as_deref().ok() != Some(*oid)
        {
            return Err(format!("unconfirmed reference {reference}"));
        }
        refs.push((reference.to_string(), oid.to_string()));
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
                if !refs.iter().any(|(r, _)| r == &reference) {
                    return Err(format!("missing reference {reference}"));
                }
            }
        }
    }
    Ok(refs)
}

pub(crate) fn release(entry: &Entry, materials: &Path) -> Result<(), String> {
    let a = &entry.address;
    let root = Path::new(&a.workspace);
    if let Scope::Git(target) = &a.scope {
        let pinned = super::check_base(root, &a.id, target)?;
        for (reference, oid) in references(entry, materials, true)? {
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
                &super::base_ref(&a.id),
                &target.base,
            ],
        )?;
    }
    Ok(())
}
