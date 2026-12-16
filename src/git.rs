use std::path::Path;
use std::process::{Command, Output};

use crate::app::Target;

fn command(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .env_clear()
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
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

pub(crate) fn scope(root: &str) -> Result<Target, String> {
    let dir = Path::new(root);
    if git(dir, &["rev-parse", "--show-toplevel"])? != root {
        return Err("open queue at repository root".into());
    }
    let repository = git(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let branch = git(dir, &["symbolic-ref", "-q", "HEAD"])
        .map_err(|e| format!("queue needs local branch, detached HEAD: {e}"))?;
    if !branch.starts_with("refs/heads/") {
        return Err("queue needs local branch".into());
    }
    Ok(Target { repository, branch })
}

pub(crate) fn documents(
    root: &Path,
    rev: &str,
    dirs: &[&str],
) -> Result<crate::app::Map<String>, String> {
    let mut args = vec!["ls-tree", "-z", rev, "--"];
    let folders: Vec<_> = dirs.iter().map(|s| format!("{s}/")).collect();
    args.extend(folders.iter().map(String::as_str));
    let mut files = crate::app::Map::new();
    for entry in git(root, &args)?.split_terminator('\0') {
        let (meta, path) = entry.split_once('\t').ok_or("invalid ls-tree")?;
        if path.ends_with(".md") && meta.starts_with("100") {
            let blob = meta.split_whitespace().last().ok_or("missing blob")?;
            let args = ["cat-file", "blob", blob];
            files.insert(path.into(), check(invoke(root, &args)?, &args)?);
        }
    }
    Ok(files)
}

pub(crate) fn changed(root: &Path, rev: &str, dirs: &[&str]) -> Result<crate::app::Names, String> {
    let mut paths = crate::app::Names::new();
    for mut args in [
        vec!["diff", "--no-renames", "--name-only", "-z", rev, "--"],
        vec!["ls-files", "--others", "--exclude-standard", "-z", "--"],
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
        args.extend(dirs);
        paths.extend(git(root, &args)?.split_terminator('\0').map(String::from));
    }
    Ok(paths)
}

use crate::app::work::{Inspection, Workspace};
use crate::app::{Action, Fact, Map, Names, Outcome, Phase, Plan};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

pub(crate) struct Git {
    pub run: String,
    pub root: PathBuf,
}

fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn key(value: &str) -> String {
    hash(value.as_bytes())
}

fn hash(value: &[u8]) -> String {
    Sha256::digest(value)
        .iter()
        .map(|n| format!("{n:02x}"))
        .collect()
}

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
    let m = path.symlink_metadata().map_err(error)?;
    if !m.is_dir() {
        return Err(format!("not an owned directory: {}", path.display()));
    }
    Ok(format!("{}:{}", m.dev(), m.ino()))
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
    fn attempt<'a>(&'a self, plan: &'a Plan, a: &'a Action) -> Attempt<'a> {
        let queue = plan.queue.as_ref().unwrap();
        let job = plan.job(&a.node_id);
        let work = a.work.as_ref().unwrap();
        let generation = queue
            .jobs
            .iter()
            .find(|j| j.job_id == job)
            .map_or(0, |j| j.generation);
        let assignment = format!("{job}-{generation}");
        let folder = self.root.join("work").join(&assignment);
        let dir = folder.join(&work.slot);
        let branch = format!("autopilot/{}/{assignment}", self.run);
        Attempt {
            root: Path::new(&plan.workspace),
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
    fn path(&self, plan: &Plan, action: &Action) -> String {
        self.attempt(plan, action).dir.display().to_string()
    }

    fn perform(&self, plan: &Plan, a: &Action) -> Result<Outcome, String> {
        let ctx = self.attempt(plan, a);
        let result = ctx.perform()?;
        let path = ctx.receipt();
        fs::create_dir_all(path.parent().unwrap()).map_err(error)?;
        let mut temp = tempfile::NamedTempFile::new_in(path.parent().unwrap()).map_err(error)?;
        let data = serde_json::to_string(&result).map_err(error)?;
        serde_json::to_writer(&mut temp, &(key(&data), data)).map_err(error)?;
        temp.as_file().sync_all().map_err(error)?;
        temp.persist_noclobber(path).map_err(error)?;
        Ok(result)
    }

    fn recover(&self, plan: &Plan, a: &Action) -> Result<Option<Outcome>, String> {
        let ctx = self.attempt(plan, a);
        let path = ctx.receipt();
        if path.try_exists().map_err(error)? {
            let (digest, data): (String, String) =
                serde_json::from_slice(&fs::read(path).map_err(error)?).map_err(error)?;
            if digest != key(&data) {
                return Err("damaged Git receipt".into());
            }
            return serde_json::from_str(&data).map(Some).map_err(error);
        }
        ctx.recover()
    }
}

impl Attempt<'_> {
    fn receipt(&self) -> PathBuf {
        self.git.root.join("git").join(key(&self.action.attempt_id))
    }

    fn target(&self) -> Result<String, String> {
        head(self.root, &self.scope.queue.target.branch)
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

    fn partial(&self) -> Result<bool, String> {
        let w = self.scope.work;
        Ok(w.target != w.candidate
            && self.target()? == w.target
            && git(
                self.root,
                &["diff", "--cached", "--name-only", &w.candidate],
            )?
            .is_empty()
            && git(self.root, &["diff", "--name-only", &w.candidate])?.is_empty())
    }

    fn own_reference(&self, id: &str) -> Result<(), String> {
        let dir = self.folder.join("refs");
        fs::create_dir_all(&dir).map_err(error)?;
        let file = dir.join(key(&self.action.attempt_id));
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
        let dirty = if submitted {
            Names::new()
        } else {
            changed(self.root, rev, &dirs)?
        };
        let mut deliveries = Map::new();
        for (id, commit) in &self.scope.work.dependencies {
            deliveries.insert(id.clone(), documents(self.root, commit, &dirs)?);
        }
        match self.scope.validate(&files, &dirty, submitted, &deliveries) {
            Ok(()) => Ok(None),
            Err(e) if submitted => Ok(Some(fact(Fact::Defect(e)))),
            Err(e) => Ok(Some(fact(Fact::Changed(e)))),
        }
    }

    fn create(&self, base: &str, branch: bool, expected: &str) -> Result<(), String> {
        fs::create_dir_all(&self.folder).map_err(error)?;
        let dir = self.dir.to_str().ok_or("invalid path")?;
        if self.dir.try_exists().map_err(error)? {
            return Err(format!("worktree collision {dir}"));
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
                        if hash(&bytes) != *digest {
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
            CheckTarget | FastForward | FinishUpdate => self.deliver(),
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
                Ok(completed("clean merge"))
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
                    let final_docs = documents(self.root, &actual, &archives)?;
                    for rev in [&target, &w.source] {
                        for (path, text) in documents(self.root, rev, &archives)? {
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

    // prepare locks the named branch at the expected SHA. Check HEAD inside
    // that transaction as well: a checkout may still point to the same SHA
    // while the owner has selected a different branch.
    fn advance(&self, branch: &str, old: &str, new: &str) -> Result<(), String> {
        use std::io::{BufRead, BufReader, Write};
        use std::process::Stdio;

        let mut child = command(self.root)
            .args(["update-ref", "--no-deref", "--stdin"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(error)?;
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let result = (|| {
            writeln!(input, "start\nupdate {branch} {new} {old}\nprepare").map_err(error)?;
            for reply in ["start: ok\n", "prepare: ok\n"] {
                let mut line = String::new();
                output.read_line(&mut line).map_err(error)?;
                if line != reply {
                    return Err(format!("failed to lock {branch} at {old}"));
                }
            }
            let finishing = self.scope.work.phase == Phase::FinishUpdate;
            if git(self.root, &["symbolic-ref", "HEAD"])? != branch
                || if finishing {
                    !self.partial()?
                } else {
                    !git(self.root, &["diff", "--cached", "--name-only", old])?.is_empty()
                }
            {
                return Err(format!(
                    "checkout or index changed while preparing {branch}"
                ));
            }
            if !finishing {
                git(self.root, &["read-tree", "-m", "-u", old, new])?;
            }
            writeln!(input, "commit").map_err(error)
        })();
        // Closing stdin before commit aborts a prepared transaction.
        drop(input);
        let out = child.wait_with_output().map_err(error)?;
        if !out.status.success() {
            return Err(format!(
                "{result:?} {}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        result
    }

    fn deliver(&self) -> Result<Outcome, String> {
        let w = self.scope.work;
        let branch = &self.scope.queue.target.branch;
        if scope(self.root.to_str().unwrap()).as_ref() != Ok(&self.scope.queue.target) {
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
        for name in [
            "MERGE_HEAD",
            "REBASE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "rebase-apply",
            "rebase-merge",
            "sequencer",
            "index.lock",
            "BISECT_LOG",
        ] {
            if self
                .root
                .join(git(self.root, &["rev-parse", "--git-path", name])?)
                .try_exists()
                .map_err(error)?
            {
                return Ok(fact(Fact::Obstacle(format!(
                    "unfinished Git operation {name}, then resume"
                ))));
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
            let affected = git(
                self.root,
                &[
                    "diff",
                    "--name-only",
                    "--no-renames",
                    "-z",
                    &target,
                    &w.candidate,
                ],
            )?;
            let dirty = changed(self.root, &target, &[])?;
            for path in affected.split_terminator('\0') {
                if dirty.contains(path) {
                    return Ok(fact(Fact::Obstacle(format!(
                        "local changes to {path}, remove obstruction then resume"
                    ))));
                }
            }
            if let Some(issue) = self.check(&target, false)? {
                return Ok(issue);
            }
        }
        if w.phase == Phase::CheckTarget {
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
        match w.phase {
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
