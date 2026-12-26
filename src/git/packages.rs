use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Seek, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::app::packages::{
    CaptureOutput, CommandError, FetchTarget, FetchedPackage, LOCK_FILE, RunCommand, TreeEntry,
    digest_entries, validate_entry_path,
};
use crate::app::{Error, GitScheme, is_commit_oid, validate_git_url};
use crate::message::msg;

const FETCH_LIMIT: Duration = if cfg!(feature = "pinned-fixture") {
    Duration::from_secs(2)
} else {
    Duration::from_secs(120)
};

fn command(dir: &Path, allow_protocol: &str) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .stdin(Stdio::null())
        .env_clear()
        .envs(crate::app::environment::inherited())
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", allow_protocol)
        .env("AUTOPILOT_ROLE", "executor");
    for name in [
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_SYSTEM",
        "GIT_CONFIG_NOSYSTEM",
    ] {
        if let Some(v) = std::env::var_os(name) {
            cmd.env(name, v);
        }
    }
    cmd.args([
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.symlinks=false",
        "-c",
        "core.autocrlf=false",
        "-c",
        "submodule.recurse=false",
        "-c",
        "fetch.recurseSubmodules=false",
    ]);
    cmd
}

fn map_error(name: &str, action: &str, err: CommandError) -> Error {
    match err {
        CommandError::MissingTool => Error::MissingTool(msg!(
            "Git is unavailable. Check PATH and the execute permission"
        )),
        CommandError::Interrupted => {
            Error::Runtime(msg!("Package sync was interrupted, nothing was written"))
        }
        CommandError::TimedOut => {
            Error::Git(msg!("Package {name}: Git timed out while fetching", name))
        }
        CommandError::Failed => {
            Error::Git(msg!("Package {name}: Git failed to {action}", name, action))
        }
        CommandError::Io(e) => Error::Io(e.into()),
    }
}

fn invoke(
    run: RunCommand<'_>,
    dir: &Path,
    allow_protocol: &str,
    args: &[&str],
    output: CaptureOutput,
    deadline: Instant,
) -> Result<Vec<u8>, CommandError> {
    let mut cmd = command(dir, allow_protocol);
    cmd.args(args);
    run(cmd, output, deadline)
}

fn resolve_commit(
    name: &str,
    url: &str,
    protocol: &str,
    target: FetchTarget<'_>,
    bare: &Path,
    deadline: Instant,
    run: RunCommand<'_>,
) -> Result<String, Error> {
    match target {
        FetchTarget::Head => {
            invoke(
                run,
                bare,
                protocol,
                &["fetch", "--no-tags", "--depth=1", "--", url, "HEAD"],
                CaptureOutput::Discard,
                deadline,
            )
            .map_err(|e| map_error(name, "resolve source HEAD", e))?;
            let bytes = invoke(
                run,
                bare,
                "",
                &["rev-parse", "--verify", "FETCH_HEAD^{commit}"],
                CaptureOutput::Bounded(256),
                deadline,
            )
            .map_err(|e| map_error(name, "verify HEAD commit", e))?;
            parse_oid(name, &bytes)
        }
        FetchTarget::Branch(refname) => {
            let spec = format!("+{refname}:refs/autopilot/fetch");
            invoke(
                run,
                bare,
                protocol,
                &["fetch", "--no-tags", "--depth=1", "--", url, &spec],
                CaptureOutput::Discard,
                deadline,
            )
            .map_err(|e| map_error(name, "fetch branch", e))?;
            let bytes = invoke(
                run,
                bare,
                "",
                &["rev-parse", "--verify", "refs/autopilot/fetch^{commit}"],
                CaptureOutput::Bounded(256),
                deadline,
            )
            .map_err(|e| map_error(name, "verify branch commit", e))?;
            parse_oid(name, &bytes)
        }
        FetchTarget::Tag(refname) => {
            let spec = format!("+{refname}:refs/autopilot/fetch");
            invoke(
                run,
                bare,
                protocol,
                &["fetch", "--no-tags", "--depth=1", "--", url, &spec],
                CaptureOutput::Discard,
                deadline,
            )
            .map_err(|e| map_error(name, "fetch tag", e))?;
            let bytes = invoke(
                run,
                bare,
                "",
                &["rev-parse", "--verify", "refs/autopilot/fetch^{commit}"],
                CaptureOutput::Bounded(256),
                deadline,
            )
            .map_err(|e| map_error(name, "resolve tag to a commit", e))?;
            parse_oid(name, &bytes)
        }
        FetchTarget::Commit(oid) => {
            match invoke(
                run,
                bare,
                protocol,
                &["fetch", "--no-tags", "--depth=1", "--", url, oid],
                CaptureOutput::Discard,
                deadline,
            ) {
                Ok(_) => {}
                Err(CommandError::Failed) => {
                    // Servers without allowReachableSHA1InWant require fetching advertised refs.
                    let first = invoke(
                        run,
                        bare,
                        protocol,
                        &[
                            "fetch",
                            "--no-tags",
                            "--",
                            url,
                            "+refs/heads/*:refs/autopilot/heads/*",
                            "+refs/tags/*:refs/autopilot/tags/*",
                        ],
                        CaptureOutput::Discard,
                        deadline,
                    );
                    if let Err(e) = first
                        && !matches!(e, CommandError::Failed)
                    {
                        return Err(map_error(name, "fetch commit", e));
                    }
                    let present = invoke(
                        run,
                        bare,
                        "",
                        &["cat-file", "-t", oid],
                        CaptureOutput::Bounded(64),
                        deadline,
                    )
                    .is_ok();
                    if !present {
                        invoke(
                            run,
                            bare,
                            protocol,
                            &["fetch", "--no-tags", "--", url, "HEAD"],
                            CaptureOutput::Discard,
                            deadline,
                        )
                        .map_err(|e| map_error(name, "fetch commit", e))?;
                    }
                }
                Err(e) => return Err(map_error(name, "fetch commit", e)),
            }
            let kind = invoke(
                run,
                bare,
                "",
                &["cat-file", "-t", oid],
                CaptureOutput::Bounded(64),
                deadline,
            )
            .map_err(|e| map_error(name, "verify commit", e))?;
            if String::from_utf8_lossy(&kind).trim() != "commit" {
                return Err(Error::Git(msg!(
                    "Package {name}: revision does not point to a commit",
                    name
                )));
            }
            Ok(oid.to_owned())
        }
    }
}

fn parse_oid(name: &str, bytes: &[u8]) -> Result<String, Error> {
    let text = String::from_utf8(bytes.to_vec()).map_err(|_| {
        Error::Git(msg!(
            "Package {name}: Git returned invalid commit OID",
            name
        ))
    })?;
    let oid = text.trim();
    if !is_commit_oid(oid) {
        return Err(Error::Git(msg!(
            "Package {name}: Git returned invalid commit OID",
            name
        )));
    }
    Ok(oid.to_owned())
}

struct TreeBlob {
    executable: bool,
    blob: String,
    path: String,
}

fn read_tree(
    name: &str,
    bare: &Path,
    commit: &str,
    deadline: Instant,
    run: RunCommand<'_>,
) -> Result<Vec<TreeBlob>, Error> {
    let mut ls_file = tempfile::tempfile().map_err(Error::io)?;
    let writer = ls_file.try_clone().map_err(Error::io)?;
    invoke(
        run,
        bare,
        "",
        &["ls-tree", "-r", "-z", commit],
        CaptureOutput::File(writer),
        deadline,
    )
    .map_err(|e| map_error(name, "read commit tree", e))?;

    ls_file.rewind().map_err(Error::io)?;
    let mut reader = BufReader::new(ls_file);
    let mut record = Vec::new();
    let mut entries = Vec::new();
    let mut seen_lower = BTreeSet::new();
    let mut dirs_lower = BTreeSet::new();

    loop {
        record.clear();
        let n = reader.read_until(0, &mut record).map_err(Error::io)?;
        if n == 0 {
            break;
        }
        if record.last() == Some(&0) {
            record.pop();
        }
        if record.is_empty() {
            continue;
        }
        let text = std::str::from_utf8(&record).map_err(|_| {
            Error::project(format!("package {name}: non-UTF-8 path in commit tree").into())
        })?;
        let Some((meta, path)) = text.split_once('\t') else {
            return Err(Error::Git(msg!(
                "Package {name}: invalid Git tree listing",
                name
            )));
        };
        let parts: Vec<&str> = meta.split_whitespace().collect();
        let [mode, kind, blob] = parts.as_slice() else {
            return Err(Error::Git(msg!(
                "Package {name}: invalid Git tree listing",
                name
            )));
        };
        let executable = match (*mode, *kind) {
            ("100644", "blob") => false,
            ("100755", "blob") => true,
            ("120000", _) => {
                return Err(Error::project(
                    format!("package {name}: symlinks are not allowed ({path})").into(),
                ));
            }
            ("160000", _) => {
                return Err(Error::project(
                    format!("package {name}: submodules are not allowed ({path})").into(),
                ));
            }
            _ => {
                return Err(Error::project(
                    format!("package {name}: unsupported file mode {mode} ({path})").into(),
                ));
            }
        };
        validate_entry_path(path)
            .map_err(|e| Error::project(format!("package {name}: {e}").into()))?;
        let lower = path.to_lowercase();
        if !seen_lower.insert(lower.clone()) {
            return Err(Error::project(
                format!("package {name}: colliding file path ({path})").into(),
            ));
        }
        let mut prefix = String::new();
        let components: Vec<&str> = path.split('/').collect();
        for part in &components[..components.len() - 1] {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(&part.to_lowercase());
            dirs_lower.insert(prefix.clone());
        }
        entries.push(TreeBlob {
            executable,
            blob: (*blob).to_owned(),
            path: path.to_owned(),
        });
    }

    for entry in &entries {
        if dirs_lower.contains(&entry.path.to_lowercase()) {
            return Err(Error::project(
                format!(
                    "package {name}: file path collides with directory ({})",
                    entry.path
                )
                .into(),
            ));
        }
    }

    entries.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
    if !entries.iter().any(|e| e.path == "autopilot.toml") {
        return Err(Error::project(
            format!("package {name}: missing autopilot.toml at repository root").into(),
        ));
    }
    if entries.iter().any(|e| e.path == LOCK_FILE) {
        return Err(Error::project(
            format!("package {name}: package cannot include its own {LOCK_FILE}").into(),
        ));
    }
    Ok(entries)
}

pub(crate) fn fetch(
    name: &str,
    url: &str,
    target: FetchTarget<'_>,
    dest: &Path,
    run: RunCommand<'_>,
) -> Result<FetchedPackage, Error> {
    let protocol = match validate_git_url(url)
        .map_err(|e| Error::project(format!("packages.{name}.{e}").into()))?
    {
        GitScheme::Https => "https",
        GitScheme::File => "file",
    };
    let deadline = Instant::now() + FETCH_LIMIT;
    let bare = tempfile::tempdir().map_err(Error::io)?;

    let init_args: &[&str] = match target {
        FetchTarget::Commit(oid) if oid.len() == 64 => {
            &["init", "--bare", "-q", "--object-format=sha256"]
        }
        _ => &["init", "--bare", "-q"],
    };
    invoke(
        run,
        bare.path(),
        "",
        init_args,
        CaptureOutput::Discard,
        deadline,
    )
    .map_err(|e| map_error(name, "initialize temporary repository", e))?;

    let commit = resolve_commit(name, url, protocol, target, bare.path(), deadline, run)?;
    let entries = read_tree(name, bare.path(), &commit, deadline, run)?;

    let mut stdin_file = tempfile::tempfile().map_err(Error::io)?;
    for entry in &entries {
        writeln!(stdin_file, "{}", entry.blob).map_err(Error::io)?;
    }
    stdin_file.rewind().map_err(Error::io)?;

    let mut batch_file = tempfile::tempfile().map_err(Error::io)?;
    let batch_writer = batch_file.try_clone().map_err(Error::io)?;
    let mut batch_cmd = command(bare.path(), "");
    batch_cmd
        .args(["cat-file", "--batch"])
        .stdin(Stdio::from(stdin_file));
    run(batch_cmd, CaptureOutput::File(batch_writer), deadline)
        .map_err(|e| map_error(name, "extract commit objects", e))?;

    batch_file.rewind().map_err(Error::io)?;
    let mut reader = BufReader::new(batch_file);
    let mut header = String::new();
    let mut digested = Vec::with_capacity(entries.len());
    let mut buffer = [0u8; 65536];

    for entry in entries {
        header.clear();
        reader.read_line(&mut header).map_err(Error::io)?;
        let line = header.trim_end_matches('\n');
        let parts: Vec<&str> = line.split_whitespace().collect();
        let [oid, kind, size_str] = parts.as_slice() else {
            return Err(Error::Git(msg!(
                "Package {name}: unexpected Git object header",
                name
            )));
        };
        if *oid != entry.blob || *kind != "blob" {
            return Err(Error::Git(msg!(
                "Package {name}: unexpected Git object for file",
                name
            )));
        }
        let mut remaining: u64 = size_str
            .parse()
            .map_err(|_| Error::Git(msg!("Package {name}: invalid Git blob size", name)))?;

        let target_path = dest.join(&entry.path);
        if let Some(parent) = target_path.parent()
            && parent != dest
        {
            fs::create_dir_all(parent).map_err(Error::io)?;
        }
        let mut out = File::options()
            .write(true)
            .create_new(true)
            .open(&target_path)
            .map_err(|e| {
                if e.kind() == io::ErrorKind::AlreadyExists {
                    Error::project(
                        format!(
                            "package {name}: filesystem collision when materializing {}",
                            entry.path
                        )
                        .into(),
                    )
                } else {
                    Error::io(e)
                }
            })?;

        let mut hasher = Sha256::new();
        while remaining > 0 {
            let chunk = remaining.min(buffer.len() as u64) as usize;
            let n = reader.read(&mut buffer[..chunk]).map_err(Error::io)?;
            if n == 0 {
                return Err(Error::Git(msg!(
                    "Package {name}: truncated Git object stream",
                    name
                )));
            }
            hasher.update(&buffer[..n]);
            out.write_all(&buffer[..n]).map_err(Error::io)?;
            remaining -= n as u64;
        }
        let mut nl = [0u8; 1];
        reader.read_exact(&mut nl).map_err(Error::io)?;
        if nl != *b"\n" {
            return Err(Error::Git(msg!(
                "Package {name}: malformed Git object stream",
                name
            )));
        }
        let mode = if entry.executable { 0o755 } else { 0o644 };
        fs::set_permissions(&target_path, fs::Permissions::from_mode(mode)).map_err(Error::io)?;
        out.sync_all().map_err(Error::io)?;
        digested.push(TreeEntry {
            executable: entry.executable,
            path: entry.path,
            sha256: hasher.finalize().into(),
        });
    }

    let sha256 = digest_entries(&digested);
    Ok(FetchedPackage { commit, sha256 })
}
