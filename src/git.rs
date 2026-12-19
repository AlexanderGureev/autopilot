pub(crate) mod cleanup;
mod index;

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

fn check(out: Output, args: &[&str]) -> Result<String, String> {
    if !out.status.success() {
        return Err(format!(
            "git {args:?}: {} {}",
            String::from_utf8_lossy(&out.stderr),
            String::from_utf8_lossy(&out.stdout)
        ));
    }
    String::from_utf8(out.stdout).map_err(|e| e.to_string())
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
    pub files: Map<String>,
    executable: Names,
    blobs: Map<String>,
}

impl Documents {
    fn validate_against(&self, prior: &Self, scope: &Inspection<'_>) -> Result<(), String> {
        for path in self.executable.symmetric_difference(&prior.executable) {
            if self.files.contains_key(path) && prior.files.contains_key(path) {
                return Err(format!("preserve file mode of {path}"));
            }
        }
        scope.validate_changes(&prior.files, &self.files)
    }
}

pub(crate) fn documents(root: &Path, rev: &str, dirs: &[&str]) -> Result<Documents, String> {
    use std::io::{BufRead, Seek, Write};

    let mut args = vec!["--literal-pathspecs", "ls-tree", "-r", "-z", rev, "--"];
    args.extend(dirs);
    let listing = git(root, &args)?;
    let mut entries = Vec::new();
    let mut docs = Documents::default();

    for entry in listing.split_terminator('\0') {
        let (meta, path) = entry.split_once('\t').ok_or("invalid ls-tree")?;
        if !path.ends_with(".md") {
            continue;
        }
        if meta.starts_with("100755 ") {
            docs.executable.insert(path.into());
        } else if !meta.starts_with("100644 ") {
            return Err(format!("expected regular Markdown file {path}"));
        }

        let blob = meta.split_whitespace().last().ok_or("missing blob")?;
        docs.blobs.insert(path.into(), blob.into());
        entries.push((path, blob));
    }

    if entries.is_empty() {
        return Ok(docs);
    }

    // A seekable input avoids blocking on a full stdout pipe for large catalogs.
    let mut input = tempfile::tempfile().map_err(error)?;
    for (_, blob) in &entries {
        writeln!(input, "{blob}").map_err(error)?;
    }
    input.rewind().map_err(error)?;

    let args = ["cat-file", "--batch"];
    let output = command(root)
        .args(args)
        .stdin(input)
        .output()
        .map_err(error)?;
    let batch = check(output, &args)?;
    let mut data = batch.as_bytes();

    for (path, blob) in entries {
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
        docs.files.insert(
            path.into(),
            std::str::from_utf8(bytes).map_err(error)?.to_owned(),
        );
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
        git(root, &args)
    };
    let mut dirty: Names = list("--others")?
        .split_terminator('\0')
        .map(String::from)
        .collect();
    let mut tracked = Names::new();
    for entry in list("--stage")?.split_terminator('\0') {
        let (meta, path) = entry.split_once('\t').ok_or("invalid index entry")?;
        let executable = docs.executable.contains(path);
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
            || docs.files[path].as_bytes() != bytes
        {
            dirty.insert(path.into());
        }
    }
    dirty.extend(docs.files.keys().filter(|p| !tracked.contains(*p)).cloned());
    Ok(dirty)
}

fn changed(root: &Path, rev: &str, dirs: &[&str]) -> Result<crate::app::Names, String> {
    let mut paths = crate::app::Names::new();
    for mut args in [
        vec!["diff", "--no-renames", "--name-only", "-z", rev, "--"],
        vec!["ls-files", "--others", "-z", "--"],
        vec![
            "diff",
            "--cached",
            "--no-renames",
            "--name-only",
            "-z",
            rev,
            "--",
        ],
    ] {
        args.insert(0, "--literal-pathspecs");
        args.extend(dirs);
        paths.extend(git(root, &args)?.split_terminator('\0').map(String::from));
    }
    Ok(paths)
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
    e.to_string()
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
    branch: Option<String>,
}

struct Attempt<'a> {
    root: &'a Path,
    scope: Inspection<'a>,
    git: &'a Git,
    action: &'a Action,
    folder: PathBuf,
    dir: PathBuf,
    branch: String,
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
        let branch = format!("autopilot/{}/{assignment}", self.run);
        Attempt {
            root: Path::new(root),
            scope: Inspection { queue, job, work },
            git: self,
            action: a,
            folder,
            dir,
            branch,
        }
    }
}

impl Workspace for Git {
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
            return Ok(Some(result));
        }

        ctx.recover()
    }
}

impl Attempt<'_> {
    fn receipt(&self) -> PathBuf {
        self.git.root.join("git").join(key(&self.action.attempt_id))
    }

    fn target(&self) -> Result<String, String> {
        head(self.root, &self.scope.queue.git().branch)
    }

    fn matches_delivery(&self, accepted: &str, current: &str) -> Result<bool, String> {
        let w = self.scope.work;
        if self.check(current, true)?.is_some() {
            return Ok(false);
        }
        if accepted == current {
            return Ok(true);
        }

        // Reachability alone also holds after a revert or an "ours" merge.
        // Require unchanged delivered paths; unrelated later commits are fine.
        let paths = git(
            self.root,
            &[
                "diff",
                "--no-renames",
                "--name-only",
                "-z",
                &w.base,
                accepted,
            ],
        )?;
        let mut args = vec![
            "--literal-pathspecs",
            "diff",
            "--name-only",
            "-z",
            accepted,
            current,
            "--",
        ];
        args.extend(paths.split_terminator('\0'));
        Ok(git(self.root, &args)?.is_empty())
    }

    fn affected_paths(&self) -> Result<String, String> {
        let work = self.scope.work;
        git(
            self.root,
            &[
                "diff",
                "--name-only",
                "--no-renames",
                "-z",
                &work.target,
                &work.candidate,
            ],
        )
    }

    fn delivered_files_match(
        &self,
        run: impl Fn(&[&str]) -> Result<String, String>,
    ) -> Result<bool, String> {
        let paths = self.affected_paths()?;
        let affected = paths.split_terminator('\0').collect::<Vec<_>>();
        for chunk in affected.chunks(128) {
            for mut args in [
                vec![
                    "--literal-pathspecs",
                    "diff",
                    "--name-only",
                    "-z",
                    &self.scope.work.candidate,
                    "--",
                ],
                vec!["--literal-pathspecs", "ls-files", "--others", "-z", "--"],
            ] {
                args.extend(chunk);
                if !run(&args)?.is_empty() {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    fn partial(&self) -> Result<bool, String> {
        let w = self.scope.work;
        Ok(w.target != w.candidate
            && self.target()? == w.target
            && git(
                self.root,
                &["diff", "--cached", "--name-only", &w.candidate],
            )?
            .is_empty()
            && self.delivered_files_match(|args| git(self.root, args))?)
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
            fs::write(file, id).map_err(error)?;
        }
        Ok(())
    }

    fn reference(&self) -> String {
        format!(
            "refs/autopilot/{}/{}",
            self.branch,
            key(&self.action.attempt_id)
        )
    }

    fn check(&self, rev: &str, submitted: bool) -> Result<Option<Outcome>, String> {
        let Some(folders) = self.scope.folders() else {
            return Ok(None);
        };
        let dirs = [folders[0].as_str(), folders[1].as_str()];
        let files = documents(self.root, rev, &dirs)?;
        if submitted {
            let work = self.scope.work;
            let base = match work.phase {
                Phase::Capture => Some(&work.base),
                Phase::Seal => Some(&work.target),
                _ => None,
            };
            if let Some(base) = base {
                let prior = documents(self.root, base, &dirs)?;
                if let Err(message) = files.validate_against(&prior, &self.scope) {
                    return Ok(Some(fact(Fact::Defect(message))));
                }
            }
        }

        let dirty = if submitted {
            Names::new()
        } else {
            changed(self.root, rev, &dirs)?
        };
        let mut deliveries = Map::new();
        for (id, commit) in &self.scope.work.dependencies {
            deliveries.insert(id.clone(), documents(self.root, commit, &dirs)?.files);
        }
        match self
            .scope
            .validate(&files.files, &dirty, submitted, &deliveries)
        {
            Ok(()) => Ok(None),
            Err(e) if submitted => Ok(Some(fact(Fact::Defect(e)))),
            Err(e) => Ok(Some(fact(Fact::Changed(e)))),
        }
    }

    fn reservation(&self) -> PathBuf {
        self.dir.with_extension("reserved")
    }

    fn registered_slot(&self, slot: &Reservation) -> Result<bool, String> {
        let pointer = self.dir.join(".git");
        if !pointer.is_file() || pointer.is_symlink() {
            return Ok(false);
        }
        let git_dir = PathBuf::from(git(&self.dir, &["rev-parse", "--absolute-git-dir"])?);
        let backlink = fs::read_to_string(git_dir.join("gitdir")).map_err(error)?;
        let linked = git_dir.join(backlink.trim_end_matches('\n'));
        if linked.canonicalize().map_err(error)? != pointer.canonicalize().map_err(error)? {
            return Ok(false);
        }

        let args = ["symbolic-ref", "-q", "HEAD"];
        let out = invoke(&self.dir, &args)?;
        match out.status.code() {
            Some(0) => Ok(slot
                .branch
                .as_ref()
                .is_some_and(|b| out.stdout == format!("refs/heads/{b}\n").as_bytes())),
            Some(1) => Ok(slot.branch.is_none()),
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
                self.branch
            ))))
        };
        let branch = self.scope.folders().is_some().then_some(&self.branch);
        if slot.branch.as_ref() != branch
            || !self.scope.work.base.is_empty() && slot.base != self.scope.work.base
            || identity(&self.dir).as_ref() != Ok(&slot.identity)
        {
            return Ok(obstacle("unconfirmed worktree ownership"));
        }

        let location = self.dir.canonicalize().map_err(error)?;
        let entry = format!("worktree {}", location.display());
        let expected = format!("HEAD {}", slot.base);
        let reference = slot
            .branch
            .as_ref()
            .map_or("detached".into(), |b| format!("branch refs/heads/{b}"));
        let listing = git(self.root, &["worktree", "list", "--porcelain", "-z"])?;
        let registered = listing.split("\0\0").any(|record| {
            record
                .split('\0')
                .eq([entry.as_str(), expected.as_str(), reference.as_str()])
        });

        if !registered
            || !self.registered_slot(&slot)?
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

        if let Some(issue) = self.check(&self.target()?, false)? {
            return Ok(Some(issue));
        }
        self.record(&slot.base)?;
        Ok(Some(output("base", &slot.base)))
    }

    fn create(&self, base: &str, branch: bool, expected: &str) -> Result<(), String> {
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
                branch: branch.then(|| self.branch.clone()),
            };
            receipt::publish(&self.reservation(), &reservation).map_err(error)?;
        }

        let mut args = vec!["worktree", "add"];
        if branch {
            args.extend(["-b", self.branch.as_str()])
        } else {
            args.push("--detach")
        }
        args.extend([dir, base]);
        git(self.root, &args)?;
        self.record(expected)
    }

    fn record(&self, expected: &str) -> Result<(), String> {
        fs::write(
            self.dir.with_extension("owned"),
            format!("{}\n{}", identity(&self.dir)?, expected),
        )
        .map_err(error)
    }

    fn author(&self) -> Result<String, String> {
        let w = self.scope.work;
        if head(&self.dir, "HEAD")? != w.base
            || git(&self.dir, &["symbolic-ref", "HEAD"])? != format!("refs/heads/{}", self.branch)
            || !git(&self.dir, &["diff", "--cached", "--name-only", &w.base])?.is_empty()
        {
            return Err("author changed HEAD or index".into());
        }
        snapshot(&self.dir, &w.base)
    }

    fn commit(&self, tree_id: &str, parents: &[&str]) -> Result<String, String> {
        let reference = self.reference();
        let message = format!("Autopilot {} {}", self.branch, self.action.attempt_id);
        let mut args = vec!["commit-tree", tree_id, "-m", &message];
        for parent in parents {
            args.extend(["-p", parent]);
        }
        let commit = git(self.root, &args)?;
        git(self.root, &["update-ref", &reference, &commit, ""])?;
        self.own_reference(&commit)?;
        if tree(self.root, &commit)? != tree_id {
            return Err("created tree differs from verification".into());
        }
        Ok(commit)
    }

    fn perform(&self) -> Result<Outcome, String> {
        use Phase::*;
        let w = self.scope.work;
        match w.phase {
            Checkout => {
                let base = if w.base.is_empty() {
                    self.target()?
                } else {
                    w.base.clone()
                };
                if let Some(problem) = self.check(&base, false)? {
                    return Ok(problem);
                }
                if let Some(result) = self.recover_checkout()? {
                    return Ok(result);
                }

                if self.dir.try_exists().map_err(error)? {
                    return Ok(fact(Fact::Obstacle(format!(
                        "worktree collision {}. Inspect git worktree list and {}, preserve foreign files, free the path and resume",
                        self.dir.display(),
                        self.branch
                    ))));
                }

                self.create(&base, self.scope.folders().is_some(), &base)?;
                Ok(output("base", &base))
            }
            Copy => {
                self.create(&w.base, false, &w.base)?;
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
                if head(&self.dir, "HEAD")? != w.base
                    || snapshot_excluding(&self.dir, &w.base, &exclude)? != expected
                {
                    return Err(format!("copy differs from {expected}"));
                }
                Ok(completed("material confirmed"))
            }
            Capture | Inspect | Commit => {
                let actual = self.author()?;
                if w.phase == Capture {
                    if let Some(problem) = self.check(&self.target()?, false)? {
                        return Ok(problem);
                    }
                    if let Some(problem) = self.check(&actual, true)? {
                        return Ok(problem);
                    }
                    git(self.root, &["update-ref", &self.reference(), &actual, ""])?;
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
            Compare | Integrate | Seal | Confirm => self.candidate(),
            CheckCriteria | CheckTarget | FastForward | FinishUpdate => self.deliver(),
            Cleanup => self.cleanup(),
            _ => Err("unexpected Git phase".into()),
        }
    }
}

impl Attempt<'_> {
    fn candidate(&self) -> Result<Outcome, String> {
        let w = self.scope.work;
        let target = self.target()?;
        if w.phase == Phase::Compare {
            let integrated = ancestor(self.root, &w.source, &target)?;
            if integrated && !self.matches_delivery(&w.source, &target)? {
                return Ok(fact(Fact::Changed(format!(
                    "{} contains {} but its material or proofs differ",
                    target, w.source
                ))));
            }
            if !integrated && let Some(issue) = self.check(&target, false)? {
                return Ok(issue);
            }
            // An opaque argv can inspect HEAD or the environment. Equality of
            // tree IDs alone is never proof of independence.
            return Ok(fact(Fact::Comparison {
                target,
                integrated,
                reusable: false,
            }));
        }
        if target != w.target {
            return Ok(fact(Fact::Moved(target)));
        }
        match w.phase {
            Phase::Integrate => {
                if ancestor(self.root, &target, &w.source)? {
                    self.create(&w.source, false, &w.source)?;
                    return Ok(output("commit", &w.source));
                }
                self.create(&target, false, &target)?;
                let args = ["merge", "--no-edit", "--no-ff", "--no-commit", &w.source];
                let result = invoke(&self.dir, &args)?;
                if !result.status.success() {
                    let paths = git(&self.dir, &["diff", "--name-only", "--diff-filter=U"])?;
                    if paths.is_empty() {
                        return check(result, &args).map(|msg| completed(&msg));
                    }
                    let diff = git(&self.dir, &["diff", "--cc"])?;
                    let conflict = if paths.lines().any(|p| {
                        p.ends_with(".lock")
                            || p.ends_with(".toml")
                            || p.ends_with("lock.json")
                            || p.ends_with("package.json")
                            || p.ends_with("lock.yaml")
                            || p.ends_with("requirements.txt")
                    }) {
                        Fact::DependencyConflict
                    } else {
                        Fact::Conflict
                    };
                    return Ok(fact(conflict(format!(
                        "{} + {} in {}\n{paths}\n{diff}",
                        target,
                        w.source,
                        self.dir.display()
                    ))));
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
                if let Some(problem) = self.check(&actual, true)? {
                    return Ok(fact(Fact::Conflict(format!(
                        "{}: {problem:?}",
                        self.dir.display()
                    ))));
                }
                if let Some(dirs) = self.scope.folders() {
                    let archives = [dirs[1].as_str()];
                    let final_docs = documents(self.root, &actual, &archives)?.files;
                    for rev in [&target, &w.source] {
                        for (path, text) in documents(self.root, rev, &archives)?.files {
                            if final_docs.get(&path) != Some(&text) {
                                return Ok(fact(Fact::Conflict(format!(
                                    "preserve {path} from {rev} in {}",
                                    self.dir.display()
                                ))));
                            }
                        }
                    }
                }
                let commit = self.commit(&actual, &[&target, &w.source])?;
                self.align(&commit, &current)?;
                Ok(output("commit", &commit))
            }
            Phase::Confirm => {
                if w.candidate != target
                    && (head(&self.dir, "HEAD")? != w.candidate
                        || snapshot(&self.dir, &w.candidate)? != tree(self.root, &w.candidate)?)
                {
                    return Err(format!(
                        "candidate changed during verification {}",
                        w.candidate
                    ));
                }
                Ok(completed(&format!(
                    "confirmed {} for {} ({})",
                    w.candidate,
                    w.target,
                    if w.candidate == target {
                        "already integrated"
                    } else {
                        "verified on commit"
                    }
                )))
            }
            _ => unreachable!(),
        }
    }

    fn align(&self, commit: &str, old: &str) -> Result<(), String> {
        git(&self.dir, &["read-tree", commit])?;
        if old == self.scope.work.target && self.scope.work.candidate.is_empty() {
            git(&self.dir, &["merge", "--quit"])?;
        }
        git(&self.dir, &["update-ref", "HEAD", commit, old])?;
        self.record(commit)
    }

    fn deliver(&self) -> Result<Outcome, String> {
        let w = self.scope.work;
        let branch = &self.scope.queue.git().branch;
        if !scope(self.root.to_str().unwrap())
            .is_ok_and(|t| t.repository == self.scope.queue.git().repository && &t.branch == branch)
        {
            return Ok(fact(Fact::Obstacle(format!(
                "restore checkout {branch}, then resume"
            ))));
        }
        let target = self.target()?;
        if target != w.target {
            return Ok(fact(Fact::Moved(target)));
        }
        if !ancestor(self.root, &target, &w.candidate)?
            || !ancestor(self.root, &w.source, &w.candidate)?
        {
            return Err(format!("candidate {} lacks verified ancestry", w.candidate));
        }
        if target == w.candidate {
            return Ok(completed("already delivered"));
        }
        let operations = [
            "MERGE_HEAD",
            "REBASE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "rebase-apply",
            "rebase-merge",
            "sequencer",
            "index.lock",
            "BISECT_LOG",
        ];
        let mut paths = vec!["rev-parse"];
        for name in operations {
            paths.extend(["--git-path", name]);
        }
        let paths = git(self.root, &paths)?;
        if paths.lines().count() != operations.len() {
            return Err("cannot resolve checkout operation paths".into());
        }
        for (name, path) in operations.into_iter().zip(paths.lines()) {
            if self.root.join(path).try_exists().map_err(error)? {
                return Ok(fact(Fact::Obstacle(format!(
                    "unfinished Git operation {name}, then resume"
                ))));
            }
        }
        if matches!(w.phase, Phase::FastForward | Phase::FinishUpdate)
            && let Some(folders) = self.scope.folders()
        {
            let dirs = [folders[0].as_str(), folders[1].as_str()];
            let before = documents(self.root, &target, &dirs)?;
            let after = documents(self.root, &w.candidate, &dirs)?;
            if let Err(message) = after.validate_against(&before, &self.scope) {
                return Ok(fact(Fact::Changed(message)));
            }
        }

        if w.phase == Phase::FinishUpdate {
            if !self.partial()? {
                return Ok(fact(Fact::Obstacle(
                    "index or checkout differs from confirmed update".into(),
                )));
            }
        } else {
            if !git(self.root, &["diff", "--cached", "--name-only", &target])?.is_empty() {
                return Ok(fact(Fact::Obstacle(
                    "staged changes in owner index, then resume".into(),
                )));
            }
            let affected = self.affected_paths()?;
            // Restrict the untracked scan to destinations so unrelated ignored
            // build directories do not have to be enumerated. A symlinked
            // parent must never be followed into another checkout.
            let paths = affected.split_terminator('\0').collect::<Vec<_>>();
            for path in &paths {
                for ancestor in Path::new(path).ancestors().skip(1) {
                    if self.root.join(ancestor).is_symlink() {
                        return Ok(fact(Fact::Obstacle(format!("symlink ancestor of {path}"))));
                    }
                }
            }

            for chunk in paths.chunks(128) {
                if let Some(path) = changed(self.root, &target, chunk)?.first() {
                    return Ok(fact(Fact::Obstacle(format!(
                        "local changes to {path}, remove obstruction then resume"
                    ))));
                }
            }
            if let Some(issue) = self.check(&target, false)? {
                return Ok(issue);
            }
        }
        if matches!(w.phase, Phase::CheckCriteria | Phase::CheckTarget) {
            return Ok(completed("target and material checked"));
        }
        if self.target()? != target {
            return Ok(fact(Fact::Moved(self.target()?)));
        }
        let result = self.advance(branch, &target, &w.candidate);
        let after = self.target()?;
        if after == w.candidate {
            return Ok(completed(&format!("delivered {branch} {target} → {after}")));
        }
        if after != target {
            return Ok(fact(Fact::Moved(after)));
        }
        if self.partial()? {
            return Ok(fact(Fact::Partial));
        }
        Ok(fact(Fact::Obstacle(format!(
            "fast-forward blocked: {result:?}"
        ))))
    }

    fn recover(&self) -> Result<Option<Outcome>, String> {
        let w = self.scope.work;
        if matches!(w.phase, Phase::FastForward | Phase::FinishUpdate) {
            self.recover_index()?;
        }

        match w.phase {
            Phase::Checkout => self.recover_checkout(),
            Phase::FastForward | Phase::FinishUpdate
                if ancestor(self.root, &w.candidate, &self.target()?)? =>
            {
                if !self.matches_delivery(&w.candidate, &self.target()?)? {
                    return Ok(Some(fact(Fact::Changed(
                        "delivery history and material disagree".into(),
                    ))));
                }
                Ok(Some(completed("reconciled delivery")))
            }
            Phase::FastForward | Phase::FinishUpdate if self.partial()? => {
                Ok(Some(fact(Fact::Partial)))
            }
            Phase::Capture | Phase::Commit | Phase::Seal => {
                let reference = self.reference();
                let rev = git(
                    self.root,
                    &["for-each-ref", "--format=%(objectname)", &reference],
                )?;
                if rev.is_empty() {
                    return Ok(None);
                }
                if w.phase == Phase::Capture {
                    if self.author()? != rev || self.check(&rev, true)?.is_some() {
                        return Ok(None);
                    }
                    self.own_reference(&rev)?;
                    return Ok(Some(output("tree", &rev)));
                }
                if w.phase == Phase::Commit && tree(self.root, &rev)? != w.tree {
                    return Err("mismatched recovered tree".into());
                }
                if w.phase == Phase::Seal && head(&self.dir, "HEAD")? != rev {
                    return Ok(None);
                }
                let expected = format!("Autopilot {} {}", self.branch, self.action.attempt_id);
                if git(self.root, &["log", "-1", "--format=%s", &rev])? != expected {
                    return Ok(None);
                }
                self.own_reference(&rev)?;
                Ok(Some(output("commit", &rev)))
            }
            _ => Ok(None),
        }
    }

    fn cleanup(&self) -> Result<Outcome, String> {
        let w = self.scope.work;
        let mut preserved = Vec::new();
        let branch = format!("refs/heads/{}", self.branch);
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
            let (owner, expected) = data.split_once('\n').ok_or("missing ownership")?;
            if !dir.try_exists().map_err(error)? {
                continue;
            }
            if identity(&dir)? != owner {
                return Err(format!("changed owner {}", dir.display()));
            }
            let old = head(&dir, "HEAD")?;
            let is_author = dir == self.dir && !w.source.is_empty();
            let material = if is_author { &w.source } else { expected };
            let exact = tree(self.root, material)?;
            if snapshot(&dir, &old)? != exact
                || !git(&dir, &["diff", "--cached", "--name-only", "HEAD"])?.is_empty()
            {
                preserved.push(dir);
                continue;
            }
            if is_author {
                if old != w.base
                    || git(&dir, &["symbolic-ref", "HEAD"])? != branch
                    || !ancestor(self.root, &w.source, &self.target()?)?
                {
                    return Err("author branch not confirmed".into());
                }
                git(&dir, &["read-tree", &w.source])?;
                git(&dir, &["update-ref", "HEAD", &w.source, &old])?;
            } else if tree(self.root, &old)? != exact {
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
            if is_author {
                git(self.root, &["update-ref", "-d", &branch, &w.source])?;
            }
        }
        let references = self.folder.join("refs");
        if preserved.is_empty() && references.try_exists().map_err(error)? {
            for item in fs::read_dir(references).map_err(error)? {
                let marker = item.map_err(error)?.path();
                if marker.is_symlink() {
                    return Err("unsafe reference marker".into());
                }
                let id = fs::read_to_string(&marker).map_err(error)?;
                let name = marker
                    .file_name()
                    .unwrap()
                    .to_str()
                    .ok_or("invalid ref name")?;
                let r = format!("refs/autopilot/{}/{name}", self.branch);
                if git(self.root, &["for-each-ref", "--format=%(objectname)", &r])? == id {
                    git(self.root, &["update-ref", "--no-deref", "-d", &r, &id])?;
                }
            }
        }
        Ok(completed(&format!(
            "released clean worktrees, retained {preserved:?}"
        )))
    }
}
