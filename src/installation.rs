use std::env;
use std::fs::{self, File};
use std::io::{self, Error, Seek, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

use crate::app::{Build, FORMAT, materials};

const REPOSITORY: &str = "AlexanderGureev/autopilot";
const STABLE: &str =
    "https://github.com/AlexanderGureev/autopilot/releases/latest/download/install.sh";
const NIGHTLY: &str = "https://alexandergureev.github.io/autopilot/nightly.sh";
const INSTALLER: &str = include_str!("../tools/install.sh.in");

fn version(text: &str) -> io::Result<(&'static str, [u64; 3])> {
    let invalid = || Error::other(format!("Некорректная версия {text:?}"));
    let number = |s: &str| {
        s.parse::<u64>()
            .ok()
            .filter(|n| n.to_string() == s)
            .ok_or_else(invalid)
    };

    if let Some((base, n)) = text.split_once("-nightly.") {
        let n = number(n)?;
        if n == 0 || version(base)?.0 != "stable" {
            return Err(invalid());
        }
        return Ok(("nightly", [n, 0, 0]));
    }

    let mut parts = text.split('.');
    let mut triple = [0; 3];
    for part in &mut triple {
        *part = number(parts.next().ok_or_else(invalid)?)?;
    }
    if parts.next().is_some() {
        return Err(invalid());
    }
    Ok(("stable", triple))
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn versions() -> io::Result<PathBuf> {
    crate::app::local("share/autopilot/versions")
}

fn destination() -> io::Result<PathBuf> {
    Ok(crate::app::local("bin")?.join("autopilot"))
}

fn folder(build: &Build) -> io::Result<PathBuf> {
    version(&build.version)?;
    if !valid_hash(&build.sha256) {
        return Err(Error::other("Неверная SHA-256"));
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
    let file = File::options()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;

    if !meta.is_file() || meta.nlink() != 1 {
        return Err(Error::other(format!(
            "Ожидался отдельный файл {}",
            path.display()
        )));
    }
    Ok(file)
}

pub(crate) struct Binary {
    pub build: Build,
    pub path: PathBuf,
    pub file: File,
    verified: (u64, u64, i64, i64),
}

fn identity(meta: &fs::Metadata) -> (u64, u64, i64, i64) {
    (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec())
}

impl Binary {
    fn verify(build: Build, path: PathBuf, file: File) -> io::Result<Self> {
        let meta = file.metadata()?;
        if materials::copy(&file, io::sink())? != build.sha256 {
            return Err(Error::other("Бинарник отсутствует или повреждён"));
        }

        let binary = Self {
            build,
            path,
            file,
            verified: identity(&meta),
        };
        binary.executable()?;
        Ok(binary)
    }

    // A shared lock protects the open inode from collection. Before each
    // exec, also confirm that the name still denotes the verified file.
    pub fn executable(&self) -> io::Result<&Path> {
        if identity(&self.path.symlink_metadata()?) != self.verified {
            return Err(Error::other("Исполняемый файл сборки изменился"));
        }
        rustix::fs::access(&self.path, rustix::fs::Access::EXEC_OK)?;
        Ok(&self.path)
    }
}

fn marker(dir: &Path) -> io::Result<Build> {
    if !dir.symlink_metadata()?.is_dir() {
        return Err(Error::other("Подмена каталога сборки"));
    }
    Ok(serde_json::from_reader(regular(&dir.join("owner"))?)?)
}

fn owner(dir: &Path) -> io::Result<Build> {
    let build = marker(dir)?;
    if dir != folder(&build)? {
        return Err(Error::other("Чужой каталог сборки"));
    }
    Ok(build)
}

pub(crate) fn open(build: &Build) -> io::Result<Binary> {
    let dir = folder(build)?;
    if owner(&dir)? != *build {
        return Err(Error::other("Неизвестная сборка"));
    }
    let path = dir.join("autopilot");
    let file = regular(&path)?;
    file.lock_shared()?;
    Binary::verify(build.clone(), path, file)
}

fn prepare(source: &File, release: &str) -> io::Result<(Build, File)> {
    let build = Build {
        version: release.into(),
        sha256: materials::copy(source, io::sink())?,
    };
    fs::create_dir_all(versions()?)?;
    Ok((build, publication()?))
}

// Keep the publication lock from prepare until the directory and any
// selection link have been published. Reuse only an intact copy.
fn save(mut source: &File, build: &Build) -> io::Result<Binary> {
    let dir = folder(build)?;
    if !dir.try_exists()? {
        let stage = tempfile::Builder::new()
            .prefix(".stage-")
            .tempdir_in(versions()?)?;
        let path = stage.path().join("autopilot");
        source.rewind()?;
        io::copy(&mut source, &mut File::create_new(&path)?)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o555))?;
        let copy = File::open(path)?;
        if materials::copy(&copy, io::sink())? != build.sha256 {
            return Err(Error::other("Сборка изменилась во время копирования"));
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
}

impl Invocation {
    pub fn binary(&self) -> Option<&Binary> {
        match self {
            Self::Managed(binary) => Some(binary),
            Self::Local(_) => None,
        }
    }
}

pub(crate) fn pin(source: &File) -> io::Result<Binary> {
    let (build, _guard) = prepare(source, env!("CARGO_PKG_VERSION"))?;
    save(source, &build)
}

pub(crate) fn running() -> io::Result<Invocation> {
    let path = env::current_exe()?.canonicalize()?;
    if env::var_os("HOME").is_some()
        && let Some(dir) = path.parent()
        && dir.parent() == Some(versions()?.as_path())
    {
        let build = owner(dir)?;
        if build.version != env!("CARGO_PKG_VERSION") || path != dir.join("autopilot") {
            return Err(Error::other("Версия исполняемого файла изменилась"));
        }
        return open(&build).map(Invocation::Managed);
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
        .ok_or_else(|| Error::other("Посторонняя ссылка autopilot"))?;
    let binary = open(&owner(dir)?)?;
    if binary.path != path {
        return Err(Error::other("Посторонняя ссылка autopilot"));
    }
    Ok(binary)
}

pub(crate) fn managed() -> Result<Binary, String> {
    let check = || -> io::Result<Binary> {
        let dest = destination()?;
        let short = dest.with_file_name("ap");
        let name = PathBuf::from(env::args_os().next().unwrap());
        let path = if name.components().count() == 1 {
            env::split_paths(&env::var_os("PATH").unwrap_or_default())
                .map(|d| d.join(&name))
                .find(|p| p.is_file())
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
                    .ok_or_else(|| Error::other("неизвестный путь CLI"))?,
            );
        if path != dest && (path != short || fs::read_link(&short)? != Path::new("autopilot")) {
            return Err(Error::other("вызвана копия или посторонняя ссылка"));
        }
        let current = selected()?;
        if current.path != env::current_exe()?.canonicalize()?
            || current.build.version != env!("CARGO_PKG_VERSION")
        {
            return Err(Error::other("текущая сборка изменилась"));
        }
        Ok(current)
    };

    check().map_err(|e| format!("update доступен только в установке ~/.local/bin/autopilot ({e})"))
}

fn install(path: &Path, release: &str, previous: Option<&Build>) -> io::Result<(Build, bool)> {
    let probe = Command::new(path)
        .args(["get", "status", "--json"])
        .env_clear()
        .current_dir("/")
        .output()?;
    let data: Value = serde_json::from_slice(&probe.stdout).unwrap_or(Value::Null);
    if !probe.status.success()
        || data["version"] != crate::app::JSON_VERSION
        || data["command"] != "get"
        || data["data"]["storageVersion"] != FORMAT
    {
        return Err(Error::other(format!(
            "Дождитесь выпуска {} с форматом хранилища {FORMAT}",
            version(release)?.0
        )));
    }

    let source = File::open(path)?;
    let (build, _guard) = prepare(&source, release)?;
    let dest = destination()?;
    let bin = dest.parent().unwrap();
    fs::create_dir_all(bin)?;

    let replace = dest.is_symlink();
    if replace {
        let current = selected()?;
        let (channel, order) = version(&current.build.version)?;
        let (target, next) = version(release)?;
        if previous.is_some_and(|initial| initial != &current.build) && channel != target {
            return Err(Error::other(
                "Другая команда сменила канал, проверьте --version",
            ));
        }

        if current.build.version == release && current.build.sha256 != build.sha256 {
            return Err(Error::other(format!(
                "Версия {release} уже установлена с другим SHA-256. Сверьте источник и сборку."
            )));
        }
        if channel == target && next <= order {
            return Ok((current.build, false));
        }
    } else if previous.is_some() || dest.try_exists()? {
        return Err(Error::other(format!(
            "Ожидалась управляемая ссылка {}. Сохраните прежнюю установку отдельно.",
            dest.display()
        )));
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
        return Err(Error::other("Неверный запрос установки"));
    }

    install(&env::current_exe()?, release, None)?;
    Ok(())
}

// Channel installers are data. Only the local, compiled-in download and
// verification function runs, with canonical numbers and known filenames.
fn preparation(script: &str, channel: &str) -> io::Result<(String, String)> {
    let invalid = || Error::other("Неполный или неверный ответ канала");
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

    let mut sums = Vec::new();
    for os in ["macos", "linux"] {
        for arch in ["arm64", "x86_64"] {
            let suffix = format!("  autopilot-{os}-{arch}.tar.gz");
            let mut lines = script.lines().filter(|line| line.ends_with(&suffix));
            if let Some(line) = lines.next() {
                if lines.next().is_some() || !valid_hash(line.strip_suffix(&suffix).unwrap()) {
                    return Err(invalid());
                }
                sums.push(line);
            }
        }
    }
    let (local, _) = INSTALLER.split_once("\ninstall_autopilot() {").unwrap();
    let prepare = local
        .replace("@REPOSITORY@", REPOSITORY)
        .replace("@TAG@", &format!("v{release}"))
        .replace("@SHA256SUMS@", &sums.join("\n"));
    Ok((
        release.into(),
        format!("{prepare}\ntmp=$PWD\nprepare_autopilot"),
    ))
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
    let tmp = tempfile::tempdir()?;
    let isolated = |program: &str| {
        let mut cmd = Command::new(program);
        cmd.env_clear()
            .current_dir(tmp.path())
            .stdin(Stdio::null())
            .env("PATH", env::var_os("PATH").unwrap_or_default());
        cmd
    };

    let (download, _) = INSTALLER.split_once("\nprepare_autopilot() {").unwrap();
    let reply = isolated("/bin/sh")
        .args([
            "-c",
            &format!("{download}\ndownload_autopilot \"$1\" \"$PWD/channel\""),
            "update",
            url,
        ])
        .output()?;
    if !reply.status.success() {
        return Err(Error::other(format!(
            "Не удалось загрузить {channel} ({}): {}",
            reply.status,
            String::from_utf8_lossy(&reply.stderr)
        )));
    }

    let (release, script) = preparation(&fs::read_to_string(tmp.path().join("channel"))?, channel)?;
    let result = isolated("/bin/sh").args(["-c", &script]).output()?;
    if !result.status.success() {
        return Err(Error::other(format!(
            "Ошибка установки {release}. Требуется выпуск {channel} формата {FORMAT}. {}",
            String::from_utf8_lossy(&result.stderr)
        )));
    }

    let (active, changed) = install(&tmp.path().join("autopilot"), &release, Some(previous))?;
    Ok(Update {
        channel: channel.into(),
        previous_version: previous.version.clone(),
        version: active.version,
        changed,
    })
}

fn idle(dir: &Path, active: Option<&Build>) -> io::Result<Option<Binary>> {
    let build = owner(dir)?;
    if Some(&build) == active {
        return Ok(None);
    }

    let path = dir.join("autopilot");
    let file = regular(&path)?;
    match file.try_lock() {
        Err(fs::TryLockError::WouldBlock) => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(()) => {}
    }

    Binary::verify(build, path, file).map(Some)
}

fn retire(binary: &Binary, versions: &Path, preview: bool) -> io::Result<()> {
    let check = |dir: &Path| -> io::Result<()> {
        if marker(dir)? != binary.build
            || identity(&dir.join("autopilot").symlink_metadata()?) != binary.verified
        {
            return Err(Error::other("подмена сборки при очистке"));
        }

        for entry in fs::read_dir(dir)? {
            let name = entry?.file_name();
            if name != "owner" && name != "autopilot" {
                return Err(Error::other("посторонние файлы"));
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
        .prefix(".retire-")
        .tempdir_in(versions)?;
    fs::rename(dir, trash.path())?;
    let retired = trash.keep();

    check(&retired)?;
    fs::remove_file(retired.join("autopilot"))?;
    fs::remove_file(retired.join("owner"))?;
    fs::remove_dir(retired)
}

pub(crate) fn collect(
    preview: bool,
    references: impl FnOnce() -> Result<std::collections::BTreeSet<Build>, String>,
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
    let mut candidates = Vec::new();
    for item in fs::read_dir(&versions)? {
        let dir = item?.path();
        match idle(&dir, active.as_ref().map(|b| &b.build)) {
            Ok(Some(binary)) => candidates.push(binary),
            Ok(None) => {}
            Err(e) => crate::app::diagnostic(format_args!(
                "Сохранён {}: {e}. Повторите ap update",
                dir.display()
            )),
        }
    }

    // A first append holds a shared lock until after commit. Take our
    // exclusive locks BEFORE reading the index so that no pin can be missed.
    let retained = references().map_err(Error::other)?;
    let mut freed = Vec::new();
    for candidate in candidates {
        if retained.contains(&candidate.build) {
            continue;
        }
        match retire(&candidate, &versions, preview) {
            Ok(()) => freed.push(candidate.build),
            Err(e) => crate::app::diagnostic(format_args!(
                "Ошибка очистки {}: {e}. Повторите ap update",
                candidate.path.display()
            )),
        }
    }

    freed.sort();
    Ok(freed)
}
