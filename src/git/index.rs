use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::{Attempt, Phase, check, command, error, git, identity, key, receipt};

// Keep the owner's index locked from its final comparison through ref commit.
// Git writes a private index next to it so publication is a single rename.
struct Index {
    path: PathBuf,
    scratch: PathBuf,
    owner: String,
    lease: fs::File,
}

impl Index {
    fn path(ctx: &Attempt) -> Result<PathBuf, String> {
        git(
            ctx.root,
            &["rev-parse", "--path-format=absolute", "--git-path", "index"],
        )
        .map(PathBuf::from)
    }

    fn record(ctx: &Attempt) -> PathBuf {
        ctx.folder
            .join(format!("index-{}", key(&ctx.action.attempt_id)))
    }

    fn acquire(ctx: &Attempt) -> Result<Self, String> {
        let path = Self::path(ctx)?;
        let dir = tempfile::Builder::new()
            .prefix("autopilot-")
            .tempdir_in(path.parent().unwrap())
            .map_err(error)?;
        let marker = dir.path().join("owner");
        fs::write(&marker, &ctx.action.attempt_id).map_err(error)?;

        let lease = fs::File::open(&marker).map_err(error)?;
        lease.try_lock().map_err(error)?;
        let owner = identity(dir.path())?;
        receipt::publish(&Self::record(ctx), &(dir.path(), &owner)).map_err(error)?;
        fs::hard_link(marker, path.with_extension("lock"))
            .map_err(|e| format!("index.lock: {e}"))?;
        Ok(Self {
            path,
            scratch: dir.keep(),
            owner,
            lease,
        })
    }

    fn owns_lock(&self) -> bool {
        let matches = |p: &Path| p.symlink_metadata().map(|m| (m.dev(), m.ino()));
        matches(&self.scratch.join("owner")).is_ok_and(|owner| {
            matches(&self.path.with_extension("lock")).is_ok_and(|lock| lock == owner)
        })
    }

    fn staged(&self, ctx: &Attempt, args: &[&str]) -> Result<String, String> {
        let out = command(ctx.root)
            .env("GIT_DIR", &self.scratch)
            .env("GIT_COMMON_DIR", &ctx.scope.queue.target.repository)
            .env("GIT_INDEX_FILE", self.scratch.join("index"))
            .env("GIT_WORK_TREE", ctx.root)
            // Noninteractive Git keeps the advisory lease even if its parent dies.
            .stdin(self.lease.try_clone().map_err(error)?)
            .args(args)
            .output()
            .map_err(error)?;
        check(out, args)
    }

    fn publish(&self, ctx: &Attempt, new: &str) -> Result<(), String> {
        if !self.owns_lock()
            || !self
                .staged(ctx, &["diff", "--cached", "--name-only", new])?
                .is_empty()
        {
            return Err("lost index lock or staged tree differs from candidate".into());
        }
        fs::rename(self.scratch.join("index"), &self.path).map_err(error)?;
        fs::File::open(self.path.parent().unwrap())
            .and_then(|dir| dir.sync_all())
            .map_err(error)
    }

    fn checkout(&self, ctx: &Attempt, old: &str, new: &str) -> Result<(), String> {
        // Only the private HEAD is detached. Use Git's own overwrite checks
        // even when an ignored file appears after the initial inspection.
        fs::write(self.scratch.join("HEAD"), format!("{old}\n")).map_err(error)?;
        fs::copy(&self.path, self.scratch.join("index")).map_err(error)?;
        self.staged(
            ctx,
            &[
                "checkout",
                "--no-overwrite-ignore",
                "--no-recurse-submodules",
                "--detach",
                "--quiet",
                new,
            ],
        )?;
        self.publish(ctx, new)
    }
}

impl Drop for Index {
    fn drop(&mut self) {
        if identity(&self.scratch).as_ref() != Ok(&self.owner) {
            eprintln!(
                "retaining unconfirmed private index {}",
                self.scratch.display()
            );
            return;
        }
        if self.owns_lock()
            && let Err(e) = fs::remove_file(self.path.with_extension("lock"))
        {
            eprintln!("release index.lock: {e}");
            return;
        }
        if let Err(e) = fs::remove_dir_all(&self.scratch) {
            eprintln!("release private index: {e}");
        }
    }
}

impl Attempt<'_> {
    pub(super) fn recover_index(&self) -> Result<(), String> {
        let Some((scratch, owner)) =
            receipt::read::<(PathBuf, String)>(&Index::record(self)).map_err(error)?
        else {
            return Ok(());
        };
        if !scratch.try_exists().map_err(error)? {
            return Ok(());
        }
        let path = Index::path(self)?;
        if scratch.parent() != path.parent() || identity(&scratch)? != owner {
            return Err("unconfirmed private index ownership".into());
        }

        let lease = fs::File::open(scratch.join("owner")).map_err(error)?;
        lease
            .try_lock()
            .map_err(|e| format!("private checkout still in use, resume after Git exits: {e}"))?;
        let index = Index {
            path,
            scratch,
            owner,
            lease,
        };
        let w = self.scope.work;
        if !index.owns_lock()
            || !index.scratch.join("index").is_file()
            || !index.scratch.join("HEAD").is_file()
            || fs::read_to_string(index.scratch.join("HEAD"))
                .map_err(error)?
                .trim()
                != w.candidate
        {
            return Ok(());
        }

        // A completed private checkout may have died before the rename.
        // Publish only its verified index, never replay the writes to files.
        if self.target()? == w.target
            && git(self.root, &["symbolic-ref", "HEAD"])? == self.scope.queue.target.branch
            && git(self.root, &["diff", "--cached", "--name-only", &w.target])?.is_empty()
            && self.delivered_files_match(|args| index.staged(self, args))?
        {
            index.publish(self, &w.candidate)?;
        }
        Ok(())
    }

    // prepare locks the named branch at the expected SHA. Check HEAD inside
    // that transaction as well: a checkout may still point to the same SHA
    // while the owner has selected a different branch.
    pub(super) fn advance(&self, branch: &str, old: &str, new: &str) -> Result<(), String> {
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
        let mut index = None;
        let result = (|| {
            writeln!(input, "start\nupdate {branch} {new} {old}\nprepare").map_err(error)?;
            for reply in ["start: ok\n", "prepare: ok\n"] {
                let mut line = String::new();
                output.read_line(&mut line).map_err(error)?;
                if line != reply {
                    return Err(format!("failed to lock {branch} at {old}"));
                }
            }
            let guard = index.insert(Index::acquire(self)?);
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
                guard.checkout(self, old, new)?;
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
}
