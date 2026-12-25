use super::{Action, Counts, Fact, Map, Names, Outcome, Phase, Resolved, Session, Status};
use crate::message::{Message, msg};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Resolution {
    None,
    Pending,
    Manual,
    Agent,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Stage {
    Preparing,
    Prepared,
    Waiting,
    Rejected,
    Included,
    Historical,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Comparison {
    pub repository: String,
    pub source_branch: String,
    pub base_sha: String,
    pub files_changed: Option<u64>,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    pub binary_files: Option<u64>,
    pub diff: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
}

impl Comparison {
    pub fn branch(&self) -> &str {
        self.source_branch.trim_start_matches("refs/heads/")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Candidate {
    #[serde(flatten)]
    pub comparison: Comparison,
    pub candidate_sha: Option<String>,
    // The commit of the author itself, outside the common series.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub independent: bool,
    pub conflicted_files: usize,
    pub conflict_paths: Names,
    pub resolution: Resolution,
    pub stage: Stage,
    pub checks: Map<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GitResult {
    #[serde(flatten)]
    pub comparison: Comparison,
    pub result_sha: Option<String>,
    pub complete: bool,
    pub partial: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub save: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apply: Option<String>,
    pub observed_head: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_warning: Option<Message>,
}

// The one way to take over a result. A fast-forward fits only a finished series
// over the branch it started from. Any other commit is saved to be merged apart.
pub(crate) enum Handover<'a> {
    Merge(&'a str),
    Save(&'a str),
}

impl GitResult {
    pub fn handover(&self) -> Option<Handover<'_>> {
        if self.complete && self.branch_warning.is_none() {
            self.apply.as_deref().map(Handover::Merge)
        } else {
            self.save.as_deref().map(Handover::Save)
        }
    }
}

impl Session {
    pub(super) fn accepted(&self) -> Vec<String> {
        self.plan.queue.as_ref().map_or_else(Vec::new, |q| {
            q.accepted(|id| self.state.status(id))
                .iter()
                .map(|a| a.job.clone())
                .collect()
        })
    }

    fn comparison(
        &self,
        base: &str,
        sha: Option<&str>,
        stats: Option<&Result<Counts, String>>,
    ) -> Comparison {
        let counts = stats.and_then(|s| s.as_ref().ok());
        let unavailable = stats.and_then(|s| s.as_ref().err()).cloned();
        let diff = sha.filter(|_| unavailable.is_none()).map(|sha| {
            format!("git --no-replace-objects --attr-source={sha} diff --no-renames --no-ext-diff --no-textconv {base} {sha} --")
        });

        Comparison {
            repository: self.plan.workspace.clone(),
            source_branch: self.plan.queue.as_ref().unwrap().git().branch.clone(),
            base_sha: base.into(),
            files_changed: counts.map(|c| c.files_changed),
            additions: counts.map(|c| c.additions),
            deletions: counts.map(|c| c.deletions),
            binary_files: counts.map(|c| c.binary_files),
            diff,
            unavailable,
        }
    }

    // Use the same expanded provenance as the delivery rule. A regular
    // audit can name its input freely and receive it through an approval.
    pub(super) fn concerns_version(&self, job: &str, node: &str) -> bool {
        let Some(c) = self.plan.queue.as_ref().and_then(|q| q.chains.get(job)) else {
            return false;
        };
        if node == c.version() || node == c.deliver {
            return true;
        }
        if self.plan.job(node) != job {
            return false;
        }
        let commit = format!("{}.commit", c.version());
        self.plan.nodes[node].inputs.values().any(|input| {
            matches!(input, Resolved::From { from }
                if self.plan.origin(from).is_ok_and(|source| source == commit))
        })
    }

    pub(super) fn delivery(&self, job: &str) -> Option<Candidate> {
        let c = self.plan.queue.as_ref()?.chains.get(job)?;
        let action = self.state.latest(c.version())?;
        self.version(&self.plan, action)
    }

    // A phase can be retried and a rejected version replaced in the same slot.
    // Match the commit in the recorded fact, never the current author checkout.
    pub(super) fn version(&self, plan: &super::Plan, action: &Action) -> Option<Candidate> {
        let q = plan.queue.as_ref()?;
        let job = &action.job_id;
        let c = q.chains.get(job)?;
        let w = action.work.as_ref()?;
        if c.version() != action.node_id && c.deliver != action.node_id {
            return None;
        }
        let candidate = match self.state.receipt(&action.attempt_id) {
            Some((
                Outcome::Fact {
                    fact: Fact::Candidate { commit, .. },
                },
                _,
            )) => Some(commit.as_str()),
            _ => (!w.candidate.is_empty()).then_some(w.candidate.as_str()),
        };
        let mut paths = Names::new();
        let mut resolver = Resolution::Pending;
        let mut stopped_at = None;
        let mut handled = false;
        let mut stats = None;
        let mut confirmed = false;
        for (_, _, a) in self.issues().filter(|(_, _, a)| a.node_id == c.version()) {
            let Some(work) = &a.work else { continue };
            let Some((outcome, diagnostics)) = self.state.receipt(&a.attempt_id) else {
                continue;
            };
            if work.target != w.target {
                continue;
            }
            match outcome {
                Outcome::Fact {
                    fact: Fact::MergeConflict { paths: files, .. },
                } => paths.extend(files.iter().cloned()),
                Outcome::Blocked { .. } | Outcome::Completed { .. }
                    if work.phase == Phase::Resolve && stats.is_none() =>
                {
                    handled = true;
                    // A continuation may ask again without changing a single file.
                    // A change between turns belongs to the owner who supplied the answer.
                    if let Some(Ok([before, after])) = &diagnostics.conflict_versions {
                        if before != after {
                            resolver = Resolution::Agent;
                        } else if matches!(a.turn, super::Turn::Answer { .. })
                            && stopped_at.is_some_and(|old| old != before)
                        {
                            resolver = Resolution::Manual;
                        }
                        stopped_at = Some(after);
                    } else {
                        stopped_at = None;
                        resolver = Resolution::Pending;
                    }
                }
                Outcome::Fact {
                    fact: Fact::Candidate { commit, job, .. },
                } if Some(commit.as_str()) == candidate => {
                    stats = Some(job);
                    if work.phase == Phase::Seal && !handled {
                        resolver = Resolution::Manual
                    }
                }
                Outcome::Completed { .. }
                    if matches!(work.phase, Phase::Confirm | Phase::AcceptCopy)
                        && Some(work.candidate.as_str()) == candidate =>
                {
                    confirmed = true
                }
                _ => {}
            }
            if candidate.is_none() && a.attempt_id == action.attempt_id {
                break;
            }
        }
        let resolution = if paths.is_empty() {
            Resolution::None
        } else if !confirmed {
            Resolution::Pending
        } else {
            resolver
        };
        let current = self.state.in_force(c.version())
            && self.state.latest(c.version()).is_some_and(|latest| {
                latest.attempt_id == action.attempt_id
                    || latest.work.as_ref().is_some_and(|v| {
                        candidate.is_some() && Some(v.candidate.as_str()) == candidate
                    })
            });
        let included = matches!(
            self.state.status(&c.deliver),
            Some(Status::Succeeded { .. })
        );
        let relevant = |id: &str| self.concerns_version(job, id);
        let mut checks = Map::new();
        if current {
            let prefix = format!("{job}/");
            let audits = self
                .plan
                .nodes
                .range(prefix.clone()..)
                .take_while(|(id, _)| id.starts_with(&prefix))
                .filter_map(|(id, step)| {
                    (!self.plan.is_call(id)
                        && self.plan.definitions[&step.uses].operation.is_program()
                        && relevant(id))
                    .then_some(id)
                });
            let snapshot_checks = self
                .plan
                .reviews
                .get(&c.snapshot)
                .into_iter()
                .flat_map(|r| r.groups.iter().flat_map(|g| g.keys()));
            for id in std::iter::once(&c.verify)
                .chain(&c.candidate)
                .chain(snapshot_checks)
                .chain(audits)
            {
                if let Some(status) = self.state.status(id) {
                    let label = match status {
                        Status::Succeeded { outputs }
                            if self.plan.nodes[id].check && outputs["accepted"].value == false =>
                        {
                            "rejected"
                        }
                        _ => status.label(),
                    };
                    checks.insert(id.clone(), label.into());
                }
            }
        }
        let stage = if !current {
            Stage::Historical
        } else if included {
            Stage::Included
        } else if self.state.requests().values().any(|r| relevant(&r.node_id)) {
            Stage::Waiting
        } else if self.state.nodes().any(|(id, s)| {
            matches!(s, Status::Failed { .. } | Status::Blocked { .. }) && relevant(id)
        }) {
            Stage::Rejected
        } else if confirmed {
            Stage::Prepared
        } else {
            Stage::Preparing
        };
        let material = if current
            && let Some(Status::Succeeded { outputs }) = self.state.status(c.version())
        {
            outputs.get("commit")
        } else {
            None
        };
        Some(Candidate {
            comparison: self.comparison(&w.target, candidate, stats),
            candidate_sha: candidate.map(String::from),
            independent: c.candidate.is_none(),
            conflicted_files: paths.len(),
            conflict_paths: paths,
            resolution,
            stage,
            checks,
            revision: material.map(|m| m.version),
            attempt_id: material.and_then(|m| m.attempt_id.clone()),
        })
    }

    // Confirmation can be a later attempt than the one that created the
    // commit. Only the owning build can identify that attempt from its log.
    pub(crate) fn retained(
        &self,
        mut check: impl FnMut(&str, usize, &str, &str) -> Result<(), Message>,
    ) -> Result<(), Message> {
        let Some(q) = &self.plan.queue else {
            return Ok(());
        };
        for (id, chain) in &q.chains {
            if !matches!(
                self.state.status(&chain.deliver),
                Some(Status::Succeeded { .. })
            ) {
                continue;
            }
            let w = self
                .state
                .latest(&chain.deliver)
                .and_then(|a| a.work.as_ref())
                .ok_or("missing accepted work")?;
            let (attempt, sha) = w
                .pins
                .iter()
                .find(|(attempt, sha)| {
                    **sha == w.candidate
                        && attempt
                            .split_once(':')
                            .is_some_and(|(owner, _)| owner == id)
                })
                .ok_or("missing accepted commit owner")?;
            check(
                id,
                q.generation(id).ok_or("unknown delivery owner")?,
                attempt,
                sha,
            )?;
        }
        Ok(())
    }

    pub(super) fn git_result(&self) -> Option<GitResult> {
        let q = self.plan.queue.as_ref()?;
        if q.chains.values().all(|c| c.candidate.is_none()) {
            return None;
        }
        let target = q.git();
        let sha = q
            .accepted(|id| self.state.status(id))
            .last()
            .map(|a| a.sha());
        let stats = sha.and_then(|sha| {
            self.completions().rev().find_map(|r| match r.outcome {
                Outcome::Fact {
                    fact: Fact::Candidate { commit, series, .. },
                } if commit == sha => Some(series),
                _ => None,
            })
        });
        let observation = self
            .completions()
            .rev()
            .find_map(|r| r.diagnostics.source_head.as_ref());
        let observed_head = observation.and_then(|o| o.as_ref().ok()).cloned();
        let branch_warning = match observation {
            Some(Ok(head)) if head != &target.base => Some(msg!(
                "At the last check the source branch pointed to {head}. The series was verified from {base}",
                head,
                base = &target.base
            )),
            Some(Err(_)) => Some(msg!(
                "At the last check the branch was unavailable. The series was verified from {base}",
                base = &target.base
            )),
            _ => None,
        };
        let complete = matches!(self.state.result(), Status::Succeeded { .. });
        let partial = sha.is_some()
            && !complete
            && (matches!(
                self.state.result(),
                Status::Cancelled | Status::Failed { .. }
            ) || self
                .state
                .nodes()
                .any(|(_, state)| matches!(state, Status::Failed { .. }))
                || self.pending_rejection());
        Some(GitResult {
            comparison: self.comparison(&target.base, sha, stats),
            result_sha: sha.map(String::from),
            complete,
            partial,
            save: sha.map(|s| format!("git branch NAME {s}")),
            apply: sha.map(|s| format!("git merge --ff-only {s}")),
            observed_head,
            branch_warning,
        })
    }
}
