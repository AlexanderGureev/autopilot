use std::collections::BTreeSet;
use std::fs::{self, DirBuilder, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    Error, Map, PackageInfo, PackageRev, PackageSources, Project, Sources, materials, receipt,
};
use crate::core::{is_commit_oid, parse_rev, segment};
use crate::message::msg;

pub(crate) const LOCK_FILE: &str = "autopilot.lock";
pub(crate) const VENDOR_DIR: &str = "autopilot.vendor";
const LOCK_FORMAT: u8 = 1;
const SYNC_LOCK: &str = ".sync.lock";
const SYNC_JOURNAL: &str = ".sync.journal";
const STAGE_PREFIX: &str = ".sync-stage-";
const INIT_PREFIX: &str = ".sync-init-";
const BACKUP_PREFIX: &str = ".sync-backup-";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Lock {
    pub format: u8,
    #[serde(default)]
    pub packages: Map<LockedPackage>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct LockedPackage {
    pub source_sha256: String,
    pub commit: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<String>,
}

impl LockedPackage {
    pub fn info(&self) -> PackageInfo {
        PackageInfo {
            commit: self.commit.clone(),
            sha256: self.sha256.clone(),
            rev: self.rev.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncResult {
    // With it changed, packages and removed describe what a sync would do.
    pub dry_run: bool,
    pub changed: bool,
    pub packages: Map<PackageInfo>,
    // The packages of autopilot.lock before the command.
    pub previous: Map<PackageInfo>,
    pub removed: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FetchTarget<'a> {
    Head,
    Branch(&'a str),
    Tag(&'a str),
    Commit(&'a str),
}

pub(crate) struct FetchedPackage {
    pub commit: String,
    pub sha256: String,
}

pub(crate) enum CaptureOutput {
    Discard,
    Bounded(usize),
    File(File),
}

pub(crate) enum CommandError {
    MissingTool,
    TimedOut,
    Interrupted,
    Failed,
    Io(io::Error),
}

pub(crate) type RunCommand<'a> =
    &'a dyn Fn(Command, CaptureOutput, Instant) -> Result<Vec<u8>, CommandError>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SyncJournal {
    stage: Option<String>,
    backup: Option<String>,
    previous_lock: Option<String>,
    next_lock: Option<String>,
    replace: Vec<String>,
    add: Vec<String>,
    remove: Vec<String>,
}

pub(crate) struct TreeEntry {
    pub executable: bool,
    pub path: String,
    pub sha256: [u8; 32],
}

pub(crate) struct TreeSnapshot {
    pub sha256: String,
    pub files: Vec<TreeEntry>,
}

pub(crate) fn validate_entry_path(relative: &str) -> Result<(), String> {
    if relative.is_empty()
        || relative.contains('\0')
        || relative.starts_with('/')
        || relative.ends_with('/')
        || relative.contains("//")
    {
        return Err(format!("invalid relative path {relative:?}"));
    }
    for part in relative.split('/') {
        if matches!(part, "" | "." | "..") || part.eq_ignore_ascii_case(".git") {
            return Err(format!("forbidden path component in {relative:?}"));
        }
    }
    Ok(())
}

pub(crate) fn digest_entries(entries: &[TreeEntry]) -> String {
    let mut hasher = Sha256::new();
    for entry in entries {
        hasher.update(if entry.executable {
            b"100755 "
        } else {
            b"100644 "
        });
        hasher.update(entry.path.as_bytes());
        hasher.update(b"\0");
        hasher.update(entry.sha256);
    }
    receipt::hex(&hasher.finalize())
}

fn sha256_file(mut file: File) -> io::Result<[u8; 32]> {
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(hasher.finalize().into())
}

fn walk_dir(
    dir: &Path,
    prefix: &str,
    files: &mut Vec<TreeEntry>,
    seen_lower: &mut BTreeSet<String>,
) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
        let raw_name = entry.file_name();
        let Some(name) = raw_name.to_str() else {
            return Err("expected UTF-8 file name".into());
        };
        if name.eq_ignore_ascii_case(".git") {
            return Err("forbidden .git entry in package".into());
        }
        let path = entry.path();
        let meta = path
            .symlink_metadata()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let rel = if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix}/{name}")
        };
        if meta.file_type().is_symlink() {
            return Err(format!("symlinks are not allowed in package ({rel})"));
        }
        if meta.is_dir() {
            walk_dir(&path, &rel, files, seen_lower)?;
        } else if meta.is_file() {
            validate_entry_path(&rel)?;
            if !seen_lower.insert(rel.to_lowercase()) {
                return Err(format!("case-colliding file path in package ({rel})"));
            }
            let file = File::open(&path).map_err(|e| format!("{rel}: {e}"))?;
            let meta = file.metadata().map_err(|e| format!("{rel}: {e}"))?;
            let sha256 = sha256_file(file).map_err(|e| format!("{rel}: {e}"))?;
            let executable = meta.permissions().mode() & 0o100 != 0;
            files.push(TreeEntry {
                executable,
                path: rel,
                sha256,
            });
        } else {
            return Err(format!("unsupported file type in package ({rel})"));
        }
    }
    Ok(())
}

pub(crate) fn walk_tree(root: &Path) -> Result<TreeSnapshot, String> {
    let meta = root
        .symlink_metadata()
        .map_err(|e| format!("{}: {e}", root.display()))?;
    if !meta.is_dir() {
        return Err(format!("{} must be a directory", root.display()));
    }
    let mut files = Vec::new();
    let mut seen_lower = BTreeSet::new();
    walk_dir(root, "", &mut files, &mut seen_lower)?;
    files.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
    if !files.iter().any(|f| f.path == "autopilot.toml") {
        return Err("missing autopilot.toml at package root".into());
    }
    if files.iter().any(|f| f.path == LOCK_FILE) {
        return Err("package cannot contain its own autopilot.lock".into());
    }
    let sha256 = digest_entries(&files);
    Ok(TreeSnapshot { sha256, files })
}

fn read_regular_text(path: &Path) -> Result<String, String> {
    let (mut file, _) = receipt::regular(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut text = String::new();
    file.read_to_string(&mut text)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(text)
}

fn read_workflows_dir(root: &Path) -> Result<Map<String>, String> {
    let mut workflows = Map::new();
    let dir = root.join("workflows");
    let meta = match dir.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(workflows),
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    };
    if !meta.is_dir() {
        return Err(format!("{} must be a directory", dir.display()));
    }
    for entry in fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "toml") {
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .ok_or_else(|| "expected UTF-8 workflow name".to_owned())?;
            workflows.insert(name.into(), read_regular_text(&path)?);
        }
    }
    Ok(workflows)
}

fn read_package_sources(dir: &Path, locked: &LockedPackage) -> Result<PackageSources, String> {
    let tree = walk_tree(dir)?;
    if tree.sha256 != locked.sha256 {
        return Err(format!(
            "package contents differ from autopilot.lock (expected {}, found {})",
            locked.sha256, tree.sha256
        ));
    }
    let project = read_regular_text(&dir.join("autopilot.toml"))?;
    let workflows = read_workflows_dir(dir)?;
    Ok(PackageSources {
        source_sha256: locked.source_sha256.clone(),
        commit: locked.commit.clone(),
        sha256: locked.sha256.clone(),
        rev: locked.rev.clone(),
        project,
        workflows,
    })
}

pub(crate) fn copy_package_verified(
    src: &Path,
    dst: &Path,
    expected_sha256: &str,
) -> Result<(), String> {
    let tree = walk_tree(src)?;
    if tree.sha256 != expected_sha256 {
        return Err(format!(
            "package contents changed (expected {expected_sha256}, found {})",
            tree.sha256
        ));
    }
    DirBuilder::new()
        .mode(0o700)
        .create(dst)
        .map_err(|e| format!("{}: {e}", dst.display()))?;
    let mut dirs = BTreeSet::new();
    dirs.insert(dst.to_path_buf());
    for entry in &tree.files {
        let src_path = src.join(&entry.path);
        let dst_path = dst.join(&entry.path);
        if let Some(parent) = dst_path.parent()
            && parent != dst
        {
            fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
            let mut cur = parent;
            while cur != dst {
                dirs.insert(cur.to_path_buf());
                cur = cur.parent().unwrap();
            }
        }
        let (mut input, _) =
            receipt::regular(&src_path).map_err(|e| format!("{}: {e}", entry.path))?;
        let mut output = File::options()
            .write(true)
            .create_new(true)
            .open(&dst_path)
            .map_err(|e| format!("{}: {e}", entry.path))?;
        let mut hasher = Sha256::new();
        let mut buffer = [0u8; 65536];
        loop {
            let n = input
                .read(&mut buffer)
                .map_err(|e| format!("{}: {e}", entry.path))?;
            if n == 0 {
                break;
            }
            hasher.update(&buffer[..n]);
            output
                .write_all(&buffer[..n])
                .map_err(|e| format!("{}: {e}", entry.path))?;
        }
        let actual: [u8; 32] = hasher.finalize().into();
        if actual != entry.sha256 {
            return Err(format!("{}: file changed while copying", entry.path));
        }
        let mode = if entry.executable { 0o755 } else { 0o644 };
        fs::set_permissions(&dst_path, fs::Permissions::from_mode(mode))
            .map_err(|e| format!("{}: {e}", entry.path))?;
        output
            .sync_all()
            .map_err(|e| format!("{}: {e}", entry.path))?;
    }
    for dir in dirs {
        File::open(&dir)
            .and_then(|f| f.sync_all())
            .map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let copied = walk_tree(dst)?;
    if copied.sha256 != expected_sha256 {
        return Err(format!(
            "copied package digest mismatch (expected {expected_sha256}, found {})",
            copied.sha256
        ));
    }
    Ok(())
}

pub(crate) fn verify_pinned(
    run_id: &str,
    packages_root: &Path,
    package: &str,
    expected_sha256: &str,
) -> Result<PathBuf, String> {
    let dir = packages_root.join(package);
    let tree =
        walk_tree(&dir).map_err(|reason| format!("run {run_id} package {package}: {reason}"))?;
    if tree.sha256 != expected_sha256 {
        return Err(format!(
            "run {run_id} package {package}: pinned package was modified (expected {expected_sha256}, found {})",
            tree.sha256
        ));
    }
    Ok(dir)
}

fn parse_lock(text: &str) -> Result<Lock, String> {
    let lock: Lock = crate::core::parse(LOCK_FILE, text)?;
    if lock.format != LOCK_FORMAT {
        return Err(format!(
            "{LOCK_FILE}: unsupported format {}, expected {LOCK_FORMAT}",
            lock.format
        ));
    }
    if lock.packages.is_empty() {
        return Err(format!("{LOCK_FILE}: expected at least one package entry"));
    }
    let mut seen = BTreeSet::new();
    for (name, pkg) in &lock.packages {
        if !segment(name) {
            return Err(format!("{LOCK_FILE} packages.{name}: invalid package name"));
        }
        if !seen.insert(name.to_lowercase()) {
            return Err(format!(
                "{LOCK_FILE} packages.{name}: ambiguous package name"
            ));
        }
        if !receipt::is_digest(&pkg.source_sha256) {
            return Err(format!(
                "{LOCK_FILE} packages.{name}.sourceSha256: expected 64 lowercase hex digits"
            ));
        }
        if !is_commit_oid(&pkg.commit) {
            return Err(format!(
                "{LOCK_FILE} packages.{name}.commit: expected full lowercase commit SHA"
            ));
        }
        if !receipt::is_digest(&pkg.sha256) {
            return Err(format!(
                "{LOCK_FILE} packages.{name}.sha256: expected 64 lowercase hex digits"
            ));
        }
        if let Some(rev) = &pkg.rev {
            parse_rev(Some(rev)).map_err(|e| format!("{LOCK_FILE} packages.{name}.{e}"))?;
        }
    }
    Ok(lock)
}

fn format_lock(lock: &Lock) -> Result<String, String> {
    toml::to_string(lock).map_err(|e| format!("{LOCK_FILE}: {e}"))
}

fn sanitize_project(raw_project: &str) -> Result<String, String> {
    let mut table: toml::Table =
        toml::from_str(raw_project).map_err(|e| format!("autopilot.toml: {e}"))?;
    if table.remove("packages").is_some() {
        toml::to_string(&table).map_err(|e| format!("autopilot.toml: {e}"))
    } else {
        Ok(raw_project.to_owned())
    }
}

fn read_lock_if_exists(root: &Path) -> Result<Option<(String, Lock)>, Error> {
    let path = root.join(LOCK_FILE);
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::Io(format!("{LOCK_FILE}: {e}").into())),
        Ok(meta) if !meta.is_file() => {
            return Err(Error::project(
                format!("{LOCK_FILE}: expected a regular file").into(),
            ));
        }
        Ok(_) => {}
    }
    let text = read_regular_text(&path).map_err(|e| Error::Io(e.into()))?;
    let lock = parse_lock(&text).map_err(|e| Error::project(e.into()))?;
    Ok(Some((text, lock)))
}

fn journal_exists(root: &Path) -> Result<bool, Error> {
    let path = root.join(VENDOR_DIR).join(SYNC_JOURNAL);
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(Error::Io(format!("{}: {e}", path.display()).into())),
        Ok(_) => Ok(true),
    }
}

fn same_file(file: &File, path: &Path) -> io::Result<Option<bool>> {
    let fd_meta = file.metadata()?;
    let path_meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    Ok(Some(
        path_meta.is_file() && fd_meta.dev() == path_meta.dev() && fd_meta.ino() == path_meta.ino(),
    ))
}

pub(crate) fn open_shared_sync_lock(root: &Path) -> Result<Option<File>, Error> {
    let path = root.join(VENDOR_DIR).join(SYNC_LOCK);
    loop {
        let meta = match path.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(Error::Io(format!("{}: {e}", path.display()).into())),
            Ok(meta) => meta,
        };
        if !meta.is_file() {
            return Err(Error::project(
                format!("{VENDOR_DIR}/{SYNC_LOCK}: expected a regular lock file").into(),
            ));
        }
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(Error::io(e)),
        };
        file.lock_shared().map_err(Error::io)?;
        match same_file(&file, &path).map_err(Error::io)? {
            Some(true) => return Ok(Some(file)),
            Some(false) => continue,
            None => return Ok(None),
        }
    }
}

fn acquire_exclusive_sync_lock(root: &Path) -> Result<File, Error> {
    let vendor = root.join(VENDOR_DIR);
    let path = vendor.join(SYNC_LOCK);
    loop {
        match vendor.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if let Err(e) = fs::create_dir(&vendor)
                    && e.kind() != io::ErrorKind::AlreadyExists
                {
                    return Err(Error::io(e));
                }
            }
            Err(e) => return Err(Error::io(e)),
            Ok(meta) if !meta.is_dir() => {
                return Err(Error::project(
                    format!("{VENDOR_DIR}: expected a directory").into(),
                ));
            }
            Ok(_) => {}
        }
        if let Ok(meta) = path.symlink_metadata()
            && !meta.is_file()
        {
            return Err(Error::project(
                format!("{VENDOR_DIR}/{SYNC_LOCK}: expected a regular lock file").into(),
            ));
        }
        let file = match File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(Error::io(e)),
        };
        file.lock().map_err(Error::io)?;
        if same_file(&file, &path).map_err(Error::io)? == Some(true) {
            return Ok(file);
        }
    }
}

pub(crate) fn load_project_sources(
    root: &Path,
    raw_project: String,
    workflows: Map<String>,
) -> Result<Sources, Error> {
    let parsed = Project::read(&raw_project).map_err(|e| Error::project(e.into()))?;
    let lock_present = match root.join(LOCK_FILE).symlink_metadata() {
        Ok(_) => true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(Error::io(e)),
    };
    let has_journal = journal_exists(root)?;
    if parsed.packages.is_empty() && !lock_present && !has_journal {
        return Ok(Sources {
            project: raw_project,
            workflows,
            packages: Map::new(),
        });
    }

    let _shared_lock = open_shared_sync_lock(root)?;
    if journal_exists(root)? {
        return Err(Error::project(
            format!(
                "{VENDOR_DIR}: an earlier package sync was interrupted. Run ap sync to finish or recover."
            )
            .into(),
        ));
    }

    let Some((lock_text, lock)) = read_lock_if_exists(root)? else {
        let names = parsed
            .packages
            .keys()
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        return Err(Error::project(
            format!(
                "{LOCK_FILE} is missing for declared packages ({names}). Run ap sync to install them."
            )
            .into(),
        ));
    };

    if parsed.packages.is_empty() {
        let names = lock.packages.keys().cloned().collect::<Vec<_>>().join(", ");
        return Err(Error::project(
            format!(
                "{LOCK_FILE} still lists removed packages ({names}). Run ap sync to remove them."
            )
            .into(),
        ));
    }

    for (name, decl) in &parsed.packages {
        let Some(locked) = lock.packages.get(name) else {
            return Err(Error::project(
                format!(
                    "package {name}: declared in autopilot.toml but missing from {LOCK_FILE}. Run ap sync."
                )
                .into(),
            ));
        };
        let source_sha256 = receipt::digest(decl.git.as_bytes());
        if locked.source_sha256 != source_sha256 {
            return Err(Error::project(
                format!(
                    "package {name}: git source in autopilot.toml differs from {LOCK_FILE}. Run ap sync."
                )
                .into(),
            ));
        }
        if locked.rev != decl.rev {
            return Err(Error::project(
                format!(
                    "package {name}: rev in autopilot.toml differs from {LOCK_FILE}. Run ap sync."
                )
                .into(),
            ));
        }
    }
    for name in lock.packages.keys() {
        if !parsed.packages.contains_key(name) {
            return Err(Error::project(
                format!(
                    "package {name}: listed in {LOCK_FILE} but removed from autopilot.toml. Run ap sync."
                )
                .into(),
            ));
        }
    }

    let vendor = root.join(VENDOR_DIR);
    match vendor.symlink_metadata() {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => {
            return Err(Error::project(
                format!("{VENDOR_DIR}: expected a directory").into(),
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let names = parsed
                .packages
                .keys()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            return Err(Error::project(
                format!(
                    "{VENDOR_DIR} is missing for declared packages ({names}). Run ap sync to restore them."
                )
                .into(),
            ));
        }
        Err(e) => return Err(Error::io(e)),
    }

    let mut packages = Map::new();
    for (name, locked) in &lock.packages {
        let dir = vendor.join(name);
        match dir.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(Error::project(
                    format!(
                        "package {name}: missing in {VENDOR_DIR}/{name}. Run ap sync to restore it."
                    )
                    .into(),
                ));
            }
            Err(e) => return Err(Error::io(e)),
            Ok(meta) if !meta.is_dir() => {
                return Err(Error::project(
                    format!(
                        "package {name}: {VENDOR_DIR}/{name} must be a directory. Save or remove it and run ap sync."
                    )
                    .into(),
                ));
            }
            Ok(_) => {}
        }
        let sources = read_package_sources(&dir, locked).map_err(|reason| {
            Error::project(
                format!(
                    "package {name}: {VENDOR_DIR}/{name} does not match {LOCK_FILE} ({reason}). Restore or save local changes before running ap sync."
                )
                .into(),
            )
        })?;
        packages.insert(name.clone(), sources);
    }

    // Re-check declaration and lock stability in case no lock file existed yet.
    let current_project =
        read_regular_text(&root.join("autopilot.toml")).map_err(|e| Error::Io(e.into()))?;
    let current_lock = read_regular_text(&root.join(LOCK_FILE)).map_err(|e| Error::Io(e.into()))?;
    if current_project != raw_project || current_lock != lock_text || journal_exists(root)? {
        return Err(Error::Conflict(msg!(
            "Package files changed during reading. Repeat the command."
        )));
    }

    let sanitized = sanitize_project(&raw_project).map_err(|e| Error::project(e.into()))?;
    Ok(Sources {
        project: sanitized,
        workflows,
        packages,
    })
}

fn unique_suffix() -> Result<String, Error> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| Error::Runtime(e.to_string().into()))?
        .as_nanos();
    Ok(format!("{}-{}", std::process::id(), nanos))
}

struct StageGuard {
    dir: Option<PathBuf>,
    _lock: Option<File>,
}

impl StageGuard {
    fn disarm(&mut self) {
        self.dir = None;
        self._lock = None;
    }

    fn clear(&mut self) {
        self._lock = None;
        if let Some(path) = self.dir.take() {
            let _ = materials::remove_tree(&path);
        }
    }
}

impl Drop for StageGuard {
    fn drop(&mut self) {
        self.clear();
    }
}

fn validate_journal_name(name: &str, prefix: &str) -> Result<(), Error> {
    if !name.starts_with(prefix) || name.contains('/') || name.contains('\0') || name.contains("..")
    {
        return Err(Error::project(
            format!("{VENDOR_DIR}/{SYNC_JOURNAL}: invalid staging name {name:?}").into(),
        ));
    }
    Ok(())
}

fn write_lock_atomic(root: &Path, text: &str) -> Result<(), Error> {
    let mut temp = tempfile::NamedTempFile::new_in(root).map_err(Error::io)?;
    temp.write_all(text.as_bytes()).map_err(Error::io)?;
    temp.as_file().sync_all().map_err(Error::io)?;
    let path = root.join(LOCK_FILE);
    temp.persist(&path).map_err(|e| Error::io(e.error))?;
    File::open(root)
        .and_then(|f| f.sync_all())
        .map_err(Error::io)?;
    Ok(())
}

fn write_journal_atomic(vendor: &Path, journal: &SyncJournal) -> Result<(), Error> {
    let mut temp = tempfile::NamedTempFile::new_in(vendor).map_err(Error::io)?;
    serde_json::to_writer(temp.as_file_mut(), journal)
        .map_err(|e| Error::Runtime(e.to_string().into()))?;
    temp.as_file().sync_all().map_err(Error::io)?;
    temp.persist(vendor.join(SYNC_JOURNAL))
        .map_err(|e| Error::io(e.error))?;
    File::open(vendor)
        .and_then(|f| f.sync_all())
        .map_err(Error::io)?;
    Ok(())
}

fn apply_journal(root: &Path, journal: &SyncJournal) -> Result<Vec<String>, Error> {
    let vendor = root.join(VENDOR_DIR);
    if let Some(stage) = &journal.stage {
        validate_journal_name(stage, STAGE_PREFIX)?;
    }
    if let Some(backup) = &journal.backup {
        validate_journal_name(backup, BACKUP_PREFIX)?;
    }
    for name in journal
        .replace
        .iter()
        .chain(&journal.add)
        .chain(&journal.remove)
    {
        if !segment(name) {
            return Err(Error::project(
                format!("{VENDOR_DIR}/{SYNC_JOURNAL}: invalid package name {name:?}").into(),
            ));
        }
    }

    let stage_dir = journal.stage.as_ref().map(|s| vendor.join(s));
    let backup_dir = journal.backup.as_ref().map(|b| vendor.join(b));

    let next_lock = journal
        .next_lock
        .as_deref()
        .map(parse_lock)
        .transpose()
        .map_err(|e| Error::project(e.into()))?;

    // Check whether roll-forward is possible (all target packages either in stage or already live).
    let can_forward = match &next_lock {
        None => true,
        Some(lock) => lock.packages.iter().all(|(name, locked)| {
            let live = vendor.join(name);
            let staged = stage_dir.as_ref().map(|d| d.join(name));
            if let Some(s) = &staged
                && s.symlink_metadata().is_ok_and(|m| m.is_dir())
            {
                return walk_tree(s).is_ok_and(|t| t.sha256 == locked.sha256);
            }
            live.symlink_metadata().is_ok_and(|m| m.is_dir())
                && walk_tree(&live).is_ok_and(|t| t.sha256 == locked.sha256)
        }),
    };

    if !can_forward {
        // Attempt clean rollback from backup + previous_lock.
        if let Some(prev_text) = &journal.previous_lock {
            let prev_lock = parse_lock(prev_text).map_err(|e| Error::project(e.into()))?;
            if let Some(backup) = &backup_dir {
                for name in journal.replace.iter().chain(&journal.remove) {
                    let backed = backup.join(name);
                    let live = vendor.join(name);
                    if backed.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                        if live.symlink_metadata().is_ok() {
                            materials::remove_tree(&live).map_err(Error::io)?;
                        }
                        fs::rename(&backed, &live).map_err(Error::io)?;
                    }
                }
            }
            for name in &journal.add {
                let live = vendor.join(name);
                if live.symlink_metadata().is_ok() {
                    materials::remove_tree(&live).map_err(Error::io)?;
                }
            }
            for (name, locked) in &prev_lock.packages {
                let live = vendor.join(name);
                let tree = walk_tree(&live).map_err(|e| {
                    Error::project(
                        format!("{VENDOR_DIR}/{name}: cannot roll back interrupted sync ({e})")
                            .into(),
                    )
                })?;
                if tree.sha256 != locked.sha256 {
                    return Err(Error::project(
                        format!(
                            "{VENDOR_DIR}/{name}: cannot roll back interrupted sync, contents damaged"
                        )
                        .into(),
                    ));
                }
            }
            write_lock_atomic(root, prev_text)?;
        } else {
            for name in &journal.add {
                let live = vendor.join(name);
                if live.symlink_metadata().is_ok() {
                    materials::remove_tree(&live).map_err(Error::io)?;
                }
            }
            match fs::remove_file(root.join(LOCK_FILE)) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(Error::io(e)),
            }
        }
        if let Some(backup) = &backup_dir {
            materials::remove_tree(backup).map_err(Error::io)?;
        }
        if let Some(stage) = &stage_dir {
            materials::remove_tree(stage).map_err(Error::io)?;
        }
        fs::remove_file(vendor.join(SYNC_JOURNAL)).map_err(Error::io)?;
        File::open(&vendor)
            .and_then(|f| f.sync_all())
            .map_err(Error::io)?;
        return Ok(Vec::new());
    }

    // Step A: move previous live directories out to backup (idempotently).
    if let Some(backup) = &backup_dir {
        if matches!(backup.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound) {
            fs::create_dir(backup).map_err(Error::io)?;
        }
        for name in &journal.replace {
            let live = vendor.join(name);
            let backed = backup.join(name);
            let staged_exists = stage_dir
                .as_ref()
                .is_some_and(|d| d.join(name).symlink_metadata().is_ok());
            if staged_exists
                && live.symlink_metadata().is_ok()
                && backed.symlink_metadata().is_err()
            {
                fs::rename(&live, &backed).map_err(Error::io)?;
            }
        }
        for name in &journal.remove {
            let live = vendor.join(name);
            let backed = backup.join(name);
            if live.symlink_metadata().is_ok() && backed.symlink_metadata().is_err() {
                fs::rename(&live, &backed).map_err(Error::io)?;
            }
        }
    }

    // Step B: move staged directories into live position (idempotently).
    if let Some(stage) = &stage_dir {
        for name in journal.replace.iter().chain(&journal.add) {
            let staged = stage.join(name);
            let live = vendor.join(name);
            if staged.symlink_metadata().is_ok() {
                if live.symlink_metadata().is_ok() {
                    return Err(Error::project(
                        format!("{VENDOR_DIR}/{name}: unexpected path during publication").into(),
                    ));
                }
                fs::rename(&staged, &live).map_err(Error::io)?;
            }
        }
    }
    File::open(&vendor)
        .and_then(|f| f.sync_all())
        .map_err(Error::io)?;

    // Verify live trees match next_lock before publishing lock.
    if let Some(lock) = &next_lock {
        for (name, locked) in &lock.packages {
            let live = vendor.join(name);
            let tree = walk_tree(&live).map_err(|e| {
                Error::project(
                    format!("{VENDOR_DIR}/{name}: verification failed before lock update ({e})")
                        .into(),
                )
            })?;
            if tree.sha256 != locked.sha256 {
                return Err(Error::project(
                    format!(
                        "{VENDOR_DIR}/{name}: digest mismatch before lock update (expected {}, found {})",
                        locked.sha256, tree.sha256
                    )
                    .into(),
                ));
            }
        }
    }

    // Step C: publish or remove autopilot.lock.
    if let Some(next_text) = &journal.next_lock {
        write_lock_atomic(root, next_text)?;
    } else {
        match fs::remove_file(root.join(LOCK_FILE)) {
            Ok(()) => {
                File::open(root)
                    .and_then(|f| f.sync_all())
                    .map_err(Error::io)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::io(e)),
        }
    }

    // Step D: remove backup and staging trees.
    if let Some(backup) = &backup_dir {
        materials::remove_tree(backup).map_err(Error::io)?;
    }
    if let Some(stage) = &stage_dir {
        materials::remove_tree(stage).map_err(Error::io)?;
    }

    // Step E: remove sync journal.
    match fs::remove_file(vendor.join(SYNC_JOURNAL)) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(Error::io(e)),
    }
    File::open(&vendor)
        .and_then(|f| f.sync_all())
        .map_err(Error::io)?;

    Ok(journal.remove.clone())
}

fn cleanup_empty_vendor(root: &Path) -> Result<(), Error> {
    let vendor = root.join(VENDOR_DIR);
    let lock_path = vendor.join(SYNC_LOCK);
    match fs::remove_file(&lock_path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(Error::io(e)),
    }
    // Only removes autopilot.vendor if completely empty; preserves any foreign files.
    let _ = fs::remove_dir(&vendor);
    Ok(())
}

fn recover_if_needed(root: &Path) -> Result<Option<Vec<String>>, Error> {
    if !journal_exists(root)? {
        return Ok(None);
    }
    let _lock = acquire_exclusive_sync_lock(root)?;
    if !journal_exists(root)? {
        return Ok(None);
    }
    let vendor = root.join(VENDOR_DIR);
    let journal_path = vendor.join(SYNC_JOURNAL);
    let text = read_regular_text(&journal_path).map_err(|e| Error::project(e.into()))?;
    let journal: SyncJournal = serde_json::from_str(&text)
        .map_err(|e| Error::project(format!("{VENDOR_DIR}/{SYNC_JOURNAL}: {e}").into()))?;
    let removed = apply_journal(root, &journal)?;
    if journal.next_lock.is_none() {
        cleanup_empty_vendor(root)?;
    }
    Ok(Some(removed))
}

fn cleanup_orphan_temps(root: &Path) {
    let vendor = root.join(VENDOR_DIR);
    let Ok(entries) = fs::read_dir(&vendor) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.starts_with(STAGE_PREFIX) || name.starts_with(BACKUP_PREFIX) {
            let path = entry.path();
            let marker = path.join(".in-use");
            if let Ok(file) = File::open(&marker)
                && matches!(file.try_lock(), Err(fs::TryLockError::WouldBlock))
            {
                continue;
            }
            let _ = materials::remove_tree(&path);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LocalState {
    Missing,
    Intact,
}

fn inspect_local_copies(
    vendor: &Path,
    project: &Project,
    previous_lock: Option<&Lock>,
) -> Result<Map<LocalState>, Error> {
    let mut states = Map::new();
    let vendor_exists = match vendor.symlink_metadata() {
        Ok(meta) if meta.is_dir() => true,
        Ok(_) => {
            return Err(Error::project(
                format!("{VENDOR_DIR}: expected a directory").into(),
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(Error::io(e)),
    };

    if let Some(prev) = previous_lock {
        for (name, locked) in &prev.packages {
            if !vendor_exists {
                states.insert(name.clone(), LocalState::Missing);
                continue;
            }
            let dir = vendor.join(name);
            match dir.symlink_metadata() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    states.insert(name.clone(), LocalState::Missing);
                }
                Err(e) => return Err(Error::io(e)),
                Ok(meta) if !meta.is_dir() => {
                    return Err(Error::project(
                        format!(
                            "{VENDOR_DIR}/{name}: expected a directory matching {LOCK_FILE}. Save or restore it before repeating ap sync."
                        )
                        .into(),
                    ));
                }
                Ok(_) => {
                    let tree = walk_tree(&dir).map_err(|reason| {
                        Error::project(
                            format!(
                                "{VENDOR_DIR}/{name}: local modifications or invalid files ({reason}). Save or restore your changes before repeating ap sync."
                            )
                            .into(),
                        )
                    })?;
                    if tree.sha256 != locked.sha256 {
                        return Err(Error::project(
                            format!(
                                "{VENDOR_DIR}/{name}: local changes or extra files differ from {LOCK_FILE}. Save or restore your changes before repeating ap sync."
                            )
                            .into(),
                        ));
                    }
                    states.insert(name.clone(), LocalState::Intact);
                }
            }
        }
    }

    if vendor_exists {
        for name in project.packages.keys() {
            if previous_lock.is_some_and(|l| l.packages.contains_key(name)) {
                continue;
            }
            let dir = vendor.join(name);
            match dir.symlink_metadata() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(Error::io(e)),
                Ok(_) => {
                    return Err(Error::project(
                        format!(
                            "{VENDOR_DIR}/{name}: unmanaged path already exists and is not recorded in {LOCK_FILE}. Save or move it before repeating ap sync."
                        )
                        .into(),
                    ));
                }
            }
        }
    }

    Ok(states)
}

pub(crate) fn sync(
    root: &Path,
    read_project: impl Fn() -> Result<(String, Map<String>), Error>,
    fetch: impl Fn(&str, &str, FetchTarget<'_>, &Path) -> Result<FetchedPackage, Error>,
    validate_catalog: impl Fn(&Sources) -> Result<(), Error>,
    dry_run: bool,
) -> Result<SyncResult, Error> {
    // A preview reads a finished publication and leaves the repair of an
    // interrupted one to a real sync.
    let (reading, recovered) = if dry_run {
        let reading = open_shared_sync_lock(root)?;
        if journal_exists(root)? {
            return Err(Error::Conflict(msg!(
                "Another package sync was interrupted. Repeat ap sync."
            )));
        }
        (reading, None)
    } else {
        (None, recover_if_needed(root)?)
    };
    let recovered_any = recovered.is_some();

    let (raw_project, workflows) = read_project()?;
    let project = Project::read(&raw_project).map_err(|e| Error::project(e.into()))?;
    let previous = read_lock_if_exists(root)?;

    if project.packages.is_empty() && previous.is_none() {
        return Ok(SyncResult {
            dry_run,
            changed: recovered_any,
            packages: Map::new(),
            previous: Map::new(),
            removed: recovered.unwrap_or_default(),
        });
    }

    let vendor = root.join(VENDOR_DIR);
    let previous_lock_raw = previous.as_ref().map(|(text, _)| text.clone());
    let previous_lock = previous.as_ref().map(|(_, lock)| lock);
    let previous_packages: Map<PackageInfo> = previous_lock
        .into_iter()
        .flat_map(|lock| &lock.packages)
        .map(|(name, locked)| (name.clone(), locked.info()))
        .collect();
    let local_states = inspect_local_copies(&vendor, &project, previous_lock)?;
    // Nobody waits for the network.
    drop(reading);

    let mut stage_guard = StageGuard {
        dir: None,
        _lock: None,
    };
    let mut stage_name = None::<String>;
    let scratch = dry_run
        .then(tempfile::tempdir)
        .transpose()
        .map_err(Error::io)?;
    let mut ensure_stage = || -> Result<PathBuf, Error> {
        if let Some(dir) = &scratch {
            return Ok(dir.path().to_owned());
        }
        if let Some(dir) = &stage_guard.dir {
            return Ok(dir.clone());
        }
        match vendor.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if let Err(e) = fs::create_dir(&vendor)
                    && e.kind() != io::ErrorKind::AlreadyExists
                {
                    return Err(Error::io(e));
                }
            }
            Err(e) => return Err(Error::io(e)),
            Ok(meta) if !meta.is_dir() => {
                return Err(Error::project(
                    format!("{VENDOR_DIR}: expected a directory").into(),
                ));
            }
            Ok(_) => {}
        }
        // Lock .in-use under a neutral prefix before exposing STAGE_PREFIX to orphan cleanup.
        let suffix = unique_suffix()?;
        let init_dir = vendor.join(format!("{INIT_PREFIX}{suffix}"));
        fs::create_dir(&init_dir).map_err(Error::io)?;
        stage_guard.dir = Some(init_dir.clone());
        let marker = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(init_dir.join(".in-use"))
            .map_err(Error::io)?;
        marker.lock().map_err(Error::io)?;
        let name = format!("{STAGE_PREFIX}{suffix}");
        let dir = vendor.join(&name);
        fs::rename(&init_dir, &dir).map_err(Error::io)?;
        stage_name = Some(name);
        stage_guard.dir = Some(dir.clone());
        stage_guard._lock = Some(marker);
        Ok(dir)
    };

    let mut next_locked = Map::<LockedPackage>::new();
    let mut replace = Vec::new();
    let mut add = Vec::new();
    let mut pkg_dirs = Map::<PathBuf>::new();

    for (name, decl) in &project.packages {
        let source_sha256 = receipt::digest(decl.git.as_bytes());
        let rev_kind = parse_rev(decl.rev.as_deref())
            .map_err(|e| Error::project(format!("packages.{name}.{e}").into()))?;
        let prev = previous_lock.and_then(|l| l.packages.get(name));
        let local = local_states.get(name).copied();
        let same_decl = prev.is_some_and(|p| p.source_sha256 == source_sha256 && p.rev == decl.rev);

        if same_decl
            && matches!(rev_kind, PackageRev::Commit(_) | PackageRev::Tag(_))
            && local == Some(LocalState::Intact)
        {
            let locked = prev.unwrap().clone();
            next_locked.insert(name.clone(), locked);
            pkg_dirs.insert(name.clone(), vendor.join(name));
            continue;
        }

        let restoring_pinned = same_decl
            && matches!(rev_kind, PackageRev::Commit(_) | PackageRev::Tag(_))
            && local == Some(LocalState::Missing);

        let target = if restoring_pinned {
            FetchTarget::Commit(&prev.unwrap().commit)
        } else {
            match &rev_kind {
                PackageRev::Head => FetchTarget::Head,
                PackageRev::Branch(r) => FetchTarget::Branch(r),
                PackageRev::Tag(full_ref) => FetchTarget::Tag(full_ref),
                PackageRev::Commit(oid) => FetchTarget::Commit(oid),
            }
        };

        let stage_root = ensure_stage()?;
        let staged_pkg = stage_root.join(name);
        fs::create_dir(&staged_pkg).map_err(Error::io)?;
        let fetched = fetch(name, &decl.git, target, &staged_pkg)?;
        let verified = walk_tree(&staged_pkg)
            .map_err(|e| Error::project(format!("package {name}: {e}").into()))?;
        if verified.sha256 != fetched.sha256 {
            return Err(Error::project(
                format!("package {name}: materialized digest mismatch").into(),
            ));
        }

        if restoring_pinned {
            let pinned = prev.unwrap();
            if fetched.commit != pinned.commit || fetched.sha256 != pinned.sha256 {
                return Err(Error::project(
                    format!(
                        "package {name}: restored commit does not match pinned {LOCK_FILE} (expected {} {}, found {} {})",
                        pinned.commit, pinned.sha256, fetched.commit, fetched.sha256
                    )
                    .into(),
                ));
            }
        }

        let locked = LockedPackage {
            source_sha256,
            commit: fetched.commit,
            sha256: fetched.sha256,
            rev: decl.rev.clone(),
        };

        if local == Some(LocalState::Intact)
            && prev.is_some_and(|p| p.commit == locked.commit && p.sha256 == locked.sha256)
        {
            // Identical files already intact on disk; only lock metadata (e.g. rev) may differ.
            materials::remove_tree(&staged_pkg).map_err(Error::io)?;
            pkg_dirs.insert(name.clone(), vendor.join(name));
        } else {
            if local == Some(LocalState::Intact) {
                replace.push(name.clone());
            } else {
                add.push(name.clone());
            }
            pkg_dirs.insert(name.clone(), staged_pkg);
        }
        next_locked.insert(name.clone(), locked);
    }

    let removed: Vec<String> = previous_lock
        .map(|l| {
            l.packages
                .keys()
                .filter(|name| !project.packages.contains_key(*name))
                .cloned()
                .collect()
        })
        .unwrap_or_default();

    // Validate the complete candidate catalog before taking the publication lock.
    let mut candidate_packages = Map::new();
    for (name, locked) in &next_locked {
        let dir = &pkg_dirs[name];
        let sources = read_package_sources(dir, locked)
            .map_err(|e| Error::project(format!("package {name}: {e}").into()))?;
        candidate_packages.insert(name.clone(), sources);
    }
    let sanitized_project = sanitize_project(&raw_project).map_err(|e| Error::project(e.into()))?;
    let candidate_sources = Sources {
        project: sanitized_project,
        workflows: workflows.clone(),
        packages: candidate_packages,
    };
    validate_catalog(&candidate_sources)?;

    let next_lock_text = if next_locked.is_empty() {
        None
    } else {
        Some(
            format_lock(&Lock {
                format: LOCK_FORMAT,
                packages: next_locked.clone(),
            })
            .map_err(|e| Error::Runtime(e.into()))?,
        )
    };

    let result_packages: Map<PackageInfo> = next_locked
        .iter()
        .map(|(k, v)| (k.clone(), v.info()))
        .collect();

    let lock_changed = next_lock_text != previous_lock_raw;
    let files_changed = !add.is_empty() || !replace.is_empty() || !removed.is_empty();
    if dry_run {
        return Ok(SyncResult {
            dry_run,
            changed: lock_changed || files_changed,
            packages: result_packages,
            previous: previous_packages,
            removed,
        });
    }
    if !lock_changed && !files_changed {
        drop(stage_guard);
        return Ok(SyncResult {
            dry_run,
            changed: recovered_any,
            packages: result_packages,
            previous: previous_packages,
            removed: recovered.unwrap_or_default(),
        });
    }

    // Acquire exclusive lock and re-verify declarations and previous state before publication.
    let _sync_lock = acquire_exclusive_sync_lock(root)?;
    if journal_exists(root)? {
        return Err(Error::Conflict(msg!(
            "Another package sync was interrupted. Repeat ap sync."
        )));
    }
    let (current_raw, _) = read_project()?;
    let current_project = Project::read(&current_raw).map_err(|e| Error::project(e.into()))?;
    if current_project.packages != project.packages {
        return Err(Error::Conflict(msg!(
            "Package declarations in autopilot.toml changed during sync. Repeat ap sync."
        )));
    }
    let current_lock_raw = read_lock_if_exists(root)?.map(|(text, _)| text);
    if current_lock_raw != previous_lock_raw {
        return Err(Error::Conflict(msg!(
            "autopilot.lock changed during sync. Repeat ap sync."
        )));
    }
    let current_states = inspect_local_copies(&vendor, &project, previous_lock)?;
    if current_states != local_states {
        return Err(Error::Conflict(msg!(
            "Installed packages in autopilot.vendor changed during sync. Repeat ap sync."
        )));
    }

    if add.is_empty() && replace.is_empty() {
        stage_guard.clear();
        stage_name = None;
    }
    let backup_name = (!replace.is_empty() || !removed.is_empty())
        .then(|| unique_suffix().map(|s| format!("{BACKUP_PREFIX}{s}")))
        .transpose()?;
    let journal = SyncJournal {
        stage: stage_name,
        backup: backup_name,
        previous_lock: previous_lock_raw,
        next_lock: next_lock_text.clone(),
        replace,
        add,
        remove: removed.clone(),
    };
    write_journal_atomic(&vendor, &journal)?;
    stage_guard.disarm();
    apply_journal(root, &journal)?;
    cleanup_orphan_temps(root);
    if next_lock_text.is_none() {
        cleanup_empty_vendor(root)?;
    }

    let mut all_removed: BTreeSet<String> = recovered.into_iter().flatten().collect();
    all_removed.extend(removed);
    Ok(SyncResult {
        dry_run,
        changed: true,
        packages: result_packages,
        previous: previous_packages,
        removed: all_removed.into_iter().collect(),
    })
}
