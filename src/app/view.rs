use serde_json::{Value, json};

use super::{AgentAttempt, Event, Intent, Session, Status, Turn, work};
use crate::core::Operation;

impl Session {
    // Git may already have recorded the snapshot for the same node. Find
    // the most recent assignment to an agent, including a resumed turn.
    pub fn agent_attempt(&self, node: &str) -> Option<AgentAttempt<'_>> {
        self.history
            .iter()
            .rev()
            .flat_map(|r| &r.actions)
            .find_map(|intent| {
                let Intent::Start(action) = intent else {
                    return None;
                };
                if action.node_id != node {
                    return None;
                }

                let phase = action.work.as_ref().map(|w| w.phase);
                let work::Executor::Operation(uses) = work::executor(&self.plan, node, phase)
                else {
                    return None;
                };
                let Operation::Agent { executor, .. } = &self.plan.definitions[uses].operation
                else {
                    return None;
                };

                Some(AgentAttempt {
                    id: &action.attempt_id,
                    executor,
                })
            })
    }

    pub fn show(&self, key: &str) -> Option<Value> {
        self.state
            .requests
            .get(key)
            .filter(|_| !self.closed())
            .map(|q| json!(q))
    }

    pub(super) fn primary_failure(&self, state: &super::State, id: &str) -> bool {
        // A call may fail on its own required export, even if every child
        // succeeded or was skipped. Suppress only propagated failures.
        !state.nodes.iter().any(|(child, status)| {
            matches!(status, Status::Failed { .. })
                && self.plan.nodes[child].parent.as_deref() == Some(id)
        })
    }

    pub(super) fn primary_block(&self, state: &super::State, id: &str) -> bool {
        !matches!(
            self.plan.definitions[&self.plan.nodes[id].uses].operation,
            Operation::Workflow { .. }
        ) && !state.requests.values().any(|q| q.node_id == id)
    }

    fn attention(&self, live: bool) -> Vec<Value> {
        if self.closed() || !self.state.begun() {
            return vec![];
        }

        let mut items: Vec<_> = self.state.requests.values().map(|q| {
            let reason = if self.state.unknown.contains_key(&q.node_id) {
                "unknown outcome"
            } else {
                "owner decision"
            };
            json!({"kind":"needsAttention","requestId":q.request_id,"jobId":q.job_id,"nodeId":q.node_id,"reason":reason})
        }).collect();

        let mut failures = Vec::new();
        for (id, status) in &self.state.nodes {
            let job = self.plan.job(id);
            match status {
                Status::Blocked { reason } if self.primary_block(&self.state, id) => {
                    items.push(
                        json!({"kind":"needsAttention","jobId":job,"nodeId":id,"reason":reason}),
                    );
                }
                Status::Failed { reason } if self.primary_failure(&self.state, id) => {
                    failures.push(json!({"kind":"failed","jobId":job,"nodeId":id,"reason":reason}))
                }
                _ => {}
            }
        }
        items.extend(failures);

        if items.is_empty() {
            if let Status::Failed { reason } = self.state.result() {
                items.push(json!({"kind":"failed","jobId":self.plan.job_id,"reason":reason}));
            } else if self.state.paused() {
                items.push(json!({"kind":"paused","reason":self.state.mode}));
            } else if !live {
                items
                    .push(json!({"kind":"paused","reason":"no driver, resume for reconciliation"}));
            } else if self.state.finished() {
                items.push(json!({"kind":"waiting","reason":"resume required"}));
            }
        }
        items
    }

    fn progress(
        &self,
        job: Option<&str>,
        attention: &[Value],
        active: &[Value],
        live: bool,
    ) -> Value {
        let belongs = |node: &str| job.is_none_or(|j| self.plan.job(node) == j);
        let matches_job = |item: &&Value| job.is_none_or(|j| item["jobId"] == j);
        let result = job
            .and_then(|j| self.state.nodes.get(j))
            .unwrap_or(self.state.result());

        if matches!(result, Status::Succeeded { .. })
            && (job.is_none()
                || self
                    .state
                    .nodes
                    .iter()
                    .filter(|(id, _)| belongs(id))
                    .all(|(_, s)| matches!(s, Status::Succeeded { .. } | Status::Skipped { .. })))
        {
            return json!({"kind":"completed"});
        }
        if matches!(self.state.result(), Status::Cancelled) {
            return json!({"kind":"cancelled","reason":"run abandoned"});
        }
        if !self.state.begun() {
            return json!({"kind":"waiting","reason":"run"});
        }
        if let Some(item) = attention.iter().find(matches_job) {
            return item.clone();
        }
        if self.state.paused() {
            return json!({"kind":"paused","reason":self.state.mode});
        }
        if let Some(step) = active.iter().find(matches_job) {
            if !live {
                return json!({"kind":"paused","nodeId":step["nodeId"],"reason":"no driver, resume for reconciliation"});
            }
            return json!({"kind":"running","nodeId":step["nodeId"],"durationMs":step["durationMs"]});
        }

        // A call stays active until its children finish. Its consumers
        // (including cleanup) cannot explain what is holding up the call.
        let waits = self.state.waits.iter().filter(|(id, _)| belongs(id));
        if let Some((node, reason)) = waits.min_by_key(|(_, reason)| {
            reason
                .strip_prefix("dependency ")
                .or_else(|| reason.strip_prefix("call "))
                .is_some_and(|parent| {
                    belongs(parent)
                        && (self.state.waits.contains_key(parent)
                            || matches!(self.state.nodes.get(parent), Some(Status::Active)))
                })
        }) {
            return json!({"kind":"waiting","nodeId":node,"reason":reason});
        }
        if let Some((node, Status::Held { reason })) = self
            .state
            .nodes
            .iter()
            .find(|(id, status)| belongs(id) && matches!(status, Status::Held { .. }))
        {
            return json!({"kind":"waiting","nodeId":node,"reason":reason});
        }
        json!({"kind":"waiting","reason":if live {"scheduler"} else {"resume"}})
    }

    pub fn summary(&self, id: &str, live: bool, now: u64) -> Value {
        let attention = self.attention(live);
        let durations = self.durations(self.observed_time(live, now));
        let active: Vec<_> = self
            .state
            .nodes
            .iter()
            .filter_map(|(node, status)| {
                let Status::Running { attempt_id } = status else {
                    return None;
                };
                Some(
                    json!({"nodeId":node,"jobId":self.plan.job(node),"attemptId":attempt_id,
                "durationMs":durations.get(node).copied().unwrap_or_default()}),
                )
            })
            .collect();
        let progress = self.progress(None, &attention, &active, live);
        let running: Vec<_> = self.state.running().collect();
        let state = match self.state.result() {
            Status::Cancelled => "cancelled",
            Status::Succeeded { .. } => "succeeded",
            _ if self.state.paused() => "paused",
            _ if !attention.is_empty() => "attention",
            _ => "running",
        };
        let mut summary = json!({
            "state":state,"active":!self.closed(),"workflow":self.plan.workflow,"progress":progress,
            "mode":self.state.mode,"planVersion":self.plan.version,"storageVersion":super::FORMAT,
            "notifications":self.delivery_status(),
            "cursor":self.history.len(),"attention":attention,"running":running,"executors":active,
            "unknown":self.state.unknown,"live":live,
            "counts":{"active":active.len(),"nodes":self.plan.nodes.len(),"attempts":self.state.attempts.values().sum::<u64>(),
            "succeeded":self.state.nodes.values().filter(|s|matches!(s,Status::Succeeded{..})).count(),
            "requests":if self.closed(){0}else{self.state.requests.len()},"repairs":self.state.repairs,"retries":self.state.retries}
        });
        if let Some(q) = &self.plan.queue {
            summary["planVersion"] = json!(q.revision);
            let mut queue = self.queue_view();
            for key in ["jobs", "audits"] {
                for job in queue[key].as_array_mut().unwrap() {
                    let p = self.progress(job["jobId"].as_str(), &attention, &active, live);
                    if p["kind"] == "waiting" {
                        job["waitingFor"] = p["reason"].clone();
                    }
                    job["progress"] = p;
                }
            }
            summary
                .as_object_mut()
                .unwrap()
                .append(queue.as_object_mut().unwrap());
            if !self.state.begun() {
                summary["state"] = json!("queued");
                summary["active"] = json!(false);
                summary["nextStep"] = json!(["run"]);
                return summary;
            }
        } else {
            summary["jobs"] = json!([{"jobId":self.plan.job_id,"workflow":self.plan.workflow,"progress":progress}]);
        }
        if state == "cancelled" {
            summary["reason"] = progress["reason"].clone();
        }
        if let Some(item) = attention.first() {
            summary["reason"] = item["reason"].clone();
            summary["nodeId"] = item["nodeId"].clone();
            summary["nextRead"] = if let Some(q) = item["requestId"].as_str() {
                json!(["show", q, "--run", id, "--json"])
            } else {
                json!([
                    "why",
                    item["nodeId"].as_str().unwrap_or(&self.plan.job_id),
                    "--run",
                    id,
                    "--json"
                ])
            };
            let fixed = item["kind"] == "failed"
                && item["nodeId"]
                    .as_str()
                    .is_none_or(|id| self.plan.is_call(id));
            if fixed {
                summary["resolution"] = json!(
                    "Ошибка зафиксированного входа или обязательного выхода графа. Изучите причину. Когда это безопасно, закройте запуск через stop --abandon и запустите исправленный план."
                );
                if self.state.finished() && attention.len() == 1 {
                    summary["nextStep"] = json!(["stop", "--abandon", "--run", id]);
                }
            } else if item["requestId"].is_null()
                && !self
                    .state
                    .replaced
                    .contains(item["jobId"].as_str().unwrap_or(""))
            {
                summary["nextStep"] = json!(["resume", "--run", id]);
            }
        } else if !self.closed() {
            summary["nextRead"] = json!([
                "wait",
                "--run",
                id,
                "--for",
                "attention,completed",
                "--json"
            ]);
        }
        summary
    }

    pub fn wait(&self, id: &str, live: bool, attention: bool, now: u64) -> Option<(u8, Value)> {
        let data = self.summary(id, live, now);
        if self.closed() || attention && data["attention"][0].is_object() {
            return Some((self.exit_code(), data));
        }
        None
    }

    fn resolve(&self, name: &str) -> Result<String, String> {
        if self.plan.nodes.contains_key(name) {
            return Ok(name.into());
        }
        let choices: Vec<_> = self
            .plan
            .nodes
            .keys()
            .filter(|id| id.ends_with(&format!("/{name}")))
            .cloned()
            .collect();
        match choices.as_slice() {
            [id] => Ok(id.clone()),
            [] => Err(format!(
                "unknown node {name}, choose {:?}",
                self.plan.nodes.keys()
            )),
            _ => Err(format!("ambiguous node {name}, choose {choices:?}")),
        }
    }

    fn selection(&self, name: &str) -> Result<(String, super::Names), String> {
        let job = name == self.plan.job_id
            || self.plan.queue.is_some()
                && self.plan.nodes.contains_key(name)
                && !name.contains('/');
        let ids = if job {
            self.plan
                .nodes
                .keys()
                .filter(|id| name == self.plan.job_id || self.plan.job(id) == name)
                .cloned()
                .collect()
        } else {
            let node = self.resolve(name)?;
            return Ok((self.plan.job(&node).into(), super::Names::from([node])));
        };

        Ok((name.into(), ids))
    }

    pub fn inspect(&self, name: &str) -> Result<Value, String> {
        let (job, ids) = self.selection(name)?;
        let mut nodes = json!({});

        for id in ids {
            let mut chain = Vec::new();
            let mut current = id.as_str();

            while let Some(why) = self.state.waits.get(current) {
                chain.push(why);
                if let Some(parent) = why
                    .strip_prefix("dependency ")
                    .or_else(|| why.strip_prefix("call "))
                {
                    current = parent;
                } else {
                    break;
                }
            }

            let step = &self.plan.nodes[&id];
            let mut info = json!({
                "state":self.state.nodes[&id], "waits":chain, "lastAttempt":self.state.latest.get(&id),
                "currentTurn":self.state.turns.get(&id), "operation":step.uses,
                "planned":step, "executor":self.plan.definitions[&step.uses].operation,
                "requestId":self.state.requests.values().find(|q| q.node_id == id && !self.closed()).map(|q| &q.request_id)
            });
            if let Some(action) = self.state.latest.get(&id) {
                info["message"] = json!(self.history.iter().rev().find_map(|r| match &r.event {
                    Event::Finished {
                        attempt_id,
                        outcome: super::Outcome::Completed { message, .. },
                        ..
                    }
                    | Event::Reconciled {
                        attempt_id,
                        outcome: super::Outcome::Completed { message, .. },
                        ..
                    } if *attempt_id == action.attempt_id => Some(message),
                    _ => None,
                }));
            }
            for (author, review) in &self.plan.reviews {
                if author != &id && !review.repeat.contains(&id) {
                    continue;
                }
                let mut verdicts = json!({});
                let mut pending = Vec::new();
                let used = self.state.repairs.get(author).copied().unwrap_or_default();
                let (versions, current) =
                    match (&self.state.nodes[author], self.state.turns.get(author)) {
                        (Status::Succeeded { outputs }, _) => (Some(outputs), true),
                        (
                            _,
                            Some(Turn::Repair {
                                previous_outputs, ..
                            }),
                        ) => (Some(previous_outputs), false),
                        _ => (None, false),
                    };
                for group in &review.groups {
                    for (check, port) in group {
                        let verdict = match &self.state.nodes[check] {
                            Status::Succeeded { outputs } => outputs["accepted"].value.clone(),
                            _ => match self.state.turns.get(author) {
                                Some(Turn::Repair {
                                    previous_outputs,
                                    repair,
                                }) if !matches!(
                                    self.state.nodes[author],
                                    Status::Succeeded { .. }
                                ) && self.state.latest.get(check).is_some_and(|a| {
                                    a.inputs.get("subject") == previous_outputs.get(port)
                                }) =>
                                {
                                    json!(repair.iter().all(|f| f.node_id != *check))
                                }
                                _ => json!("pending"),
                            },
                        };
                        if current && verdict == "pending" {
                            pending.push(check);
                        }
                        verdicts[check] = json!({"output":port,"accepted":verdict,"status":self.state.nodes[check],
                            "version":versions.and_then(|v| v.get(port)).map(|m| m.version)});
                    }
                }

                info["review"] = json!({"author":author,"submission":self.state.nodes[author],
                    "used":used,"remaining":review.max_repairs.saturating_sub(used),"maxRepairs":review.max_repairs,
                    "current":current,"pending":pending,
                    "verdicts":verdicts,"groups":review.groups,"repair":self.state.turns.get(author)});
            }
            nodes[&id] = info;
        }

        let result = if job == self.plan.job_id {
            self.state.result()
        } else {
            &self.state.nodes[&job]
        };

        Ok(json!({"jobId":job,"result":result,"mode":self.state.mode,"nodes":nodes}))
    }

    pub fn logs(&self, name: &str, tail: usize) -> Result<Value, String> {
        let (job, ids) = self.selection(name)?;
        let selected = |node: &str| {
            if name == job {
                job == self.plan.job_id || self.plan.job(node) == job
            } else {
                ids.contains(node)
            }
        };
        let attempts = self
            .history
            .iter()
            .flat_map(|r| &r.actions)
            .filter_map(|intent| match intent {
                super::Intent::Start(action) if selected(&action.node_id) => {
                    Some(&action.attempt_id)
                }
                _ => None,
            })
            .collect::<std::collections::BTreeSet<_>>();

        let mut lines = Vec::new();
        for record in self.history.iter().rev() {
            if let Event::Finished {
                attempt_id,
                outcome,
                diagnostics,
            }
            | Event::Reconciled {
                attempt_id,
                outcome,
                diagnostics,
            } = &record.event
            {
                if !attempts.contains(attempt_id) {
                    continue;
                }
                let result = json!(outcome);
                for text in [
                    diagnostics
                        .stderr_tail
                        .as_deref()
                        .unwrap_or(&diagnostics.stderr),
                    diagnostics
                        .stdout_tail
                        .as_deref()
                        .unwrap_or(&diagnostics.stdout),
                    result["message"].as_str().unwrap_or(""),
                ] {
                    for line in text.lines().rev().take(tail - lines.len()) {
                        lines.push(json!({"attemptId":attempt_id,"line":line,"directory":diagnostics.directory}));
                    }
                }
            }
            if lines.len() == tail {
                break;
            }
        }
        lines.reverse();
        Ok(json!(lines))
    }
}
