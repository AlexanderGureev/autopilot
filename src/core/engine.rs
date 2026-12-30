use serde::Serialize;
use serde_json::json;

use crate::message::{Message, msg};

#[derive(
    Default, Debug, PartialEq, Clone, Copy, Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Mode {
    #[default]
    Normal,
    Paused,
    Stopped,
    Abandon,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Paused => "paused",
            Self::Stopped => "stopped",
            Self::Abandon => "abandon",
        }
    }
}

mod replacement;
mod state;
mod switch;

use super::model::*;
use super::ports::{OutputError, validate_outputs};
use super::scheduler::{Readiness, candidates, dependencies};
use state::*;

#[derive(Default, Debug, PartialEq, Clone)]
pub(crate) struct State {
    run: Journal,
    nodes: Map<Node>,
    groups: Map<Expansion>,
    switches: Vec<Switch>,
    // Dynamic members or group preparations from a revoked composition whose
    // attempt is still live or unresolved. Maps node path -> group path.
    retired: Map<String>,
    // Temporary group worktrees opened in a Git queue, keyed by release node ID.
    group_trees: Map<GroupTree>,
    requests: Map<Request>,
    withdrawals: Map<Replacement>,
    mode: Mode,
    result: Status,
}

pub(crate) struct RetryTarget<'a> {
    pub action: &'a Action,
    pub agent: AgentAssignment,
    pub session: Option<&'a str>,
    reason: &'a Message,
}

impl RetryTarget<'_> {
    pub fn modes(&self) -> impl Iterator<Item = SessionMode> {
        self.session
            .map(|_| SessionMode::Continue)
            .into_iter()
            .chain([SessionMode::New])
    }
}

impl Plan {
    pub fn empty_queue(&self) -> bool {
        self.queue.as_ref().is_some_and(|q| q.jobs.is_empty())
    }

    pub fn check_retry_path(&self, id: &str) -> Result<(), Message> {
        if !self.nodes.contains_key(id) || self.is_call(id) {
            return Err(msg!(
                "Give the full path of an executable step from ap status"
            ));
        }
        Ok(())
    }

    pub fn check_begin(&self) -> Result<(), Rejection> {
        if self.empty_queue() {
            return Err(Rejection::Request("empty queue, use add".into()));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum RepairScope {
    Author,
    Git,
}

#[derive(Clone, Debug, PartialEq, Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RepairLimit {
    pub scope: RepairScope,
    pub limit: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rejected_attempt_id: Option<String>,
}

fn group_prepare_spec(plan: &Plan, group_id: &str) -> (Vec<Phase>, Option<ServiceRetry>) {
    let route = plan
        .queue
        .as_ref()
        .and_then(|q| q.routes.get(group_id))
        .map(|phases| {
            phases
                .iter()
                .copied()
                .filter(|p| matches!(p, Phase::GroupCheckout | Phase::PrepareGroup))
                .collect::<Vec<_>>()
        })
        .filter(|phases| !phases.is_empty())
        .unwrap_or_else(|| vec![Phase::GroupCheckout]);
    let retry = plan
        .nodes
        .get(group_id)
        .and_then(|step| step.service_retry.clone());
    (route, retry)
}

fn ensure_group_definitions(plan: &mut Plan) {
    plan.definitions
        .entry("@group-prepare".into())
        .or_insert_with(group_prepare_definition);
    plan.definitions
        .entry("@group-release".into())
        .or_insert_with(group_release_definition);
}

fn insert_group_prepare(
    plan: &mut Plan,
    base: &Plan,
    group_id: &str,
    prep_node: &str,
    attached: bool,
) {
    ensure_group_definitions(plan);
    let (route, retry) = group_prepare_spec(base, group_id);
    plan.nodes.insert(
        prep_node.to_owned(),
        group_prepare_step(group_id, attached, retry),
    );
    if let Some(q) = plan.queue.as_mut() {
        q.routes.insert(prep_node.to_owned(), route);
    }
}

fn insert_group_member(
    plan: &mut Plan,
    group_id: &str,
    template: &Step,
    index: usize,
    path: &str,
    prep_node: Option<&str>,
    git: bool,
) {
    let mut step = member_step(group_id, template, index);
    if let Some(prep) = prep_node {
        step.needs.insert(prep.to_owned());
    }
    if git {
        step.timed_phases.clone_from(&template.timed_phases);
        if let Some(q) = plan.queue.as_mut() {
            q.routes.insert(path.to_owned(), vec![Phase::GroupExecute]);
        }
    }
    plan.nodes.insert(path.to_owned(), step);
}

fn insert_group_release(
    plan: &mut Plan,
    group_id: &str,
    release_node: &str,
    attached: bool,
    needs: Names,
) {
    ensure_group_definitions(plan);
    plan.nodes.insert(
        release_node.to_owned(),
        group_release_step(group_id, attached, needs),
    );
    if let Some(q) = plan.queue.as_mut() {
        q.routes
            .insert(release_node.to_owned(), vec![Phase::GroupRelease]);
    }
}

impl State {
    pub(crate) fn effective_plan(&self, base: &Plan) -> Plan {
        if self.groups.is_empty() && self.retired.is_empty() && self.group_trees.is_empty() {
            return self.project(base.clone());
        }
        let mut plan = base.clone();
        let git = plan.queue.as_ref().is_some_and(|q| q.target.is_some());

        for (group_id, Expansion { members, .. }) in &self.groups {
            let template = base.nodes[group_id].clone();
            plan.nodes
                .get_mut(group_id)
                .unwrap()
                .foreach
                .as_mut()
                .unwrap()
                .members = Some(members.clone());
            let prep = self
                .group_trees
                .values()
                .find(|t| t.attached && t.group_id == *group_id)
                .map(|t| t.prepare_node.clone());
            for (index, path) in members.iter().enumerate() {
                insert_group_member(
                    &mut plan,
                    group_id,
                    &template,
                    index,
                    path,
                    prep.as_deref(),
                    prep.is_some(),
                );
            }
        }
        for (path, group_id) in &self.retired {
            if split_group_prepare(path).is_some() {
                insert_group_prepare(&mut plan, base, group_id, path, false);
                continue;
            }
            let index = path.rsplit_once('/').unwrap().1.parse::<usize>().unwrap();
            insert_group_member(
                &mut plan,
                group_id,
                &base.nodes[group_id],
                index,
                path,
                None,
                git,
            );
        }
        for tree in self.group_trees.values() {
            if tree.attached {
                insert_group_prepare(&mut plan, base, &tree.group_id, &tree.prepare_node, true);
            }
            let needs = if tree.attached {
                tree.members.iter().cloned().collect()
            } else {
                Names::new()
            };
            insert_group_release(
                &mut plan,
                &tree.group_id,
                &tree.release_node,
                tree.attached,
                needs,
            );
        }
        self.project(plan)
    }

    pub fn can_admit(&self, action: &Action) -> bool {
        self.mode == Mode::Normal || self.mode == Mode::Abandon && action.is_group_release()
    }

    pub fn can_admit_attempt(&self, attempt_id: &str) -> bool {
        self.assigned(attempt_id)
            .is_some_and(|action| self.can_admit(action))
    }

    pub fn has_pending_group_release(&self) -> bool {
        self.group_trees.values().any(GroupTree::unreleased)
    }

    fn has_blocked_group_release(&self) -> bool {
        self.group_trees.iter().any(|(id, tree)| {
            tree.stage == TreeStage::Releasing
                && matches!(
                    self.status(id),
                    Some(Status::Blocked { .. } | Status::Failed { .. })
                )
        })
    }

    fn tree_busy(&self, tree: &GroupTree) -> bool {
        let busy = |node: &str| {
            matches!(self.status(node), Some(Status::Running { .. }))
                || self.mode != Mode::Abandon && self.unresolved(node).is_some()
        };
        busy(&tree.prepare_node) || tree.members.iter().any(|m| busy(m))
    }

    fn release_delayed(&self, id: &str) -> bool {
        let Some(tree) = self.group_trees.get(id) else {
            return false;
        };
        if tree.attached {
            return false;
        }
        tree.stage != TreeStage::Releasing || self.tree_busy(tree)
    }

    fn snapshot_release_work(&mut self, release_id: &str, source: Option<Work>) {
        let need_work = self
            .nodes
            .get(release_id)
            .is_none_or(|n| n.revision.operation.is_none());
        if !need_work {
            return;
        }
        if let Some(mut work) = source {
            work.phase = Phase::GroupRelease;
            work.saved_files.clear();
            work.report = None;
            self.revision(release_id).operation = Some(Box::new(work));
        }
    }

    fn detach_tree(&mut self, plan: Option<&mut Plan>, release_id: &str) {
        let Some((prep_id, opened, released)) = self.group_trees.get_mut(release_id).map(|tree| {
            tree.attached = false;
            let opened = tree.opened();
            let released = tree.stage == TreeStage::Released;
            if opened && !released {
                tree.stage = TreeStage::Releasing;
            }
            (tree.prepare_node.clone(), opened, released)
        }) else {
            return;
        };
        if opened && !released {
            let prep_work = self
                .nodes
                .get(&prep_id)
                .and_then(|n| n.revision.operation.as_deref())
                .or_else(|| self.latest(&prep_id).and_then(|a| a.work.as_ref()))
                .cloned();
            self.snapshot_release_work(release_id, prep_work);
            if !matches!(
                self.status(release_id),
                Some(
                    Status::Running { .. }
                        | Status::Succeeded { .. }
                        | Status::Blocked { .. }
                        | Status::Failed { .. }
                )
            ) {
                self.revision(release_id).status = Status::Waiting;
            }
        }
        if let Some(step) = plan.and_then(|p| p.nodes.get_mut(release_id)) {
            step.parent = None;
            step.internal_to = None;
            step.needs.clear();
        }
    }

    fn drop_unopened_tree(&mut self, plan: &mut Plan, release_id: &str) {
        self.group_trees.remove(release_id);
        self.nodes.remove(release_id);
        plan.nodes.remove(release_id);
        if let Some(q) = plan.queue.as_mut() {
            q.routes.remove(release_id);
        }
        self.requests.retain(|_, q| q.node_id != release_id);
    }

    fn note_tree_checkout(
        &mut self,
        plan: &mut Plan,
        id: &str,
        action: &Action,
        completed: bool,
        unresolved: bool,
    ) {
        let Some(release_id) = self
            .group_trees
            .values()
            .find(|t| t.prepare_node == id)
            .map(|t| t.release_node.clone())
        else {
            return;
        };
        if completed {
            let attached = self.group_trees[&release_id].attached;
            if attached && self.mode != Mode::Abandon {
                self.group_trees.get_mut(&release_id).unwrap().stage =
                    TreeStage::Preparing { opened: true };
            } else {
                self.group_trees.get_mut(&release_id).unwrap().stage = TreeStage::Releasing;
                self.group_trees.get_mut(&release_id).unwrap().attached = false;
                self.snapshot_release_work(&release_id, action.work.clone());
                self.revision(&release_id).status = Status::Waiting;
                if let Some(step) = plan.nodes.get_mut(&release_id) {
                    step.parent = None;
                    step.internal_to = None;
                    step.needs.clear();
                }
            }
        } else if self.mode == Mode::Abandon && unresolved {
            self.group_trees.get_mut(&release_id).unwrap().stage = TreeStage::Releasing;
            self.group_trees.get_mut(&release_id).unwrap().attached = false;
            self.snapshot_release_work(&release_id, action.work.clone());
            self.revision(&release_id).status = Status::Waiting;
            if let Some(step) = plan.nodes.get_mut(&release_id) {
                step.parent = None;
                step.internal_to = None;
                step.needs.clear();
            }
        } else if !unresolved
            && (!self.group_trees[&release_id].attached || self.mode == Mode::Abandon)
            && !self.group_trees[&release_id].opened()
        {
            self.drop_unopened_tree(plan, &release_id);
        }
    }

    fn dynamic_owner<'a>(&'a self, id: &'a str) -> Option<&'a str> {
        if let Some(group) = self.retired.get(id) {
            return Some(group);
        }
        if let Some(tree) = self
            .group_trees
            .values()
            .find(|t| t.attached && (t.prepare_node == id || t.release_node == id))
        {
            return Some(&tree.group_id);
        }
        let (group, _) = id.rsplit_once('/')?;
        self.groups
            .get(group)
            .filter(|group| group.members.iter().any(|m| m == id))
            .map(|_| group)
    }

    fn clear_retired(&mut self, plan: &mut Plan, id: &str) {
        self.retired.remove(id);
        self.nodes.remove(id);
        plan.nodes.remove(id);
        if let Some(q) = plan.queue.as_mut() {
            q.routes.remove(id);
        }
        self.requests.retain(|_, q| q.node_id != id);
        self.release();
    }

    pub fn begun(&self) -> bool {
        !self.run.id.is_empty()
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn requests(&self) -> &Map<Request> {
        &self.requests
    }

    pub fn nodes(&self) -> impl Iterator<Item = (&String, &Status)> {
        self.nodes.iter().map(|(id, n)| (id, &n.revision.status))
    }

    pub fn statuses(&self) -> Map<&Status> {
        self.nodes().map(|(id, s)| (id.clone(), s)).collect()
    }

    pub fn status(&self, id: &str) -> Option<&Status> {
        self.nodes.get(id).map(|n| &n.revision.status)
    }

    fn revision(&mut self, id: &str) -> &mut Revision {
        &mut self.nodes.get_mut(id).unwrap().revision
    }

    pub fn turn(&self, id: &str) -> Option<&Turn> {
        self.nodes.get(id)?.revision.turn.as_ref()
    }

    fn history(&self, id: &str) -> &[Attempt] {
        let Some(node) = self.nodes.get(id) else {
            return &[];
        };
        &self.run.attempts.get(id).map_or(&[][..], Vec::as_slice)[node.first..]
    }

    fn last(&self, id: &str) -> Option<&Attempt> {
        self.history(id).last()
    }

    fn last_mut(&mut self, id: &str) -> &mut Attempt {
        self.run.attempts.get_mut(id).unwrap().last_mut().unwrap()
    }

    pub fn latest(&self, id: &str) -> Option<&Action> {
        self.last(id).map(|a| &a.action)
    }

    // The assignment bounds history. A new phase, turn or invalidation
    // starts a fresh batch, even if dispatch never becomes possible.
    pub fn current_attempt(&self, id: &str) -> Option<&Action> {
        let last = self.last(id)?;
        if matches!(self.status(id), Some(Status::Failed { .. })) && last.closed_reservation() {
            return Some(&self.retry_source(id)?.action);
        }
        (last.batch == self.nodes[id].revision.batch).then_some(&last.action)
    }

    fn session_for(&self, id: &str, provider: &str) -> Option<&str> {
        let key = self.nodes[id].context.session_attempt.as_deref()?;
        let attempt = self.attempt(key)?;
        if attempt.action.assignment.provider() != Some(provider) {
            return None;
        }
        self.run.session(attempt).ok().flatten()
    }

    // A reservation closed before admission did not replace the failed call.
    fn retry_source(&self, id: &str) -> Option<&Attempt> {
        self.history(id)
            .iter()
            .rev()
            .take_while(|a| a.batch == self.nodes[id].revision.batch)
            .find(|a| !a.closed_reservation())
    }

    pub fn retryable(&self, plan: &Plan, id: &str) -> Result<RetryTarget<'_>, Message> {
        plan.check_retry_path(id)?;
        if !self.begun() || self.closed() || self.mode == Mode::Abandon {
            return Err(msg!("A started open run is required. Check ap status"));
        }
        if !self.withdrawals.is_empty() || self.requests.values().any(|q| q.replacement.is_some()) {
            return Err(msg!(
                "An assignment is being withdrawn. Reply through inbox and answer, finish the replacement with add --replace, or drop the withdrawal with a plain resume"
            ));
        }
        let Some(Status::Failed { reason }) = self.status(id) else {
            return Err(msg!(
                "Step {id} has no failure of its own. Check ap status and the questions in inbox",
                id
            ));
        };
        let Some(last) = self.retry_source(id) else {
            return Err(msg!(
                "The current turn has no attempt. Check inputs, outputs and the repair limit in inspect {id}",
                id
            ));
        };
        let action = &last.action;
        if action.assignment.provider().is_none()
            || !action.work.as_ref().is_none_or(Work::producer)
        {
            return Err(msg!(
                "Only an agent call can be retried on its own. Check inspect before a plain resume"
            ));
        }
        if last.withdrawal.is_some() {
            return Err(msg!(
                "The attempt was withdrawn or timed out. Check its effects with inspect before a plain resume"
            ));
        }
        if self.last(id).unwrap().retry != Retry::None {
            return Err(msg!(
                "The retry is already approved. Check its dispatch with ap status"
            ));
        }
        let Some(receipt) = last.receipt.as_ref().filter(|_| last.released()) else {
            return Err(msg!(
                "Wait until the outcome is reconciled and the resource is released. Check ap status"
            ));
        };
        if receipt.diagnostics.irreversible_effect {
            return Err(msg!(
                "An irreversible effect is confirmed. Check it with inspect"
            ));
        }
        let rejected_response = matches!(receipt.outcome, Outcome::Completed { .. })
            && last.retry_cause == Some(RetryCause::InvalidResponse);
        if !rejected_response
            && !matches!(
                receipt.outcome,
                Outcome::Failed { .. } | Outcome::Unstarted { .. } | Outcome::Lost { .. }
            )
        {
            return Err(msg!(
                "The agent has no confirmed failure. Check the outcome and the decision with inspect"
            ));
        }
        if action.inputs != self.inputs(plan, id)? {
            return Err(msg!(
                "The materials have changed. Check the inputs in inspect again"
            ));
        }
        let agent = plan.agent(id).expect("compiled agent step");
        Ok(RetryTarget {
            action,
            session: self.session_for(id, &agent.executor),
            agent,
            reason,
        })
    }

    pub fn attempts(&self) -> Map<usize> {
        self.run
            .attempts
            .iter()
            .map(|(id, v)| (id.clone(), v.len()))
            .collect()
    }

    fn automatic_retries(&self, id: &str) -> usize {
        let batch = self.nodes[id].revision.batch;
        self.history(id)
            .iter()
            .filter(|a| {
                a.batch == batch && matches!(a.action.retry, Some(RetryOrigin::Automatic { .. }))
            })
            .count()
    }

    pub fn retry_cause(&self, attempt: &str) -> Option<RetryCause> {
        self.attempt(attempt)?.retry_cause
    }

    pub fn retry_block(&self, attempt: &str) -> Option<&Message> {
        self.attempt(attempt)?.retry_block.as_ref()
    }

    pub fn automatic(&self, id: &str) -> Option<Automatic> {
        let revision = &self.nodes.get(id)?.revision;
        revision
            .automatic
            .filter(|_| revision.status == Status::Waiting)
    }

    pub fn retry_deadlines(&self) -> impl Iterator<Item = u64> + '_ {
        self.nodes
            .keys()
            .filter_map(|id| Some(self.automatic(id)?.due_at))
    }

    pub fn delay(&self, id: &str, now: u64) -> Option<(&str, Automatic)> {
        let retry = self.automatic(id).filter(|r| now < r.due_at)?;
        Some((&self.current_attempt(id)?.attempt_id, retry))
    }

    fn failed(&mut self, plan: &Plan, id: &str, mut reason: Message, bad_ports: bool) -> Status {
        let last = self.last(id).unwrap();
        let Some(cause) = last.cause(bad_ports) else {
            return Status::Failed { reason };
        };
        let policy = match last.action.assignment.provider() {
            Some(executor) => plan.agent_retry(id, executor),
            None => plan.nodes[id].retry_for(&last.action).cloned(),
        };
        let d = &last.receipt.as_ref().unwrap().diagnostics;
        let number = self.automatic_retries(id) + 1;
        let block = if self.mode == Mode::Abandon || last.withdrawal.is_some() {
            msg!("The attempt was withdrawn")
        } else if d.irreversible_effect
            || !d.pipe_errors.is_empty()
            || d.conflict_versions.as_ref().is_some_and(Result::is_err)
        {
            msg!("Retry is forbidden because of effects or incomplete data")
        } else if let Some(policy) = policy.filter(|p| p.on.contains(&cause)) {
            if number > policy.limit {
                msg!("The automatic retry limit is used up")
            } else if let Some(due_at) = self.run.time.checked_add(policy.delay_ms.unwrap()) {
                if cause == RetryCause::Unstarted
                    && let Some(mode) = last.action.session_mode
                {
                    let next = plan.agent(id).unwrap();
                    if mode == SessionMode::Continue
                        && self.session_for(id, &next.executor).is_none()
                    {
                        return Status::Failed { reason };
                    }
                    self.revision(id).manual = Some(PendingRetry {
                        mode,
                        reason: reason.clone(),
                    });
                }
                self.last_mut(id).retry_cause = Some(cause);
                self.revision(id).automatic = Some(Automatic {
                    cause,
                    number,
                    limit: policy.limit,
                    due_at,
                });
                return Status::Waiting;
            } else {
                let block = msg!("The automatic retry time overflowed");
                reason = Message::joined(" · ", [reason, block.clone()]);
                block
            }
        } else {
            msg!("The retry policy does not allow this cause")
        };
        let last = self.last_mut(id);
        last.retry_cause = Some(cause);
        last.retry_block = Some(block);
        Status::Failed { reason }
    }

    pub fn retries(&self) -> Map<usize> {
        self.nodes
            .keys()
            .filter_map(|id| {
                let count = self.automatic_retries(id);
                (count > 0).then(|| (id.clone(), count))
            })
            .collect()
    }

    // A question or a repeat can issue several actions for a single repair.
    // A proven refusal before start releases only that action's reservation.
    fn charges(&self, personal: bool) -> Map<usize> {
        let mut rounds = Map::<std::collections::BTreeSet<u64>>::new();
        for attempt in self.nodes.keys().flat_map(|id| self.history(id)) {
            if let Some(repair) = &attempt.repair
                && (!personal || repair.personal)
            {
                let key = if personal {
                    &attempt.action.node_id
                } else {
                    &repair.owner
                };
                let used = rounds.entry(key.clone()).or_default();
                if attempt.consumes_repair() {
                    used.insert(repair.round);
                }
            }
        }

        rounds
            .into_iter()
            .map(|(id, set)| (id, set.len()))
            .collect()
    }

    pub fn repairs(&self) -> Map<usize> {
        self.charges(false)
    }

    pub fn author_repairs(&self, id: &str) -> usize {
        self.charges(true).get(id).copied().unwrap_or_default()
    }

    pub fn obstacle(&self, id: &str) -> bool {
        self.nodes
            .get(id)
            .is_some_and(|n| matches!(n.revision.gate, Gate::Obstacle))
    }

    pub fn unresolved(&self, id: &str) -> Option<&String> {
        let attempt = self.last(id)?;
        attempt.unresolved().then_some(&attempt.action.attempt_id)
    }

    pub fn unknown(&self) -> Map<String> {
        self.nodes
            .keys()
            .filter_map(|id| Some((id.clone(), self.unresolved(id)?.clone())))
            .collect()
    }

    pub fn verifying(&self, id: &str) -> bool {
        self.last(id).is_some_and(|a| a.retry == Retry::Checking)
    }

    pub fn verifications(&self) -> impl Iterator<Item = &String> {
        self.nodes
            .keys()
            .filter(|id| self.verifying(id))
            .map(|id| &self.latest(id).unwrap().attempt_id)
    }

    pub(super) fn check_edit(&self) -> Result<(), Rejection> {
        if self.mode == Mode::Abandon {
            return Err(Rejection::Request(msg!(
                "The queue cannot change after a final cancellation"
            )));
        }
        Ok(())
    }

    fn revise(&mut self, old: &Plan, plan: &Plan) -> Result<(), Message> {
        let q = plan.queue.as_ref().ok_or("expected queue")?;
        let prior = old.queue.as_ref().ok_or("expected queue")?;
        if self.replacement(old, plan)?.is_some() {
            return Err("withdrawal requires owner approval".into());
        }
        for (name, definition) in &old.definitions {
            if definition.operation.reusable() && plan.definitions.get(name) != Some(definition) {
                return Err(format!("{name}: changed pinned operation").into());
            }
        }
        let mut reset = Names::new();

        for job in &q.jobs {
            if self.nodes.contains_key(&job.job_id)
                && let Some(previous) = prior.jobs.iter().find(|j| j.job_id == job.job_id)
                && previous.generation != job.generation
            {
                if job.generation != previous.generation + 1 {
                    return Err(format!("{}: invalid replacement", job.job_id).into());
                }
                reset.insert(job.job_id.clone());
            }
        }

        let retained_releases: Names = self
            .group_trees
            .iter()
            .filter(|(_, tree)| tree.unreleased())
            .map(|(id, _)| id.clone())
            .collect();
        let removed: Names = self
            .nodes
            .keys()
            .filter(|id| {
                !retained_releases.contains(*id)
                    && (reset.contains(old.job(id))
                        || self.dynamic_owner(id).map_or_else(
                            || !plan.nodes.contains_key(*id),
                            |owner| !plan.nodes.contains_key(owner),
                        ))
            })
            .cloned()
            .collect();
        for id in &removed {
            self.can_withdraw(id)?;
        }
        let detach: Vec<String> = self
            .group_trees
            .iter()
            .filter(|(_, tree)| {
                tree.unreleased()
                    && (reset.contains(&tree.job_id) || !plan.nodes.contains_key(&tree.group_id))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for release_id in detach {
            self.detach_tree(None, &release_id);
        }
        for id in &removed {
            self.nodes.remove(id);
            self.retired.remove(id);
        }
        self.group_trees
            .retain(|id, tree| tree.unreleased() || !removed.contains(id));
        self.groups.retain(|id, _| !removed.contains(id));
        self.requests.retain(|_, q| !removed.contains(&q.node_id));
        self.withdrawals
            .retain(|_, review| !removed.contains(&review.job_id));

        for id in plan.nodes.keys() {
            self.nodes.entry(id.clone()).or_insert_with(|| Node {
                first: self.run.attempts.get(id).map_or(0, Vec::len),
                ..Default::default()
            });
        }

        self.release();
        Ok(())
    }

    pub fn issued(&self, job: &str) -> bool {
        self.nodes
            .keys()
            .any(|id| self.latest(id).is_some_and(|a| a.job_id == job))
    }

    fn can_withdraw(&self, id: &str) -> Result<(), Message> {
        if matches!(self.status(id), Some(Status::Running { .. }))
            || self
                .last(id)
                .is_some_and(|a| a.unresolved() || a.retry != Retry::None)
        {
            return Err(format!("{id}: active or unresolved attempt").into());
        }
        Ok(())
    }

    pub fn removable(&self, job: &str) -> bool {
        !matches!(self.status(job), Some(Status::Succeeded { .. }))
            && (self.paused()
                || matches!(
                    self.status(job),
                    Some(Status::Blocked { .. } | Status::Held { .. } | Status::Failed { .. })
                ))
            && self.nodes.keys().all(|id| {
                self.latest(id)
                    .is_none_or(|a| a.job_id != job || self.can_withdraw(id).is_ok())
            })
    }

    // A dispatched step stays in force until its materials are revoked.
    pub fn in_force(&self, id: &str) -> bool {
        self.nodes
            .get(id)
            .is_some_and(|n| n.revision.operation.is_some())
    }

    // Name the current integration by its acceptance step. The first dispatch
    // of a candidate takes it, acceptance or removal of the job gives it back.
    pub fn integration<'a>(&self, plan: &'a Plan) -> Option<&'a str> {
        let mut chains = plan.queue.as_ref()?.chains.values();
        let chain = chains.find(|chain| {
            chain
                .candidate
                .as_deref()
                .is_some_and(|id| self.in_force(id))
                && !matches!(self.status(&chain.deliver), Some(Status::Succeeded { .. }))
        })?;
        Some(&chain.deliver)
    }

    pub fn running(&self) -> impl Iterator<Item = &String> {
        self.nodes().filter_map(|(_, s)| match s {
            Status::Running { attempt_id } => Some(attempt_id),
            _ => None,
        })
    }

    pub fn recovery(&self) -> Vec<String> {
        // Also look for receipts published while a retry question was open.
        // Approved repeats have their own mandatory check before dispatch.
        self.nodes
            .keys()
            .filter_map(|id| {
                let a = self.last(id)?;
                let live = matches!(self.status(id), Some(Status::Running { .. }));
                let late = a.unresolved() && !a.revoked() && a.retry != Retry::Checking;
                (a.site.is_some() && (live || late || self.automatic(id).is_some()))
                    .then(|| a.action.attempt_id.clone())
            })
            .collect()
    }

    fn attempt(&self, key: &str) -> Option<&Attempt> {
        let (_, path) = key.split_once(':')?;
        let (node, number) = path.rsplit_once(':')?;
        let index = number.parse::<usize>().ok()?.checked_sub(1)?;
        self.run
            .attempts
            .get(node)?
            .get(index)
            .filter(|a| a.action.attempt_id == key)
    }

    pub fn receipt(&self, key: &str) -> Option<(&Outcome, &Diagnostics)> {
        let r = self.attempt(key)?.receipt.as_ref()?;
        Some((&r.outcome, &r.diagnostics))
    }

    pub fn confirmed_session(&self, key: &str) -> Option<&str> {
        // A mismatch is recorded as a step failure at acceptance. Its raw
        // diagnostic remains available, but is never a confirmed address.
        self.run.session(self.attempt(key)?).ok().flatten()
    }

    pub fn assigned(&self, key: &str) -> Option<&Action> {
        self.attempt(key).map(|a| &a.action)
    }

    pub fn pending(&self, attempt: &str) -> bool {
        self.attempt(attempt)
            .is_some_and(|a| a.site.is_none() && a.receipt.is_none())
    }

    pub fn reservations(&self) -> impl Iterator<Item = &Action> {
        let mut pending: Vec<_> = self
            .running()
            .filter_map(|id| self.attempt(id))
            .filter(|a| a.site.is_none())
            .collect();
        pending.sort_by_key(|a| a.order);
        pending.into_iter().map(|a| &a.action)
    }

    pub fn reservation(&self) -> Option<&Action> {
        self.reservations().next()
    }

    pub fn withdrawn(&self, attempt: &str) -> bool {
        self.attempt(attempt)
            .is_some_and(|a| a.withdrawal.is_some())
    }

    pub fn expired(&self, attempt: &str) -> bool {
        self.attempt(attempt)
            .is_some_and(|a| a.withdrawal == Some(Withdrawal::Timeout))
    }

    pub fn finished(&self) -> bool {
        self.running().next().is_none()
    }

    pub fn closed(&self) -> bool {
        matches!(self.result, Status::Succeeded { .. } | Status::Cancelled)
    }

    pub fn redundant(&self, event: &Event) -> Result<bool, Rejection> {
        match event {
            Event::Switch { rule } => {
                self.check_edit()?;
                Ok(!self.closed()
                    && (self.switches.last() == Some(rule)
                        || self.switches.is_empty()
                            && matches!(rule.change, SwitchChange::Reset { .. })))
            }
            Event::Answer { request_id, answer } => {
                if let Some(previous) = self.run.decisions.get(request_id) {
                    if answer == previous {
                        return Ok(true);
                    }
                    return Err(Rejection::Stale);
                }
                Ok(false)
            }
            Event::Reconciled {
                attempt_id,
                outcome,
                diagnostics,
            } => {
                let Some(a) = self.attempt(attempt_id) else {
                    return Ok(false);
                };
                // A switch can settle a reservation while the driver is
                // publishing the same proof of non-execution.
                if a.site.is_none() && a.revoked() && matches!(outcome, Outcome::Unstarted { .. }) {
                    return Ok(a.receipt.as_deref().is_some_and(|saved| {
                        saved.agrees(outcome) && &saved.diagnostics == diagnostics
                    }));
                }
                if !a.released() {
                    return Ok(false);
                }
                let Some(prior) = a.receipt.as_deref() else {
                    return Ok(false);
                };
                let unresolved = a.unresolved()
                    && a.retry != Retry::Checking
                    && matches!(outcome, Outcome::Unknown { .. });
                let waiting = self.automatic(&a.action.node_id).is_some()
                    && prior.agrees(outcome)
                    && !prior.new_start(diagnostics);
                if !unresolved && !waiting {
                    return Ok(false);
                }
                let mut merged = prior.clone();
                merged
                    .merge(outcome, diagnostics)
                    .map_err(Rejection::Request)?;
                Ok(merged == *prior)
            }
            Event::AttemptTimeout { attempt_id, .. } => {
                Ok(self.withdrawn(attempt_id) || !self.running().any(|a| a == attempt_id))
            }
            Event::Pause => Ok(self.paused() || self.closed()),
            Event::Stop => Ok(matches!(self.mode, Mode::Stopped | Mode::Abandon) || self.closed()),
            Event::Cancel => Ok(
                self.closed() || self.mode == Mode::Abandon && !self.has_blocked_group_release()
            ),
            Event::Resume => Ok(self.mode == Mode::Abandon || self.closed()),
            _ => Ok(false),
        }
    }

    pub fn paused(&self) -> bool {
        self.mode != Mode::Normal
    }

    pub fn result(&self) -> &Status {
        &self.result
    }

    pub(crate) fn material(&self, plan: &Plan, reference: &str) -> Result<Material, Message> {
        let (id, port) = reference.split_once('.').unwrap();

        if id == "input" {
            return Ok(Material {
                collection: None,
                source: reference.into(),
                value: input_at(&plan.inputs, port)
                    .ok_or("missing plan input")?
                    .clone(),
                attempt_id: None,
                version: 0,
                artifact: plan.input_artifacts.get(port).cloned(),
            });
        }

        let status = &self.nodes[id].revision.status;

        if let Status::Succeeded { outputs } = status {
            if let Some((name, index)) = port.split_once('/') {
                let index = index
                    .parse::<usize>()
                    .map_err(|_| format!("{reference}: invalid element index"))?;
                let list = outputs
                    .get(name)
                    .ok_or_else(|| format!("{id}.{name}: missing output"))?;
                let value = list
                    .value
                    .as_array()
                    .and_then(|items| items.get(index))
                    .ok_or_else(|| format!("{reference}: missing list element"))?
                    .clone();
                if let Some(collection) = &list.collection {
                    let member = collection
                        .members
                        .get(index)
                        .ok_or_else(|| format!("{reference}: missing collection member"))?;
                    return Ok(Material {
                        collection: None,
                        value,
                        source: member.source.clone(),
                        attempt_id: member.attempt_id.clone(),
                        version: member.version,
                        artifact: member.artifact.clone(),
                    });
                }
                return Ok(Material {
                    collection: None,
                    value,
                    source: format!("{}/{index}", list.source),
                    attempt_id: list.attempt_id.clone(),
                    version: list.version,
                    artifact: None,
                });
            }
            return outputs
                .get(port)
                .cloned()
                .ok_or_else(|| format!("{reference}: missing output").into());
        }

        Err(Message::joined(
            " ",
            [
                format!("{reference} unavailable because").into(),
                status.cause(id),
            ],
        ))
    }

    fn rejections<'a>(
        &'a self,
        plan: &'a Plan,
        id: &str,
        port: &str,
    ) -> Result<(u64, impl Iterator<Item = &'a Feedback>), Message> {
        let step = &plan.nodes[id];
        let Some(Resolved::Rejections { rejections }) = step.inputs.get(port) else {
            return Err(format!("{id}.inputs.{port}: missing rejections binding").into());
        };
        let Resolved::From { from } = &step.inputs["subject"] else {
            return Err(format!("{id}.inputs.subject: missing producer").into());
        };
        let subject = self.material(plan, from)?;
        let (producer, _) = subject
            .source
            .split_once('.')
            .ok_or("missing subject port")?;
        let history = self.history(producer);
        if history.is_empty() {
            return Err(format!("{id}.inputs.{port}: missing history for {producer}").into());
        }
        // Attempts of one producer are sequential. Each return is already in full path order.
        let entries = history
            .iter()
            .filter_map(|a| a.returned.as_ref())
            .flat_map(|round| &round.feedback)
            .filter(|item| rejections.contains(&item.node_id));
        Ok((subject.version, entries))
    }

    fn bound_material(
        &self,
        plan: &Plan,
        id: &str,
        port: &str,
        from: &str,
    ) -> Result<Material, Message> {
        let mut material = self.material(plan, from)?;
        let schema = &plan.definitions[&plan.nodes[id].uses].contract.inputs[port];
        if schema.artifact_list()
            && let Some(key) = material.source.strip_prefix("input.")
        {
            let mut members = Vec::new();
            for index in 0..material.value.as_array().unwrap().len() {
                let path = format!("{key}/{index}");
                let artifact = plan
                    .input_artifacts
                    .get(&path)
                    .ok_or_else(|| format!("input.{path}: missing artifact"))?;
                members.push(Member {
                    source: format!("input.{path}"),
                    attempt_id: None,
                    version: 0,
                    artifact: Some(artifact.clone()),
                });
            }
            material.collection = Some(Collection {
                generation: plan
                    .queue
                    .as_ref()
                    .and_then(|q| q.generation(plan.job(id)))
                    .unwrap_or_default(),
                members,
            });
        }
        Ok(material)
    }

    fn inputs(&self, plan: &Plan, id: &str) -> Result<Map<Material>, Message> {
        let node = &plan.nodes[id];
        let contract = &plan.definitions[&node.uses].contract;
        let mut inputs = Map::new();

        for (port, binding) in &node.inputs {
            let binding = match binding {
                Resolved::Shared { node, port } => &plan.nodes[node].inputs[port],
                _ => binding,
            };
            let material = match binding {
                Resolved::Shared { .. } => unreachable!("shared literal"),
                Resolved::From { from } => self.bound_material(plan, id, port, from)?,
                Resolved::Rejections { .. } => {
                    let (version, entries) = self.rejections(plan, id, port)?;
                    Material {
                        collection: None,
                        value: entries.map(|item| json!(item)).collect(),
                        source: format!("{id}.inputs.{port}.rejections"),
                        attempt_id: None,
                        version,
                        artifact: None,
                    }
                }
                Resolved::Literal { value, source } => Material {
                    collection: None,
                    value: value.clone(),
                    source: source.clone(),
                    attempt_id: None,
                    version: 0,
                    artifact: None,
                },
            };

            let schema = &contract.inputs[port];
            schema
                .validate(&material.value)
                .map_err(|e| format!("{id}.inputs.{port} from {}: {e}", material.source))?;
            inputs.insert(port.clone(), material);
        }

        Ok(inputs)
    }

    fn collect(&self, plan: &Plan, id: &str, group: &Group) -> Result<Map<Material>, Message> {
        let paths = group.members.as_deref().ok_or("unexpanded foreach group")?;
        let contract = &plan.definitions[&plan.nodes[id].uses].contract;
        let generation = plan
            .queue
            .as_ref()
            .and_then(|q| q.generation(plan.job(id)))
            .unwrap_or_default();
        let mut outputs = Map::new();
        for name in contract.outputs.keys() {
            let mut values = Vec::with_capacity(paths.len());
            let mut members = Vec::with_capacity(paths.len());
            for path in paths {
                let m = self.material(plan, &format!("{path}.{name}"))?;
                if !super::ports::fits_collection(&m.value) {
                    return Err(format!(
                        "{id}.{name}: JSON nesting limit exceeded collecting {path}"
                    )
                    .into());
                }
                values.push(m.value);
                members.push(Member {
                    source: m.source,
                    version: m.version,
                    attempt_id: m.attempt_id,
                    artifact: m.artifact,
                });
            }
            outputs.insert(
                name.clone(),
                Material {
                    source: format!("{id}.{name}"),
                    value: values.into(),
                    version: self.run.version,
                    attempt_id: None,
                    artifact: None,
                    collection: Some(Collection {
                        generation,
                        members,
                    }),
                },
            );
        }
        Ok(outputs)
    }

    fn close(&self, plan: &Plan, parent: Option<&str>, exports: &Map<String>) -> Status {
        if parent.is_none() && plan.empty_queue() {
            return Status::Active;
        }

        let mut failure = None;

        for (id, status) in self.nodes() {
            if plan.nodes[id].parent.as_deref() != parent || self.retired.contains_key(id) {
                continue;
            }

            match status {
                Status::Waiting | Status::Running { .. } | Status::Active => return Status::Active,
                Status::Skipped { .. } | Status::Succeeded { .. } => {}
                Status::Cancelled => failure = Some(Status::Cancelled),
                Status::Blocked { reason } if !matches!(failure, Some(Status::Cancelled)) => {
                    failure = Some(Status::Blocked {
                        reason: Message::joined(": ", [id.as_str().into(), reason.clone()]),
                    });
                }
                Status::Held { .. } if failure.is_none() => {
                    failure = Some(Status::Held {
                        reason: status.cause(id),
                    })
                }
                Status::Failed { .. } if matches!(failure, Some(Status::Held { .. })) => {
                    failure = Some(Status::Failed {
                        reason: status.cause(id),
                    })
                }
                other if failure.is_none() => {
                    failure = Some(Status::Failed {
                        reason: other.cause(id),
                    })
                }
                _ => {}
            }
        }

        if let Some(status) = failure {
            return status;
        }

        if let Some(id) = parent
            && let Some(group) = &plan.nodes[id].foreach
        {
            return match self.collect(plan, id, group) {
                Ok(outputs) => Status::Succeeded { outputs },
                Err(reason) => Status::Failed { reason },
            };
        }
        let mut outputs = Map::new();

        for (name, reference) in exports {
            match self.material(plan, reference) {
                Ok(value) => {
                    outputs.insert(name.clone(), value);
                }
                Err(e) => {
                    return Status::Failed {
                        reason: Message::joined(
                            ": ",
                            [format!("required output {name}").into(), e],
                        ),
                    };
                }
            }
        }

        Status::Succeeded { outputs }
    }

    fn decision_inputs(
        &self,
        plan: &Plan,
        id: &str,
        kind: &RequestKind,
    ) -> Result<Map<Material>, Message> {
        if matches!(kind, RequestKind::Approval { retry: true, .. }) {
            // Selection itself can fail. Such a retry only authorizes
            // re-selection under the same plan, never bypasses validation.
            return Ok(self
                .latest(id)
                .map(|a| a.inputs.clone())
                .unwrap_or_default());
        }
        self.inputs(plan, id)
    }

    fn request_attempt(&self, id: &str) -> Option<&Attempt> {
        match &self.nodes[id].revision.gate {
            Gate::Dialogue(attempt) => self.attempt(attempt),
            _ => self.last(id),
        }
    }

    pub fn dialogue_stop(&self, id: &str) -> Option<&Message> {
        let revision = &self.nodes.get(id)?.revision;
        if matches!(revision.gate, Gate::Dialogue(_))
            && let Status::Blocked { reason } = &revision.status
            && !self.requests.values().any(|q| q.node_id == id)
        {
            return Some(reason);
        }
        None
    }

    fn dialogue(&mut self, plan: &Plan, id: &str) -> Result<Status, Message> {
        let attempt = self.request_attempt(id).unwrap();
        let action = &attempt.action;
        let Outcome::Blocked { message } = &attempt.receipt.as_ref().unwrap().outcome else {
            return Err(format!("{id}: missing dialogue").into());
        };
        for (port, binding) in &plan.nodes[id].inputs {
            let Resolved::From { from } = binding else {
                continue;
            };
            let Ok(current) = self.bound_material(plan, id, port, from) else {
                return Ok(Status::Waiting);
            };
            let previous = &action.inputs[port];
            if previous != &current {
                let address = |m: &Material| {
                    format!(
                        "{} · {} · v{}",
                        m.source,
                        m.attempt_id.as_deref().unwrap_or("input"),
                        m.version
                    )
                };
                return Ok(Status::Blocked {
                    reason: msg!(
                        "{attempt} · dialogue input {port} changed from {previous} to {current}. Check the external result first. If necessary, end the run with cancel and start a new one.",
                        attempt = &action.attempt_id,
                        port,
                        previous = address(previous),
                        current = address(&current),
                    ),
                });
            }
        }
        self.ask(plan, id, message.as_str().into(), RequestKind::Question)
    }

    fn ask(
        &mut self,
        plan: &Plan,
        id: &str,
        message: Message,
        kind: RequestKind,
    ) -> Result<Status, Message> {
        let inputs = self.decision_inputs(plan, id, &kind)?;
        self.run.next_request += 1;
        let request_id = format!("Q{}-{}", self.run.next_request, self.run.id);
        let last = self.request_attempt(id);
        let request = Request {
            request_id: request_id.clone(),
            job_id: plan.job(id).into(),
            node_id: id.into(),
            operation: last.map_or_else(
                || plan.nodes[id].uses.clone(),
                |a| a.action.assignment.uses.clone(),
            ),
            attempt_id: last.map(|a| a.action.attempt_id.clone()),
            message: message.clone(),
            inputs,
            workspace: last
                .and_then(|a| a.site.as_ref())
                .map_or(&plan.workspace, |s| &s.workspace)
                .clone(),
            session: last
                .and_then(|a| a.action.assignment.provider())
                .and_then(|provider| self.session_for(id, provider))
                .map(str::to_owned),
            log: last.and_then(|a| a.receipt.as_ref()?.diagnostics.directory.clone()),
            turn: self.turn(id).cloned(),
            kind,
            replacement: None,
        };

        self.requests.insert(request_id, request);
        Ok(Status::Blocked { reason: message })
    }

    fn answer(&mut self, plan: &mut Plan, key: &str, answer: &Answer) -> Result<(), Rejection> {
        let request = self.requests.remove(key).ok_or(Rejection::Stale)?;
        let id = &request.node_id;

        if let Some(review) = request.replacement {
            if self.review(plan, id).map_err(Rejection::Request)? != Some(review.clone()) {
                return Err(Rejection::Stale);
            }
            match answer {
                Answer::Approve => {
                    self.withdrawals.insert(key.into(), review);
                }
                Answer::Reject => (),
                Answer::Text(_) => {
                    return Err(Rejection::Request("expected --approve or --reject".into()));
                }
            }
            self.run.decisions.insert(key.into(), answer.clone());
            return Ok(());
        }

        if !matches!(self.status(id), Some(Status::Blocked { .. }))
            || request.attempt_id.as_ref() != self.request_attempt(id).map(|a| &a.action.attempt_id)
            || self
                .decision_inputs(plan, id, &request.kind)
                .map_err(Rejection::Request)?
                != request.inputs
        {
            return Err(Rejection::Stale);
        }

        let version = self.run.version;
        let gate = std::mem::take(&mut self.revision(id).gate);
        if matches!(request.kind, RequestKind::Approval { retry: true, .. })
            && matches!(gate, Gate::Reply(_) | Gate::Reask(_))
        {
            self.revision(id).gate = gate.clone();
        }
        let status = match (&request.kind, answer, gate) {
            (RequestKind::Question, Answer::Text(text), Gate::Dialogue(attempt))
                if !text.trim().is_empty() =>
            {
                let node = self.nodes.get_mut(id).unwrap();
                node.revision.gate = Gate::Reply(attempt);
                node.context.evidence.push(Evidence::Answer {
                    question: request.message.english(),
                    answer: text.clone(),
                });
                node.revision.batch = version;
                node.revision.turn = Some(Turn::Answer {
                    request_id: key.into(),
                    answer: text.clone(),
                });
                Status::Waiting
            }
            (RequestKind::Approval { retry: true, .. }, Answer::Approve, _) => {
                if self.unresolved(id).is_some() {
                    self.last_mut(id).retry = Retry::Checking;
                    Status::Blocked {
                        reason: "repeat approved, reconciliation required".into(),
                    }
                } else {
                    if self.last(id).is_some() {
                        self.last_mut(id).retry = Retry::Authorized;
                    }
                    Status::Waiting
                }
            }
            (RequestKind::Approval { retry: false, .. }, Answer::Approve, Gate::Approval(work)) => {
                self.revision(id).operation = Some(work);
                self.revision(id).batch = version;
                Status::Waiting
            }
            (RequestKind::Approval { .. }, Answer::Reject, Gate::Approval(work))
                if work.manual() =>
            {
                self.revision(id).gate = Gate::Reconsider(work, Box::new(request.clone()));
                Status::Blocked {
                    reason: format!("{key} rejected, resume for reconsideration").into(),
                }
            }
            (RequestKind::Approval { .. }, Answer::Reject, Gate::Approval(_)) => {
                self.revision(id).gate = Gate::Obstacle;
                Status::Blocked {
                    reason: format!("{key} rejected, resume to check again").into(),
                }
            }
            (RequestKind::Approval { retry: false, .. }, Answer::Approve, Gate::Open) => {
                Status::Succeeded {
                    outputs: Map::from([("subject".into(), request.inputs["subject"].clone())]),
                }
            }
            (RequestKind::Approval { .. }, Answer::Reject, _) => Status::Blocked {
                reason: format!("{key} rejected, resume for reconsideration").into(),
            },
            _ => {
                return Err(Rejection::Request(
                    "wrong answer kind or empty answer".into(),
                ));
            }
        };

        if self.retired.contains_key(id) {
            if matches!(status, Status::Waiting) {
                self.clear_retired(plan, id);
            } else {
                self.revision(id).status = status;
            }
            self.run.decisions.insert(key.into(), answer.clone());
            return Ok(());
        }

        self.reopen(plan, id);
        self.revision(id).status = status;
        self.run.decisions.insert(key.into(), answer.clone());
        self.release();
        Ok(())
    }

    fn release(&mut self) {
        // A held call has not entered its children. Select its inputs again.
        for node in self.nodes.values_mut() {
            if matches!(node.revision.status, Status::Held { .. }) {
                node.revision.status = Status::Waiting;
            }
        }
    }

    fn select(
        &mut self,
        plan: &mut Plan,
        id: &str,
        holder: Option<&str>,
    ) -> Result<Option<Status>, Message> {
        match dependencies(plan, id, holder, |id| &self.nodes[id].revision.status) {
            Readiness::Waiting(_) => return Ok(None),
            Readiness::Held(reason) => return Ok(Some(Status::Held { reason })),
            Readiness::Skipped(reason) => return Ok(Some(Status::Skipped { reason })),
            Readiness::Ready => {}
        }

        match &plan.nodes[id].when {
            Some(Condition::Equal { from, eq })
                if !jsonschema::ext::cmp::equal(&self.material(plan, from)?.value, eq) =>
            {
                return Ok(Some(Status::Skipped {
                    reason: format!("{from} != {eq}").into(),
                }));
            }
            Some(Condition::NonEmpty { non_empty })
                if self.rejections(plan, id, non_empty)?.1.next().is_none() =>
            {
                return Ok(Some(Status::Skipped {
                    reason: format!("when.nonEmpty: {non_empty} is empty").into(),
                }));
            }
            _ => {}
        }

        if let Gate::Reask(attempt) = &self.nodes[id].revision.gate {
            let attempt = attempt.clone();
            // Reconcile the admitted effect first. Only when another dispatch
            // becomes possible do we return to the unanswered turn.
            let original = self.attempt(&attempt).unwrap();
            let turn = original.action.turn.clone();
            let batch = original.batch;
            // The permission belonged to the withdrawn reply. The next dispatch
            // needs a new answer, and until then nothing here is unresolved.
            if let Some(last) = self.run.attempts.get_mut(id).and_then(|a| a.last_mut())
                && last.retry == Retry::Authorized
            {
                last.retry = Retry::None;
            }
            let node = self.nodes.get_mut(id).unwrap();
            node.revision.manual = None;
            let evidence = &mut node.context.evidence;
            let answer = evidence
                .iter()
                .rposition(|e| matches!(e, Evidence::Answer { .. }))
                .ok_or("missing reply to withdrawn question")?;
            // An executor that already ran with the reply may have left effects.
            // Keep its attempt and drop only the words it must not see again.
            evidence.remove(answer);
            for item in &mut evidence[answer..] {
                if let Evidence::Attempt { turn: asked, .. } = item {
                    asked.clone_from(&turn);
                }
            }
            node.revision.gate = Gate::Dialogue(attempt);
            node.revision.turn = (turn != Turn::Initial).then_some(turn);
            node.revision.batch = batch;
            node.revision.automatic = None;
        }
        if matches!(self.nodes[id].revision.gate, Gate::Dialogue(_)) {
            return self.dialogue(plan, id).map(Some);
        }

        if matches!(
            plan.definitions[&plan.nodes[id].uses].operation,
            Operation::Approval
        ) {
            let inputs = self.inputs(plan, id)?;
            let subject = &inputs["subject"];
            let mut revision = subject
                .revision()
                .ok_or("approval requires versioned material")?;
            let (producer, _) = subject.source.split_once('.').unwrap();
            if let Some(role) = plan.definitions[&plan.nodes[producer].uses].role {
                let work = self.nodes[producer].revision.operation.as_ref().unwrap();
                revision.push_str(&role.revision(work, subject.value.as_str().unwrap()));
            }
            return self
                .ask(
                    plan,
                    id,
                    inputs["question"].value.as_str().unwrap().into(),
                    RequestKind::Approval {
                        subject: format!("{id} {}", subject.source),
                        revision,
                        retry: false,
                    },
                )
                .map(Some);
        }

        if plan.is_call(id) {
            if let Some(group) = plan.nodes[id].foreach.clone()
                && group.members.is_none()
            {
                if let Some(old) = self
                    .retired
                    .iter()
                    .find_map(|(member, owner)| (owner == id).then_some(member))
                {
                    return Ok(match self.status(old) {
                        Some(Status::Running { .. }) => None,
                        Some(other) => Some(Status::Held {
                            reason: other.cause(old),
                        }),
                        None => None,
                    });
                }
                if let Some(tree) = self
                    .group_trees
                    .values()
                    .find(|t| t.group_id == id && t.stage != TreeStage::Released)
                {
                    return Ok(match self.status(&tree.release_node) {
                        Some(Status::Waiting | Status::Running { .. }) => None,
                        Some(other) => Some(Status::Held {
                            reason: other.cause(&tree.release_node),
                        }),
                        None => None,
                    });
                }

                self.inputs(plan, id)?;
                let list = self.material(plan, &group.from)?;
                let item_schema =
                    &plan.definitions[&plan.nodes[id].uses].contract.inputs[&group.item];
                let items = list
                    .value
                    .as_array()
                    .ok_or_else(|| format!("{id}.foreach.from ({}): expected array", group.from))?;
                super::compiler::input_size(&list.value, false)
                    .map_err(|e| format!("{id}.foreach.from ({}): {e}", group.from))?;
                if item_schema.artifact() {
                    let valid_files = list.collection.as_ref().is_some_and(|c| {
                        c.members.len() == items.len()
                            && c.members.iter().all(|m| m.artifact.is_some())
                    });
                    if !valid_files {
                        return Err(format!(
                            "{id}.foreach.as ({}) from {}: artifact input requires verified file versions",
                            group.item, group.from
                        )
                        .into());
                    }
                }
                for (index, value) in items.iter().enumerate() {
                    item_schema.validate(value).map_err(|e| {
                        format!(
                            "{id}.foreach.as ({}) from {}[{index}]: {e}",
                            group.item, group.from
                        )
                    })?;
                }

                let template = plan.nodes[id].clone();
                let git =
                    !items.is_empty() && plan.queue.as_ref().is_some_and(|q| q.target.is_some());
                let version = self.run.version;
                let prep_node = git.then(|| group_prepare_node(id, version));
                let rel_node = git.then(|| group_release_node(id, version));
                if let Some(prep) = &prep_node {
                    let snapshot = plan.clone();
                    insert_group_prepare(plan, &snapshot, id, prep, true);
                    let first = self.run.attempts.get(prep).map_or(0, Vec::len);
                    self.nodes.insert(
                        prep.clone(),
                        Node {
                            first,
                            context: Context::default(),
                            revision: Revision {
                                batch: version,
                                ..Default::default()
                            },
                        },
                    );
                }

                let mut members = Vec::with_capacity(items.len());
                for index in 0..items.len() {
                    let path = format!("{id}/{index}");
                    insert_group_member(
                        plan,
                        id,
                        &template,
                        index,
                        &path,
                        prep_node.as_deref(),
                        git,
                    );
                    let first = self.run.attempts.get(&path).map_or(0, Vec::len);
                    self.nodes.insert(
                        path.clone(),
                        Node {
                            first,
                            context: Context::default(),
                            revision: Revision {
                                batch: version,
                                ..Default::default()
                            },
                        },
                    );
                    members.push(path);
                }
                if let (Some(prep), Some(rel)) = (prep_node, rel_node) {
                    let needs = members.iter().cloned().collect();
                    insert_group_release(plan, id, &rel, true, needs);
                    let first = self.run.attempts.get(&rel).map_or(0, Vec::len);
                    self.nodes.insert(
                        rel.clone(),
                        Node {
                            first,
                            context: Context::default(),
                            revision: Revision {
                                batch: version,
                                ..Default::default()
                            },
                        },
                    );
                    self.group_trees.insert(
                        rel.clone(),
                        GroupTree {
                            job_id: plan.job(id).into(),
                            group_id: id.to_owned(),
                            prepare_node: prep,
                            release_node: rel,
                            members: members.clone(),
                            attached: true,
                            stage: TreeStage::Preparing { opened: false },
                        },
                    );
                }
                plan.nodes
                    .get_mut(id)
                    .unwrap()
                    .foreach
                    .as_mut()
                    .unwrap()
                    .members = Some(members.clone());
                self.groups
                    .insert(id.to_owned(), Expansion { members, version });
                return Ok(Some(Status::Active));
            }
            self.inputs(plan, id)?;
            return Ok(Some(Status::Active));
        }

        Ok(None)
    }

    fn advance(
        &mut self,
        rule: ProcessRule,
        plan: &mut Plan,
        actions: &mut Vec<Intent>,
    ) -> Result<(), Message> {
        loop {
            let mut changed = false;
            let holder = self.integration(plan).map(str::to_owned);
            let ids: Vec<String> = plan.nodes.keys().cloned().collect();

            for id in ids {
                if self.retired.contains_key(&id) {
                    continue;
                }
                let next = match &self.nodes[&id].revision.status {
                    Status::Waiting => match self.select(plan, &id, holder.as_deref()) {
                        Ok(Some(status)) => status,
                        Err(reason) => Status::Failed { reason },
                        Ok(None) => continue,
                    },
                    Status::Active => {
                        let exports = plan.nodes[&id].exports.clone();
                        self.close(plan, Some(&id), &exports)
                    }
                    _ => continue,
                };

                if self.nodes[&id].revision.status != next {
                    let skipped = plan.nodes[&id].check && matches!(next, Status::Skipped { .. });
                    self.revision(&id).status = next;
                    // A skip can close a group with a refusal. Settle it before
                    // even selecting the next node, which may open an approval.
                    if skipped {
                        self.reviews(rule, plan)?;
                        changed = true;
                        break;
                    }
                    changed = true;
                }
            }

            if changed {
                continue;
            }

            let ready = candidates(&self.statuses(), plan, holder.as_deref(), |id| {
                self.retired.contains_key(id)
                    || self.delay(id, self.run.time).is_some()
                    || self.release_delayed(id)
            });
            if ready.is_empty() {
                break;
            }

            for id in ready {
                let inputs = match self.inputs(plan, &id) {
                    Ok(inputs) => inputs,
                    Err(reason) => {
                        self.revision(&id).status = Status::Failed { reason };
                        // Discard provisional reservations before choosing another candidate.
                        break;
                    }
                };
                if self.nodes[&id].revision.manual.is_some()
                    && (self
                        .retry_source(&id)
                        .is_none_or(|a| a.action.inputs != inputs)
                        || plan
                            .agent(&id)
                            .is_none_or(|agent| self.revokes_continuation(&id, &agent)))
                {
                    self.withdraw_retry(&id);
                    break;
                }
                if self.automatic(&id).is_some()
                    && self.current_attempt(&id).is_none_or(|a| a.inputs != inputs)
                {
                    self.revision(&id).automatic = None;
                    self.revision(&id).status = Status::Failed {
                        reason: msg!("The inputs of the automatic retry have changed"),
                    };
                    break;
                }
                self.issue(rule, plan, id, inputs, actions);
            }
        }

        self.result = self.close(plan, None, &plan.outputs);
        Ok(())
    }

    fn issue(
        &mut self,
        rule: ProcessRule,
        plan: &Plan,
        id: String,
        inputs: Map<Material>,
        actions: &mut Vec<Intent>,
    ) {
        let number = self.run.attempts.get(&id).map_or(0, Vec::len) + 1;
        let attempt_id = format!("{}:{id}:{number}", plan.job(&id));
        let node = &self.nodes[&id];
        let work = node.revision.operation.as_deref().cloned().or_else(|| {
            (rule.initial)(
                plan,
                &|id| &self.nodes[id].revision.status,
                &|id| {
                    self.nodes
                        .get(id)
                        .and_then(|n| n.revision.operation.as_deref())
                },
                &id,
                &inputs,
                number,
            )
        });

        let assignment = (rule.assignment)(plan, &id, work.as_ref().map(|w| w.phase));
        let provider = assignment.provider();
        let session_mode = node.revision.manual.as_ref().map(|r| r.mode);
        let session = match session_mode {
            Some(SessionMode::New) => None,
            _ => provider
                .and_then(|p| self.session_for(&id, p))
                .map(str::to_owned),
        };
        let recovery = match provider {
            Some(executor) if session.is_none() => {
                self.transcript(&id, executor, session_mode == Some(SessionMode::New))
            }
            _ => Vec::new(),
        };
        let charge =
            work.as_ref().is_none_or(Work::producer) || work.as_ref().is_some_and(Work::resolving);

        let retry = self
            .last(&id)
            .filter(|a| a.batch == node.revision.batch)
            .and_then(|a| {
                let attempt_id = a.action.attempt_id.clone();
                match node.revision.automatic {
                    Some(details) => Some(RetryOrigin::Automatic {
                        attempt_id,
                        details,
                    }),
                    None if a.retry == Retry::Authorized => {
                        let attempt_id = if session_mode.is_some() {
                            self.retry_source(&id).unwrap().action.attempt_id.clone()
                        } else {
                            attempt_id
                        };
                        Some(RetryOrigin::Manual { attempt_id })
                    }
                    None => None,
                }
            });
        let turn = node.revision.turn.clone().unwrap_or(Turn::Initial);
        let reuse = assignment.operation.reusable().then(|| {
            // The retry charge belongs to the original reservation. Losing
            // that reservation does not start a fresh turn.
            let continuing = self.last(&id).is_some_and(|prior| {
                prior.batch == node.revision.batch
                    && (prior.site.is_some() || !prior.action.can_reuse())
            });
            let eligible = !continuing
                && retry.is_none()
                && work.is_none()
                && matches!(turn, Turn::Initial)
                && assignment.operation.pin().is_some();
            Reuse {
                reason: if eligible {
                    ReuseReason::Pending
                } else {
                    ReuseReason::Continuation
                },
                decision: None,
            }
        });

        let action = Action {
            reuse,
            retry,
            session_mode,
            timeout_ms: if assignment.git() {
                None
            } else {
                plan.nodes[&id].timeout_ms
            },
            job_id: plan.job(&id).into(),
            work,
            recovery,
            assignment,
            node_id: id.clone(),
            attempt_id: attempt_id.clone(),
            inputs,
            session,
            turn,
            reason: "dependencies satisfied, selected, inputs valid, resources granted".into(),
        };

        let order = (self.run.version, actions.len());
        let revision = self.revision(&id);
        revision.automatic = None;
        revision.status = Status::Running { attempt_id };
        revision.operation = action.work.clone().map(Box::new);
        let attempt = Attempt::new(action.clone(), order, revision, charge);
        self.run.attempts.entry(id).or_default().push(attempt);
        actions.push(Intent::Start(Box::new(action)));
    }

    // A verified copy settles the reservation in this very record. It can
    // never settle an admission, even if no program start was confirmed.
    fn validate_transfer(
        &self,
        plan: &Plan,
        action: &Action,
        finished: bool,
        outcome: &Outcome,
        d: &Diagnostics,
    ) -> Result<(), Message> {
        let Some(Reuse {
            reason,
            decision: Some(ReuseDecision::Reused { run_id, attempt_id }),
        }) = &d.reuse
        else {
            return Err("missing reuse source".into());
        };
        let Outcome::Completed { .. } = outcome else {
            return Err("expected completed transfer".into());
        };
        let expected = Diagnostics {
            artifacts: d.artifacts.clone(),
            reuse: d.reuse.clone(),
            ..Default::default()
        };
        if !finished
            || self.mode != Mode::Normal
            || !action.can_reuse()
            || !self.pending(&action.attempt_id)
            || self.withdrawn(&action.attempt_id)
            || plan.nodes[&action.node_id].check
            || plan.queue.as_ref().is_some_and(|q| q.target.is_some())
            || run_id.is_empty()
            || *run_id == self.run.id
            || attempt_id.is_empty()
            || *reason != ReuseReason::Matched
            || d != &expected
            || action.artifact_ports().ne(d.artifacts.keys())
        {
            return Err("invalid transfer for this reservation".into());
        }
        Ok(())
    }

    fn accept(
        &mut self,
        plan: &mut Plan,
        attempt: &str,
        outcome: &Outcome,
        diagnostics: &Diagnostics,
        rule: ProcessRule,
    ) -> Result<(), Message> {
        if self.pending(attempt) != diagnostics.transferred() {
            return Err("attempt not admitted or already assigned to a program".into());
        }

        let Some((id, _)) = self
            .nodes()
            .find(|(_, s)| matches!(s,Status::Running{attempt_id} if attempt_id==attempt))
        else {
            return Err(format!("unknown or closed attempt {attempt}").into());
        };
        let id = id.clone();
        let last = self.run.record(&id, outcome, diagnostics)?;

        if !last.released() {
            return Ok(());
        }

        if self.retired.contains_key(&id) {
            let last = self.run.attempts[&id].last().unwrap();
            let action = last.action.clone();
            let unresolved = last.unresolved();
            let completed = matches!(
                last.receipt.as_deref().unwrap().outcome,
                Outcome::Completed { .. }
            );
            if action.work.as_ref().is_some_and(Work::group_checkout) {
                self.note_tree_checkout(plan, &id, &action, completed, unresolved);
            }
            let last = self.run.attempts[&id].last().unwrap();
            if unresolved && self.mode != Mode::Abandon {
                let message = match &last.receipt.as_deref().unwrap().outcome {
                    Outcome::Unknown { message } => message.as_str().into(),
                    _ if last.withdrawal == Some(Withdrawal::Timeout) => {
                        "attempt_timeout, external effects unknown".into()
                    }
                    _ => "stopped, external effects unknown".into(),
                };
                self.revision(&id).status = self.retry(plan, &id, message)?;
            } else {
                self.clear_retired(plan, &id);
            }
            return Ok(());
        }

        let last = self.run.attempts[&id].last().unwrap();
        let Receipt {
            outcome,
            diagnostics,
            ..
        } = last.receipt.as_deref().unwrap();
        if last.started_agent().is_some() {
            let context = &mut self.nodes.get_mut(&id).unwrap().context;
            // Once the program may have run, only this turn can renew the binding.
            context.session_attempt = None;
            if last.revoked() {
                // A future handover must distinguish possible effects from accepted work.
                context.evidence.push(Evidence::Attempt {
                    attempt_id: attempt.into(),
                    outcome: Box::new(Outcome::Unknown {
                        message: if last.withdrawal == Some(Withdrawal::Timeout) {
                            "timed out, result withdrawn"
                        } else {
                            "stopped, result withdrawn"
                        }
                        .into(),
                    }),
                    log: None,
                    stderr: None,
                    artifacts: Map::new(),
                    turn: last.action.turn.clone(),
                });
            }
        }
        if last.revoked() {
            let action = last.action.clone();
            let unresolved = last.unresolved();
            let completed = matches!(outcome, Outcome::Completed { .. });
            if action.work.as_ref().is_some_and(Work::group_checkout) {
                self.note_tree_checkout(plan, &id, &action, completed, unresolved);
            }
            if action.is_group_release() && self.mode == Mode::Abandon {
                if completed {
                    if let Some(tree) = self.group_trees.get_mut(&id) {
                        tree.stage = TreeStage::Released;
                    }
                    self.revision(&id).status = Status::Succeeded {
                        outputs: Map::new(),
                    };
                } else {
                    self.revision(&id).status = Status::Waiting;
                }
                return Ok(());
            }
            let last = self.run.attempts[&id].last().unwrap();
            let Receipt { outcome, .. } = last.receipt.as_deref().unwrap();
            let expired = last.withdrawal == Some(Withdrawal::Timeout);
            let cause = if expired {
                "attempt_timeout"
            } else {
                "stopped"
            };
            let status = if self.mode == Mode::Abandon {
                Status::Cancelled
            } else if !expired && let Outcome::Unstarted { message, .. } = outcome {
                Status::Blocked {
                    reason: message.as_str().into(),
                }
            } else if let Outcome::Unstarted { message, .. } | Outcome::Failed { message } = outcome
            {
                Status::Failed {
                    reason: format!("{cause}: {message}").into(),
                }
            } else {
                // A receipt establishes the fact, never acceptance of a withdrawn result.
                self.retry(
                    plan,
                    &id,
                    format!("{cause}, external effects unknown").into(),
                )?
            };

            self.revision(&id).status = status;
            return Ok(());
        }

        let action = &last.action;
        let context = &mut self.nodes.get_mut(&id).unwrap().context;
        if action.assignment.provider().is_some() {
            match self.run.session(last) {
                Err(reason) => {
                    self.revision(&id).status = Status::Failed { reason };
                    return Ok(());
                }
                Ok(Some(_)) => {
                    context.session_attempt = Some(attempt.into());
                    context.recover = false;
                }
                Ok(None) => {}
            }
            // A late confirmed result supersedes the earlier unknown receipt.
            context.evidence.retain(
                |e| !matches!(e, Evidence::Attempt { attempt_id, .. } if attempt_id == attempt),
            );
            context.evidence.push(Evidence::Attempt {
                attempt_id: attempt.into(),
                outcome: Box::new(outcome.clone()),
                log: diagnostics.directory.clone(),
                stderr: Some(diagnostics.stderr.clone()),
                artifacts: diagnostics.artifacts.clone(),
                turn: action.turn.clone(),
            });
        }

        if plan.nodes[&id].check && action.work.as_ref().is_none_or(Work::producer) {
            self.nodes.get_mut(&id).unwrap().revision.verdict = Some(attempt.into());
        }

        if let Outcome::Completed { outputs, .. } = outcome
            && let Err(error) =
                validate_outputs(&action.assignment.outputs, outputs, &diagnostics.artifacts)
        {
            if diagnostics.transferred() {
                return Err(error.reason().into());
            }
            self.revision(&id).status = if self.mode == Mode::Abandon {
                Status::Cancelled
            } else if let OutputError::Response(reason) = error {
                self.failed(plan, &id, reason.into(), true)
            } else {
                Status::Failed {
                    reason: error.reason().into(),
                }
            };
            return Ok(());
        }

        let checkout_completed = action.work.as_ref().is_some_and(Work::group_checkout)
            && matches!(outcome, Outcome::Completed { .. });
        let checkout_action = action
            .work
            .as_ref()
            .is_some_and(Work::group_checkout)
            .then(|| action.clone());
        let next = (rule.transition)(plan, action, outcome, diagnostics);
        let next = match next {
            // A final cancellation keeps what is accepted and accepts nothing
            // more, even if a success of an unknown check arrives late.
            Next::Accept { .. } if self.mode == Mode::Abandon => {
                self.revision(&id).status = Status::Cancelled;
                return Ok(());
            }
            Next::Accept {
                base,
                commit,
                message,
            } => {
                let q = plan.queue.as_ref().unwrap();
                let chain = &q.chains[&action.job_id];
                let current = q.base(&action.job_id, |id| self.status(id));
                let Status::Succeeded { outputs } = &self.nodes[chain.version()].revision.status
                else {
                    return Err(format!("{id}: missing verified commit").into());
                };
                if chain.deliver != id
                    || current != base
                    || outputs["commit"] != action.inputs["candidate"]
                    || outputs["commit"].value != commit
                {
                    return Err(format!("{id}: stale acceptance for {base} → {commit}").into());
                }
                Next::Finish(Outcome::Completed {
                    message,
                    outputs: Map::from([
                        ("base".into(), json!(base)),
                        ("commit".into(), json!(commit)),
                    ]),
                })
            }
            Next::Repair(root, message) if self.mode != Mode::Abandon => {
                let feedback = Feedback {
                    attempt_id: self.latest(&root).unwrap().attempt_id.clone(),
                    output: root.clone(),
                    node_id: id.clone(),
                    message,
                };
                self.revision(&id).status = Status::Waiting;
                return self.return_material(plan, rule, &root, vec![feedback]);
            }
            other => other,
        };
        let restore_lost = action.session.is_some()
            && action.session_mode != Some(SessionMode::Continue)
            && !diagnostics.irreversible_effect
            && diagnostics.pipe_errors.is_empty()
            && diagnostics.agent_fact.is_none()
            && !last.receipt.as_ref().unwrap().conflicting;
        let checkout_unresolved = last.unresolved();
        if let Some(action) = &checkout_action {
            self.note_tree_checkout(plan, &id, action, checkout_completed, checkout_unresolved);
        }
        let Next::Finish(outcome) = next else {
            if self.mode == Mode::Abandon {
                if self.group_trees.contains_key(&id) && matches!(next, Next::Wait(_)) {
                    return self.progress(plan, &id, next);
                }
                self.revision(&id).status = Status::Cancelled;
                return Ok(());
            }
            return self.progress(plan, &id, next);
        };

        let next = match &outcome {
            Outcome::Fact { .. } => return Err("unexpected process fact".into()),
            Outcome::Unstarted { message, .. } | Outcome::Failed { message } => {
                self.failed(plan, &id, message.as_str().into(), false)
            }
            Outcome::Lost { message } => {
                let context = &mut self.nodes.get_mut(&id).unwrap().context;
                context.session_attempt = None;
                if restore_lost {
                    context.recover = true;
                    Status::Waiting
                } else {
                    Status::Failed {
                        reason: message.as_str().into(),
                    }
                }
            }
            Outcome::Unknown { message } if self.mode != Mode::Abandon => {
                self.retry(plan, &id, message.as_str().into())?
            }
            Outcome::Blocked { .. } if self.mode != Mode::Abandon => {
                self.revision(&id).gate = Gate::Dialogue(attempt.into());
                let holder = self.integration(plan).map(str::to_owned);
                self.select(plan, &id, holder.as_deref())?
                    .unwrap_or(Status::Waiting)
            }
            Outcome::Cancelled | Outcome::Unknown { .. } | Outcome::Blocked { .. } => {
                Status::Cancelled
            }
            Outcome::Completed { outputs, message } => {
                let bounds = plan
                    .queue
                    .as_ref()
                    .and_then(|q| q.bounds(&id, |id| self.status(id)));
                let last = self.run.attempts[&id].last().unwrap();
                let action = &last.action;
                let diagnostics = &last.receipt.as_deref().unwrap().diagnostics;
                let schemas = &plan.definitions[&plan.nodes[&id].uses].contract.outputs;
                let artifacts = action
                    .work
                    .as_ref()
                    .and_then(|w| w.report.as_ref())
                    .map_or(&diagnostics.artifacts, |report| &report.artifacts);
                // Reports were validated on receipt. Check logical outputs
                // assembled by the engine when they differ from the action.
                let check = if action.assignment.outputs != *schemas
                    && action.work.as_ref().is_some_and(|w| w.report.is_none())
                {
                    validate_outputs(schemas, outputs, artifacts)
                } else {
                    Ok(())
                };
                let artifacts = artifacts.clone();
                let revision = &mut self.nodes.get_mut(&id).unwrap().revision;
                revision.gate = Gate::Open;
                revision.message = message.clone();
                match (bounds, check) {
                    // The action only prepares the worktree of the group. Its
                    // bounds were checked when each of them was accepted.
                    (Some(outputs), _) => Status::Succeeded { outputs },
                    (None, Err(error)) => Status::Failed {
                        reason: error.reason().into(),
                    },
                    (None, Ok(())) => Status::Succeeded {
                        outputs: outputs
                            .iter()
                            .map(|(name, value)| {
                                (
                                    name.clone(),
                                    Material {
                                        collection: None,
                                        value: value.clone(),
                                        source: format!("{id}.{name}"),
                                        attempt_id: Some(attempt.into()),
                                        version: self.run.version,
                                        artifact: artifacts.get(name).cloned(),
                                    },
                                )
                            })
                            .collect(),
                    },
                }
            }
        };

        let next = if self.mode == Mode::Abandon
            && !matches!(next, Status::Succeeded { .. })
            && !self.group_trees.contains_key(&id)
        {
            Status::Cancelled
        } else {
            next
        };
        if let Some(tree) = self.group_trees.get_mut(&id) {
            if matches!(next, Status::Succeeded { .. }) {
                tree.stage = TreeStage::Released;
            }
        } else if matches!(next, Status::Succeeded { .. })
            && let Some(tree) = self
                .group_trees
                .values_mut()
                .find(|t| t.attached && t.prepare_node == id)
        {
            tree.stage = TreeStage::Active;
        }
        self.revision(&id).status = next;
        Ok(())
    }

    fn revoke_consumers(&mut self, plan: &Plan, reset: &Names, revoked: &Names) {
        for (id, step) in &plan.nodes {
            if reset.contains(id) {
                continue;
            }
            let lost = |reference: &str| revoked.contains(reference.split_once('.').unwrap().0);
            let condition = plan.conditions(id).any(lost);
            let input = step
                .inputs
                .values()
                .any(|v| matches!(v, Resolved::From { from } if lost(from)))
                || step
                    .foreach
                    .as_ref()
                    .is_some_and(|g| is_output_ref(&g.from) && lost(&g.from));
            let group_reset =
                std::iter::successors(step.parent.as_ref(), |p| plan.nodes[*p].parent.as_ref())
                    .any(|p| plan.nodes[p].foreach.is_some() && reset.contains(p));
            if !input && !condition && !group_reset && step.needs.is_disjoint(revoked) {
                continue;
            }
            let pending = !self.group_trees.contains_key(id)
                && matches!(self.status(id),Some(Status::Running{attempt_id}) if self.pending(attempt_id));
            if pending {
                self.last_mut(id).withdrawal = Some(Withdrawal::Stop);
            }
            if !input && !condition {
                continue;
            }
            if let Gate::Reply(attempt) = self.nodes[id].revision.gate.clone() {
                self.revision(id).gate = Gate::Reask(attempt);
            }
            if matches!(self.nodes[id].revision.gate, Gate::Dialogue(_)) {
                self.requests.retain(|_, q| q.node_id != *id);
                if !pending {
                    self.reopen(plan, id);
                }
            } else if condition && matches!(self.status(id), Some(Status::Skipped { .. })) {
                self.reopen(plan, id);
            }
        }
    }

    fn repeat(&mut self, plan: &mut Plan, nodes: &Names) -> Result<(), Message> {
        for id in nodes {
            if self
                .dynamic_owner(id)
                .is_some_and(|owner| nodes.contains(owner))
            {
                continue;
            }
            self.can_withdraw(id)?;
        }
        // Admission, not reservation, binds the program to its inputs.
        // The driver still owes the usual Unstarted record for a withdrawn lease.
        let revoked: Names = nodes
            .iter()
            .filter(|id| {
                matches!(
                    plan.definitions[&plan.nodes[*id].uses].operation,
                    Operation::Approval
                ) || plan.nodes[*id].foreach.is_some()
                    && matches!(self.status(id), Some(Status::Succeeded { .. }))
            })
            .cloned()
            .collect();
        if !revoked.is_empty() || nodes.iter().any(|id| plan.nodes[id].foreach.is_some()) {
            self.revoke_consumers(plan, nodes, &revoked);
        }
        self.requests.retain(|_, q| !nodes.contains(&q.node_id));

        for id in nodes {
            if !self.nodes.contains_key(id) || self.retired.contains_key(id) {
                continue;
            }
            if let Some(Expansion { members, .. }) = self.groups.remove(id) {
                plan.nodes
                    .get_mut(id)
                    .unwrap()
                    .foreach
                    .as_mut()
                    .unwrap()
                    .members = None;
                for member in members {
                    let active = matches!(self.status(&member), Some(Status::Running { .. }))
                        || self.unresolved(&member).is_some();
                    if active {
                        self.retired.insert(member.clone(), id.clone());
                        if self.unresolved(&member).is_none() {
                            self.requests.retain(|_, q| q.node_id != member);
                        } else {
                            self.requests.retain(|_, q| {
                                q.node_id != member
                                    || matches!(q.kind, RequestKind::Approval { retry: true, .. })
                            });
                        }
                    } else {
                        if self.last(&member).is_some() {
                            self.last_mut(&member).retry = Retry::None;
                        }
                        self.nodes.remove(&member);
                        plan.nodes.remove(&member);
                        if let Some(q) = plan.queue.as_mut() {
                            q.routes.remove(&member);
                        }
                        self.requests.retain(|_, q| q.node_id != member);
                    }
                }
                if let Some(release_id) = self
                    .group_trees
                    .values()
                    .find(|t| t.attached && t.group_id == *id)
                    .map(|t| t.release_node.clone())
                {
                    let prep_id = self.group_trees[&release_id].prepare_node.clone();
                    let prep_active = matches!(self.status(&prep_id), Some(Status::Running { .. }))
                        || self.unresolved(&prep_id).is_some();
                    // Detach before removing prep_id so release_id captures prep_work.
                    let drop_tree = {
                        let tree = &self.group_trees[&release_id];
                        tree.stage == TreeStage::Released || !tree.opened() && !prep_active
                    };
                    if drop_tree {
                        self.drop_unopened_tree(plan, &release_id);
                    } else {
                        self.detach_tree(Some(plan), &release_id);
                    }
                    if prep_active {
                        self.retired.insert(prep_id.clone(), id.clone());
                        if let Some(step) = plan.nodes.get_mut(&prep_id) {
                            step.parent = None;
                            step.internal_to = None;
                        }
                        if self.unresolved(&prep_id).is_none() {
                            self.requests.retain(|_, q| q.node_id != prep_id);
                        } else {
                            self.requests.retain(|_, q| {
                                q.node_id != prep_id
                                    || matches!(q.kind, RequestKind::Approval { retry: true, .. })
                            });
                        }
                    } else {
                        if self.last(&prep_id).is_some() {
                            self.last_mut(&prep_id).retry = Retry::None;
                        }
                        self.nodes.remove(&prep_id);
                        plan.nodes.remove(&prep_id);
                        if let Some(q) = plan.queue.as_mut() {
                            q.routes.remove(&prep_id);
                        }
                        self.requests.retain(|_, q| q.node_id != prep_id);
                    }
                }
            }
            let node = self.nodes.get_mut(id).unwrap();
            node.context = Context::default();
            node.revision = Revision {
                batch: self.run.version,
                ..Default::default()
            };
            if plan.nodes[id]
                .parent
                .as_ref()
                .is_none_or(|p| !nodes.contains(p))
            {
                self.reopen(plan, id);
            }
        }
        self.release();
        Ok(())
    }

    fn invalidate(&mut self, plan: &mut Plan, root: &str, keep_root: bool) -> Result<(), Message> {
        let mut repeat = plan.affected(root);
        repeat.retain(|id| plan.job(id) == plan.job(root));
        if keep_root {
            repeat.remove(root);
        }
        let members: Names = repeat
            .iter()
            .filter(|id| {
                self.dynamic_owner(id)
                    .is_some_and(|owner| repeat.contains(owner))
            })
            .cloned()
            .collect();
        repeat.retain(|id| !members.contains(id));

        self.repeat(plan, &repeat)
    }

    fn repair(
        &mut self,
        plan: &Plan,
        id: &str,
        previous_outputs: Map<Material>,
        repair: Vec<Feedback>,
    ) {
        self.reopen(plan, id);
        let round = self.run.version;
        let owner = plan
            .queue
            .as_ref()
            .and_then(|q| q.chains.get(plan.job(id)))
            .filter(|c| c.writers.contains(id))
            .map_or(id, Chain::owner);
        *self.revision(id) = Revision {
            turn: Some(Turn::Repair {
                previous_outputs,
                repair,
            }),
            batch: round,
            repair: Some(Repair {
                owner: owner.into(),
                round,
                personal: true,
            }),
            ..Default::default()
        };
        self.limit(plan, id);
    }

    pub fn repair_limit(&self, plan: &Plan, id: &str) -> Option<RepairLimit> {
        let revision = &self.nodes[id].revision;
        let repair = revision.repair.as_ref()?;
        if self.current_attempt(id).is_some() || revision.batch != repair.round {
            return None;
        }
        let owner = repair.owner.as_str();
        let personal = plan.nodes[id].max_repairs.unwrap_or_default();
        let shared = plan
            .queue
            .as_ref()
            .and_then(|q| q.chains.get(plan.job(owner)))
            .filter(|c| c.owner() == owner)
            .map(|c| c.budget);
        let (scope, limit) = if repair.personal && self.author_repairs(id) >= personal {
            (RepairScope::Author, personal)
        } else {
            let max = shared
                .filter(|&max| self.repairs().get(owner).copied().unwrap_or_default() >= max)?;
            (RepairScope::Git, max)
        };
        let rejected_attempt_id = match self.turn(id) {
            Some(Turn::Repair { repair, .. }) => Some(repair[0].attempt_id.clone()),
            _ => None,
        };
        Some(RepairLimit {
            scope,
            limit,
            rejected_attempt_id,
        })
    }

    fn limit(&mut self, plan: &Plan, id: &str) {
        if let Some(RepairLimit { limit: max, .. }) = self.repair_limit(plan, id) {
            let is_author = self.nodes[id].revision.repair.as_ref().unwrap().personal;
            let cause = if is_author {
                let Turn::Repair {
                    repair,
                    previous_outputs,
                } = self.turn(id).unwrap()
                else {
                    unreachable!("repair turn is recorded before checking its budget")
                };
                repair
                    .iter()
                    .map(|f| {
                        let version = previous_outputs
                            .get(&f.output)
                            .map_or(String::new(), |m| format!(" v{}", m.version));
                        let verdict = if plan.nodes[&f.node_id].check {
                            " accepted=false"
                        } else {
                            ""
                        };
                        let attempt = self.nodes[&f.node_id]
                            .revision
                            .verdict
                            .as_ref()
                            .unwrap_or(&self.latest(&f.node_id).unwrap().attempt_id);
                        let message = f.message.lines().next().unwrap_or_default();

                        format!(
                            "{attempt}{verdict} · {}.{}{version} · {message}",
                            f.attempt_id, f.output
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" · ")
            } else {
                let detail = self.nodes[id]
                    .revision
                    .operation
                    .as_ref()
                    .unwrap()
                    .detail
                    .lines()
                    .next()
                    .unwrap_or_default();
                format!("{} · {detail}", self.latest(id).unwrap().attempt_id)
            };

            self.revision(id).status = Status::Failed {
                reason: format!("{cause} · maxRepairs={max} exhausted").into(),
            };
        }
    }

    fn progress(&mut self, plan: &Plan, id: &str, next: Next) -> Result<(), Message> {
        self.revision(id).status = Status::Waiting;
        match next {
            Next::Continue(work) => {
                let batch = self.run.version;
                let revision = self.revision(id);
                if matches!(revision.turn, Some(Turn::Answer { .. })) {
                    revision.turn = None;
                }
                revision.operation = Some(Box::new(work));
                revision.batch = batch;
            }
            Next::Wait(reason) => {
                let revision = self.revision(id);
                revision.gate = Gate::Obstacle;
                revision.status = Status::Blocked { reason };
            }
            Next::Approval {
                subject,
                revision,
                message,
                approved,
            } => {
                let status = self.ask(
                    plan,
                    id,
                    message,
                    RequestKind::Approval {
                        subject,
                        revision,
                        retry: false,
                    },
                )?;
                let current = self.revision(id);
                current.gate = Gate::Approval(Box::new(approved));
                current.status = status;
            }
            Next::Accept { .. } | Next::Repair(..) => unreachable!(),
            Next::Resolve(work, owner) => {
                let round = self.run.version;
                let revision = self.revision(id);
                revision.operation = Some(Box::new(work));
                revision.batch = round;
                revision.repair = Some(Repair {
                    owner: owner.clone(),
                    round,
                    personal: false,
                });
                self.limit(plan, id);
            }
            Next::Finish(_) => unreachable!(),
        }
        Ok(())
    }

    fn reopen(&mut self, plan: &Plan, id: &str) {
        self.revision(id).status = Status::Waiting;

        let mut parent = plan.nodes[id].parent.as_ref();
        while let Some(p) = parent {
            self.revision(p).status = Status::Active;
            parent = plan.nodes[p].parent.as_ref();
        }
    }

    fn record_return(&mut self, plan: &Plan, producer: &str, feedback: &[Feedback]) {
        let Some(review) = plan.reviews.get(producer) else {
            return;
        };
        let checks = review.groups.iter().flat_map(|g| g.keys());
        if !checks.clone().any(|id| {
            plan.nodes[id]
                .inputs
                .values()
                .any(|v| matches!(v, Resolved::Rejections { .. }))
        }) {
            return;
        }

        // A skip has no action. It may even close the group and be reset
        // in the same decision, before any status change reaches the journal.
        let skipped = checks
            .filter_map(|id| {
                let status = self.status(id)?;
                matches!(status, Status::Skipped { .. }).then(|| (id.clone(), status.clone()))
            })
            .collect();
        self.last_mut(producer).returned = Some(Box::new(Returned {
            feedback: feedback.to_vec(),
            skipped,
        }));
    }

    pub fn review_status(
        &self,
        producer: &str,
        subject: Option<&Material>,
        check: &str,
    ) -> &Status {
        let submission = match subject.and_then(|m| m.attempt_id.as_deref()) {
            Some(id) => self.attempt(id),
            None => self.last(producer),
        };
        submission
            .and_then(|a| a.returned.as_ref())
            .and_then(|round| round.skipped.get(check))
            .unwrap_or(&self.nodes[check].revision.status)
    }

    fn return_material(
        &mut self,
        plan: &mut Plan,
        rule: ProcessRule,
        root: &str,
        mut feedback: Vec<Feedback>,
    ) -> Result<(), Message> {
        let (author, output, is_snapshot) = {
            let chain = &plan.queue.as_ref().unwrap().chains[plan.job(root)];
            (
                chain.author.clone().filter(|_| root == chain.snapshot),
                chain.output.clone(),
                root == chain.snapshot,
            )
        };
        if is_snapshot {
            for entry in &mut feedback {
                if let Some(author) = &author {
                    entry.attempt_id = self.latest(author).unwrap().attempt_id.clone();
                }
                entry.output.clone_from(&output);
            }
        }

        if plan.nodes[&feedback[0].node_id].check {
            self.record_return(plan, root, &feedback);
        }
        if let Some(author) = author {
            let Status::Succeeded { outputs } = &self.nodes[&author].revision.status else {
                return Err(format!("{root}: missing author {author}").into());
            };
            self.repair(plan, &author, outputs.clone(), feedback);
            self.invalidate(plan, &author, true)?;
        } else {
            let work = self.nodes[root].revision.operation.as_deref().unwrap();
            let detail = feedback
                .iter()
                .map(|f| format!("{}: {}", f.node_id, f.message))
                .collect::<Vec<_>>()
                .join("\n");
            let next = (rule.reject)(plan, root, work, detail);
            self.invalidate(plan, root, true)?;
            self.reopen(plan, root);
            self.progress(plan, root, next)?;
        }
        Ok(())
    }

    fn reviews(&mut self, rule: ProcessRule, plan: &mut Plan) -> Result<(), Message> {
        let reviews: Vec<_> = plan
            .reviews
            .iter()
            .map(|(author, review)| (author.clone(), review.clone()))
            .collect();
        for (author, review) in &reviews {
            let Status::Succeeded {
                outputs: previous_outputs,
            } = &self.nodes[author].revision.status
            else {
                continue;
            };

            'groups: for group in &review.groups {
                let mut repair = Vec::new();
                for (check, output) in group {
                    let outputs = match &self.nodes[check].revision.status {
                        Status::Skipped { .. } => continue,
                        Status::Succeeded { outputs } => outputs,
                        _ => break 'groups,
                    };
                    if outputs["accepted"].value == false {
                        repair.push(Feedback {
                            attempt_id: previous_outputs[output].attempt_id.clone().unwrap(),
                            output: output.clone(),
                            node_id: check.clone(),
                            message: self.nodes[check].revision.message.clone(),
                        });
                    }
                }

                if repair.is_empty() {
                    continue;
                }

                if plan.definitions[&plan.nodes[author].uses].role.is_some() {
                    self.return_material(plan, rule, author, repair)?;
                } else {
                    let previous_outputs = previous_outputs.clone();
                    self.record_return(plan, author, &repair);
                    self.repair(plan, author, previous_outputs, repair);
                    self.repeat(plan, &review.repeat)?;
                }
                break;
            }
        }
        Ok(())
    }

    fn retry(&mut self, plan: &Plan, id: &str, reason: Message) -> Result<Status, Message> {
        let revision = match self.turn(id) {
            Some(Turn::Repair { repair, .. }) => {
                format!("{} repair {}", repair[0].attempt_id, self.run.version)
            }
            _ => format!(
                "{}:{}",
                self.latest(id).map_or(id, |a| a.attempt_id.as_str()),
                self.run.version
            ),
        };
        let operation = self
            .latest(id)
            .map_or(&plan.nodes[id].uses, |a| &a.assignment.uses);
        let subject = format!("{id} {operation}");
        let question = msg!(
            "Allow one retry of {subject}? The external effect may repeat.",
            subject
        );
        self.ask(
            plan,
            id,
            Message::joined("\n", [reason, question]),
            RequestKind::Approval {
                subject,
                revision,
                retry: true,
            },
        )
    }

    fn resume(&mut self, plan: &Plan) -> Result<(), Message> {
        self.mode = Mode::Normal;
        self.requests.retain(|_, q| q.replacement.is_none());
        self.withdrawals.clear();

        for id in plan.nodes.keys() {
            if plan.is_call(id)
                || self.requests.values().any(|q| q.node_id == *id)
                || self.verifying(id)
            {
                continue;
            }
            if self.retired.contains_key(id) {
                if let Status::Blocked { reason } = &self.nodes[id].revision.status
                    && self.unresolved(id).is_some()
                {
                    let reason = reason.clone();
                    self.revision(id).status = self.retry(plan, id, reason)?;
                }
                continue;
            }

            let revision = &self.nodes[id].revision;
            let next = match (&revision.status, &revision.gate) {
                (_, Gate::Dialogue(_)) => continue,
                (Status::Blocked { .. }, Gate::Reconsider(work, request)) => {
                    let work = work.clone();
                    let status =
                        self.ask(plan, id, request.message.clone(), request.kind.clone())?;
                    self.revision(id).gate = Gate::Approval(work);
                    status
                }
                (Status::Blocked { .. }, Gate::Obstacle) => {
                    self.revision(id).gate = Gate::Open;
                    Status::Waiting
                }
                (Status::Blocked { .. }, _)
                    if matches!(
                        plan.definitions[&plan.nodes[id].uses].operation,
                        Operation::Approval
                    ) =>
                {
                    Status::Waiting
                }
                (Status::Failed { reason } | Status::Blocked { reason }, _) => {
                    self.retry(plan, id, reason.clone())?
                }
                _ => continue,
            };
            self.reopen(plan, id);
            self.revision(id).status = next;
        }

        self.release();
        Ok(())
    }

    fn reconcile(
        &mut self,
        plan: &mut Plan,
        attempt: &str,
        outcome: &Outcome,
        diagnostics: &Diagnostics,
        rule: ProcessRule,
    ) -> Result<(), Message> {
        let prior = self.attempt(attempt).ok_or("missing attempt")?;
        if prior
            .receipt
            .as_ref()
            .is_some_and(|r| r.diagnostics.transferred())
        {
            return Err("a transfer has no process to reconcile".into());
        }
        let id = prior.action.node_id.clone();

        if self.pending(attempt) {
            if !matches!(outcome, Outcome::Unstarted { .. }) {
                return Err("expected an unstarted reservation".into());
            }
            self.run.record(&id, outcome, diagnostics)?.withdrawal = Some(Withdrawal::Stop);

            if self.retired.contains_key(&id) {
                let release_id = self
                    .group_trees
                    .values()
                    .find(|t| t.prepare_node == id && !t.opened())
                    .map(|t| t.release_node.clone());
                if let Some(release_id) = release_id {
                    self.drop_unopened_tree(plan, &release_id);
                }
                self.clear_retired(plan, &id);
            } else if self.mode == Mode::Abandon
                && self
                    .group_trees
                    .get(&id)
                    .is_some_and(|t| t.stage == TreeStage::Releasing)
            {
                self.revision(&id).status = Status::Waiting;
            } else {
                self.revision(&id).status = if self.mode == Mode::Abandon {
                    Status::Cancelled
                } else {
                    Status::Waiting
                };
            }
            return Ok(());
        }

        // Until another dispatch the same turn can still be settled by a
        // recovered success. Supersede the earlier failure in session evidence.
        if self.automatic(&id).is_some()
            && self
                .current_attempt(&id)
                .is_some_and(|a| a.attempt_id == attempt)
        {
            let saved = prior.receipt.as_ref().unwrap();
            let effect = saved.diagnostics.irreversible_effect || diagnostics.irreversible_effect;
            let started = saved.new_start(diagnostics);
            let success = matches!(outcome, Outcome::Completed { .. }) && !saved.agrees(outcome);
            if started || success {
                let unknown = Outcome::Unknown {
                    message: "start confirmed, effects unknown".into(),
                };
                let outcome = if started && matches!(outcome, Outcome::Unstarted { .. }) {
                    &unknown
                } else {
                    outcome
                };
                let mut facts = diagnostics.clone();
                facts.irreversible_effect = effect;
                facts.group_stopped = saved.diagnostics.group_stopped;
                if saved.diagnostics.session.is_some() && saved.diagnostics.session != facts.session
                {
                    return Err("conflicting provider sessions".into());
                }
                let node = self.nodes.get_mut(&id).unwrap();
                node.context.evidence.retain(
                    |e| !matches!(e, Evidence::Attempt{attempt_id,..} if attempt_id == attempt),
                );
                node.revision.automatic = None;
                node.revision.manual = None;
                node.revision.status = Status::Running {
                    attempt_id: attempt.into(),
                };
                let last = self.last_mut(&id);
                last.receipt = None;
                last.retry_cause = None;
                return self.accept(plan, attempt, outcome, &facts, rule);
            }
        }

        // A later inspection can add start or effect evidence even when
        // the exit status was already final. Never carry consent across it.
        if !prior.unresolved()
            && prior.released()
            && let Some(receipt) = &prior.receipt
            && self
                .history(&id)
                .iter()
                .any(|a| a.action.attempt_id == attempt)
        {
            let mut merged = receipt.clone();
            merged.merge(outcome, diagnostics)?;
            if merged != *receipt {
                let job = prior.action.job_id.clone();
                self.withdrawals.retain(|_, review| review.job_id != job);
                self.requests.retain(|_, q| {
                    !(q.job_id == job && q.replacement.is_some()
                        || q.node_id == id
                            && matches!(q.kind, RequestKind::Approval { retry: true, .. }))
                });

                let attempts = self.run.attempts.get_mut(&id).unwrap();
                let changed = attempts
                    .iter_mut()
                    .find(|a| a.action.attempt_id == attempt)
                    .unwrap();
                if merged.conflicting {
                    changed.retry_cause = None;
                }
                changed.receipt = Some(merged);

                if self.automatic(&id).is_some()
                    && self
                        .current_attempt(&id)
                        .is_some_and(|a| a.attempt_id == attempt)
                {
                    let block = msg!("New evidence of effects forbids the automatic retry");
                    self.last_mut(&id).retry_block = Some(block.clone());
                    self.revision(&id).automatic = None;
                    self.revision(&id).manual = None;
                    self.revision(&id).status = Status::Failed { reason: block };
                } else if self.last(&id).is_some_and(|a| a.retry != Retry::None) {
                    self.last_mut(&id).retry = Retry::None;
                    self.revision(&id).manual = None;
                    self.revision(&id).status = Status::Failed {
                        reason: "new evidence, reconcile again".into(),
                    };
                }
            }
            return Ok(());
        }

        if prior.unresolved()
            && self.latest(&id).is_some_and(|a| a.attempt_id == attempt)
            && !matches!(self.status(&id), Some(Status::Running { .. }))
        {
            let checking = prior.retry == Retry::Checking;
            let withdrawn = prior.revoked();
            if !checking && matches!(outcome, Outcome::Unknown { .. }) {
                self.run.record(&id, outcome, diagnostics)?;
                return Ok(());
            }
            if !checking && withdrawn && !self.retired.contains_key(&id) {
                return Err("unexpected verification".into());
            }

            if withdrawn || matches!(outcome, Outcome::Unknown { .. }) {
                let last = self.run.record(&id, outcome, diagnostics)?;
                if !last.released() {
                    return Err("release not confirmed".into());
                }

                if self.retired.contains_key(&id) {
                    let action = last.action.clone();
                    let completed = matches!(
                        last.receipt.as_deref().unwrap().outcome,
                        Outcome::Completed { .. }
                    );
                    let cleared = checking || !last.unresolved();
                    if cleared {
                        if action.work.as_ref().is_some_and(Work::group_checkout) {
                            self.note_tree_checkout(plan, &id, &action, completed, false);
                        }
                        self.clear_retired(plan, &id);
                    }
                    return Ok(());
                }
                last.retry = Retry::Authorized;
                self.reopen(plan, &id);
                self.release();
                return Ok(());
            }

            // A late result supersedes the retry question, even after consent.
            self.last_mut(&id).retry = Retry::None;
            self.requests.retain(|_, q| q.node_id != id);
            if !self.retired.contains_key(&id) {
                self.reopen(plan, &id);
                self.release();
            }
            self.revision(&id).status = Status::Running {
                attempt_id: attempt.into(),
            };
        }

        self.accept(plan, attempt, outcome, diagnostics, rule)
    }

    fn cancel(&mut self, plan: &mut Plan) {
        self.mode = Mode::Abandon;
        self.requests.clear();
        self.withdrawals.clear();

        let releases: Vec<String> = self.group_trees.keys().cloned().collect();
        let active_releases: Names = self
            .group_trees
            .iter()
            .filter(|(_, t)| t.unreleased())
            .map(|(id, _)| id.clone())
            .collect();

        for (id, node) in &mut self.nodes {
            if active_releases.contains(id) {
                continue;
            }
            let status = &mut node.revision.status;
            if matches!(status, Status::Waiting | Status::Active) {
                *status = Status::Cancelled;
            }
        }
        for release_id in releases {
            let tree = &self.group_trees[&release_id];
            let prep_id = tree.prepare_node.clone();
            let prep_running = matches!(self.status(&prep_id), Some(Status::Running { .. }));
            let prep_unresolved = self.unresolved(&prep_id).is_some();
            if !tree.opened() && !prep_running && !prep_unresolved {
                self.drop_unopened_tree(plan, &release_id);
            } else {
                if !tree.opened() && !prep_running && prep_unresolved {
                    self.group_trees.get_mut(&release_id).unwrap().stage = TreeStage::Releasing;
                }
                self.detach_tree(Some(plan), &release_id);
                if self.group_trees[&release_id].stage == TreeStage::Releasing
                    && !matches!(
                        self.status(&release_id),
                        Some(Status::Running { .. } | Status::Succeeded { .. })
                    )
                {
                    let revision = self.revision(&release_id);
                    revision.gate = Gate::Open;
                    revision.status = Status::Waiting;
                }
            }
        }
    }

    fn abandon_releases(&mut self, rule: ProcessRule, plan: &Plan, actions: &mut Vec<Intent>) {
        let mut slots = plan
            .execution
            .max_parallel
            .saturating_sub(self.running().count());
        if slots == 0 {
            return;
        }
        let ready: Vec<String> = self
            .group_trees
            .iter()
            .filter(|(id, tree)| {
                !tree.attached
                    && tree.stage == TreeStage::Releasing
                    && self.status(id) == Some(&Status::Waiting)
                    && !self.tree_busy(tree)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in ready {
            if slots == 0 {
                break;
            }
            self.issue(rule, plan, id, Map::new(), actions);
            slots -= 1;
        }
    }
}

pub(crate) fn decide(
    rule: ProcessRule,
    plan: &Plan,
    previous: &State,
    time: u64,
    mut event: Event,
) -> Result<(State, Record), Rejection> {
    if let Event::Revise { revision, .. } | Event::ReviewReplacement { revision, .. } = &event {
        if *revision as u64 != previous.run.version {
            return Err(Rejection::Conflict);
        }
        previous.check_edit()?;
    }

    if let Event::Retry { cursor, .. } = &event
        && *cursor as u64 != previous.run.version
    {
        return Err(Rejection::Conflict);
    }

    let mut effective = previous.effective_plan(plan);
    let finished = matches!(event, Event::Finished { .. });
    if let Event::Finished {
        attempt_id,
        outcome,
        diagnostics,
    }
    | Event::Reconciled {
        attempt_id,
        outcome,
        diagnostics,
    } = &mut event
        && let Some(action) = previous.assigned(attempt_id)
    {
        if diagnostics.transferred() {
            previous
                .validate_transfer(&effective, action, finished, outcome, diagnostics)
                .map_err(Rejection::Request)?;
        } else if action.reuse.is_some() {
            let start = match diagnostics.program_start {
                Some(ProgramStart::Unknown) | None => previous
                    .receipt(attempt_id)
                    .and_then(|(_, earlier)| earlier.program_start)
                    .or(diagnostics.program_start),
                start => start,
            };
            let started = start == Some(ProgramStart::Confirmed);
            let reason = match start {
                Some(ProgramStart::NotStarted) if previous.pending(attempt_id) => {
                    ReuseReason::WithdrawnBeforeAdmission
                }
                Some(ProgramStart::NotStarted) => ReuseReason::NotStarted,
                Some(ProgramStart::Unknown) => ReuseReason::UnknownStart,
                None => ReuseReason::Unconfirmed,
                Some(ProgramStart::Confirmed) if action.can_reuse() => ReuseReason::NoMatch,
                Some(ProgramStart::Confirmed) => ReuseReason::Continuation,
            };
            diagnostics.reuse = Some(Reuse {
                reason,
                decision: started.then_some(ReuseDecision::Executed),
            });
        } else if diagnostics.reuse.is_some() {
            return Err(Rejection::Request("unexpected reuse policy".into()));
        }
    }

    let mut state = previous.clone();
    let mut actions = Vec::new();
    state.run.version += 1;
    state.run.time = time;

    if matches!(event, Event::Stop | Event::Cancel) {
        for attempt in previous.running() {
            if previous.withdrawn(attempt) {
                continue;
            }
            let action = &previous.attempt(attempt).unwrap().action;
            if event == Event::Cancel && action.is_group_release() {
                continue;
            }
            let id = &action.node_id;
            state.last_mut(id).withdrawal = Some(Withdrawal::Stop);
            if !previous.pending(attempt) {
                actions.push(Intent::Stop {
                    attempt_id: attempt.clone(),
                });
            }
        }
    }

    match &event {
        Event::Begin { run_id } if state.result == Status::Waiting => {
            plan.check_begin()?;
            state.run.id = run_id.clone();
            state.nodes = plan
                .nodes
                .keys()
                .map(|id| (id.clone(), Node::default()))
                .collect();
        }
        Event::Answer { .. } if previous.closed() || state.mode == Mode::Abandon => {
            return Err(Rejection::Stale);
        }
        _ if previous.closed() => return Err(Rejection::Request("closed run".into())),
        Event::Switch { rule: change } => {
            state.switch(&mut effective, change, rule)?;
        }
        Event::ReviewReplacement { review, .. } => {
            state
                .request_replacement(plan, review)
                .map_err(Rejection::Request)?;
        }
        Event::Revise { plan: new, .. } => {
            state.revise(plan, new).map_err(Rejection::Request)?;
            effective = state.effective_plan(new);
        }
        Event::Cancel if plan.queue.is_some() || previous.begun() => state.cancel(&mut effective),
        _ if !previous.begun() => {
            return Err(Rejection::Request("queue has not started, use run".into()));
        }
        Event::Answer { request_id, answer } if state.mode != Mode::Abandon => {
            state.answer(&mut effective, request_id, answer)?
        }
        Event::AttemptTimeout {
            attempt_id,
            elapsed_ms,
        } if !state.pending(attempt_id)
            && !state.withdrawn(attempt_id)
            && state.running().any(|a| a == attempt_id)
            && let Some(a) = previous.attempt(attempt_id)
            && a.action
                .timeout_ms
                .is_some_and(|limit| *elapsed_ms >= limit) =>
        {
            state.last_mut(&a.action.node_id).withdrawal = Some(Withdrawal::Timeout);
            actions.push(Intent::Stop {
                attempt_id: attempt_id.clone(),
            });
        }
        Event::Pause if state.mode == Mode::Normal => state.mode = Mode::Paused,
        Event::Stop if state.mode != Mode::Abandon => {
            state.mode = Mode::Stopped;
        }
        Event::Admit { attempt_id, site }
            if state.can_admit_attempt(attempt_id)
                && !state.withdrawn(attempt_id)
                && state.pending(attempt_id) =>
        {
            let action = previous
                .reservations()
                .find(|a| a.attempt_id == *attempt_id)
                .unwrap();
            if site.workspace.is_empty()
                || action.assignment.git() != matches!(site.launch, Launch::Git { .. })
                || plan.queue.is_none() && site.workspace != plan.workspace
            {
                return Err(Rejection::Request("invalid execution site".into()));
            }
            state.last_mut(&action.node_id).site = Some(site.clone());
            state.revision(&action.node_id).manual = None;
        }
        Event::Retry {
            node_id,
            attempt_id,
            session_mode,
            resume,
            ..
        } => {
            let target = previous
                .retryable(&effective, node_id)
                .map_err(Rejection::Request)?;
            if &target.action.attempt_id != attempt_id
                || *resume != previous.paused()
                || !target.modes().any(|m| m == *session_mode)
            {
                return Err(Rejection::Conflict);
            }
            state.mode = Mode::Normal;
            state.revision(node_id).manual = Some(PendingRetry {
                mode: *session_mode,
                reason: target.reason.clone(),
            });
            state.last_mut(node_id).retry = Retry::Authorized;
            state.reopen(&effective, node_id);
            state.release();
        }
        Event::Resume if state.mode != Mode::Abandon => {
            state.resume(&effective).map_err(Rejection::Request)?
        }
        Event::Wake | Event::Activity => {}
        Event::Reconciled {
            attempt_id,
            outcome,
            diagnostics,
        } => {
            state
                .reconcile(&mut effective, attempt_id, outcome, diagnostics, rule)
                .map_err(Rejection::Request)?;
        }
        Event::Finished {
            attempt_id,
            outcome,
            diagnostics,
        } => {
            state
                .accept(&mut effective, attempt_id, outcome, diagnostics, rule)
                .map_err(Rejection::Request)?;
        }
        _ => {
            return Err(Rejection::Request(msg!(
                "This transition is not available in the current state"
            )));
        }
    }

    if state.mode == Mode::Abandon {
        state.abandon_releases(rule, &effective, &mut actions);
        if state.finished() && !state.has_pending_group_release() {
            state.result = Status::Cancelled;
        }
    } else if !state.begun() {
        state.result = Status::Waiting;
    } else {
        state
            .reviews(rule, &mut effective)
            .map_err(Rejection::Request)?;
        if !state.paused()
            && matches!(
                event,
                Event::Begin { .. } | Event::Finished { .. } | Event::Wake
            )
        {
            state
                .advance(rule, &mut effective, &mut actions)
                .map_err(Rejection::Request)?;
        } else {
            state.result = state.close(&effective, None, &effective.outputs);
        }
    }

    let changes = state
        .nodes()
        .filter(|(id, s)| previous.status(id) != Some(*s))
        .map(|(id, s)| (id.clone(), s.clone()))
        .collect();

    Ok((
        state,
        Record {
            time,
            event,
            changes,
            actions,
            notifications: Vec::new(),
        },
    ))
}
