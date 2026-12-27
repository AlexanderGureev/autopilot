pub(crate) mod cleanup;
pub(crate) mod packages;

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Output};

use crate::app::{Error, Target};
use crate::message::{Message, msg};

fn command(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    // A terminal interrupt belongs to the driver. Git must reach a verifiable boundary.
    cmd.process_group(0)
        .current_dir(dir)
        .env_clear()
        .envs(crate::app::environment::inherited())
        // Its replies are parsed.
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("AUTOPILOT_ROLE", "executor");
    // Where the owner keeps the settings and the name for commits.
    for name in [
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_SYSTEM",
        "GIT_CONFIG_NOSYSTEM",
        "GIT_AUTHOR_NAME",
        "GIT_AUTHOR_EMAIL",
        "GIT_COMMITTER_NAME",
        "GIT_COMMITTER_EMAIL",
        "EMAIL",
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
    ]);
    cmd
}

fn isolated_command(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.process_group(0)
        .current_dir(dir)
        .env_clear()
        .envs(crate::app::environment::inherited())
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("AUTOPILOT_ROLE", "executor")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.excludesfile=/dev/null",
            "-c",
            "core.attributesfile=/dev/null",
        ]);
    cmd
}

fn run_git(mut cmd: Command, args: &[&str]) -> Result<Output, Error> {
    cmd.args(args).output().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied => Error::MissingTool(
            msg!("Git is unavailable. Check PATH and the execute permission"),
        ),
        _ => Error::Git(format!("git {args:?}: {e}").into()),
    })
}

fn invoke(dir: &Path, args: &[&str]) -> Result<Output, Error> {
    run_git(command(dir), args)
}

fn invoke_isolated(dir: &Path, args: &[&str]) -> Result<Output, Error> {
    run_git(isolated_command(dir), args)
}

fn checked_bytes(out: Output, args: &[&str]) -> Result<Vec<u8>, Message> {
    if !out.status.success() {
        // A partial stdout can already contain data from the repository.
        return Err(format!(
            "git {args:?}: {} {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
                .trim()
                .replace(char::is_control, " ")
        )
        .into());
    }
    Ok(out.stdout)
}

fn check(out: Output, args: &[&str]) -> Result<String, Message> {
    String::from_utf8(checked_bytes(out, args)?).map_err(|e| e.to_string().into())
}

fn git(dir: &Path, args: &[&str]) -> Result<String, Error> {
    Ok(check(invoke(dir, args)?, args)
        .map_err(Error::Git)?
        .trim_end_matches('\n')
        .to_string())
}

fn git_isolated(dir: &Path, args: &[&str]) -> Result<String, Error> {
    Ok(check(invoke_isolated(dir, args)?, args)
        .map_err(Error::Git)?
        .trim_end_matches('\n')
        .to_string())
}

// Older versions refuse "worktree list -z" and would stop a run halfway.
fn supported(version: &str) -> Result<(), Error> {
    const LEAST: (u32, u32) = (2, 36);
    let number = version.split_whitespace().nth(2).unwrap_or_default();
    let mut parts = number.split('.').map(|part| part.parse::<u32>().ok());
    if let (Some(Some(major)), Some(Some(minor))) = (parts.next(), parts.next())
        && (major, minor) < LEAST
    {
        return Err(Error::MissingTool(msg!(
            "A Git queue needs Git {major}.{minor} or later, found {number}",
            major = LEAST.0,
            minor = LEAST.1,
            number
        )));
    }
    Ok(())
}

pub(crate) fn check_supported() -> Result<(), Error> {
    supported(&git_isolated(Path::new("/"), &["version"])?)
}

pub(crate) fn init_repository(
    root: &Path,
    branch: &str,
    author: (&str, &str),
    message: &str,
) -> Result<(), Error> {
    check_supported()?;
    if root.join(".git").symlink_metadata().is_ok() {
        return Err(Error::Request(msg!(
            "A Git repository already exists in {path}.",
            path = root.display()
        )));
    }

    git_isolated(root, &["init", "--quiet", "--template=", "-b", branch])?;
    for (key, value) in [
        ("user.name", author.0),
        ("user.email", author.1),
        ("commit.gpgsign", "false"),
        ("tag.gpgsign", "false"),
        ("core.hooksPath", "/dev/null"),
        ("core.autocrlf", "false"),
        ("core.eol", "lf"),
        ("core.excludesfile", "/dev/null"),
        ("core.attributesfile", "/dev/null"),
        ("core.fsmonitor", "false"),
    ] {
        git_isolated(root, &["config", "--local", key, value])?;
    }
    git_isolated(root, &["add", "-A", "--", "."])?;
    git_isolated(
        root,
        &[
            "commit",
            "--quiet",
            "--no-gpg-sign",
            "--no-verify",
            "-m",
            message,
        ],
    )?;
    Ok(())
}

pub(crate) fn verify_repository(
    root: &Path,
    branch: &str,
    author: (&str, &str),
    files: &[(&str, &str)],
) -> Result<(), Error> {
    use std::io::{BufRead, Seek, Write};

    check_supported()?;
    let mismatch = |detail: &str| {
        Error::Request(msg!(
            "Keep your files in {path} safe. The Git repository on branch {branch} does not match the original base ({detail}). Restore or remove it before repeating.",
            path = root.display(),
            branch,
            detail
        ))
    };

    if !root
        .join(".git")
        .symlink_metadata()
        .is_ok_and(|meta| meta.is_dir())
    {
        return Err(mismatch("missing .git directory"));
    }

    let canon = fs::canonicalize(root).map_err(Error::io)?;
    let Some(canon_str) = canon.to_str() else {
        return Err(Error::Request("expected UTF-8 workspace".into()));
    };
    let expected_git = canon.join(".git");
    let Some(expected_git) = expected_git.to_str() else {
        return Err(Error::Request("expected UTF-8 workspace".into()));
    };

    let top =
        git_isolated(root, &["rev-parse", "--show-toplevel"]).map_err(|_| mismatch("root"))?;
    let common = git_isolated(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .map_err(|_| mismatch("common dir"))?;
    if top != canon_str || common != expected_git {
        return Err(mismatch("repository root"));
    }

    let expected_ref = format!("refs/heads/{branch}");
    let current = git_isolated(root, &["symbolic-ref", "-q", "HEAD"])
        .map_err(|_| mismatch("detached HEAD or branch"))?;
    if current != expected_ref {
        return Err(mismatch("branch"));
    }

    let head_sha = git_isolated(
        root,
        &[
            "rev-parse",
            "--verify",
            &format!("{expected_ref}^{{commit}}"),
        ],
    )
    .map_err(|_| mismatch("HEAD commit"))?;
    let parents = git_isolated(root, &["rev-list", "--parents", "--max-count=1", &head_sha])
        .map_err(|_| mismatch("commit history"))?;
    if parents != head_sha {
        return Err(mismatch("extra commits"));
    }

    let name = git_isolated(root, &["config", "--local", "--get", "user.name"])
        .map_err(|_| mismatch("local user.name"))?;
    let email = git_isolated(root, &["config", "--local", "--get", "user.email"])
        .map_err(|_| mismatch("local user.email"))?;
    if name != author.0 || email != author.1 {
        return Err(mismatch("local author identity"));
    }
    for var in ["GIT_AUTHOR_IDENT", "GIT_COMMITTER_IDENT"] {
        git_isolated(root, &["var", var]).map_err(|_| mismatch("author identity"))?;
    }

    let staged = git_isolated(
        root,
        &[
            "diff",
            "--cached",
            "--ita-visible-in-index",
            "--ignore-submodules=none",
            "--name-only",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            &head_sha,
            "--",
        ],
    )
    .map_err(|_| mismatch("index"))?;
    if !staged.is_empty() {
        return Err(mismatch("staged changes"));
    }

    let listing_args = ["--literal-pathspecs", "ls-tree", "-r", "-z", &head_sha];
    let listing = checked_bytes(invoke_isolated(root, &listing_args)?, &listing_args)
        .map_err(|_| mismatch("base tree"))?;
    let mut selected = Vec::new();
    for entry in entries(&listing) {
        if matches!(entry, std::borrow::Cow::Owned(_)) {
            return Err(mismatch("base tree"));
        }
        let Some((meta, path)) = entry.split_once('\t') else {
            return Err(mismatch("base tree"));
        };
        let Some((_, body)) = files.iter().find(|(expected, _)| *expected == path) else {
            return Err(mismatch("base files"));
        };
        let expected_mode = if crate::app::materials::file_mode(body) & 0o100 != 0 {
            "100755 blob "
        } else {
            "100644 blob "
        };
        let Some(blob) = meta.strip_prefix(expected_mode) else {
            return Err(mismatch("base file modes"));
        };
        selected.push((blob.to_owned(), *body));
    }
    if selected.len() != files.len() {
        return Err(mismatch("base file count"));
    }

    let mut input = tempfile::tempfile().map_err(Error::io)?;
    for (blob, _) in &selected {
        writeln!(input, "{blob}").map_err(Error::io)?;
    }
    input.rewind().map_err(Error::io)?;
    let output = isolated_command(root)
        .args(["cat-file", "--batch"])
        .stdin(input)
        .output()
        .map_err(Error::io)?;
    if !output.status.success() {
        return Err(mismatch("base objects"));
    }
    let mut data = output.stdout.as_slice();
    for (blob, body) in selected {
        let mut header = String::new();
        data.read_line(&mut header).map_err(Error::io)?;
        let Some(len) = header
            .trim_end()
            .strip_prefix(&format!("{blob} blob "))
            .and_then(|s| s.parse::<usize>().ok())
        else {
            return Err(mismatch("base objects"));
        };
        let Some((bytes, rest)) = data.split_at_checked(len) else {
            return Err(mismatch("base objects"));
        };
        let Some(rest) = rest.strip_prefix(b"\n") else {
            return Err(mismatch("base objects"));
        };
        data = rest;
        if bytes != body.as_bytes() {
            return Err(mismatch("base file contents"));
        }
    }
    if !data.is_empty() {
        return Err(mismatch("base objects"));
    }
    Ok(())
}

pub(crate) fn scope(root: &str) -> Result<Target, Error> {
    let dir = Path::new(root);
    supported(&git(dir, &["version"])?)?;
    let top = invoke(dir, &["rev-parse", "--show-toplevel"])?;
    if !top.status.success() && !dir.join(".git").try_exists().map_err(Error::io)? {
        return Err(Error::Request(msg!("A queue needs a Git repository")));
    }
    if check(top, &["rev-parse", "--show-toplevel"])
        .map_err(Error::Git)?
        .trim_end_matches('\n')
        != root
    {
        return Err(Error::Request("open queue at repository root".into()));
    }

    let repository = git(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let args = ["symbolic-ref", "-q", "HEAD"];
    let head = invoke(dir, &args)?;
    if head.status.code() == Some(1) {
        return Err(Error::Request(
            "queue needs local branch, detached HEAD. Select --run ID".into(),
        ));
    }
    let branch = check(head, &args)
        .map_err(Error::Git)?
        .trim_end_matches('\n')
        .to_owned();
    if !branch.starts_with("refs/heads/") {
        return Err(Error::Request("queue needs local branch".into()));
    }
    let base = git(
        dir,
        &["rev-parse", "--verify", &format!("{branch}^{{commit}}")],
    )?;
    Ok(Target {
        repository_id: receipt::identity(Path::new(&repository)).map_err(Error::io)?,
        repository,
        branch,
        base,
    })
}

fn base_ref(id: &str) -> String {
    format!("refs/autopilot/bases/{id}")
}

fn check_base(root: &Path, id: &str, target: &Target) -> Result<bool, Error> {
    let common = git(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    if common != target.repository
        || receipt::identity(Path::new(&common)).map_err(Error::io)? != target.repository_id
    {
        return Err(Error::Conflict(msg!("The queue repository has changed")));
    }

    let reference = base_ref(id);
    let args = ["symbolic-ref", "-q", &reference];
    let symbolic = invoke(root, &args)?;
    if symbolic.status.success() {
        return Err(Error::Conflict(msg!(
            "The direct ref {reference} cannot be confirmed",
            reference
        )));
    }
    if symbolic.status.code() != Some(1) {
        checked_bytes(symbolic, &args).map_err(Error::Git)?;
    }

    let result = invoke(root, &["show-ref", "--verify", "--hash", &reference])?;
    if result.status.success() {
        if result.stdout.trim_ascii() != target.base.as_bytes() {
            return Err(Error::Conflict(msg!(
                "{reference}: base {base} was expected",
                reference,
                base = &target.base
            )));
        }
        return Ok(true);
    }

    let found = git(root, &["for-each-ref", "--format=%(refname)", &reference])?;
    if !found.is_empty() {
        return Err(Error::Git(
            format!("git show-ref {reference}: {}", result.status).into(),
        ));
    }
    Ok(false)
}

pub(crate) fn ensure_base(
    id: &str,
    root: &str,
    target: &Target,
    restore: bool,
) -> Result<(), Error> {
    let root = Path::new(root);
    let reference = base_ref(id);
    let exists = check_base(root, id, target)?;
    git(
        root,
        &["cat-file", "-e", &format!("{}^{{commit}}", target.base)],
    )?;
    if restore
        && !exists
        && let Err(e) = git(
            root,
            &["update-ref", "--no-deref", &reference, &target.base, ""],
        )
        && !check_base(root, id, target)?
    {
        return Err(e);
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct Documents {
    pub content: crate::app::sources::Documents,
    blobs: Map<String>,
}

// Preserve raw names until the per-entry check. Lossy text is only a
// diagnostic and must never be used to open a file.
fn entries(bytes: &[u8]) -> impl Iterator<Item = std::borrow::Cow<'_, str>> {
    bytes
        .split(|b| *b == 0)
        .filter(|e| !e.is_empty())
        .map(String::from_utf8_lossy)
}

pub(crate) fn documents(root: &Path, rev: &str, dirs: &[&str]) -> Result<Documents, Message> {
    use std::io::{BufRead, Seek, Write};

    let mut args = vec!["--literal-pathspecs", "ls-tree", "-r", "-z", rev, "--"];
    args.extend(dirs);
    let listing = checked_bytes(invoke(root, &args)?, &args)?;
    let mut selected = Vec::new();
    let mut docs = Documents::default();

    for entry in entries(&listing) {
        let (meta, path) = entry
            .split_once('\t')
            .ok_or_else(|| "invalid ls-tree".to_owned())?;
        if !path
            .rsplit_once('/')
            .is_some_and(|(dir, _)| dirs.contains(&dir))
        {
            continue;
        }
        if matches!(entry, std::borrow::Cow::Owned(_)) {
            docs.content
                .problems
                .insert(path.into(), "expected UTF-8 name".into());
            continue;
        }
        if meta.starts_with("100755 ") {
            docs.content.executable.insert(path.into());
        } else if !meta.starts_with("100644 ") {
            docs.content
                .problems
                .insert(path.into(), "expected regular file".into());
            continue;
        }

        let blob = meta
            .split_whitespace()
            .last()
            .ok_or_else(|| "missing blob".to_owned())?;
        docs.blobs.insert(path.into(), blob.into());
        selected.push((path.to_owned(), blob.to_owned()));
    }

    if selected.is_empty() {
        return Ok(docs);
    }

    // A seekable input avoids blocking on a full stdout pipe for large catalogs.
    let mut input = tempfile::tempfile().map_err(error)?;
    for (_, blob) in &selected {
        writeln!(input, "{blob}").map_err(error)?;
    }
    input.rewind().map_err(error)?;

    let args = ["cat-file", "--batch"];
    let output = command(root)
        .args(args)
        .stdin(input)
        .output()
        .map_err(error)?;
    if !output.status.success() {
        return Err(format!("git cat-file --batch: {}", output.status).into());
    }
    let mut data = output.stdout.as_slice();

    for (path, blob) in selected {
        let mut header = String::new();
        data.read_line(&mut header).map_err(error)?;
        let len = header
            .trim_end()
            .strip_prefix(&format!("{blob} blob "))
            .and_then(|s| s.parse::<usize>().ok())
            .ok_or_else(|| format!("unexpected git object {blob} for {path}"))?;
        let (bytes, rest) = data
            .split_at_checked(len)
            .ok_or_else(|| format!("incomplete blob {blob} at {path}"))?;
        data = rest
            .strip_prefix(b"\n")
            .ok_or_else(|| format!("missing delimiter for {blob} at {path}"))?;
        match std::str::from_utf8(bytes) {
            Ok(text) => {
                docs.content.files.insert(path, text.to_owned());
            }
            Err(_) => {
                docs.content.problems.insert(path, "expected UTF-8".into());
            }
        }
    }
    if !data.is_empty() {
        return Err("unexpected trailing Git data".into());
    }

    Ok(docs)
}

// diff and status may run a project clean filter even for read-only queries.
// Compare object identities in the index and the literal worktree bytes instead.
pub(crate) fn uncommitted(root: &Path, docs: &Documents, dirs: &[&str]) -> Result<Names, Message> {
    use std::os::unix::fs::MetadataExt;
    let list = |mode| {
        let mut args = vec!["--literal-pathspecs", "ls-files", mode, "-z", "--"];
        args.extend(dirs);
        checked_bytes(invoke(root, &args)?, &args)
    };
    let mut dirty: Names = entries(&list("--others")?)
        .map(|entry| entry.into_owned())
        .collect();
    let mut tracked = Names::new();
    for entry in entries(&list("--stage")?) {
        let (meta, path) = entry.split_once('\t').ok_or("invalid index entry")?;
        if matches!(entry, std::borrow::Cow::Owned(_)) {
            dirty.insert(path.into());
            continue;
        }
        let executable = docs.content.executable.contains(path);
        let mode = if executable { "100755" } else { "100644" };
        if docs
            .blobs
            .get(path)
            .is_none_or(|blob| meta != format!("{mode} {blob} 0"))
        {
            dirty.insert(path.into());
            continue;
        }

        tracked.insert(path.into());
        let mut bytes = Vec::new();
        let file = crate::app::materials::snapshot(root, path, &mut bytes);
        if !matches!(file, Ok((_,m)) if (m.mode() & 0o100 != 0) == executable)
            || docs
                .content
                .files
                .get(path)
                .is_none_or(|text| text.as_bytes() != bytes)
        {
            dirty.insert(path.into());
        }
    }
    dirty.extend(
        docs.content
            .files
            .keys()
            .filter(|p| !tracked.contains(*p))
            .cloned(),
    );
    Ok(dirty)
}

use crate::app::receipt;
use crate::app::work::{Inspection, Workspace};
use crate::app::{Action, Fact, Map, Names, Outcome, Phase, Queue};
use serde_json::json;
use std::fs;
use std::path::PathBuf;

#[derive(Clone)]
pub(crate) struct Git {
    pub run: String,
    pub root: PathBuf,
}

fn error(e: impl std::fmt::Display) -> String {
    format!("Git: {e}")
}

use receipt::key;

fn completed(message: &str) -> Outcome {
    Outcome::Completed {
        message: message.into(),
        outputs: Map::new(),
    }
}

fn output(name: &str, value: &str) -> Outcome {
    Outcome::Completed {
        message: format!("{name} {value}"),
        outputs: Map::from([(name.into(), json!(value))]),
    }
}

fn fact(fact: Fact) -> Outcome {
    Outcome::Fact { fact }
}

fn changes(root: &Path, from: &str, to: &str) -> Result<crate::app::Counts, Message> {
    let args = [
        "--no-replace-objects",
        &format!("--attr-source={to}"),
        "diff",
        "--numstat",
        "-z",
        "--no-renames",
        "--no-ext-diff",
        "--no-textconv",
        from,
        to,
        "--",
    ];
    let result = invoke(root, &args)?;
    if !result.status.success() {
        return Err(format!(
            "git diff --numstat: {}",
            String::from_utf8_lossy(&result.stderr).trim()
        )
        .into());
    }
    if !result.stdout.is_empty() && !result.stdout.ends_with(&[0]) {
        return Err("incomplete git diff --numstat -z".into());
    }
    let mut counts = crate::app::Counts::default();
    for record in result.stdout.split(|&b| b == 0).filter(|r| !r.is_empty()) {
        let mut parts = record.splitn(3, |&b| b == b'\t');
        let (Some(add), Some(del), Some(_)) = (parts.next(), parts.next(), parts.next()) else {
            return Err("invalid numstat".into());
        };
        counts.files_changed += 1;
        if add == b"-" && del == b"-" {
            counts.binary_files += 1;
        } else {
            let count = |bytes: &[u8]| {
                std::str::from_utf8(bytes)
                    .map_err(error)?
                    .parse::<u64>()
                    .map_err(error)
            };
            counts.additions = counts
                .additions
                .checked_add(count(add)?)
                .ok_or("numstat additions overflow")?;
            counts.deletions = counts
                .deletions
                .checked_add(count(del)?)
                .ok_or("numstat deletions overflow")?;
        }
    }
    Ok(counts)
}

fn ancestor(root: &Path, old: &str, new: &str) -> Result<bool, Message> {
    let args = ["merge-base", "--is-ancestor", old, new];
    let out = invoke(root, &args)?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => check(out, &args).map(|_| true),
    }
}

fn head(root: &Path, rev: &str) -> Result<String, Message> {
    git(root, &["rev-parse", "--verify", rev]).map_err(Into::into)
}

fn tree(root: &Path, rev: &str) -> Result<String, Message> {
    head(root, &format!("{rev}^{{tree}}"))
}

fn unchanged_index(dir: &Path, base: &str) -> Result<bool, Message> {
    Ok(git(
        dir,
        &[
            "diff",
            "--cached",
            "--ita-visible-in-index",
            "--ignore-submodules=none",
            "--name-only",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            base,
            "--",
        ],
    )?
    .is_empty())
}

fn indexed(dir: &Path, index: &Path, args: &[&str]) -> Result<String, Message> {
    let out = command(dir)
        .env("GIT_INDEX_FILE", index)
        .args(args)
        .output()
        .map_err(error)?;
    Ok(check(out, args)?.trim_end_matches('\n').to_owned())
}

// Build an index from an explicit commit. In particular the author's real
// index continues to describe the base while the submission is under review.
// The inner error names a file that must not enter the project.
fn snapshot(dir: &Path, base: &str, known: &[&str]) -> Result<Result<String, String>, Message> {
    let tmp = tempfile::tempdir().map_err(error)?;
    let index = tmp.path().join("index");
    let run = |args: &[&str]| indexed(dir, &index, args);
    run(&["read-tree", base])?;
    let paths = run(&[
        "ls-files",
        "-z",
        "-t",
        "--modified",
        "--others",
        "--exclude-standard",
    ])?;
    for item in paths.split_terminator('\0') {
        let (kind, path) = item.split_once(' ').ok_or("invalid git ls-files result")?;
        if let Some(why) = refusal(dir, path, kind == "?", known)? {
            return Ok(Err(why));
        }
    }
    run(&["add", "-A", "--", "."])?;
    run(&["write-tree"]).map(Ok)
}

// A removal is always allowed, even of a secret. So is any change of a file
// which the project already keeps. Only the owner may bring in a new kind.
fn refusal(dir: &Path, path: &str, new: bool, known: &[&str]) -> Result<Option<String>, Message> {
    let file = dir.join(path);
    let meta = match file.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(error(e).into()),
    };
    let listed = |place: &str| -> Result<Vec<String>, Message> {
        let mut names = Vec::new();
        for rev in known {
            let mut args = vec![
                "--literal-pathspecs",
                "ls-tree",
                "-z",
                "--name-only",
                rev,
                "--",
            ];
            // Without a path Git lists the root itself.
            args.extend((!place.is_empty()).then_some(place));
            let found = git(dir, &args)?;
            names.extend(found.split_terminator('\0').map(str::to_owned));
        }
        Ok(names)
    };

    if meta.is_dir() {
        return Ok(Some(format!(
            "{path} is a nested repository. Its commits stay only in this worktree. Publish them and update the submodule in the project first"
        )));
    }
    let suspect = if meta.is_symlink() {
        (!inside(path, &fs::read_link(&file).map_err(error)?)).then(|| {
            (
                format!("{path} is a link that leads out of the project"),
                None,
            )
        })
    } else if new {
        unexpected(dir, path).map_err(error)?
    } else {
        None
    };
    let Some((why, kind)) = suspect else {
        return Ok(None);
    };
    if !listed(path)?.is_empty() {
        return Ok(None);
    }
    if let Some(kind) = kind
        && listed(&kind.place)?
            .iter()
            .any(|name| name.ends_with(kind.suffix))
    {
        return Ok(None);
    }
    Ok(Some(format!(
        "{why}. Remove it or add it to .gitignore. If the project needs it, its owner commits the first such file"
    )))
}

// Where the project would already keep files of the same kind.
struct Kind {
    place: String,
    suffix: &'static str,
}

fn unexpected(dir: &Path, path: &str) -> std::io::Result<Option<(String, Option<Kind>)>> {
    use std::io::Read;

    let lower = path.to_ascii_lowercase();
    let (folder, name) = lower.rsplit_once('/').unwrap_or(("", &lower));
    let mut end = 0;
    for part in folder.split('/').filter(|part| !part.is_empty()) {
        end += part.len();
        let place = &path[..end];
        end += 1;
        // A cache marks itself, whatever its name is. The name alone would
        // also refuse a module called target.
        if matches!(part, ".autopilot" | "node_modules" | ".ssh")
            || dir.join(place).join("CACHEDIR.TAG").try_exists()?
        {
            let kind = Kind {
                place: format!("{place}/"),
                suffix: "",
            };
            return Ok(Some((
                format!("{path} belongs to the working files of a tool in {place}"),
                Some(kind),
            )));
        }
    }

    let template = [".example", ".sample", ".template", ".dist", ".defaults"];
    let secret = matches!(
        name,
        "credentials" | "credentials.json" | "id_rsa" | "id_ed25519" | ".npmrc" | ".netrc"
    ) || name.starts_with(".env") && !template.iter().any(|s| name.ends_with(s));
    if secret {
        return Ok(Some((format!("{path} may hold a secret"), None)));
    }

    let extensions = [".pem", ".key", ".p12", ".pfx", ".sqlite3", ".o", ".class"];
    let Some(suffix) = extensions.into_iter().find(|s| lower.ends_with(s)) else {
        return Ok(None);
    };
    let why = match suffix {
        ".pem" | ".key" => {
            // A public certificate has the same extension.
            let mut head = Vec::new();
            fs::File::open(dir.join(path))?
                .take(64 * 1024)
                .read_to_end(&mut head)?;
            if !head.windows(11).any(|w| w == b"PRIVATE KEY") {
                return Ok(None);
            }
            "holds a private key"
        }
        ".p12" | ".pfx" => "holds a private key",
        _ => "is a product of a build or a run",
    };
    let place = match path.rsplit_once('/') {
        Some((folder, _)) => format!("{folder}/"),
        None => String::new(),
    };
    Ok(Some((
        format!("{path} {why}"),
        Some(Kind { place, suffix }),
    )))
}

// The target of a link, resolved by its text only.
fn inside(path: &str, target: &Path) -> bool {
    use std::path::Component;
    let mut depth = path.matches('/').count();
    for part in target.components() {
        match part {
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::ParentDir if depth > 0 => depth -= 1,
            _ => return false,
        }
    }
    true
}

// Compare against the authorized tree without writing objects. A project
// clean filter can both run code before admission and hide a foreign edit
// from cleanup. Built-in Git conversions (e.g. text/eol) still apply.
fn worktree_change(
    dir: &Path,
    expected: &str,
    index: &Path,
    mut saved: impl FnMut(&str) -> bool,
) -> Result<Option<String>, Message> {
    indexed(dir, index, &["read-tree", expected])?;

    let (mut files, no_filters) = unfiltered(dir)?;
    let args = [
        "ls-files",
        "-z",
        "-t",
        "--modified",
        "--others",
        "--exclude-standard",
    ];
    let changes = files
        .env("GIT_INDEX_FILE", index)
        .args(args)
        .output()
        .map_err(error)?;
    let changes = check(changes, &args)?;
    let mut converted = Vec::new();
    let mut changed = None;
    for item in changes.split_terminator('\0') {
        // Only a new, separately saved output may differ. An artifact must
        // never hide a modification to a tracked input.
        let (kind, path) = item.split_once(' ').ok_or("invalid git ls-files result")?;
        if kind == "?" && saved(path) {
            continue;
        }
        if kind == "?" || no_filters {
            changed = Some(path);
            break;
        }
        converted.push(path);
    }
    let changed = match changed {
        Some(path) => Some(path),
        None => filtered_change(dir, index, &converted)?,
    };
    let Some(path) = changed else {
        return Ok(None);
    };
    let hint = if converted.contains(&path) {
        " Check .gitattributes. The file is compared with what a checkout writes, without external clean filters."
    } else {
        ""
    };
    Ok(Some(format!(
        "File {path:?} in {} does not match version {expected}. Check the worktree and restore the verified version before resume.{hint}",
        dir.display()
    )))
}

// With a filter such as Git LFS the worktree never holds the bytes of the
// object. Compare it with the result of a checkout, which has already run the
// same filters here. Unlike a clean filter this cannot hide an edit.
fn filtered_change<'a>(
    dir: &Path,
    index: &Path,
    paths: &[&'a str],
) -> Result<Option<&'a str>, Message> {
    use crate::app::materials;
    use std::io::{BufRead, BufReader, Read, Seek, Write};
    use std::os::unix::fs::PermissionsExt;

    if paths.is_empty() {
        return Ok(None);
    }
    let mut objects = Map::new();
    for entry in indexed(dir, index, &["ls-files", "--stage", "-z"])?.split_terminator('\0') {
        let (meta, path) = entry.split_once('\t').ok_or("invalid index entry")?;
        let mut meta = meta.split(' ');
        let (Some(mode), Some(object)) = (meta.next(), meta.next()) else {
            return Err("invalid index entry".into());
        };
        objects.insert(path.to_owned(), (mode.to_owned(), object.to_owned()));
    }

    let mut input = tempfile::tempfile().map_err(error)?;
    let mut expected = Vec::new();
    for path in paths {
        let Some((mode, object)) = objects.get(*path) else {
            return Ok(Some(path));
        };
        let (hash, meta) = match materials::snapshot(dir, path, std::io::sink()) {
            Ok(file) => file,
            Err(_) => return Ok(Some(path)),
        };
        let executable = meta.permissions().mode() & 0o100 != 0;
        if *mode != if executable { "100755" } else { "100644" } || path.contains('\n') {
            return Ok(Some(path));
        }
        writeln!(input, "{object} {path}").map_err(error)?;
        expected.push((*path, object, hash, meta.len()));
    }
    input.rewind().map_err(error)?;

    // One process serves the whole list, and with it one process of the filter.
    let mut child = command(dir)
        .args(["cat-file", "--batch=%(objectname)", "--filters"])
        .stdin(input)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(error)?;
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut compare = || -> std::io::Result<Option<&'a str>> {
        for (path, object, hash, size) in &expected {
            let mut header = String::new();
            output.read_line(&mut header)?;
            let mut end = [0];
            // The converted size is not announced. Any other length moves the
            // delimiter, so it cannot be taken for a match.
            if header.trim_end() != object.as_str()
                || materials::copy(output.by_ref().take(*size), std::io::sink())? != *hash
                || output.read(&mut end)? != 1
                || end != *b"\n"
            {
                return Ok(Some(path));
            }
        }
        Ok(None)
    };
    let changed = compare().map_err(error);
    drop(output);
    let status = child.wait().map_err(error)?;
    match changed? {
        Some(path) => Ok(Some(path)),
        None if status.success() => Ok(None),
        None => Err(format!("git cat-file --filters: {status}").into()),
    }
}

fn marker(line: &[u8]) -> Option<usize> {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if line.starts_with(b"<<<<<<<") {
        Some(0)
    } else if line == b"=======" {
        Some(1)
    } else if line.starts_with(b">>>>>>>") {
        Some(2)
    } else {
        None
    }
}

// The index still names every conflict, as only the engine records a merge.
// A line that looks like a marker can be ordinary text, e.g. underline a
// heading. So count what both sides have added, and refuse only the excess.
fn unresolved(dir: &Path) -> Result<Option<(String, usize)>, Message> {
    type Counts = [usize; 3];
    let mut stages: std::collections::BTreeMap<String, [Counts; 3]> = Default::default();
    let args = ["ls-files", "--unmerged", "-z"];
    for entry in check(invoke(dir, &args)?, &args)?.split_terminator('\0') {
        let (meta, path) = entry.split_once('\t').ok_or("invalid index entry")?;
        let meta: Vec<_> = meta.split(' ').collect();
        let [mode, object, stage @ ("1" | "2" | "3")] = meta.as_slice() else {
            return Err("invalid unmerged index entry".into());
        };
        let counts = stages.entry(path.to_owned()).or_default();
        // A submodule has no text, and the target of a link is not a file.
        if !mode.starts_with("100") {
            continue;
        }
        let args = ["cat-file", "blob", object];
        let blob = checked_bytes(invoke(dir, &args)?, &args)?;
        let counts = &mut counts[stage.parse::<usize>().unwrap() - 1];
        for kind in blob.split(|b| *b == b'\n').filter_map(marker) {
            counts[kind] += 1;
        }
    }

    for (path, [base, ours, theirs]) in stages {
        let file = dir.join(&path);
        match file.symlink_metadata() {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(error(e).into()),
        }
        let text = fs::read(&file).map_err(error)?;
        let mut found = [0; 3];
        for (index, line) in text.split(|b| *b == b'\n').enumerate() {
            let Some(kind) = marker(line) else { continue };
            found[kind] += 1;
            if found[kind] + base[kind] > ours[kind] + theirs[kind] {
                return Ok(Some((path, index + 1)));
            }
        }
    }
    Ok(None)
}

fn remove_worktree_path(path: &Path) -> std::io::Result<()> {
    let meta = path.symlink_metadata()?;
    if !meta.is_dir() {
        return fs::remove_file(path);
    }
    let mut children = Vec::new();
    for entry in fs::read_dir(path)? {
        children.push(entry?.path());
    }
    children.sort_by_key(|child| child.file_name().is_some_and(|n| n == ".gitignore"));
    for child in children {
        remove_worktree_path(&child)?;
    }
    fs::remove_dir(path)
}

// Git may name a complete ignored directory, including nested repositories.
// Validate every path component inside the worktree and never follow links.
fn discard(dir: &Path, path: &Path) -> std::io::Result<()> {
    let mut current = dir.to_path_buf();
    let mut any = false;
    let mut parts = path.components().peekable();
    while let Some(part) = parts.next() {
        let std::path::Component::Normal(name) = part else {
            return Err(std::io::Error::other("invalid untracked path"));
        };
        any = true;
        current.push(name);
        if parts.peek().is_some() && !current.symlink_metadata()?.is_dir() {
            return Err(std::io::Error::other(
                "unexpected non-directory in untracked path",
            ));
        }
    }
    if !any {
        return Err(std::io::Error::other("invalid untracked path"));
    }
    remove_worktree_path(&current)
}

fn registered_slot(dir: &Path, target: &Target) -> Result<bool, Message> {
    let pointer = dir.join(".git");
    if pointer.is_symlink() || !pointer.is_file() {
        return Ok(false);
    }
    let git_dir = PathBuf::from(git(dir, &["rev-parse", "--absolute-git-dir"])?);
    let backlink = fs::read_to_string(git_dir.join("gitdir")).map_err(error)?;
    let linked = git_dir.join(backlink.trim_end_matches('\n'));
    if linked.canonicalize().map_err(error)? != pointer.canonicalize().map_err(error)? {
        return Ok(false);
    }

    let args = ["symbolic-ref", "-q", "HEAD"];
    let out = invoke(dir, &args)?;
    match out.status.code() {
        Some(0) => Ok(false),
        Some(1) => Ok(git(
            dir,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )? == target.repository),
        _ => check(out, &args).map(|_| false),
    }
}

fn unlocked(dir: &Path) -> Result<PathBuf, Message> {
    let admin = PathBuf::from(git(dir, &["rev-parse", "--absolute-git-dir"])?);
    for name in ["locked", "index.lock", "HEAD.lock"] {
        if !matches!(admin.join(name).symlink_metadata(), Err(e) if e.kind()==std::io::ErrorKind::NotFound)
        {
            return Err("locked worktree".into());
        }
    }
    Ok(admin)
}

fn check_module(dir: &Path, meta: &str, path: &str) -> Result<(), Message> {
    use crate::app::materials;
    if meta.starts_with("160000 ")
        && let Some(module) = materials::source_directory(dir, path, None)?
        && fs::read_dir(&module).map_err(error)?.next().is_some()
    {
        return Err(format!("populated submodule {path}").into());
    }
    Ok(())
}
fn unfiltered(dir: &Path) -> Result<(Command, bool), Message> {
    let args = [
        "config",
        "--name-only",
        "-z",
        "--get-regexp",
        r"^filter\..*\.(clean|process|required)$",
    ];
    let filters = match invoke(dir, &args)? {
        out if out.status.code() == Some(1) && out.stderr.is_empty() => String::new(),
        out => check(out, &args)?,
    };
    let mut files = command(dir);
    for name in filters.split_terminator('\0') {
        let value = if name.ends_with(".required") {
            "false"
        } else {
            ""
        };
        files.arg("-c").arg(format!("{name}={value}"));
    }

    Ok((files, filters.is_empty()))
}

fn registered(root: &Path, dir: &Path) -> Result<bool, Message> {
    // Git lists physical paths. A removed directory has only its own name.
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_owned());
    let listing = git(root, &["worktree", "list", "--porcelain", "-z"])?;
    Ok(listing
        .split('\0')
        .filter_map(|line| line.strip_prefix("worktree "))
        .any(|path| Path::new(path) == dir))
}

fn identity(path: &Path) -> Result<String, Message> {
    receipt::identity(path).map_err(Into::into)
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Reservation {
    identity: String,
    base: String,
}

struct Attempt<'a> {
    root: &'a Path,
    scope: Inspection<'a>,
    git: &'a Git,
    action: &'a Action,
    folder: PathBuf,
    dir: PathBuf,
    namespace: String,
}

impl Git {
    fn attempt<'a>(
        &'a self,
        root: &'a str,
        queue: &'a Queue,
        a: &'a Action,
    ) -> Result<Attempt<'a>, Message> {
        let job = &a.job_id;
        let work = a.work.as_ref().unwrap();
        let generation = queue
            .generation(job)
            .or(work.generation)
            .ok_or("unknown worktree owner")?;
        let assignment = format!("{job}-{generation}");
        let folder = self.root.join("work").join(&assignment);
        let dir = folder.join(&work.slot);
        let namespace = format!("{}/{assignment}", self.run);
        Ok(Attempt {
            root: Path::new(root),
            scope: Inspection { queue, job, work },
            git: self,
            action: a,
            folder,
            dir,
            namespace,
        })
    }
}

// Object type makes Git look up each object even for packed refs.
// A symbolic ref has a fourth (target) field and cannot prove ownership.
fn direct_refs(root: &Path, patterns: &[&str]) -> Result<Map<String>, Message> {
    let mut refs = Map::new();
    // Bound the argv size even for a long history of accepted commits.
    for group in patterns.chunks(256) {
        let mut args = vec![
            "for-each-ref",
            "--format=%(refname) %(objectname) %(objecttype) %(symref)",
        ];
        args.extend_from_slice(group);
        for line in check(invoke(root, &args)?, &args[..1])?.lines() {
            let parts: Vec<_> = line.split_ascii_whitespace().collect();
            let [reference, oid, "tree" | "commit"] = parts.as_slice() else {
                let name = parts.first().copied().unwrap_or_default();
                return Err(format!(
                    "unconfirmed reference {name}: expected a direct tree or commit"
                )
                .into());
            };
            if refs.insert((*reference).into(), (*oid).into()).is_some() {
                return Err(format!("duplicate reference {reference}").into());
            }
        }
    }
    Ok(refs)
}

fn verify_refs(root: &Path, pins: &[(String, &str)]) -> Result<(), Message> {
    let names = pins
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<Vec<_>>();
    let refs = direct_refs(root, &names)?;
    for (reference, oid) in pins {
        if refs.get(reference).map(String::as_str) != Some(*oid) {
            return Err(format!("unconfirmed reference {reference}, expected {oid}").into());
        }
    }
    Ok(())
}

impl Workspace for Git {
    fn source_head(&self, root: &str, branch: &str) -> Result<String, Message> {
        head(Path::new(root), branch)
    }

    fn documents(
        &self,
        root: &str,
        rev: &str,
        dirs: &[&str],
    ) -> Result<crate::app::sources::Documents, Message> {
        Ok(documents(Path::new(root), rev, dirs)?.content)
    }

    fn changes(
        &self,
        root: &str,
        before: &str,
        after: &str,
        folders: &Names,
    ) -> Result<Names, Message> {
        let mut args = vec![
            "--literal-pathspecs",
            "diff-tree",
            "-r",
            "--no-commit-id",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--name-only",
            "-z",
            before,
            after,
            "--",
        ];
        args.extend(folders.iter().map(String::as_str));
        Ok(git(Path::new(root), &args)?
            .split_terminator('\0')
            .map(String::from)
            .collect())
    }

    fn path(
        &self,
        root: &str,
        queue: &Queue,
        action: &Action,
    ) -> Result<(String, Option<String>), Message> {
        if !check_base(Path::new(root), &self.run, queue.git())? {
            return Err(msg!("The ref to the queue base is missing"));
        }
        let ctx = self.attempt(root, queue, action)?;
        for path in [
            self.root.join("work"),
            self.root.join("git"),
            ctx.folder.clone(),
            ctx.folder.join("refs"),
            ctx.dir.clone(),
            ctx.dir.with_extension("owned"),
            ctx.dir.with_extension("releasing"),
            ctx.reservation(),
        ] {
            if path.is_symlink() {
                return Err(
                    format!("unexpected symlink in Git materials {}", path.display()).into(),
                );
            }
        }
        let w = ctx.scope.work;
        let mut pins = Vec::with_capacity(w.pins.len());
        for (attempt, oid) in &w.pins {
            let (job, _) = attempt.split_once(':').ok_or("invalid pin attempt")?;
            let generation = queue.generation(job).ok_or("unknown pin owner")?;
            let r = format!(
                "refs/autopilot/{}/{job}-{generation}/{}",
                self.run,
                key(attempt)
            );
            pins.push((r, oid.as_str()));
        }
        verify_refs(ctx.root, &pins)?;
        let existing = !action.assignment.git()
            || matches!(
                w.phase,
                Phase::AcceptCopy
                    | Phase::Capture
                    | Phase::Inspect
                    | Phase::Commit
                    | Phase::Seal
                    | Phase::Confirm
            );
        let owner = if existing {
            let owned = fs::read_to_string(ctx.dir.with_extension("owned")).map_err(error)?;
            let actual = identity(&ctx.dir)?;
            if owned.lines().next() != Some(&actual) {
                return Err(format!("worktree changed: {}", ctx.dir.display()).into());
            }
            if !ctx.registered_slot(&ctx.dir)? {
                return Err(
                    format!("not an owned detached worktree: {}", ctx.dir.display()).into(),
                );
            }
            Some(actual)
        } else {
            None
        };

        Ok((ctx.dir.display().to_string(), owner))
    }

    fn check_program(&self, root: &str, queue: &Queue, action: &Action) -> Result<(), Message> {
        let ctx = self.attempt(root, queue, action)?;
        let w = ctx.scope.work;
        // Repeat the check for each admission. A previous program can leave
        // a changed tree behind when interrupted or awaiting an answer.
        match w.phase {
            Phase::Verify | Phase::Recheck => ctx.check_copy(&w.candidate),
            Phase::Execute if queue.chains.contains_key(&action.job_id) => ctx.check_copy(&w.base),
            _ => Ok(()),
        }
    }

    fn perform(&self, root: &str, queue: &Queue, a: &Action) -> Result<Outcome, Message> {
        let ctx = self.attempt(root, queue, a)?;
        let result = ctx.perform().unwrap_or_else(|e| Outcome::Failed {
            message: e.english(),
        });
        receipt::publish(
            &ctx.receipt(),
            &(&self.run, &a.attempt_id, (ctx.scope.work.phase, &result)),
        )
        .map_err(error)?;
        Ok(result)
    }

    fn recover(&self, root: &str, queue: &Queue, a: &Action) -> Result<Option<Outcome>, Message> {
        let ctx = self.attempt(root, queue, a)?;
        if let Some((run, attempt, (phase, result))) =
            receipt::read::<(String, String, (Phase, Outcome))>(&ctx.receipt()).map_err(error)?
        {
            if run != self.run || attempt != a.attempt_id || phase != ctx.scope.work.phase {
                return Err("wrong Git action receipt".into());
            }
            if matches!(ctx.scope.work.phase, Phase::Checkout | Phase::GroupCheckout)
                && matches!(result, Outcome::Completed { .. })
            {
                return ctx.recover_checkout();
            }
            if matches!(
                ctx.scope.work.phase,
                Phase::CheckTarget | Phase::CheckCriteria
            ) && matches!(result, Outcome::Completed { .. })
            {
                return ctx.perform().map(Some);
            }
            if let Outcome::Fact {
                fact: Fact::Candidate { commit, .. },
            } = &result
                && ctx.scope.work.protected()
                && ctx.recover()? != Some(output("commit", commit))
            {
                return Err("receipt does not match retained candidate".into());
            }
            if ctx.scope.work.protected() && matches!(result, Outcome::Completed { .. }) {
                let confirmed = ctx
                    .recover()?
                    .ok_or("missing reference of completed attempt")?;
                if result != confirmed {
                    return Err("receipt does not match retained object".into());
                }
            }
            return Ok(Some(result));
        }

        match ctx.recover()? {
            Some(Outcome::Completed { outputs, .. })
                if matches!(ctx.scope.work.phase, Phase::Commit | Phase::Seal) =>
            {
                Ok(Some(ctx.prepared(
                    outputs["commit"].as_str().ok_or("missing commit")?,
                )))
            }
            recovered => Ok(recovered),
        }
    }
}

impl Attempt<'_> {
    fn receipt(&self) -> PathBuf {
        self.git.root.join("git").join(key(&self.action.attempt_id))
    }

    fn reference_marker(&self) -> Result<PathBuf, Message> {
        let file = self.folder.join("refs").join(key(&self.action.attempt_id));
        if file.is_symlink() {
            return Err("unexpected symlink in reference marker".into());
        }
        Ok(file)
    }

    fn own_reference(&self, id: &str) -> Result<(), Message> {
        let file = self.reference_marker()?;
        if file.try_exists().map_err(error)? {
            if fs::read_to_string(file).map_err(error)? != id {
                return Err("changed owned reference".into());
            }
        } else {
            receipt::publish_file(&file, |f| {
                use std::io::Write;
                f.write_all(id.as_bytes())
            })
            .map_err(error)?;
        }
        Ok(())
    }

    fn reference(&self) -> String {
        format!(
            "refs/autopilot/{}/{}",
            self.namespace,
            key(&self.action.attempt_id)
        )
    }

    fn reservation(&self) -> PathBuf {
        self.dir.with_extension("reserved")
    }

    fn registered_slot(&self, dir: &Path) -> Result<bool, Message> {
        registered_slot(dir, self.scope.queue.git())
    }

    fn recover_checkout(&self) -> Result<Option<Outcome>, Message> {
        let Some(slot) = receipt::read::<Reservation>(&self.reservation()).map_err(error)? else {
            return Ok(None);
        };
        if self.unfinished(&slot)? {
            return Ok(None);
        }

        let obstacle = |reason: &str| {
            Some(fact(Fact::Obstacle(format!(
                "{reason} at {}. Preserve the checkout, inspect git worktree list and {}. Restore the reserved tree or cancel --run ID and requeue after verifying ownership.",
                self.dir.display(),
                self.namespace
            ))))
        };
        if slot.base != self.scope.work.base || identity(&self.dir).as_ref() != Ok(&slot.identity) {
            return Ok(obstacle("unconfirmed worktree ownership"));
        }

        let location = self.dir.canonicalize().map_err(error)?;
        let entry = format!("worktree {}", location.display());
        let expected = format!("HEAD {}", slot.base);
        let reference = String::from("detached");
        let listing = git(self.root, &["worktree", "list", "--porcelain", "-z"])?;
        let registered = listing.split("\0\0").any(|record| {
            record
                .split('\0')
                .eq([entry.as_str(), expected.as_str(), reference.as_str()])
        });

        if !registered
            || !self.registered_slot(&self.dir)?
            || git(
                &self.dir,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )? != self.scope.queue.git().repository
            || head(&self.dir, "HEAD")? != slot.base
            || !git(
                &self.dir,
                &[
                    "status",
                    "--porcelain",
                    "--ignored",
                    "--untracked-files=all",
                    "--ignore-submodules=none",
                    "-z",
                ],
            )?
            .is_empty()
        {
            return Ok(obstacle(
                "unconfirmed registration, branch, HEAD or local files",
            ));
        }

        self.record(&slot.base)?;
        Ok(Some(output("base", &slot.base)))
    }

    fn create(&self, base: &str) -> Result<(), Message> {
        fs::create_dir_all(&self.folder).map_err(error)?;
        let dir = self.dir.to_str().ok_or("invalid path")?;
        let checkout = matches!(
            self.scope.work.phase,
            Phase::Checkout | Phase::GroupCheckout
        );
        let reserved = checkout && self.reservation().try_exists().map_err(error)?;
        if !reserved && self.dir.try_exists().map_err(error)? {
            return Err(format!("worktree collision {dir}").into());
        }
        // Git accepts an existing empty directory. Reserve its inode before
        // worktree add so a crash cannot turn a mere path into proof of ownership.
        if checkout && !reserved {
            fs::create_dir(&self.dir).map_err(error)?;
            let reservation = Reservation {
                identity: identity(&self.dir)?,
                base: base.into(),
            };
            receipt::publish(&self.reservation(), &reservation).map_err(error)?;
        }

        git(self.root, &["worktree", "add", "--detach", dir, base])?;
        self.record(base)
    }

    fn record(&self, expected: &str) -> Result<(), Message> {
        fs::write(
            self.dir.with_extension("owned"),
            format!(
                "{}\n{}\n{}",
                identity(&self.dir)?,
                head(&self.dir, "HEAD")?,
                expected
            ),
        )
        .map_err(Into::into)
    }

    fn author(&self) -> Result<Result<String, String>, Message> {
        let w = self.scope.work;
        if head(&self.dir, "HEAD")? != w.base
            || !self.registered_slot(&self.dir)?
            || !unchanged_index(&self.dir, &w.base)?
        {
            return Err("author changed HEAD or index".into());
        }
        snapshot(&self.dir, &w.base, &[&w.base])
    }

    // The author's snapshot and the result of a merge may only contain what
    // was already accepted into one of the versions they are made of.
    fn merged(&self) -> Result<Result<String, String>, Message> {
        let w = self.scope.work;
        snapshot(&self.dir, &w.target, &[&w.target, &w.source])
    }

    // An interrupted "git worktree add" leaves the reserved directory empty and
    // unknown to Git. Nothing in it can belong to anybody else.
    fn unfinished(&self, slot: &Reservation) -> Result<bool, Message> {
        Ok(slot.base == self.scope.work.base
            && identity(&self.dir).as_ref() == Ok(&slot.identity)
            && fs::read_dir(&self.dir).map_err(error)?.next().is_none()
            && !registered(self.root, &self.dir)?)
    }

    fn commit(&self, tree_id: &str, parents: &[&str]) -> Result<String, Message> {
        let reference = self.reference();
        let message = format!("Autopilot {} {}", self.namespace, self.action.attempt_id);
        let mut args = vec!["commit-tree", tree_id, "-m", &message];
        for parent in parents {
            args.extend(["-p", parent]);
        }
        let commit = git(self.root, &args)?;
        git(
            self.root,
            &["update-ref", "--no-deref", &reference, &commit, ""],
        )?;
        verify_refs(self.root, &[(reference, &commit)])?;
        self.own_reference(&commit)?;
        if tree(self.root, &commit)? != tree_id
            || git(self.root, &["log", "-1", "--format=%P", &commit])? != parents.join(" ")
        {
            return Err("created tree differs from verification".into());
        }
        Ok(commit)
    }

    fn check_copy(&self, base: &str) -> Result<(), Message> {
        match self.copy_change(base)? {
            Some(change) => Err(change.into()),
            None => Ok(()),
        }
    }

    fn copy_change(&self, base: &str) -> Result<Option<String>, Message> {
        let w = self.scope.work;
        // An uncommitted snapshot keeps the base index. Other copies
        // should still have both the index and the files of their commit.
        let expected = if w.tree.is_empty() { base } else { &w.tree };
        let mut exclude = vec![];
        if let Some(report) = &w.report {
            for (name, digest) in &report.artifacts {
                let path = report.outputs[name]
                    .as_str()
                    .ok_or("expected artifact path")?;
                let (actual, _) = crate::app::materials::snapshot(&self.dir, path, std::io::sink())
                    .map_err(error)?;
                if actual != *digest {
                    return Err(format!("changed artifact {path}").into());
                }
                exclude.push(self.dir.join(path));
            }
        }
        if !self.registered_slot(&self.dir)?
            || head(&self.dir, "HEAD")? != base
            || !unchanged_index(&self.dir, base)?
        {
            return Err(msg!(
                "Check the registration of worktree {dir}, HEAD and the index against {base} before resume",
                dir = self.dir.display(),
                base
            ));
        }
        let tmp = tempfile::tempdir()?;
        worktree_change(&self.dir, expected, &tmp.path().join("index"), |path| {
            exclude.contains(&self.dir.join(path))
        })
    }

    fn perform(&self) -> Result<Outcome, Message> {
        use Phase::*;
        let w = self.scope.work;
        match w.phase {
            Checkout => {
                let base = &w.base;
                if let Some(result) = self.recover_checkout()? {
                    return Ok(result);
                }

                // Past the check above a reservation is only an interrupted one.
                if !self.reservation().try_exists().map_err(error)?
                    && self.dir.try_exists().map_err(error)?
                {
                    return Ok(fact(Fact::Obstacle(format!(
                        "worktree collision {}. Inspect git worktree list and {}, preserve foreign files, free the path and resume",
                        self.dir.display(),
                        self.namespace
                    ))));
                }

                // Without a name for commits all the work of the author would
                // end in a refusal. Ask Git before the work begins.
                for name in ["GIT_AUTHOR_IDENT", "GIT_COMMITTER_IDENT"] {
                    git(self.root, &["var", name])?;
                }
                self.create(base)?;
                Ok(output("base", base))
            }
            GroupCheckout => {
                let base = &w.base;
                if let Some(result) = self.recover_checkout()? {
                    return Ok(result);
                }

                if !self.reservation().try_exists().map_err(error)?
                    && self.dir.try_exists().map_err(error)?
                {
                    return Ok(fact(Fact::Obstacle(format!(
                        "worktree collision {}. Inspect git worktree list and {}, preserve foreign files, free the path and resume",
                        self.dir.display(),
                        self.namespace
                    ))));
                }

                self.create(base)?;
                Ok(output("base", base))
            }
            Copy => {
                // A stop may have withdrawn a finished copy. Nothing has used
                // it yet, so only an intact one can be taken again.
                if self
                    .dir
                    .with_extension("owned")
                    .try_exists()
                    .map_err(error)?
                {
                    self.check_copy(&w.base)?;
                    return Ok(completed("isolated material"));
                }
                self.create(&w.base)?;
                if !w.tree.is_empty() {
                    git(
                        &self.dir,
                        &["restore", "--source", &w.tree, "--worktree", "--", "."],
                    )?;
                    if snapshot(&self.dir, &w.base, &[&w.tree])? != Ok(w.tree.clone()) {
                        return Err("review copy changed".into());
                    }
                    self.record(&w.tree)?;
                }
                Ok(completed("isolated material"))
            }
            // The author answers for a project whose check changes its files.
            Inspect | AcceptCopy if w.report.is_none() => {
                Ok(match self.copy_change(&w.candidate)? {
                    Some(change) => fact(Fact::Defect(change)),
                    None if w.phase == Inspect => completed("the copy is prepared"),
                    None => completed("verified on a clean copy of the commit"),
                })
            }
            AcceptCopy => {
                self.check_copy(&w.base)?;
                Ok(completed("material confirmed"))
            }
            Confirm => {
                self.check_copy(&w.candidate)?;
                Ok(completed("verified candidate confirmed"))
            }
            Capture | Commit => {
                let actual = match self.author()? {
                    Ok(tree) => tree,
                    Err(why) => return Ok(fact(Fact::Defect(why))),
                };
                if w.phase == Capture {
                    git(
                        self.root,
                        &["update-ref", "--no-deref", &self.reference(), &actual, ""],
                    )?;
                    verify_refs(self.root, &[(self.reference(), &actual)])?;
                    self.own_reference(&actual)?;
                    return Ok(output("tree", &actual));
                }
                if actual != w.tree {
                    return Ok(fact(Fact::Defect(format!(
                        "tree changed: {} → {actual}",
                        w.tree
                    ))));
                }
                Ok(self.prepared(&self.commit(&actual, &[&w.base])?))
            }
            Integrate | Seal => self.candidate(),
            InspectCandidate => Ok(completed(&format!("inspect {}", w.candidate))),
            CheckCriteria | CheckTarget => {
                let job = self.scope.job;
                let own = |attempt: &str| attempt.split_once(':').is_some_and(|(j, _)| j == job);
                let mut pins = w.pins.iter();
                if !pins.any(|(attempt, oid)| oid == &w.candidate && own(attempt)) {
                    return Err("unconfirmed commit reference".into());
                }
                // An independent commit has the queue base as its only parent.
                let confirmed = if self.scope.queue.chains[job].candidate.is_none() {
                    git(self.root, &["log", "-1", "--format=%P", &w.candidate])? == w.target
                } else {
                    ancestor(self.root, &w.target, &w.candidate)?
                        && ancestor(self.root, &w.source, &w.candidate)?
                };
                if !confirmed {
                    return Err("unconfirmed candidate or parent".into());
                }
                Ok(completed(&format!(
                    "confirmed {} → {}",
                    w.target, w.candidate
                )))
            }
            Cleanup => self.cleanup(),
            GroupRelease => self.release_group(),
            _ => Err("unexpected Git phase".into()),
        }
    }
}

impl Attempt<'_> {
    fn prepared(&self, commit: &str) -> Outcome {
        let base = &self.scope.queue.git().base;
        let target = &self.scope.work.target;
        let stats = |from: &str| changes(self.root, from, commit).map_err(|e| e.english());
        let job = stats(target);
        let series = if base == target {
            job.clone()
        } else {
            stats(base)
        };
        fact(Fact::Candidate {
            commit: commit.into(),
            job,
            series,
        })
    }
    fn candidate(&self) -> Result<Outcome, Message> {
        let w = self.scope.work;
        let target = w.target.clone();
        match w.phase {
            Phase::Integrate => {
                if ancestor(self.root, &target, &w.source)? {
                    self.create(&w.source)?;
                    return Ok(self.prepared(&w.source));
                }
                self.create(&target)?;
                let args = ["merge", "--no-edit", "--no-ff", "--no-commit", &w.source];
                let result = invoke(&self.dir, &args)?;
                if !result.status.success() {
                    let paths: Vec<_> =
                        git(&self.dir, &["diff", "--name-only", "--diff-filter=U", "-z"])?
                            .split_terminator('\0')
                            .map(str::to_owned)
                            .collect();
                    if paths.is_empty() {
                        return check(result, &args).map(|msg| completed(&msg));
                    }

                    let dependency = paths.iter().any(|p| {
                        p.ends_with(".lock")
                            || p.ends_with(".toml")
                            || p.ends_with("lock.json")
                            || p.ends_with("package.json")
                            || p.ends_with("lock.yaml")
                            || p.ends_with("requirements.txt")
                    });
                    let message = format!(
                        "{target} + {} in {}\n{paths:?}",
                        w.source,
                        self.dir.display()
                    );
                    return Ok(fact(Fact::MergeConflict {
                        paths,
                        message,
                        dependency,
                    }));
                }
                Ok(fact(Fact::ReadyToSeal))
            }
            Phase::Seal => {
                let current = head(&self.dir, "HEAD")?;
                if current != target && current != w.candidate {
                    return Err("integration HEAD changed".into());
                }
                if let Some((path, line)) = unresolved(&self.dir)? {
                    return Ok(fact(Fact::Conflict(format!(
                        "unresolved {path} in {}, line {line} is a conflict marker",
                        self.dir.display()
                    ))));
                }
                let actual = match self.merged()? {
                    Ok(tree) => tree,
                    Err(why) => return Ok(fact(Fact::Conflict(why))),
                };
                let commit = self.commit(&actual, &self.parents())?;
                self.align(&commit, &current)?;
                Ok(self.prepared(&commit))
            }
            _ => unreachable!(),
        }
    }

    fn align(&self, commit: &str, old: &str) -> Result<(), Message> {
        git(&self.dir, &["read-tree", commit])?;
        if self.dir.join(".git").is_file()
            && invoke(&self.dir, &["rev-parse", "--verify", "-q", "MERGE_HEAD"])?
                .status
                .success()
        {
            git(&self.dir, &["merge", "--quit"])?;
        }
        git(
            &self.dir,
            &["update-ref", "--no-deref", "HEAD", commit, old],
        )?;
        self.record(commit)
    }

    fn parents(&self) -> Vec<&str> {
        let w = self.scope.work;
        if w.phase == Phase::Commit {
            vec![&w.base]
        } else if w.base == w.target {
            vec![&w.source]
        } else {
            vec![&w.target, &w.source]
        }
    }

    fn recover(&self) -> Result<Option<Outcome>, Message> {
        let w = self.scope.work;
        match w.phase {
            Phase::Checkout | Phase::GroupCheckout => self.recover_checkout(),
            Phase::Cleanup => self.cleanup().map(Some),
            Phase::GroupRelease => self.release_group().map(Some),
            Phase::CheckTarget | Phase::CheckCriteria => self.perform().map(Some),
            Phase::Capture | Phase::Commit | Phase::Seal => {
                let reference = self.reference();
                let mut refs = direct_refs(self.root, &[&reference])?;
                if refs.is_empty() {
                    // Publication of the marker follows a verified update-ref.
                    // Losing the ref afterwards is not a pre-effect crash.
                    let marker = self.reference_marker()?;
                    if marker.try_exists().map_err(error)? {
                        return Err(msg!(
                            "Ref {reference} is lost. Check the SHA in {marker} and restore the ref before resume",
                            reference,
                            marker = marker.display()
                        ));
                    }
                    return Ok(None);
                }
                let rev = refs.remove(&reference).ok_or("unconfirmed reference")?;
                if w.phase == Phase::Capture {
                    if self.author()? != Ok(rev.clone()) {
                        return Err("mismatched recovered snapshot".into());
                    }
                    self.own_reference(&rev)?;
                    return Ok(Some(output("tree", &rev)));
                }
                let actual = if w.phase == Phase::Commit {
                    w.tree.clone()
                } else {
                    self.merged()?.unwrap_or_default()
                };
                let message = format!("Autopilot {} {}", self.namespace, self.action.attempt_id);
                if tree(self.root, &rev)? != actual
                    || git(self.root, &["log", "-1", "--format=%P", &rev])?
                        != self.parents().join(" ")
                    || git(self.root, &["log", "-1", "--format=%s", &rev])? != message
                {
                    return Err("mismatched recovered commit".into());
                }
                self.own_reference(&rev)?;
                if w.phase == Phase::Seal {
                    let old = head(&self.dir, "HEAD")?;
                    if old != rev && old != w.target && old != w.candidate {
                        return Err("integration HEAD changed".into());
                    }
                    if old != rev {
                        self.align(&rev, &old)?;
                    } else {
                        self.record(&rev)?;
                    }
                }
                Ok(Some(output("commit", &rev)))
            }
            _ => Ok(None),
        }
    }

    // A refusal here retains this checkout without revoking the result.
    // Ownership and durable copies are checked separately: losing either
    // is an error for the run, even if Git would refuse removal anyway.
    fn release(&self, dir: &Path, expected_head: &str, material: &str) -> Result<(), Message> {
        use crate::app::materials;
        use std::collections::BTreeMap;
        use std::os::unix::ffi::OsStrExt;

        if !self.registered_slot(dir)? || !registered(self.root, dir)? {
            return Err("unconfirmed registration".into());
        }
        unlocked(dir)?;
        if head(dir, "HEAD")? != expected_head || !unchanged_index(dir, "HEAD")? {
            return Err("changed HEAD or index".into());
        }

        let exact = tree(self.root, material)?;
        let restore = tree(self.root, expected_head)? != exact;
        let slot = dir
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("invalid slot")?;
        let mut saved = BTreeMap::new();
        for (name, hash) in &self.scope.work.saved_files {
            if let Some((owner, path)) = name.split_once('/')
                && owner == slot
            {
                saved.insert(path, hash);
            }
        }

        // Only Git's lists of untracked paths authorize deletion. In particular,
        // a reported artifact can name the worktree's own .git file.
        let tmp = tempfile::tempdir()?;
        let index = tmp.path().join("index");
        let mut remove = Vec::new();
        if let Some(change) = worktree_change(dir, &exact, &index, |path| {
            if !saved.contains_key(path) {
                return false;
            }
            remove.push(PathBuf::from(path));
            true
        })? {
            return Err(change.into());
        }

        // The accepted version supersedes earlier outputs at tracked paths.
        // Gitlinks can have a clean index even with a populated checkout.
        let tracked = indexed(dir, &index, &["ls-files", "--stage", "-z"])?;
        for entry in tracked.split_terminator('\0') {
            let (meta, path) = entry.split_once('\t').ok_or("invalid index entry")?;
            saved.remove(path);
            check_module(dir, meta, path)?;
        }
        for (path, hash) in saved {
            match materials::snapshot(dir, path, std::io::sink()) {
                Ok((actual, _)) if actual == *hash => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Err(format!("changed artifact {path}").into()),
            }
        }

        let args = [
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
        ];
        let out = command(dir)
            .env("GIT_INDEX_FILE", &index)
            .args(args)
            .output()?;
        // ls-files can exit successfully with an incomplete listing when
        // it cannot read a directory. No paths are safe to remove then.
        if out.status.success() && !out.stderr.is_empty() {
            return Err(error(String::from_utf8_lossy(&out.stderr).trim()).into());
        }
        let ignored = checked_bytes(out, &args)?;
        for name in ignored.split(|b| *b == 0).filter(|name| !name.is_empty()) {
            remove.push(PathBuf::from(std::ffi::OsStr::from_bytes(name)));
        }

        // Git can list both an ignored directory and its contents. Finish
        // children first and keep the ignore rules last at each depth so
        // that a self-ignored cache remains recognizable after a crash.
        remove.sort_by_cached_key(|path| {
            (
                std::cmp::Reverse(path.components().count()),
                path.ends_with(".gitignore"),
            )
        });
        for path in remove {
            discard(dir, &path)?;
        }

        if restore {
            git(dir, &["read-tree", &exact])?;
            git(
                dir,
                &[
                    "restore",
                    "--staged",
                    "--worktree",
                    "--source=HEAD",
                    "--",
                    ".",
                ],
            )?;
        }
        git(self.root, &["worktree", "remove", dir.to_str().unwrap()])?;
        Ok(())
    }

    fn release_group(&self) -> Result<Outcome, Message> {
        use std::os::unix::ffi::OsStrExt;

        let w = self.scope.work;
        let store = self.git.root.join("artifacts");
        for hash in w.saved_files.values() {
            crate::app::materials::verify(&store, hash).map_err(error)?;
        }
        if !w.slot.starts_with("group-") {
            return Err(format!("refusing temporary release of non-group slot {}", w.slot).into());
        }

        let dir = &self.dir;
        let owned = dir.with_extension("owned");
        let releasing = dir.with_extension("releasing");
        let reserved = self.reservation();
        let obstacle = |reason: &str| {
            Ok(fact(Fact::Obstacle(format!(
                "{reason} at {}. Preserve the worktree, inspect git worktree list and status, then resume.",
                dir.display()
            ))))
        };

        for path in [dir.as_path(), &owned, &releasing, &reserved] {
            if path.is_symlink() {
                return obstacle("unexpected symlink in worktree markers");
            }
        }
        if !owned.symlink_metadata().is_ok_and(|m| m.is_file()) {
            // An interrupted GroupCheckout before worktree add leaves at most
            // an empty reserved directory and its reservation marker.
            if let Some(res) = receipt::read::<Reservation>(&reserved).map_err(error)?
                && res.base == w.base
                && !registered(self.root, dir)?
            {
                match dir.symlink_metadata() {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        let _ = fs::remove_file(&reserved);
                        return Ok(completed("released empty reserved group worktree"));
                    }
                    Ok(meta)
                        if meta.is_dir()
                            && identity(dir).as_ref() == Ok(&res.identity)
                            && fs::read_dir(dir)?.next().is_none() =>
                    {
                        fs::remove_dir(dir).map_err(error)?;
                        let _ = fs::remove_file(&reserved);
                        return Ok(completed("released empty reserved group worktree"));
                    }
                    _ => {}
                }
            }
            return obstacle("lost worktree ownership marker");
        }
        let owned_data = fs::read_to_string(&owned).map_err(error)?;
        let mut lines = owned_data.lines();
        let (Some(owner), Some(expected_head), Some(expected_tree), None) =
            (lines.next(), lines.next(), lines.next(), lines.next())
        else {
            return obstacle("unconfirmed worktree ownership marker");
        };
        if expected_head != w.base || expected_tree != w.base {
            return obstacle("unexpected worktree base in ownership marker");
        }

        let resuming = match releasing.symlink_metadata() {
            Ok(meta) if meta.is_file() => {
                if fs::read_to_string(&releasing).map_err(error)? != owned_data {
                    return obstacle("unconfirmed release marker");
                }
                true
            }
            Ok(_) => return obstacle("unexpected release marker"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => return Err(error(e).into()),
        };

        match dir.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if !resuming {
                    return obstacle("lost worktree ownership (directory missing)");
                }
                if registered(self.root, dir)? {
                    return obstacle("dangling worktree registration after interrupted removal");
                }
                let _ = fs::remove_file(&reserved);
                return Ok(completed("released temporary group worktree"));
            }
            Err(e) => return Err(error(e).into()),
            Ok(meta) if !meta.is_dir() => return obstacle("unexpected non-directory worktree"),
            Ok(_) => {}
        }

        if identity(dir)? != owner {
            return obstacle("lost worktree ownership");
        }
        if !self.registered_slot(dir)? || !registered(self.root, dir)? {
            return obstacle("unexpected worktree registration");
        }
        if unlocked(dir).is_err() {
            return obstacle("locked worktree");
        }
        if head(dir, "HEAD")? != expected_head {
            return obstacle("unexpected worktree HEAD");
        }
        if !unchanged_index(dir, "HEAD")? {
            return obstacle("unexpected worktree index changes");
        }

        let tracked = git(dir, &["ls-files", "--stage", "-z"])?;
        let mut has_tracked = false;
        for entry in tracked.split_terminator('\0') {
            has_tracked = true;
            let (meta, path) = entry.split_once('\t').ok_or("invalid index entry")?;
            if let Err(why) = check_module(dir, meta, path) {
                return obstacle(&why.english());
            }
        }

        if !resuming {
            receipt::publish_file(&releasing, |f| {
                use std::io::Write;
                f.write_all(owned_data.as_bytes())
            })
            .map_err(error)?;
        }

        let args = ["ls-files", "-z", "--others", "--directory"];
        let out = command(dir).args(args).output().map_err(error)?;
        if !out.status.success() || !out.stderr.is_empty() {
            return obstacle("incomplete untracked file listing");
        }
        let mut remove: Vec<PathBuf> = out
            .stdout
            .split(|b| *b == 0)
            .filter(|name| !name.is_empty())
            .map(|name| PathBuf::from(std::ffi::OsStr::from_bytes(name)))
            .collect();
        remove.sort_by_cached_key(|path| {
            (
                std::cmp::Reverse(path.components().count()),
                path.ends_with(".gitignore"),
            )
        });
        for path in remove {
            if let Err(e) = discard(dir, &path) {
                return obstacle(&format!("cannot remove {}: {e}", path.display()));
            }
        }

        if has_tracked
            && let Err(e) = git(dir, &["restore", "--worktree", "--source=HEAD", "--", "."])
        {
            return obstacle(&format!(
                "cannot restore worktree: {}",
                Message::from(e).english()
            ));
        }
        if let Err(e) = git(self.root, &["worktree", "remove", dir.to_str().unwrap()]) {
            return obstacle(&format!(
                "cannot remove worktree: {}",
                Message::from(e).english()
            ));
        }
        let _ = fs::remove_file(&reserved);
        Ok(completed("released temporary group worktree"))
    }

    fn cleanup(&self) -> Result<Outcome, Message> {
        let w = self.scope.work;
        let store = self.git.root.join("artifacts");
        for hash in w.saved_files.values() {
            crate::app::materials::verify(&store, hash).map_err(error)?;
        }
        let mut preserved = Vec::new();
        // A missing marker must not make a live checkout invisible. A
        // removed checkout, on the other hand, needs no work on resume.
        for item in fs::read_dir(&self.folder)? {
            let item = item?;
            let kind = item.file_type()?;
            let dir = item.path();
            let group_marker = kind.is_file()
                && item.file_name().to_str().is_some_and(|name| {
                    name.starts_with("group-")
                        && (name.ends_with(".reserved") || name.ends_with(".releasing"))
                });
            if item.file_name() == "refs"
                || group_marker
                || (kind.is_file()
                    && (dir.extension().is_some_and(|s| s == "owned") || dir == self.reservation()))
            {
                continue;
            }
            let marker = dir.with_extension("owned");
            if kind.is_dir()
                && !marker.symlink_metadata().is_ok_and(|m| m.is_file())
                && item
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.starts_with("group-"))
                && let Some(res) =
                    receipt::read::<Reservation>(&dir.with_extension("reserved")).map_err(error)?
                && identity(&dir).as_ref() == Ok(&res.identity)
                && fs::read_dir(&dir)?.next().is_none()
                && !registered(self.root, &dir)?
            {
                let _ = fs::remove_dir(&dir);
                let _ = fs::remove_file(dir.with_extension("reserved"));
                continue;
            }
            if !kind.is_dir() || marker.is_symlink() || !marker.is_file() {
                return Err(format!("missing ownership for {}", dir.display()).into());
            }
            let data = fs::read_to_string(&marker).map_err(error)?;
            let mut lines = data.lines();
            let owner = lines.next().ok_or("missing ownership")?;
            let expected_head = lines.next().ok_or("missing HEAD")?;
            let expected = lines.next().ok_or("missing expected object")?;
            if identity(&dir)? != owner {
                return Err(format!("changed owner {}", dir.display()).into());
            }
            let is_author = dir == self.dir && !w.source.is_empty();
            let material = if is_author { &w.source } else { expected };
            if let Err(why) = self.release(&dir, expected_head, material) {
                preserved.push(format!("{}: {}", dir.display(), why.english()));
            }
        }
        Ok(completed(&format!(
            "released clean worktrees, retained {preserved:?}"
        )))
    }
}
