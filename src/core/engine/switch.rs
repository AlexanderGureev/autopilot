use super::{Mode, State};
use crate::core::model::*;
use crate::message::{Message, msg};

impl Plan {
    fn original_agent(&self, id: &str) -> Option<AgentAssignment> {
        let step = &self.nodes[id];
        let call = step.agent_call.as_ref()?;
        let Operation::Agent {
            agent, executor, ..
        } = &self.definitions[&call.operation].operation
        else {
            unreachable!("compiled agent operation")
        };
        Some(AgentAssignment {
            name: agent.clone(),
            executor: executor.clone(),
            settings: step.settings.clone(),
        })
    }

    pub fn agent(&self, id: &str) -> Option<AgentAssignment> {
        self.nodes[id]
            .next_agent
            .as_deref()
            .cloned()
            .or_else(|| self.original_agent(id))
    }

    pub fn agent_retry(&self, id: &str, executor: &str) -> Option<RetryPolicy> {
        let step = &self.nodes[id];
        let call = step.agent_call.as_ref()?;
        if call.operation != step.uses {
            return step.planned_agent_retry().cloned();
        }
        let source = if call.inherit_retry {
            &self.execution.retry
        } else {
            &step.retry
        };
        let supported = self.retry_capabilities.get(executor);
        Some(source.as_ref()?.filtered(|cause| {
            *cause == RetryCause::Unstarted
                || supported.is_some_and(|causes| causes.contains(cause))
        }))
    }
}

impl SwitchScope {
    fn contains(&self, id: &str, call: &AgentCall) -> bool {
        self.operation
            .as_ref()
            .is_none_or(|name| name == &call.operation)
            && self.step.as_ref().is_none_or(|path| {
                id == path
                    || id
                        .strip_prefix(path)
                        .is_some_and(|tail| tail.starts_with('/'))
            })
    }
}

impl State {
    fn membership(&self, plan: &Plan, id: &str) -> Option<Membership> {
        let (group, _) = id.rsplit_once('/')?;
        let expansion = self.groups.get(group)?;
        expansion
            .members
            .iter()
            .any(|m| m == id)
            .then(|| Membership {
                generation: plan.queue.as_ref().and_then(|q| q.generation(plan.job(id))),
                version: expansion.version,
            })
    }

    pub fn bind_switch(&self, plan: &Plan, scope: SwitchScope, change: SwitchChange) -> Switch {
        let member = scope.step.as_ref().and_then(|id| self.membership(plan, id));
        Switch {
            scope,
            change,
            member,
        }
    }

    pub fn known_agent(&self, plan: &Plan, name: &str) -> bool {
        plan.agent_operations.values().any(|agent| agent == name)
            || self.switches.iter().any(|rule| {
                matches!(&rule.change, SwitchChange::Replace {agent,..} if agent.name == name)
                    || rule.scope.from.as_deref() == Some(name)
            })
    }

    pub fn scope_agents(&self, plan: &Plan, scope: &SwitchScope) -> Result<Names, Message> {
        if self.closed() || self.mode == Mode::Abandon {
            return Err(msg!("Cannot switch agents in a closed or cancelling run"));
        }
        if scope == &SwitchScope::default() || scope.step.is_some() && scope.operation.is_some() {
            return Err(msg!(
                "Select --from, --operation or --step. Use --operation and --step separately."
            ));
        }
        if let Some(name) = &scope.operation
            && !plan.agent_operations.contains_key(name)
        {
            return Err(msg!("Expected a saved agent operation, got {name}", name));
        }

        let mut names = Names::new();
        for (id, step) in &plan.nodes {
            if let Some(call) = &step.agent_call
                && !self.retired.contains_key(id)
                && scope.contains(id, call)
            {
                names.insert(plan.agent(id).unwrap().name);
            }
        }
        if let Some(path) = &scope.step
            && (names.is_empty() || !plan.nodes.contains_key(path))
        {
            return Err(msg!("No agent calls at step {path}", path));
        }
        Ok(names)
    }

    // A declaration snapshot and the model settings on a call have different
    // precedence. Keep the source even if the final values happen to coincide.
    fn selection<'a>(
        &'a self,
        plan: &Plan,
        id: &str,
        extra: Option<&'a Switch>,
    ) -> Option<(AgentAssignment, Option<&'a AgentAssignment>)> {
        let call = plan.nodes[id].agent_call.as_ref()?;
        let original = plan.original_agent(id)?;
        let mut current = original.clone();
        let mut source = None;
        for rule in self.switches.iter().chain(extra) {
            if !rule.scope.contains(id, call)
                || rule
                    .scope
                    .from
                    .as_ref()
                    .is_some_and(|name| name != &current.name)
                || rule.member.is_some() && rule.member != self.membership(plan, id)
            {
                continue;
            }

            match &rule.change {
                SwitchChange::Replace { agent, overrides } => {
                    source = Some(agent);
                    current = agent.clone();
                    if agent.name == original.name {
                        if let Some(values) = &plan.definitions[&call.operation].agent_overrides {
                            current.settings = current.settings.with(values);
                        }
                        current.settings = current.settings.with(&call.overrides);
                    }
                    if let Some(values) = overrides {
                        current.settings = current.settings.with(values);
                    }
                }
                SwitchChange::Tune { settings } if current.name == settings.agent => {
                    current.settings = current.settings.with(&settings.values);
                }
                SwitchChange::Tune { .. } => {}
                SwitchChange::Reset { .. } => {
                    source = None;
                    current = original.clone();
                }
            }
        }
        Some((current, source))
    }

    pub fn retained_members<'a>(
        &'a self,
        current: &'a Plan,
        proposed: &'a Plan,
    ) -> impl Iterator<Item = &'a String> {
        self.groups
            .iter()
            .filter_map(move |(group, expansion)| {
                let job = current.job(group);
                let (before, after) = current.queue.as_ref().zip(proposed.queue.as_ref())?;
                (proposed.nodes.contains_key(group)
                    && before.generation(job) == after.generation(job))
                .then_some(&expansion.members)
            })
            .flatten()
    }

    pub fn changed_agents(
        &self,
        plan: &Plan,
        saved: &crate::core::Project,
        current: &crate::core::Project,
    ) -> Names {
        plan.nodes
            .keys()
            .filter_map(|id| {
                let (next, snapshot) = self.selection(plan, id, None)?;
                let now = current.agents.get(&next.name)?;
                let (executor, settings) = match snapshot {
                    Some(agent) => (&agent.executor, &agent.settings),
                    None => {
                        let original = saved.agents.get(&next.name)?;
                        (&original.executor, &original.settings)
                    }
                };
                (executor != &now.executor || settings != &now.settings).then_some(next.name)
            })
            .collect()
    }

    pub fn project(&self, mut plan: Plan) -> Plan {
        if self.switches.is_empty() {
            return plan;
        }
        let agents: Vec<_> = plan
            .nodes
            .keys()
            .filter_map(|id| {
                let (agent, _) = self.selection(&plan, id, None)?;
                let changed = agent != plan.original_agent(id)?;
                let policy = plan.nodes[id].retry_change(plan.agent_retry(id, &agent.executor));
                Some((id.clone(), changed.then(|| Box::new(agent)), policy))
            })
            .collect();
        for (id, agent, retry) in agents {
            let step = plan.nodes.get_mut(&id).unwrap();
            step.next_agent = agent;
            step.next_retry = retry;
        }
        plan
    }

    pub fn switch_steps(
        &self,
        plan: &Plan,
        rule: &Switch,
    ) -> Vec<(String, AgentAssignment, AgentAssignment)> {
        plan.nodes
            .keys()
            .filter(|id| !self.retired.contains_key(*id))
            .filter_map(|id| {
                let before = plan.agent(id)?;
                let (after, _) = self.selection(plan, id, Some(rule))?;
                (before != after).then(|| (id.clone(), before, after))
            })
            .collect()
    }

    pub(super) fn transcript(&self, id: &str, provider: &str, fresh: bool) -> Vec<Evidence> {
        let context = &self.nodes[id].context;
        let handover = fresh
            || self.history(id).iter().any(|a| {
                a.started_agent().is_some_and(|p| {
                    p != provider || a.action.session_mode == Some(SessionMode::New)
                })
            });
        if !handover && !context.recover {
            return Vec::new();
        }

        // Use the dialogue after withdrawals, never reconstruct answers from
        // issued actions. A later loss must respect earlier handovers too.
        context
            .evidence
            .iter()
            .filter_map(|item| {
                let Evidence::Attempt {
                    attempt_id,
                    outcome,
                    artifacts,
                    turn,
                    ..
                } = item
                else {
                    return Some(item.clone());
                };
                let attempt = self.attempt(attempt_id).unwrap();
                if !handover && attempt.action.assignment.provider() == Some(provider) {
                    return (!attempt.revoked()).then(|| item.clone());
                }
                attempt.started_agent()?;
                let receipt = attempt.receipt.as_ref().unwrap();
                let outcome = match outcome.as_ref() {
                    Outcome::Completed { .. } | Outcome::Blocked { .. } if !receipt.conflicting => {
                        outcome.clone()
                    }
                    Outcome::Failed { .. }
                        if !receipt.conflicting
                            && receipt.diagnostics.agent_fact
                                == Some(AgentFact::ReportedFailure) =>
                    {
                        outcome.clone()
                    }
                    Outcome::Unknown { .. } if attempt.revoked() => outcome.clone(),
                    Outcome::Unknown { .. } | Outcome::Cancelled => Box::new(Outcome::Unknown {
                        message: "effects unknown".into(),
                    }),
                    Outcome::Lost { .. } => Box::new(Outcome::Lost {
                        message: "session unavailable".into(),
                    }),
                    _ => Box::new(Outcome::Failed {
                        message: "agent call failed".into(),
                    }),
                };
                Some(Evidence::Attempt {
                    attempt_id: attempt_id.clone(),
                    outcome,
                    turn: turn.clone(),
                    artifacts: artifacts.clone(),
                    log: None,
                    stderr: None,
                })
            })
            .collect()
    }

    pub fn revokes_continuation(&self, id: &str, next: &AgentAssignment) -> bool {
        self.nodes[id]
            .revision
            .manual
            .as_ref()
            .is_some_and(|r| r.mode == SessionMode::Continue)
            && self.session_for(id, &next.executor).is_none()
    }

    pub(super) fn withdraw_retry(&mut self, id: &str) {
        self.last_mut(id).retry = super::Retry::None;
        let revision = self.revision(id);
        revision.automatic = None;
        revision.status = Status::Failed {
            reason: revision.manual.take().unwrap().reason,
        };
    }

    pub(super) fn switch(
        &mut self,
        plan: &mut Plan,
        rule: &Switch,
        process: ProcessRule,
    ) -> Result<(), Rejection> {
        self.scope_agents(plan, &rule.scope)
            .map_err(Rejection::Request)?;
        if rule.member
            != rule
                .scope
                .step
                .as_deref()
                .and_then(|id| self.membership(plan, id))
        {
            return Err(Rejection::Conflict);
        }

        for (id, _, next) in self.switch_steps(plan, rule) {
            if let Some(Status::Running { attempt_id }) = self.status(&id)
                && self.pending(attempt_id)
                && self
                    .assigned(attempt_id)
                    .unwrap()
                    .assignment
                    .provider()
                    .is_some()
            {
                let attempt = attempt_id.clone();
                let (outcome, diagnostics) = Outcome::withdrawn_reservation();
                self.reconcile(plan, &attempt, &outcome, &diagnostics, process)
                    .map_err(Rejection::Request)?;
            }
            if self.revokes_continuation(&id, &next) {
                self.withdraw_retry(&id);
            }
        }
        self.switches.push(rule.clone());
        Ok(())
    }
}
