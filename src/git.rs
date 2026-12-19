pub(crate) mod cleanup;

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Output};

use crate::app::{Error, Target};

fn command(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    // A terminal interrupt belongs to the driver. Git must reach a verifiable boundary.
    cmd.process_group(0)
        .current_dir(dir)
        .env_clear()
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("AUTOPILOT_ROLE", "executor");
    for name in ["HOME", "PATH"] {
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

fn invoke(dir: &Path, args: &[&str]) -> Result<Output, String> {
    command(dir)
        .args(args)
        .output()
        .map_err(|e| format!("git {args:?}: {e}"))
}

fn checked_bytes(out: Output, args: &[&str]) -> Result<Vec<u8>, String> {
    if !out.status.success() {
        return Err(format!(
            "git {args:?}: {} {}",
            String::from_utf8_lossy(&out.stderr),
            String::from_utf8_lossy(&out.stdout)
        ));
    }
    Ok(out.stdout)
}

fn check(out: Output, args: &[&str]) -> Result<String, String> {
    String::from_utf8(checked_bytes(out, args)?).map_err(|e| e.to_string())
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    Ok(check(invoke(dir, args)?, args)?
        .trim_end_matches('\n')
        .to_string())
}

pub(crate) fn scope(root: &str) -> Result<Target, Error> {
    let dir = Path::new(root);
    let probe = |args: &[&str]| {
        command(dir)
            .args(args)
            .output()
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => {
                    Error::MissingTool("Git недоступен. Проверьте PATH".into())
                }
                _ => Error::Git(format!("git {}: {e}", args[0])),
            })
    };

    let top = probe(&["rev-parse", "--show-toplevel"])?;
    if !top.status.success() && !dir.join(".git").try_exists().map_err(Error::io)? {
        return Err(Error::Request("Для очереди нужен репозиторий Git".into()));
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
    )
    .map_err(Error::Git)?;
    let args = ["symbolic-ref", "-q", "HEAD"];
    let head = probe(&args)?;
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
    )
    .map_err(Error::Git)?;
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

fn check_base(root: &Path, id: &str, target: &Target) -> Result<bool, String> {
    let common = git(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    if common != target.repository
        || receipt::identity(Path::new(&common)).map_err(error)? != target.repository_id
    {
        return Err("Репозиторий очереди изменился".into());
    }

    let reference = base_ref(id);
    let symbolic = invoke(root, &["symbolic-ref", "-q", &reference])?;
    if symbolic.status.code() != Some(1) {
        return Err(format!("Нельзя подтвердить прямую ссылку {reference}"));
    }

    let result = invoke(root, &["show-ref", "--verify", "--hash", &reference])?;
    if result.status.success() {
        if result.stdout.trim_ascii() != target.base.as_bytes() {
            return Err(format!("{reference}: ожидалась база {}", target.base));
        }
        return Ok(true);
    }

    let found = git(root, &["for-each-ref", "--format=%(refname)", &reference])?;
    if !found.is_empty() {
        return Err(format!("Не удалось сверить {reference}"));
    }
    Ok(false)
}

pub(crate) fn ensure_base(id: &str, root: &str, target: &Target) -> Result<(), Error> {
    let root = Path::new(root);
    let reference = base_ref(id);
    let exists = check_base(root, id, target).map_err(Error::Conflict)?;
    git(
        root,
        &["cat-file", "-e", &format!("{}^{{commit}}", target.base)],
    )
    .map_err(Error::Git)?;
    if !exists
        && let Err(e) = git(
            root,
            &["update-ref", "--no-deref", &reference, &target.base, ""],
        )
        && !check_base(root, id, target).map_err(Error::Conflict)?
    {
        return Err(Error::Git(e));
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

pub(crate) fn documents(root: &Path, rev: &str, dirs: &[&str]) -> Result<Documents, String> {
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
        return check(output, &args).map(|_| docs);
    }
    let mut data = output.stdout.as_slice();

    for (path, blob) in selected {
        let mut header = String::new();
        data.read_line(&mut header).map_err(error)?;
        let len = header
            .trim_end()
            .strip_prefix(&format!("{blob} blob "))
            .and_then(|s| s.parse::<usize>().ok())
            .ok_or_else(|| format!("unexpected git object for {path}: {header}"))?;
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
pub(crate) fn uncommitted(root: &Path, docs: &Documents, dirs: &[&str]) -> Result<Names, String> {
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
use crate::app::{Action, Fact, Map, Names, Outcome, Phase, Plan};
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

fn changes(root: &Path, from: &str, to: &str) -> Result<crate::app::Counts, String> {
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
        ));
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

fn ancestor(root: &Path, old: &str, new: &str) -> Result<bool, String> {
    let args = ["merge-base", "--is-ancestor", old, new];
    let out = invoke(root, &args)?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => check(out, &args).map(|_| true),
    }
}

fn head(root: &Path, rev: &str) -> Result<String, String> {
    git(root, &["rev-parse", "--verify", rev])
}

fn tree(root: &Path, rev: &str) -> Result<String, String> {
    head(root, &format!("{rev}^{{tree}}"))
}

// Build an index from an explicit commit. In particular the author's real
// index continues to describe the base while the submission is under review.
fn snapshot(dir: &Path, base: &str) -> Result<String, String> {
    snapshot_excluding(dir, base, &[])
}

fn snapshot_excluding(dir: &Path, base: &str, exclude: &[&str]) -> Result<String, String> {
    let tmp = tempfile::tempdir().map_err(error)?;
    let index = tmp.path().join("index");
    let run = |args: &[&str]| -> Result<String, String> {
        let out = command(dir)
            .env("GIT_INDEX_FILE", &index)
            .args(args)
            .output()
            .map_err(error)?;
        Ok(check(out, args)?.trim_end_matches('\n').to_owned())
    };
    run(&["read-tree", base])?;
    let paths = run(&[
        "ls-files",
        "-z",
        "--modified",
        "--others",
        "--exclude-standard",
    ])?;
    for path in paths.split_terminator('\0') {
        let lower = path.to_ascii_lowercase();
        if lower.split('/').any(|s| {
            matches!(
                s,
                ".autopilot"
                    | "node_modules"
                    | "target"
                    | ".ssh"
                    | "credentials"
                    | "credentials.json"
                    | "id_rsa"
                    | "id_ed25519"
                    | ".npmrc"
                    | ".netrc"
            ) || s.starts_with(".env") && s != ".env.example"
        }) || [".key", ".pem", ".p12", ".pfx", ".sqlite3", ".o", ".class"]
            .iter()
            .any(|s| lower.ends_with(s))
        {
            return Err(format!("unapproved artifact or secret {path}"));
        }
        let file = dir.join(path);
        if file.is_symlink() || file.is_dir() {
            return Err(format!("ambiguous material {path}"));
        }
    }
    run(&["add", "-A", "--", "."])?;
    for path in exclude {
        run(&["update-index", "--force-remove", "--", path])?;
    }
    run(&["write-tree"])
}

fn identity(path: &Path) -> Result<String, String> {
    receipt::identity(path).map_err(error)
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
        queue: &'a crate::app::Queue,
        a: &'a Action,
    ) -> Attempt<'a> {
        let job = &a.job_id;
        let work = a.work.as_ref().unwrap();
        let generation = queue
            .jobs
            .iter()
            .find(|j| j.job_id == *job)
            .map_or(0, |j| j.generation);
        let assignment = format!("{job}-{generation}");
        let folder = self.root.join("work").join(&assignment);
        let dir = folder.join(&work.slot);
        let namespace = format!("{}/{assignment}", self.run);
        Attempt {
            root: Path::new(root),
            scope: Inspection { queue, job, work },
            git: self,
            action: a,
            folder,
            dir,
            namespace,
        }
    }
}

fn verify_ref(root: &Path, reference: &str, oid: &str) -> Result<(), String> {
    let args = ["symbolic-ref", "-q", reference];
    if invoke(root, &args)?.status.code() != Some(1) || head(root, reference)? != oid {
        return Err(format!("unconfirmed reference {reference}, expected {oid}"));
    }
    git(root, &["cat-file", "-e", oid])?;
    Ok(())
}

impl Workspace for Git {
    fn source_head(&self, root: &str, branch: &str) -> Result<String, String> {
        head(Path::new(root), branch)
    }

    fn documents(
        &self,
        root: &str,
        rev: &str,
        dirs: &[&str],
    ) -> Result<crate::app::sources::Documents, String> {
        Ok(documents(Path::new(root), rev, dirs)?.content)
    }

    fn changes(
        &self,
        root: &str,
        before: &str,
        after: &str,
        folders: &Names,
    ) -> Result<Names, String> {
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

    fn path(&self, plan: &Plan, action: &Action) -> Result<(String, Option<String>), String> {
        let queue = plan.queue.as_ref().unwrap();
        if !check_base(Path::new(&plan.workspace), &self.run, queue.git())? {
            return Err("Отсутствует ссылка на базу очереди".into());
        }
        let ctx = self.attempt(&plan.workspace, queue, action);
        for path in [
            self.root.join("work"),
            self.root.join("git"),
            ctx.folder.clone(),
            ctx.folder.join("refs"),
            ctx.dir.clone(),
            ctx.dir.with_extension("owned"),
            ctx.reservation(),
        ] {
            if path.is_symlink() {
                return Err(format!("unsafe Git materials {}", path.display()));
            }
        }
        let w = ctx.scope.work;
        for (attempt, oid) in &w.pins {
            let job = attempt.split_once(':').unwrap().0;
            let generation = queue
                .jobs
                .iter()
                .find(|j| j.job_id == job)
                .ok_or("unknown pin owner")?
                .generation;
            let r = format!(
                "refs/autopilot/{}/{job}-{generation}/{}",
                self.run,
                key(attempt)
            );
            verify_ref(ctx.root, &r, oid)?;
        }
        let existing = !action.assignment.git()
            || matches!(
                w.phase,
                Phase::CheckCopy
                    | Phase::AcceptCopy
                    | Phase::Capture
                    | Phase::Inspect
                    | Phase::Commit
                    | Phase::Seal
            )
            || w.phase == Phase::Confirm && w.candidate != w.target;
        let owner = if existing {
            let owned = fs::read_to_string(ctx.dir.with_extension("owned")).map_err(error)?;
            let actual = identity(&ctx.dir)?;
            if owned.lines().next() != Some(&actual) {
                return Err(format!("worktree changed: {}", ctx.dir.display()));
            }
            if !ctx.registered_slot(&ctx.dir)? {
                return Err(format!(
                    "not an owned detached worktree: {}",
                    ctx.dir.display()
                ));
            }
            Some(actual)
        } else {
            None
        };

        Ok((ctx.dir.display().to_string(), owner))
    }

    fn perform(
        &self,
        root: &str,
        queue: &crate::app::Queue,
        a: &Action,
    ) -> Result<Outcome, String> {
        let ctx = self.attempt(root, queue, a);
        let result = ctx
            .perform()
            .unwrap_or_else(|message| Outcome::Failed { message });
        receipt::publish(
            &ctx.receipt(),
            &(&self.run, &a.attempt_id, ctx.scope.work.phase, &result),
        )
        .map_err(error)?;
        Ok(result)
    }

    fn recover(
        &self,
        root: &str,
        queue: &crate::app::Queue,
        a: &Action,
    ) -> Result<Option<Outcome>, String> {
        let ctx = self.attempt(root, queue, a);
        if let Some((run, attempt, phase, result)) =
            receipt::read::<(String, String, Phase, Outcome)>(&ctx.receipt()).map_err(error)?
        {
            if run != self.run || attempt != a.attempt_id || phase != ctx.scope.work.phase {
                return Err("wrong Git action receipt".into());
            }
            if ctx.scope.work.phase == Phase::Checkout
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
                && phase == Phase::Seal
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
            Some(Outcome::Completed { outputs, .. }) if ctx.scope.work.phase == Phase::Seal => Ok(
                Some(ctx.prepared(outputs["commit"].as_str().ok_or("missing candidate")?)),
            ),
            recovered => Ok(recovered),
        }
    }
}

impl Attempt<'_> {
    fn receipt(&self) -> PathBuf {
        self.git.root.join("git").join(key(&self.action.attempt_id))
    }

    fn own_reference(&self, id: &str) -> Result<(), String> {
        let dir = self.folder.join("refs");
        fs::create_dir_all(&dir).map_err(error)?;
        let file = dir.join(key(&self.action.attempt_id));
        if file.is_symlink() {
            return Err("unsafe reference marker".into());
        }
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

    fn registered_slot(&self, dir: &Path) -> Result<bool, String> {
        let pointer = dir.join(".git");
        if !pointer.is_file() || pointer.is_symlink() {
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
            )? == self.scope.queue.git().repository),
            _ => check(out, &args).map(|_| false),
        }
    }

    fn recover_checkout(&self) -> Result<Option<Outcome>, String> {
        let Some(slot) = receipt::read::<Reservation>(&self.reservation()).map_err(error)? else {
            return Ok(None);
        };

        let obstacle = |reason: &str| {
            Some(fact(Fact::Obstacle(format!(
                "{reason} at {}. Preserve the checkout, inspect git worktree list and {}. Restore the reserved tree or stop --abandon --run ID and requeue after verifying ownership.",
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

    fn create(&self, base: &str) -> Result<(), String> {
        fs::create_dir_all(&self.folder).map_err(error)?;
        let dir = self.dir.to_str().ok_or("invalid path")?;
        if self.dir.try_exists().map_err(error)? {
            return Err(format!("worktree collision {dir}"));
        }
        // Git accepts an existing empty directory. Reserve its inode before
        // worktree add so a crash cannot turn a mere path into proof of ownership.
        if self.scope.work.phase == Phase::Checkout {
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

    fn record(&self, expected: &str) -> Result<(), String> {
        fs::write(
            self.dir.with_extension("owned"),
            format!(
                "{}\n{}\n{}",
                identity(&self.dir)?,
                head(&self.dir, "HEAD")?,
                expected
            ),
        )
        .map_err(error)
    }

    fn author(&self) -> Result<String, String> {
        let w = self.scope.work;
        if head(&self.dir, "HEAD")? != w.base
            || !self.registered_slot(&self.dir)?
            || !git(&self.dir, &["diff", "--cached", "--name-only", &w.base])?.is_empty()
        {
            return Err("author changed HEAD or index".into());
        }
        snapshot(&self.dir, &w.base)
    }

    fn commit(&self, tree_id: &str, parents: &[&str]) -> Result<String, String> {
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
        verify_ref(self.root, &reference, &commit)?;
        self.own_reference(&commit)?;
        if tree(self.root, &commit)? != tree_id
            || git(self.root, &["log", "-1", "--format=%P", &commit])? != parents.join(" ")
        {
            return Err("created tree differs from verification".into());
        }
        Ok(commit)
    }

    fn perform(&self) -> Result<Outcome, String> {
        use Phase::*;
        let w = self.scope.work;
        match w.phase {
            Checkout => {
                let base = &w.base;
                if let Some(result) = self.recover_checkout()? {
                    return Ok(result);
                }

                if self.dir.try_exists().map_err(error)? {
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
                self.create(&w.base)?;
                if !w.tree.is_empty() {
                    git(
                        &self.dir,
                        &["restore", "--source", &w.tree, "--worktree", "--", "."],
                    )?;
                    if snapshot(&self.dir, &w.base)? != w.tree {
                        return Err("review copy changed".into());
                    }
                    self.record(&w.tree)?;
                }
                Ok(completed("isolated material"))
            }
            CheckCopy | AcceptCopy => {
                let expected = if w.tree.is_empty() {
                    tree(&self.dir, &w.base)?
                } else {
                    w.tree.clone()
                };
                let mut exclude = vec![];
                if let Some(report) = &w.report {
                    for (name, digest) in &report.artifacts {
                        let path = report.outputs[name]
                            .as_str()
                            .ok_or("expected artifact path")?;
                        let file = self.dir.join(path);
                        let bytes = fs::read(file).map_err(error)?;
                        if receipt::digest(&bytes) != *digest {
                            return Err(format!("changed artifact {path}"));
                        }
                        exclude.push(path);
                    }
                }
                if !self.registered_slot(&self.dir)?
                    || head(&self.dir, "HEAD")? != w.base
                    || tree(&self.dir, &w.base)? != git(&self.dir, &["write-tree"])?
                    || snapshot_excluding(&self.dir, &w.base, &exclude)? != expected
                {
                    return Err(format!("copy differs from {expected}"));
                }
                Ok(completed("material confirmed"))
            }
            Capture | Inspect | Commit => {
                let actual = self.author()?;
                if w.phase == Capture {
                    git(
                        self.root,
                        &["update-ref", "--no-deref", &self.reference(), &actual, ""],
                    )?;
                    verify_ref(self.root, &self.reference(), &actual)?;
                    self.own_reference(&actual)?;
                    return Ok(output("tree", &actual));
                }
                if actual != w.tree {
                    return Ok(fact(Fact::Defect(format!(
                        "tree changed: {} → {actual}",
                        w.tree
                    ))));
                }
                if w.phase == Inspect {
                    return Ok(completed(&format!("verify {actual}")));
                }
                Ok(output("commit", &self.commit(&actual, &[&w.base])?))
            }
            Integrate | Seal | Confirm => self.candidate(),
            InspectCandidate => Ok(completed(&format!("inspect {}", w.candidate))),
            CheckCriteria | CheckTarget => {
                if !w.pins.values().any(|oid| oid == &w.candidate)
                    || !ancestor(self.root, &w.target, &w.candidate)?
                    || !ancestor(self.root, &w.source, &w.candidate)?
                {
                    return Err("unconfirmed candidate or parent".into());
                }
                Ok(completed(&format!(
                    "confirmed {} → {}",
                    w.target, w.candidate
                )))
            }
            Cleanup => self.cleanup(),
            _ => Err("unexpected Git phase".into()),
        }
    }
}

impl Attempt<'_> {
    fn prepared(&self, commit: &str) -> Outcome {
        let base = &self.scope.queue.git().base;
        let target = &self.scope.work.target;
        let job = changes(self.root, target, commit);
        let series = if base == target {
            job.clone()
        } else {
            changes(self.root, base, commit)
        };
        fact(Fact::Candidate {
            commit: commit.into(),
            job,
            series,
        })
    }
    fn candidate(&self) -> Result<Outcome, String> {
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
                let unresolved = git(&self.dir, &["diff", "--name-only", "--diff-filter=U", "-z"])?;
                for path in unresolved.split_terminator('\0') {
                    let file = self.dir.join(path);
                    if file.try_exists().map_err(error)?
                        && fs::read_to_string(file).map_err(error)?.lines().any(|l| {
                            l.starts_with("<<<<<<<") || l.starts_with(">>>>>>>") || l == "======="
                        })
                    {
                        return Ok(fact(Fact::Conflict(format!(
                            "unresolved {path} in {}",
                            self.dir.display()
                        ))));
                    }
                }
                let actual = snapshot(&self.dir, &target)?;
                let commit = self.commit(&actual, &self.parents())?;
                self.align(&commit, &current)?;
                Ok(self.prepared(&commit))
            }
            Phase::Confirm => {
                if !self.registered_slot(&self.dir)?
                    || git(&self.dir, &["write-tree"])? != tree(self.root, &w.candidate)?
                    || (head(&self.dir, "HEAD")? != w.candidate
                        || snapshot(&self.dir, &w.candidate)? != tree(self.root, &w.candidate)?)
                {
                    return Err(format!(
                        "candidate changed during verification {}",
                        w.candidate
                    ));
                }
                Ok(completed("verified on candidate commit"))
            }
            _ => unreachable!(),
        }
    }

    fn align(&self, commit: &str, old: &str) -> Result<(), String> {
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

    fn recover(&self) -> Result<Option<Outcome>, String> {
        let w = self.scope.work;
        match w.phase {
            Phase::Checkout => self.recover_checkout(),
            Phase::Cleanup => self.cleanup().map(Some),
            Phase::CheckTarget | Phase::CheckCriteria => self.perform().map(Some),
            Phase::Capture | Phase::Commit | Phase::Seal => {
                let reference = self.reference();
                let rev = git(
                    self.root,
                    &["for-each-ref", "--format=%(objectname)", &reference],
                )?;
                if rev.is_empty() {
                    return Ok(None);
                }
                verify_ref(self.root, &reference, &rev)?;
                if w.phase == Phase::Capture {
                    if self.author()? != rev {
                        return Err("mismatched recovered snapshot".into());
                    }
                    self.own_reference(&rev)?;
                    return Ok(Some(output("tree", &rev)));
                }
                let actual = if w.phase == Phase::Commit {
                    w.tree.clone()
                } else {
                    snapshot(&self.dir, &w.target)?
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

    // worktree remove silently drops ignored files. Keep the checkout if
    // even one is unaccounted for, differs, or has lost its saved copy.
    fn ignored_saved(&self, dir: &Path) -> Result<bool, String> {
        use crate::app::materials;
        let args = [
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
        ];
        let files = checked_bytes(invoke(dir, &args)?, &args)?;
        let slot = dir
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("invalid slot")?;
        for name in files.split(|b| *b == 0).filter(|name| !name.is_empty()) {
            let Ok(path) = std::str::from_utf8(name) else {
                return Ok(false);
            };
            let Some(hash) = self.scope.work.saved_files.get(&format!("{slot}/{path}")) else {
                return Ok(false);
            };
            let (actual, _) = materials::snapshot(dir, path, std::io::sink()).map_err(error)?;
            if actual != *hash {
                return Ok(false);
            }
            materials::verify(&self.git.root.join("artifacts"), hash).map_err(error)?;
        }
        Ok(true)
    }

    fn cleanup(&self) -> Result<Outcome, String> {
        let w = self.scope.work;
        let mut preserved = Vec::new();
        for item in fs::read_dir(&self.folder).map_err(error)? {
            let marker = item.map_err(error)?.path();
            if marker.extension().is_none_or(|s| s != "owned") {
                continue;
            }
            let dir = marker.with_extension("");
            if marker.is_symlink() {
                return Err("unsafe worktree marker".into());
            }
            let data = fs::read_to_string(&marker).map_err(error)?;
            let mut lines = data.lines();
            let owner = lines.next().ok_or("missing ownership")?;
            let expected_head = lines.next().ok_or("missing HEAD")?;
            let expected = lines.next().ok_or("missing expected object")?;
            if !dir.try_exists().map_err(error)? {
                continue;
            }
            if identity(&dir)? != owner {
                return Err(format!("changed owner {}", dir.display()));
            }
            let old = head(&dir, "HEAD")?;
            let admin = PathBuf::from(git(&dir, &["rev-parse", "--absolute-git-dir"])?);
            if old != expected_head
                || !self.registered_slot(&dir)?
                || admin.join("locked").try_exists().map_err(error)?
                || admin.join("index.lock").try_exists().map_err(error)?
            {
                preserved.push(dir);
                continue;
            }
            let is_author = dir == self.dir && !w.source.is_empty();
            let material = if is_author { &w.source } else { expected };
            let exact = tree(self.root, material)?;
            if snapshot(&dir, &old)? != exact
                || !git(&dir, &["diff", "--cached", "--name-only", "HEAD"])?.is_empty()
                || !self.ignored_saved(&dir)?
            {
                preserved.push(dir);
                continue;
            }
            if tree(self.root, &old)? != exact {
                git(&dir, &["read-tree", &exact])?;
                git(
                    &dir,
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
        }
        Ok(completed(&format!(
            "released clean worktrees, retained {preserved:?}"
        )))
    }
}
