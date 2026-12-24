use super::super::model::*;
use super::{Mode, State};
use crate::message::{Message, msg};

impl State {
    pub(crate) fn withdrawals(&self) -> &Map<Replacement> {
        &self.withdrawals
    }

    pub(in crate::core) fn ever_issued(&self, job: &str) -> bool {
        self.run
            .attempts
            .values()
            .any(|v| v.iter().any(|a| a.action.job_id == job))
    }

    // Validate the entire proposed edit on preview, commit and replay. Consent
    // concerns withdrawal of this generation only, never the new file.
    pub(in crate::core) fn replacement(
        &self,
        old: &Plan,
        new: &Plan,
    ) -> Result<Option<Replacement>, Message> {
        let before = old.queue.as_ref().ok_or("expected queue")?;
        let after = new.queue.as_ref().ok_or("expected queue")?;
        for job in &before.jobs {
            let id = &job.job_id;
            let Some(next) = after.jobs.iter().find(|j| j.job_id == *id) else {
                continue;
            };
            if job.generation == next.generation {
                continue;
            }
            // Even a workflow without external actions can have released its consumers.
            if matches!(self.status(id), Some(Status::Succeeded { .. })) {
                return Err(format!("{id}: already succeeded").into());
            }
            if !self.issued(id) {
                continue;
            }

            let reason = || {
                format!(
                    "{id}: only the failed document can change, preserve workflow, bindings and dependencies"
                )
            };
            let prior = job.source.as_ref().ok_or_else(reason)?;
            let source = next.source.as_ref().ok_or_else(reason)?;
            if before.target.is_some() || after.target.is_some() {
                return Err(format!("{id} already issued in Git").into());
            }
            if before.editions.contains_key(id)
                || after.editions.contains_key(id)
                || prior.document.is_none()
                || source.document.is_none()
                || prior.document.as_ref().map(|d| &d.path)
                    != source.document.as_ref().map(|d| &d.path)
                || prior.name != source.name
                || prior.key != source.key
                || prior.provenance != source.provenance
                || prior.revision == source.revision
                || prior.fields != source.fields
                || prior.requires != source.requires
                || prior.proofs != source.proofs
                || job.workflow != next.workflow
                || job.after != next.after
                || job.inputs != next.inputs
                || job.generation + 1 != next.generation
                || before.catalog != after.catalog
                || before.jobs.len() != after.jobs.len()
                || before.jobs.iter().zip(&after.jobs).any(|(a, b)| {
                    if &a.job_id == id {
                        b.job_id != *id
                    } else {
                        a != b
                    }
                })
                || job.inputs.iter().any(|name| {
                    !prior.fields.contains_key(name) && {
                        let key = format!("{id}/{name}");
                        old.inputs.get(&key) != new.inputs.get(&key)
                    }
                })
            {
                return Err(reason().into());
            }

            let review = self.review(old, id)?;
            return Ok(review.filter(|r| !self.withdrawals.values().any(|prior| prior == r)));
        }
        Ok(None)
    }

    pub(super) fn review(&self, plan: &Plan, id: &str) -> Result<Option<Replacement>, Message> {
        let queue = plan.queue.as_ref().ok_or("expected queue")?;
        let job = queue
            .jobs
            .iter()
            .find(|j| j.job_id == id)
            .ok_or("unknown job")?;
        if queue.target.is_some()
            || queue.editions.contains_key(id)
            || job.source.as_ref().is_none_or(|s| s.document.is_none())
        {
            return Err(format!("{id}: expected local document").into());
        }
        if self.mode != Mode::Stopped || self.closed() {
            return Err(format!("{id}: stop and reconcile before --replace").into());
        }
        for other in &queue.jobs {
            if self.issued(&other.job_id) && queue.dependencies(other)?.contains(id) {
                return Err(format!("{id}: consumer {} already issued", other.job_id).into());
            }
        }
        for request in self.requests.values().filter(|q| q.job_id == id) {
            if request.replacement.is_none()
                && !matches!(request.kind, RequestKind::Approval { retry: true, .. })
            {
                return Err(format!("{id}: outstanding request {}", request.request_id).into());
            }
        }

        let mut attempts = Vec::new();
        let mut started = false;
        let mut failed = false;
        for node in self.nodes.keys().filter(|n| plan.job(n) == id) {
            self.can_withdraw(node)?;
            for a in self.history(node) {
                let key = &a.action.attempt_id;
                let receipt = a
                    .receipt
                    .as_ref()
                    .ok_or_else(|| format!("{key}: missing receipt"))?;
                if a.site.is_some() && !a.released() || a.unresolved() {
                    return Err(
                        format!("{key}: reconcile unresolved outcome or resource first").into(),
                    );
                }
                if receipt.diagnostics.irreversible_effect {
                    return Err(format!("{key}: irreversible effect").into());
                }
                started |= receipt.diagnostics.program_start != Some(ProgramStart::NotStarted);
                attempts.push(key.clone());
            }
            failed |= matches!(self.status(node), Some(Status::Failed { .. }))
                || matches!(self.status(node), Some(Status::Blocked { .. }))
                    && self
                        .last(node)
                        .and_then(|a| a.receipt.as_ref())
                        .is_some_and(|r| {
                            matches!(
                                r.outcome,
                                Outcome::Failed { .. } | Outcome::Unstarted { .. }
                            )
                        });
        }
        if !failed {
            return Err(format!("{id}: expected a failed assignment").into());
        }

        Ok(started.then(|| Replacement {
            run_id: self.run.id.clone(),
            job_id: id.into(),
            generation: job.generation,
            attempts,
        }))
    }

    pub(super) fn request_replacement(
        &mut self,
        plan: &Plan,
        review: &Replacement,
    ) -> Result<(), Message> {
        let id = &review.job_id;
        if self.review(plan, id)?.as_ref() != Some(review)
            || self.withdrawals.values().any(|r| &r.job_id == id)
            || self
                .requests
                .values()
                .any(|r| r.replacement.as_ref() == Some(review))
        {
            return Err(format!("{id}: stale replacement").into());
        }
        self.requests.retain(|_, q| q.job_id != *id);

        let revision = format!("{}:{id}:{}", review.run_id, review.generation);
        let message = msg!(
            "Check the external effects of attempts {attempts}. May assignment {revision} be withdrawn? After approval repeat add --replace. The decision does not permit a start.",
            attempts = review.attempts.join(", "),
            revision,
        );
        self.ask(
            plan,
            id,
            message,
            RequestKind::Approval {
                subject: "replace-assignment".into(),
                revision,
                retry: false,
            },
        )?;
        let request = self
            .requests
            .values_mut()
            .find(|q| q.job_id == *id)
            .unwrap();
        request.operation = "replace-assignment".into();
        request.replacement = Some(review.clone());
        Ok(())
    }
}
