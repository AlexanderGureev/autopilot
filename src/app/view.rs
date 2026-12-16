use serde_json::{Value, json};

use super::{Event, Session, Status, Turn};
use crate::core::Operation;

impl Session {
    fn attention(&self) -> Vec<Value> {
        if self.closed() {
            return vec![];
        }
        let mut items: Vec<_> = self
            .state
            .requests
            .values()
            .map(|q| json!({"requestId":q.request_id,"nodeId":q.node_id,"reason":"owner decision"}))
            .collect();

        for (id, status) in &self.state.nodes {
            if let Status::Blocked { reason } = status
                && (self.state.obstacles.contains(id)
                    || self.state.replaced.contains(self.plan.job(id)))
            {
                items.push(json!({"nodeId":id,"reason":reason}));
            }
            if let Status::Failed { reason } = status
                && !matches!(
                    self.plan.definitions[&self.plan.nodes[id].uses].operation,
                    Operation::Workflow { .. }
                )
            {
                items.push(json!({"nodeId":id,"reason":reason}));
            }
        }

        if items.is_empty() {
            if let Status::Failed { reason } = self.state.result() {
                items.push(json!({"jobId":self.plan.job_id,"reason":reason}));
            } else if self.state.paused() {
                items.push(json!({"reason":self.state.mode}));
            } else if self.state.finished() {
                items.push(json!({"reason":"resume required"}));
            }
        }
        items
    }

    pub fn summary(&self, id: &str, live: bool) -> Value {
        let mut attention = self.attention();
        if !live && !self.closed() && attention.is_empty() {
            attention.push(json!({"reason":"no driver, resume for reconciliation"}));
        }

        let running: Vec<_> = self.state.running().collect();
        let state = match self.state.result() {
            Status::Cancelled => "cancelled",
            Status::Succeeded { .. } => "succeeded",
            _ if self.state.paused() => "paused",
            _ if !attention.is_empty() => "attention",
            _ => "running",
        };
        let mut summary = json!({
            "state":state,"active":!self.closed(),"workflow":self.plan.workflow,
            "mode":self.state.mode,"planVersion":self.plan.version,"storageVersion":super::FORMAT,
            "cursor":self.history.len(),"attention":attention,"running":running,
            "unknown":self.state.unknown,"live":live,
            "counts":{"nodes":self.plan.nodes.len(),"attempts":self.state.attempts.values().sum::<u64>(),
            "succeeded":self.state.nodes.values().filter(|s|matches!(s,Status::Succeeded{..})).count(),
            "requests":self.state.requests.len(),"repairs":self.state.repairs,"retries":self.state.retries}
        });
        if let Some(q) = &self.plan.queue {
            summary["planVersion"] = json!(q.revision);
            summary["target"] = json!(q.target);
            if !self.state.begun() {
                summary["state"] = json!("queued");
                summary["active"] = json!(false);
                summary["attention"] = json!([]);
                summary["nextStep"] = json!(["run"]);
                return summary;
            }
        }
        if state == "cancelled" {
            summary["reason"] = json!("run abandoned")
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
            if item["requestId"].is_null() {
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

    pub fn wait(&self, id: &str, live: bool, attention: bool) -> Option<(u8, Value)> {
        let data = self.summary(id, live);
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

    pub fn inspect(&self, name: &str) -> Result<Value, String> {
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
            vec![self.resolve(name)?]
        };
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

            let mut info = json!({"state":self.state.nodes[&id],"waits":chain,"lastAttempt":self.state.latest.get(&id),
                "currentTurn":self.state.turns.get(&id),"operation":self.plan.nodes[&id].uses});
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
                        verdicts[check] = json!({"output":port,"accepted":verdict,"status":self.state.nodes[check]});
                    }
                }

                info["review"] = json!({"author":author,"submission":self.state.nodes[author],
                    "used":self.state.repairs.get(author).copied().unwrap_or_default(),"maxRepairs":review.max_repairs,
                    "verdicts":verdicts,"groups":review.groups,"repair":self.state.turns.get(author)});
            }
            nodes[&id] = info;
        }

        Ok(
            json!({"jobId":self.plan.job_id,"result":self.state.result(),"mode":self.state.mode,"nodes":nodes}),
        )
    }

    pub fn logs(&self, name: &str, tail: usize) -> Result<Value, String> {
        let node = if name == self.plan.job_id {
            None
        } else {
            Some(self.resolve(name)?)
        };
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
                if node
                    .as_ref()
                    .is_some_and(|id| attempt_id.split(':').nth(1) != Some(id))
                {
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
