use super::{Host, Operator, Registry, Reply, SwitchRequest, Switched, SwitchedStep};
use crate::app::{
    AgentAssignment, AgentTuning, Error, Event, ModelSettings, Session, Status, SwitchChange,
    runs::Use,
    view::{args, step_args},
};
use crate::message::msg;

impl Session {
    pub(super) fn definitions_changed(
        &self,
        saved: &crate::app::Sources,
        current: &crate::app::Sources,
        mut warn: impl FnMut(String),
    ) -> bool {
        if current.workflows != saved.workflows || current.packages != saved.packages {
            return true;
        }
        let without_agents = |text: &str| {
            let mut root = toml::from_str::<toml::Table>(text).ok()?;
            root.remove("agents");
            Some(root)
        };
        if saved.project != current.project
            && without_agents(&saved.project) != without_agents(&current.project)
        {
            return true;
        }
        if let (Ok(before), Ok(now)) = (
            crate::app::Project::read_agents(&saved.project),
            crate::app::Project::read_agents(&current.project),
        ) {
            for name in self.state.changed_agents(&self.plan, &before, &now) {
                warn(name);
            }
        }
        false
    }

    fn switch_proposal(
        &self,
        project: impl FnOnce() -> Result<crate::app::Project, Error>,
        id: &str,
        request: SwitchRequest,
        live: bool,
    ) -> Result<Switched, Error> {
        let SwitchRequest {
            scope,
            agent,
            settings,
            reset,
        } = request;
        let plan = &self.plan;
        let names = self
            .state
            .scope_agents(plan, &scope)
            .map_err(Error::Request)?;
        let unknown = scope
            .from
            .as_ref()
            .filter(|name| !self.state.known_agent(plan, name));
        let mut agents = if unknown.is_some() || agent.is_some() {
            project()?.checked_agents()?.agents
        } else {
            Default::default()
        };
        if let Some(name) = unknown
            && !agents.contains_key(name)
        {
            return Err(Error::Request(msg!("Unknown agent {name}", name)));
        }

        ModelSettings::validate(&settings.model, &settings.effort)
            .map_err(|e| Error::Request(e.into()))?;
        let tuning = settings != ModelSettings::default();
        let change = if reset && agent.is_none() && !tuning {
            SwitchChange::Reset { reset }
        } else if !reset && let Some(name) = agent {
            let target = agents.remove(&name).ok_or_else(|| {
                Error::Request(msg!(
                    "Unknown project agent {name}. See ap get agents",
                    name
                ))
            })?;
            let agent = AgentAssignment {
                name,
                executor: target.executor,
                settings: target.settings,
            };
            SwitchChange::Replace {
                agent,
                overrides: tuning.then_some(settings),
            }
        } else if !reset && tuning {
            let agent = match scope.from.clone() {
                Some(name) => name,
                None if names.len() == 1 => names.into_iter().next().unwrap(),
                None => {
                    return Err(Error::Request(msg!(
                        "Select one agent with --from. Matching agents — {names}",
                        names = names.into_iter().collect::<Vec<_>>().join(", ")
                    )));
                }
            };
            SwitchChange::Tune {
                settings: AgentTuning {
                    agent,
                    values: settings,
                },
            }
        } else {
            return Err(Error::Request(msg!(
                "Give an agent, --model, --effort or --reset"
            )));
        };

        let rule = self.state.bind_switch(plan, scope, change);
        let mut steps = Vec::new();
        let mut retry = None;
        for (node_id, before, after) in self.state.switch_steps(plan, &rule) {
            let status = self.state.status(&node_id);
            let active_attempt_id = match status {
                Some(Status::Running { attempt_id })
                    if !self.state.pending(attempt_id)
                        && self
                            .state
                            .assigned(attempt_id)
                            .is_some_and(|a| a.assignment.provider().is_some()) =>
                {
                    Some(attempt_id.clone())
                }
                _ => None,
            };
            let continuation_revoked = self.state.revokes_continuation(&node_id, &after);
            let next_step = (continuation_revoked || matches!(status, Some(Status::Failed { .. })))
                .then(|| {
                    if continuation_revoked || self.state.retryable(plan, &node_id).is_ok() {
                        let command = step_args("retry", id, &node_id);
                        if continuation_revoked || retry.is_none() {
                            retry = Some(command.clone());
                        }
                        command
                    } else {
                        args(["resume", "--run", id])
                    }
                });
            let policy = plan.agent_retry(&node_id, &after.executor);
            let next_retry = plan.nodes[&node_id].retry_change(policy.clone());
            steps.push(SwitchedStep {
                node_id,
                before,
                after,
                active: active_attempt_id.is_some(),
                continuation_revoked,
                active_attempt_id,
                next_step,
                next_retry,
                retry: policy,
            });
        }

        let next_step = (!live).then(|| {
            if !self.state.begun() {
                args(["run"])
            } else {
                retry.unwrap_or_else(|| args(["resume", "--run", id]))
            }
        });
        let confirmation = serde_json::to_vec(&(id, &rule, &steps))
            .map(|bytes| crate::app::receipt::digest(&bytes))
            .map_err(|e| Error::Runtime(e.to_string().into()))?;
        Ok(Switched {
            rule,
            steps,
            next_step,
            recorded: false,
            confirmation,
        })
    }
}

impl<H: Host> Operator<'_, H> {
    pub(super) fn switch(
        &mut self,
        run: Option<String>,
        request: SwitchRequest,
        preview: bool,
        confirmation: Option<String>,
    ) -> Result<Reply, Error> {
        let usage = Use::Switch { preview };
        let project = run.is_none().then(|| self.host.agents()).transpose()?;
        let super::Reader {
            mut db,
            id,
            mut session,
        } = self
            .saved_in(
                usage,
                run,
                None,
                project.as_ref().map(|p| p.execution.queue_workspace),
            )?
            .ok_or_else(|| Error::Request(msg!("No open run in this project")))?;
        let live = db.live(&id).map_err(Error::Storage)?;
        let conflict = || Error::Conflict(msg!("The switch has changed. Preview it again."));
        let mut result = session
            .switch_proposal(
                || project.map_or_else(|| self.host.agents(), Ok),
                &id,
                request,
                live,
            )
            .map_err(|e| {
                if confirmation.is_some()
                    && matches!(e, Error::Request(_) | Error::Project(_) | Error::Io(_))
                {
                    conflict()
                } else {
                    e
                }
            })?;
        if confirmation.is_some_and(|expected| expected != result.confirmation) {
            return Err(conflict());
        }
        // Compare the confirmed subject before inspecting a program that
        // might belong to an entirely different declaration.
        let replacement = if let SwitchChange::Replace { agent, .. } = &result.rule.change {
            self.host.check_program(&session.plan.workspace, agent)?;
            true
        } else {
            false
        };
        for step in &result.steps {
            step.after.check().map_err(|e| {
                Error::Request(format!("{} {}: {e}", step.node_id, step.after.executor).into())
            })?;
            if !replacement {
                self.host
                    .check_program(&session.plan.workspace, &step.after)?;
            }
        }
        if !preview {
            let cursor = session.history.len();
            let now = session.observed_time(live, crate::app::now().map_err(Error::Runtime)?);
            session.apply(
                &mut self.peer_journal(&mut db),
                &id,
                Event::Switch {
                    rule: Box::new(result.rule.clone()),
                },
                now,
            )?;
            result.recorded = cursor != session.history.len();
        }
        Ok(Reply::Switched(Box::new(result)))
    }
}
