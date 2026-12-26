use super::{
    Action, Contract, Diagnostics, Event, Launch, Outcome, ProgramStart, Reuse, ReuseDecision,
    ReuseReason, Session, Status, materials, receipt,
};
use std::path::Path;

impl Session {
    // Read the final state in reverse acceptance order, never assemble a
    // response from ports that happened to be accepted at different times.
    pub(crate) fn matching(
        &self,
        run: &str,
        contract: &Contract,
        action: &Action,
    ) -> Option<(&Action, Event)> {
        if !action.can_reuse() || !matches!(self.state.result(), Status::Succeeded { .. }) {
            return None;
        }
        let name = &action.assignment.uses;
        if &self.plan.definitions.get(name)?.contract != contract {
            return None;
        }
        for record in self.history.iter().rev() {
            let Event::Finished {
                attempt_id,
                outcome: Outcome::Completed { outputs, .. },
                diagnostics,
            } = &record.event
            else {
                continue;
            };
            let prior = self.state.assigned(attempt_id)?;
            if prior.assignment != action.assignment
                || !prior.can_reuse()
                || self.state.withdrawn(attempt_id)
                || !prior.same_inputs(action, contract)
            {
                continue;
            }
            let Some(accepted @ Status::Succeeded { .. }) = record.changes.get(&prior.node_id)
            else {
                continue;
            };
            if self.state.status(&prior.node_id) != Some(accepted) {
                continue;
            }
            if !diagnostics.transferred()
                && diagnostics.program_start != Some(ProgramStart::Confirmed)
            {
                continue;
            }
            return Some((
                prior,
                Event::Finished {
                    attempt_id: action.attempt_id.clone(),
                    outcome: Outcome::Completed {
                        message: "reused".into(),
                        outputs: outputs.clone(),
                    },
                    diagnostics: Diagnostics {
                        reuse: Some(Reuse {
                            reason: ReuseReason::Matched,
                            decision: Some(ReuseDecision::Reused {
                                run_id: run.into(),
                                attempt_id: attempt_id.clone(),
                            }),
                        }),
                        artifacts: diagnostics.artifacts.clone(),
                        ..Default::default()
                    },
                },
            ));
        }
        None
    }

    pub(crate) fn transfer(
        &self,
        run: &str,
        source: &Path,
        target: &Path,
        contract: &Contract,
        action: &Action,
    ) -> Result<Option<Event>, String> {
        let Some((prior, event)) = self.matching(run, contract, action) else {
            return Ok(None);
        };
        let attempt_id = &prior.attempt_id;
        let (accepted, facts) = self
            .state
            .receipt(attempt_id)
            .ok_or("missing source result")?;
        let program_root = if let Some(pkg) = &prior.assignment.package {
            let expected_sha = prior
                .assignment
                .package_sha256
                .as_deref()
                .ok_or("missing source package digest")?;
            super::packages::verify_pinned(run, &source.join("packages"), pkg, expected_sha)?
        } else {
            Path::new(&self.plan.workspace).to_path_buf()
        };
        if !facts.transferred() {
            let dir = receipt::attempt_dir(source, attempt_id);
            receipt::identity(&dir).map_err(|e| e.to_string())?;
            let Some(Event::Reconciled {
                outcome,
                mut diagnostics,
                ..
            }) = receipt::process_result(&dir, run, attempt_id)?
            else {
                return Err("missing process receipt".into());
            };
            diagnostics.reuse.clone_from(&facts.reuse);
            let program = program_root.join(&prior.assignment.operation.argv().unwrap()[0]);
            if !matches!(
                self.admission(attempt_id).map(|(_,s)| &s.launch),
                Some(Launch::Program { program: recorded, .. }) if Path::new(recorded) == program
            ) || &outcome != accepted
                || &diagnostics != facts
            {
                return Err("source receipt disagrees with history".into());
            }
        }

        let from = source.join("artifacts");
        let to = target.join("artifacts");
        if action.artifact_ports().ne(facts.artifacts.keys()) {
            return Err("unexpected source artifacts".into());
        }
        if !to.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
            return Err("invalid destination artifact directory".into());
        }
        for (store, inputs) in [(&from, &prior.inputs), (&to, &action.inputs)] {
            for (_, _, hash) in inputs.values().flat_map(|v| v.files()) {
                materials::verify(store, hash).map_err(|e| format!("artifact {hash}: {e}"))?;
            }
        }
        for hash in facts.artifacts.values() {
            materials::transfer(&from, &to, hash).map_err(|e| format!("artifact {hash}: {e}"))?;
        }
        Ok(Some(event))
    }
}
