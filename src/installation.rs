use std::env;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Error, Seek, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use serde_json::Value;

use crate::app::receipt::is_digest;
use crate::app::{Build, FORMAT, materials};
use crate::message::{Message, msg};

const REPOSITORY: &str = "AlexanderGureev/autopilot";
const STABLE: &str =
    "https://github.com/AlexanderGureev/autopilot/releases/latest/download/install.sh";
const NIGHTLY: &str = "https://alexandergureev.github.io/autopilot/nightly.sh";
const HANDOFF_PREFIX: &str = ".pin-";
const STAGE_PREFIX: &str = ".stage-";
const RETIRE_PREFIX: &str = ".retire-";
const HANDOFF_GRACE: Duration = Duration::from_secs(60);

fn version(text: &str) -> io::Result<(&'static str, [u64; 3])> {
    Build::parse_version(text)
        .ok_or_else(|| Error::from(msg!("Invalid version {text}", text = format!("{text:?}"))))
}

fn versions() -> io::Result<PathBuf> {
    crate::app::local("share/autopilot/versions")
}

fn destination() -> io::Result<PathBuf> {
    Ok(crate::app::local("bin")?.join("autopilot"))
}

fn folder(build: &Build) -> io::Result<PathBuf> {
    version(&build.version)?;
    if !is_digest(&build.sha256) {
        return Err(Error::from(msg!("Wrong SHA-256")));
    }

    Ok(versions()?.join(format!("{}-{}", build.version, build.sha256)))
}

fn publication() -> io::Result<File> {
    let dir = versions()?;
    let lock = File::open(dir)?;
    lock.lock()?;
    Ok(lock)
}

fn regular(path: &Path) -> io::Result<File> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() {
        return Err(Error::from(msg!(
            "{path} has to be a regular file",
            path = path.display()
        )));
    }
    File::open(path)
}

pub(crate) struct Binary {
    pub build: Build,
    pub path: PathBuf,
    _lease: File,
}

impl Binary {
    fn new(build: Build, path: PathBuf, lease: File) -> Self {
        Self {
            build,
            path,
            _lease: lease,
        }
    }

    pub fn executable(&self) -> io::Result<&Path> {
        if !self.path.symlink_metadata()?.is_file() {
            return Err(Error::from(msg!("The binary is missing or damaged")));
        }
        rustix::fs::access(&self.path, rustix::fs::Access::EXEC_OK)?;
        Ok(&self.path)
    }
}

fn marker(dir: &Path) -> io::Result<Build> {
    if !dir.symlink_metadata()?.is_dir() {
        return Err(Error::from(msg!("The build directory was replaced")));
    }
    Ok(serde_json::from_reader(regular(&dir.join("owner"))?)?)
}

fn owner(dir: &Path) -> io::Result<Build> {
    let build = marker(dir)?;
    if dir != folder(&build)? {
        return Err(Error::from(msg!(
            "The build directory belongs to something else"
        )));
    }
    Ok(build)
}

pub(crate) fn open(build: &Build) -> io::Result<Binary> {
    let binary = lease(build)?;
    binary.executable()?;
    Ok(binary)
}

fn lease(build: &Build) -> io::Result<Binary> {
    let dir = folder(build)?;
    if owner(&dir)? != *build {
        return Err(Error::from(msg!("Unknown build")));
    }
    let path = dir.join("autopilot");
    let file = regular(&path)?;
    file.lock_shared()?;
    let actual = materials::copy(&file, io::sink())?;
    if actual != build.sha256 {
        return Err(Error::from(msg!(
            "The binary SHA-256 does not match the pinned build (found {actual})",
            actual
        )));
    }
    Ok(Binary::new(build.clone(), path, file))
}

fn prepare(source: &File, release: &str) -> io::Result<(Build, File)> {
    let build = Build {
        version: release.into(),
        sha256: materials::copy(source, io::sink())?,
    };
    crate::app::environment::Kit::resolve()
        .and_then(|kit| kit.bind())
        .map_err(Error::from)?;
    fs::create_dir_all(versions()?)?;
    Ok((build, publication()?))
}

// Keep the publication lock from prepare until the directory and any
// selection link have been published. Reuse only an intact copy.
fn save(mut source: &File, build: &Build) -> io::Result<Binary> {
    let dir = folder(build)?;
    if !dir.try_exists()? {
        let stage = tempfile::Builder::new()
            .prefix(STAGE_PREFIX)
            .tempdir_in(versions()?)?;
        let path = stage.path().join("autopilot");
        source.rewind()?;
        io::copy(&mut source, &mut File::create_new(&path)?)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o555))?;
        let copy = File::open(path)?;
        if materials::copy(&copy, io::sink())? != build.sha256 {
            return Err(Error::from(msg!("The build changed while it was copied")));
        }
        copy.sync_all()?;

        let mut marker = File::create_new(stage.path().join("owner"))?;
        marker.write_all(&serde_json::to_vec(build)?)?;
        marker.sync_all()?;
        File::open(stage.path())?.sync_all()?;
        fs::rename(stage.path(), &dir)?;
        File::open(versions()?)?.sync_all()?;
    }

    open(build)
}

pub(crate) enum Invocation {
    Managed(Binary),
    Local(File),
    Damaged(Message),
}

impl Invocation {
    pub fn identity(&self) -> io::Result<Build> {
        match self {
            Self::Managed(binary) => Ok(binary.build.clone()),
            Self::Damaged(reason) => Err(reason.clone().into()),
            Self::Local(file) => {
                let sha256 = materials::copy(file, io::sink())?;
                Seek::rewind(&mut &*file)?;
                Ok(Build {
                    version: env!("CARGO_PKG_VERSION").into(),
                    sha256,
                })
            }
        }
    }

    pub fn binary(&self) -> Option<&Binary> {
        match self {
            Self::Managed(binary) => Some(binary),
            Self::Local(_) | Self::Damaged(_) => None,
        }
    }
}

pub(crate) fn pin(source: &File) -> io::Result<(Binary, String)> {
    let (build, _guard) = prepare(source, env!("CARGO_PKG_VERSION"))?;
    let binary = save(source, &build)?;
    let mut marker = tempfile::Builder::new()
        .prefix(HANDOFF_PREFIX)
        .tempfile_in(versions()?)?;
    marker.write_all(&serde_json::to_vec(&binary.build)?)?;
    marker.as_file().sync_all()?;
    let (_, path) = marker.keep().map_err(|e| e.error)?;
    let name = path
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(|| Error::other("invalid handoff marker"))?
        .to_owned();
    Ok((binary, name))
}

pub(crate) fn release_handoff(name: &str) {
    if !name.starts_with(HANDOFF_PREFIX) || name.contains('/') || name.contains('\\') {
        return;
    }
    if let Ok(versions) = versions() {
        let _ = fs::remove_file(versions.join(name));
    }
}

pub(crate) fn running() -> io::Result<Invocation> {
    let path = env::current_exe()?.canonicalize()?;
    if env::var_os("HOME").is_some()
        && let Some(dir) = path.parent()
        && dir.parent() == Some(versions()?.as_path())
    {
        let verified = || -> io::Result<Binary> {
            let build = owner(dir)?;
            if build.version != env!("CARGO_PKG_VERSION") || path != dir.join("autopilot") {
                return Err(Error::from(msg!(
                    "The version of the executable has changed"
                )));
            }
            lease(&build)
        };
        return Ok(match verified() {
            Ok(binary) => Invocation::Managed(binary),
            Err(error) => Invocation::Damaged(Message::from(error)),
        });
    }

    // Keep the original inode even if Cargo or a symlink changes while
    // discovering the scope. Copy it only on a first saving operation.
    Ok(Invocation::Local(File::open(path)?))
}

fn selected() -> io::Result<Binary> {
    let path = fs::read_link(destination()?)?;
    let root = versions()?;
    let dir = path
        .parent()
        .filter(|p| p.parent() == Some(&root))
        .ok_or_else(|| Error::from(msg!("The autopilot link is not ours")))?;
    let binary = open(&owner(dir)?)?;
    if binary.path != path {
        return Err(Error::from(msg!("The autopilot link is not ours")));
    }
    Ok(binary)
}

pub(crate) fn managed() -> Result<Binary, Message> {
    let check = || -> io::Result<Binary> {
        let dest = destination()?;
        let short = dest.with_file_name("ap");
        let name = PathBuf::from(env::args_os().next().unwrap());
        let path = if name.components().count() == 1 {
            env::split_paths(&env::var_os("PATH").unwrap_or_default())
                .map(|d| d.join(&name))
                .find(|p| p.is_file() && rustix::fs::access(p, rustix::fs::Access::EXEC_OK).is_ok())
                .unwrap_or(name)
        } else {
            std::path::absolute(name)?
        };

        let path = path
            .parent()
            .unwrap_or(Path::new("."))
            .canonicalize()?
            .join(
                path.file_name()
                    .ok_or_else(|| Error::from(msg!("unknown CLI path")))?,
            );
        if path != dest && (path != short || fs::read_link(&short)? != Path::new("autopilot")) {
            return Err(Error::from(msg!("a copy or a foreign link was called")));
        }
        let current = selected()?;
        if current.path != env::current_exe()?.canonicalize()?
            || current.build.version != env!("CARGO_PKG_VERSION")
        {
            return Err(Error::from(msg!("the current build has changed")));
        }
        Ok(current)
    };

    check().map_err(|e| {
        msg!(
            "update works only for the installation in ~/.local/bin/autopilot ({error})",
            error = Message::from(e)
        )
    })
}

fn check_candidate(path: &Path, release: &str) -> io::Result<()> {
    let channel = version(release)?.0;
    let probe = Command::new(path)
        .args(["get", "status", "--json"])
        .env_clear()
        .current_dir("/")
        .output()
        .map_err(|e| {
            Error::from(msg!(
                "Compatibility check failed for {channel} release {release}: {error}",
                channel,
                release,
                error = Message::from(e)
            ))
        })?;
    if !probe.status.success() {
        return Err(Error::from(msg!(
            "Compatibility check failed for {channel} release {release} (get status --json exited with {status})",
            channel,
            release,
            status = probe.status
        )));
    }

    let invalid = || {
        Error::from(msg!(
            "Compatibility check failed for {channel} release {release}: invalid get status --json reply",
            channel,
            release
        ))
    };
    let reply: Value = serde_json::from_slice(&probe.stdout).map_err(|_| invalid())?;
    let obj = reply.as_object().ok_or_else(invalid)?;
    if obj.contains_key("error")
        || obj.get("version").and_then(Value::as_u64) != Some(u64::from(crate::app::JSON_VERSION))
        || obj.get("command").and_then(Value::as_str) != Some("get")
        || !obj
            .keys()
            .all(|k| matches!(k.as_str(), "version" | "command" | "data"))
    {
        return Err(invalid());
    }
    let found = obj
        .get("data")
        .and_then(Value::as_object)
        .and_then(|data| data.get("storageVersion"))
        .and_then(Value::as_u64)
        .ok_or_else(invalid)?;
    if found != u64::from(FORMAT) {
        return Err(Error::from(msg!(
            "The {channel} release {release} uses storage format {found}, expected {format}",
            channel,
            release,
            found,
            format = FORMAT
        )));
    }
    Ok(())
}

fn install(path: &Path, release: &str, previous: Option<&Build>) -> io::Result<(Build, bool)> {
    check_candidate(path, release)?;

    let dest = destination()?;
    let replace = dest.is_symlink();
    if !replace && (previous.is_some() || dest.try_exists()?) {
        return Err(Error::from(msg!(
            "{path} has to be a managed link. Keep the previous installation elsewhere.",
            path = dest.display()
        )));
    }
    if replace && !versions()?.try_exists()? {
        return Err(Error::from(msg!("The autopilot link is not ours")));
    }

    let source = File::open(path)?;
    let (build, _guard) = prepare(&source, release)?;
    let bin = dest.parent().unwrap();
    fs::create_dir_all(bin)?;

    if replace {
        let current = selected()?;
        let (channel, order) = version(&current.build.version)?;
        let (target, next) = version(release)?;
        if previous.is_some_and(|initial| initial != &current.build) && channel != target {
            return Err(Error::from(msg!(
                "Another command switched the channel, check --version"
            )));
        }

        if current.build.version == release && current.build.sha256 != build.sha256 {
            return Err(Error::from(msg!(
                "Version {release} is already installed with another SHA-256. Check the source and the build.",
                release
            )));
        }
        if channel == target && next <= order {
            return Ok((current.build, false));
        }
    }

    let candidate = save(&source, &build)?;
    if replace {
        let staging = tempfile::tempdir_in(bin)?;
        let link = staging.path().join("autopilot");
        symlink(&candidate.path, &link)?;
        fs::rename(link, dest)?;
    } else {
        // Do not overwrite a file created concurrently by another program.
        symlink(&candidate.path, dest)?;
    }
    Ok((candidate.build, true))
}

pub(crate) fn bootstrap(tag: &str) -> io::Result<()> {
    let release = env!("CARGO_PKG_VERSION");
    if tag != format!("v{release}") {
        return Err(Error::from(msg!("Invalid installation request")));
    }

    install(&env::current_exe()?, release, None)?;
    Ok(())
}

fn platform() -> io::Result<&'static str> {
    match (env::consts::OS, env::consts::ARCH) {
        ("macos", "aarch64") => Ok("macos-arm64"),
        ("macos", "x86_64") => Ok("macos-x86_64"),
        ("linux", "aarch64") => Ok("linux-arm64"),
        ("linux", "x86_64") => Ok("linux-x86_64"),
        (os, arch) => Err(Error::from(msg!(
            "There is no Autopilot build for {os}-{arch}",
            os,
            arch
        ))),
    }
}

fn isolated(program: impl AsRef<OsStr>, dir: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .envs(crate::app::environment::network())
        .current_dir(dir)
        .stdin(Stdio::null())
        .env("PATH", env::var_os("PATH").unwrap_or_default());
    cmd
}

fn download(url: &str, dest: &Path, tmp: &Path) -> io::Result<()> {
    let reply = isolated("curl", tmp)
        .args([
            "-qfsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "10",
            "--max-time",
            "120",
            "--output",
        ])
        .arg(dest)
        .args(["--write-out", "%{url_effective}", url])
        .output()?;
    if !reply.status.success() {
        return Err(Error::other(format!(
            "({}): {}",
            reply.status,
            String::from_utf8_lossy(&reply.stderr).trim()
        )));
    }

    let effective = String::from_utf8(reply.stdout)
        .map_err(|_| Error::from(msg!("The Autopilot download address is not allowed")))?;
    let allowed = effective == url
        || effective.starts_with("https://release-assets.githubusercontent.com/")
        || effective.starts_with("https://objects.githubusercontent.com/");
    if !allowed {
        return Err(Error::from(msg!(
            "The Autopilot download address is not allowed"
        )));
    }
    Ok(())
}

// Channel installers are parsed as data; only fixed local commands run.
fn channel_release(script: &str, channel: &str, archive: &str) -> io::Result<(String, String)> {
    let invalid = || Error::from(msg!("The channel reply is incomplete or invalid"));
    let prefix = format!("url=\"https://github.com/{REPOSITORY}/releases/download/v");
    let mut tags = script
        .lines()
        .filter_map(|s| s.trim().strip_prefix(&prefix)?.strip_suffix("/$archive\""));
    let release = tags.next().ok_or_else(invalid)?;
    if tags.next().is_some()
        || version(release)?.0 != channel
        || !script.ends_with("\ninstall_autopilot\n")
    {
        return Err(invalid());
    }

    let suffix = format!("  {archive}");
    let mut expected = None;
    for os in ["macos", "linux"] {
        for arch in ["arm64", "x86_64"] {
            let item = format!("  autopilot-{os}-{arch}.tar.gz");
            let mut lines = script.lines().filter(|line| line.ends_with(&item));
            if let Some(line) = lines.next() {
                let hash = line.strip_suffix(&item).unwrap();
                if lines.next().is_some() || !is_digest(hash) {
                    return Err(invalid());
                }
                if item == suffix {
                    expected = Some(hash.to_owned());
                }
            }
        }
    }

    let expected = expected.ok_or_else(|| {
        Error::from(msg!(
            "Autopilot {release} has no build for this system ({archive})",
            release,
            archive
        ))
    })?;
    Ok((release.into(), expected))
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Update {
    pub channel: String,
    pub previous_version: String,
    pub version: String,
    pub changed: bool,
}

pub(crate) fn update(current: Binary, requested: Option<&str>) -> io::Result<Update> {
    let previous = &current.build;
    let channel = requested.unwrap_or(version(&previous.version)?.0);
    let url = if channel == "nightly" {
        NIGHTLY
    } else {
        STABLE
    };
    let archive = format!("autopilot-{}.tar.gz", platform()?);
    let tmp = tempfile::tempdir()?;

    let channel_file = tmp.path().join("channel");
    download(url, &channel_file, tmp.path()).map_err(|e| {
        msg!(
            "Could not download {name}: {error}",
            name = channel,
            error = Message::from(e)
        )
    })?;

    let (release, expected) =
        channel_release(&fs::read_to_string(&channel_file)?, channel, &archive)?;
    let archive_url =
        format!("https://github.com/{REPOSITORY}/releases/download/v{release}/{archive}");
    let archive_path = tmp.path().join(&archive);
    download(&archive_url, &archive_path, tmp.path()).map_err(|e| {
        msg!(
            "Could not download {name}: {error}",
            name = &archive,
            error = Message::from(e)
        )
    })?;

    let actual = materials::copy(File::open(&archive_path)?, io::sink())?;
    if actual != expected {
        return Err(Error::from(msg!(
            "SHA-256 check failed for {archive}",
            archive
        )));
    }

    let binary_path = tmp.path().join("autopilot");
    let out = File::create_new(&binary_path)?;
    let extract = isolated("tar", tmp.path())
        .arg("-xOzf")
        .arg(&archive_path)
        .arg("autopilot")
        .stdout(Stdio::from(out))
        .stderr(Stdio::piped())
        .spawn()?
        .wait_with_output()?;
    if !extract.status.success() {
        return Err(Error::from(msg!(
            "Could not unpack {release}: {output}",
            release,
            output = String::from_utf8_lossy(&extract.stderr).trim()
        )));
    }

    fs::set_permissions(&binary_path, fs::Permissions::from_mode(0o755))?;
    let check = isolated(&binary_path, tmp.path())
        .arg("--version")
        .output()?;
    if !check.status.success() || check.stdout != format!("autopilot {release}\n").as_bytes() {
        return Err(Error::from(msg!(
            "The CLI version does not match tag v{release}",
            release
        )));
    }

    let (active, changed) = install(&binary_path, &release, Some(previous))?;
    Ok(Update {
        channel: channel.into(),
        previous_version: previous.version.clone(),
        version: active.version,
        changed,
    })
}

fn handoff_build(path: &Path, preview: bool) -> io::Result<Option<Build>> {
    let file = match regular(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let modified = file.metadata()?.modified()?;
    let expired = SystemTime::now()
        .duration_since(modified)
        .is_ok_and(|age| age >= HANDOFF_GRACE);
    if expired {
        if !preview {
            let _ = fs::remove_file(path);
        }
        return Ok(None);
    }
    Ok(Some(serde_json::from_reader(file)?))
}

fn idle(
    dir: &Path,
    active: Option<&Build>,
    protected: &std::collections::BTreeSet<Build>,
) -> io::Result<Option<Binary>> {
    let build = owner(dir)?;
    if Some(&build) == active || protected.contains(&build) {
        return Ok(None);
    }

    let path = dir.join("autopilot");
    let file = regular(&path)?;
    match file.try_lock() {
        Err(fs::TryLockError::WouldBlock) => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(()) => {}
    }

    let binary = Binary::new(build, path, file);
    binary.executable()?;
    Ok(Some(binary))
}

fn retire(binary: &Binary, versions: &Path, preview: bool) -> io::Result<()> {
    let check = |dir: &Path| -> io::Result<()> {
        if marker(dir)? != binary.build || !dir.join("autopilot").symlink_metadata()?.is_file() {
            return Err(Error::from(msg!("the build was replaced during cleaning")));
        }

        for entry in fs::read_dir(dir)? {
            let name = entry?.file_name();
            if name != "owner" && name != "autopilot" {
                return Err(Error::from(msg!("foreign files")));
            }
        }
        Ok(())
    };

    // Reading the index can block. Check the contents afterwards, then
    // withdraw the directory atomically and never delete it recursively.
    let dir = binary.path.parent().unwrap();
    check(dir)?;
    if preview {
        return Ok(());
    }

    let trash = tempfile::Builder::new()
        .prefix(RETIRE_PREFIX)
        .tempdir_in(versions)?;
    fs::rename(dir, trash.path())?;
    let retired = trash.keep();

    check(&retired)?;
    fs::remove_file(retired.join("autopilot"))?;
    fs::remove_file(retired.join("owner"))?;
    fs::remove_dir(retired)
}

// The lock of the publication is ours, so nobody is filling or emptying such a
// directory now. It holds at most the two files of an interrupted command.
fn discard(dir: &Path) -> io::Result<()> {
    if !dir.symlink_metadata()?.is_dir() {
        return Err(Error::from(msg!("The build directory was replaced")));
    }
    for name in ["autopilot", "owner"] {
        match fs::remove_file(dir.join(name)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    fs::remove_dir(dir)
}

fn kept(path: &Path, error: Error) -> Message {
    msg!(
        "{path} is kept: {error}. Repeat ap update",
        path = path.display(),
        error = Message::from(error)
    )
}

pub(crate) fn collect(
    preview: bool,
    warn: impl Fn(&Message),
    references: impl FnOnce() -> Result<std::collections::BTreeSet<Build>, Message>,
) -> io::Result<Vec<Build>> {
    let versions = versions()?;
    if !versions.try_exists()? {
        return Ok(Vec::new());
    }
    let _guard = publication()?;
    let active = match destination()?.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
        Ok(_) => Some(selected()?),
    };
    let mut entries = Vec::new();
    let mut protected = std::collections::BTreeSet::new();
    for item in fs::read_dir(&versions)? {
        let entry = item?;
        let path = entry.path();
        let name = entry.file_name();
        let begins = |prefix: &str| name.to_str().is_some_and(|name| name.starts_with(prefix));
        if begins(STAGE_PREFIX) || begins(RETIRE_PREFIX) {
            if !preview && let Err(e) = discard(&path) {
                warn(&kept(&path, e));
            }
        } else if begins(HANDOFF_PREFIX) {
            match handoff_build(&path, preview) {
                Ok(Some(build)) => {
                    protected.insert(build);
                }
                Ok(None) => {}
                Err(e) => warn(&kept(&path, e)),
            }
        } else {
            entries.push(path);
        }
    }

    let mut candidates = Vec::new();
    for dir in entries {
        match idle(&dir, active.as_ref().map(|b| &b.build), &protected) {
            Ok(Some(binary)) => candidates.push(binary),
            Ok(None) => {}
            Err(e) => warn(&kept(&dir, e)),
        }
    }

    // A first append holds a shared lock until after commit. Take our
    // exclusive locks BEFORE reading the index so that no pin can be missed.
    let retained = references()?;
    let mut freed = Vec::new();
    for candidate in candidates {
        if retained.contains(&candidate.build) {
            continue;
        }
        match retire(&candidate, &versions, preview) {
            Ok(()) => freed.push(candidate.build),
            Err(e) => warn(&msg!(
                "Could not clean {path}: {error}. Repeat ap update",
                path = candidate.path.display(),
                error = Message::from(e)
            )),
        }
    }

    freed.sort();
    Ok(freed)
}
