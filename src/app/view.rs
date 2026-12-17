use serde_json::{Value, json};

use super::{Event, Map, Mode, Session, Status, Turn};
use crate::core::Operation;

fn inspect_args(run: &str, key: &str) -> Value {
    if key.starts_with('-') {
        json!(["inspect", "--run", run, "--json", "--", key])
    } else {
        json!(["inspect", key, "--run", run, "--json"])
    }
}

impl Session {
    pub fn show(&self, key: &str) -> Option<Value> {
        self.state
            .requests
            .get(key)
            .filter(|_| self.answerable())
            .map(|q| json!(q))
    }

    pub fn answerable(&self) -> bool {
        !self.closed() && self.state.mode != Mode::Abandon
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

    pub(super) fn attention(&self, live: bool) -> Vec<Value> {
        if self.closed() || !self.state.begun() {
            return vec![];
        }

        if self.state.mode == Mode::Abandon {
            return vec![json!({"kind":"paused","reason":"abandoning"})];
        }

        let mut items: Vec<_> = self.state.requests.values().map(|q| {
            let reason = if self.state.unknown.contains_key(&q.node_id) {
                "unknown outcome"
            } else {
                "owner decision"
            };
            json!({"kind":"needsAttention","requestId":q.request_id,"attemptId":q.attempt_id,"jobId":q.job_id,"nodeId":q.node_id,"reason":reason})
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
        waits: &Map<Vec<Value>>,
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
        let pending = waits.iter().filter(|(id, _)| belongs(id));
        if let Some((node, reasons)) = pending.min_by_key(|(_, reasons)| {
            reasons[0]["nodeId"].as_str().is_some_and(|parent| {
                belongs(parent)
                    && (waits.contains_key(parent)
                        || matches!(self.state.nodes.get(parent), Some(Status::Active)))
            })
        }) {
            return json!({"kind":"waiting","nodeId":node,"reason":reasons[0]["reason"]});
        }
        json!({"kind":"waiting","reason":if live {"scheduler"} else {"resume"}})
    }

    fn waits(&self, live: bool) -> Map<Vec<Value>> {
        if self.closed() {
            return Map::new();
        }
        let mut waits = crate::core::waits(&self.plan, &self.state.nodes);
        for reasons in waits.values_mut() {
            if !self.state.begun() {
                reasons.push(json!({"kind":"queued","reason":"Запуск ещё не начат"}));
                continue;
            }
            if self.state.paused() {
                reasons.push(json!({"kind":"pause","reason":format!("Выдача остановлена ({:?})",self.state.mode)}));
            }
            if !live {
                reasons.push(json!({"kind":"noDriver","reason":"Нет ведущего процесса"}));
            }
            if reasons.is_empty() {
                reasons.push(json!({"kind":"dispatch","reason":"Ожидается выдача"}));
            }
        }
        waits
    }

    pub fn summary(&self, id: &str, live: bool, now: u64) -> Value {
        self.snapshot(id, live, now, None)
    }

    pub fn snapshot(
        &self,
        id: &str,
        live: bool,
        now: u64,
        open: Option<super::activity::Open>,
    ) -> Value {
        let attention = self.attention(live);
        let durations = self.durations(self.observed_time(live, now));
        let active: Vec<_> = self
            .attempts()
            .into_iter()
            .filter(|a| a.result.is_none())
            .map(|a| {
                let mut data = a.address(live, now);
                if let Some(open) = open {
                    a.observe(id, live, open, &mut data);
                }
                data["durationMs"] = json!(
                    durations
                        .get(&a.action.node_id)
                        .copied()
                        .unwrap_or_default()
                );
                data
            })
            .collect();
        let waits = self.waits(live);
        let progress = self.progress(None, &attention, &active, &waits, live);
        let started = self
            .history
            .iter()
            .find(|r| matches!(r.event, Event::Begin { .. }))
            .map(|r| r.time);
        let finished = self.closed().then(|| self.time());
        let running: Vec<_> = self.state.running().collect();
        let state = match self.state.result() {
            Status::Cancelled => "cancelled",
            Status::Succeeded { .. } => "succeeded",
            _ if self.state.paused() => "paused",
            _ if !attention.is_empty() => "attention",
            _ => "running",
        };
        let mut summary = json!({
            "waits":waits, "startedAt":started.map_or_else(||json!({"status":"pending"}),|t|json!(t)),
            "finishedAt":finished.map_or_else(||json!({"status":"pending"}),|t|json!(t)),
            "durationMs":started.map_or_else(||json!({"status":"pending"}),|t|json!(finished.unwrap_or(now).saturating_sub(t))),
            "workspace":self.plan.workspace,"state":state,"active":!self.closed(),"workflow":self.plan.workflow,"progress":progress,
            "mode":self.state.mode,"planVersion":self.plan.version,"storageVersion":super::FORMAT,
            "notifications":self.delivery_status(),
            "cursor":self.history.len(),"attention":attention,"running":running,"executors":active,
            "unknown":self.state.unknown,"live":live,
            "counts":{"active":active.len(),"nodes":self.plan.nodes.len(),"attempts":self.state.attempts.values().sum::<u64>(),
            "succeeded":self.state.nodes.values().filter(|s|matches!(s,Status::Succeeded{..})).count(),
            "waiting":waits.len(),"requests":if self.answerable(){self.state.requests.len()}else{0},"repairs":self.state.repairs,"retries":self.state.retries}
        });
        if !self.history.is_empty() {
            summary["runId"] = json!(id);
            if let Some(build) = &self.build {
                summary["build"] = json!(build);
            }
        }
        if let Some(q) = &self.plan.queue {
            summary["planVersion"] = json!(q.revision);
            let mut queue = self.queue_view();
            for key in ["jobs", "audits"] {
                for job in queue[key].as_array_mut().unwrap() {
                    let fields = job.as_object_mut().unwrap();
                    fields.remove("waitingFor");
                    fields.remove("input");
                    fields.remove("inputs");
                    let p = self.progress(job["jobId"].as_str(), &attention, &active, &waits, live);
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
            if !self.closed() && !self.state.begun() {
                summary["state"] = json!("queued");
                summary["active"] = json!(false);
            }
        } else {
            summary["jobs"] = json!([{"jobId":self.plan.job_id,"workflow":self.plan.workflow,"progress":progress}]);
        }
        if state == "cancelled" {
            if started.is_none() {
                summary["startedAt"] = json!({"status":"notApplicable"});
                summary["durationMs"] = json!({"status":"notApplicable"});
            }
            summary["reason"] = progress["reason"].clone();
        }
        if let Some(item) = attention.first() {
            summary["reason"] = item["reason"].clone();
            summary["nodeId"] = item["nodeId"].clone();
        }
        self.advise(&mut summary, id, live, attention.first(), None);
        summary
    }

    pub(super) fn advise(
        &self,
        data: &mut Value,
        run: &str,
        live: bool,
        issue: Option<&Value>,
        selected: Option<&str>,
    ) {
        let item = issue.unwrap_or(&Value::Null);
        let node = item["nodeId"].as_str();
        let resume = json!(["resume", "--run", run]);
        let wait = json!([
            "wait",
            "--run",
            run,
            "--for",
            "attention,completed",
            "--json"
        ]);
        data["workspace"] = json!(self.plan.workspace);
        if let Some(q) = &self.plan.queue {
            data["target"] = json!(q.target);
        }

        if self.closed() {
            data["resolution"] = if self.state.unknown.is_empty() {
                json!("Запуск закрыт. Продолжение не требуется.")
            } else {
                json!(format!(
                    "Запуск закрыт. Проверьте неизвестные внешние эффекты {:?}. Продолжение не требуется.",
                    self.state.unknown
                ))
            };
            return;
        }
        if self.state.mode == Mode::Abandon {
            data["resolution"] = if live {
                data["nextRead"] = json!(["wait", "--run", run, "--for", "completed", "--json"]);
                json!(
                    "Идёт окончательная отмена. Дождитесь остановки выданных действий. Ответы недоступны."
                )
            } else {
                data["nextStep"] = resume.clone();
                json!(
                    "Оператору нужна сверка выданных действий для завершения отмены. Ответы недоступны."
                )
            };
            return;
        }
        if !self.state.begun() {
            data["resolution"] = if self.plan.queue.as_ref().is_some_and(|q| q.jobs.is_empty()) {
                data["nextRead"] = json!(["get", "add", "--json"]);
                json!(
                    "Очередь пуста. Оператору нужно выбрать задачу в проекте и выполнить add СПЕКА или add --workflow ИМЯ."
                )
            } else {
                data["nextStep"] = json!(["run"]);
                json!("Оператору нужно запустить очередь на целевой ветке.")
            };
            return;
        }

        if let Some(key) = node.or_else(|| (item["kind"] == "failed").then_some(&self.plan.job_id))
            && Some(key) != selected
        {
            data["nextRead"] = inspect_args(run, key);
        }

        let mut text = if let Some(request) = item["requestId"].as_str() {
            data["nextRead"] = json!(["show", request, "--run", run, "--json"]);
            let question = &self.state.requests[request];
            let mut text = if let Some(a) = self.state.unknown.get(&question.node_id) {
                format!(
                    "Исход {a} неизвестен. До разрешения повтора владелец должен проверить внешние последствия."
                )
            } else {
                "Требуется ответ владельца.".into()
            };
            match &question.kind {
                crate::core::RequestKind::Approval { revision, .. } => {
                    text.push_str(&format!(" Проверьте версию {revision} и выберите --approve или --reject для answer {request} --run {run}."));
                }
                crate::core::RequestKind::Question => {
                    data["nextStep"] = json!(["answer", request, "--run", run, "--file", "-"]);
                }
            }
            if !live || self.state.paused() {
                text.push_str(" После ответа потребуется resume.");
            }
            text
        } else if item["kind"] == "failed"
            && node.is_none_or(|n| self.plan.is_call(n) || !self.state.latest.contains_key(n))
        {
            "Ошибка зафиксированного входа или обязательного выхода. Повтор с тем же входом не поможет. Оператору нужен исправленный план.".into()
        } else if self
            .state
            .replaced
            .contains(item["jobId"].as_str().unwrap_or(""))
        {
            "Назначение отозвано. Оператору нужно заменить или удалить задачу.".into()
        } else if let Some(n) = node {
            data["nextStep"] = resume.clone();
            if self.state.obstacles.contains(n) {
                "Оператору нужно устранить препятствие и продолжить запуск.".into()
            } else if self.state.verify.contains(n) {
                "Нужна сверка последствий перед повтором.".into()
            } else {
                "Оператору нужно изучить причину и устранить её. Для пересмотра решения или запроса повтора выполните resume.".into()
            }
        } else if self.state.paused() || !live || self.state.finished() {
            data["nextStep"] = resume.clone();
            "Для продолжения оператору нужно выполнить resume.".into()
        } else {
            data["nextRead"] = wait;
            "Участие владельца не требуется.".into()
        };

        if !live && !self.state.finished() {
            text.push_str(
                " Ведущий процесс отсутствует. Требуется сверка незавершённых выдач через resume.",
            );
            data["nextStep"] = resume.clone();
        } else if self.state.paused() {
            text.push_str(" Новые выдачи приостановлены.");
        }
        if live
            && !self.state.paused()
            && selected.is_some_and(|n| matches!(self.state.nodes.get(n), Some(Status::Waiting)))
            && issue.is_none()
        {
            text.insert_str(0, "Шаг будет выбран автоматически после выполнения зависимостей и освобождения ресурсов. ");
        }
        if let Some(n) = selected {
            match self.state.nodes.get(n) {
                Some(Status::Running { attempt_id }) => text.insert_str(
                    0,
                    &format!("Выдано {attempt_id}. Дождитесь подтверждённого исхода. "),
                ),
                Some(Status::Skipped { .. } | Status::Succeeded { .. }) => {
                    text.insert_str(0, "Шаг завершён. Для запуска в целом — ")
                }
                Some(Status::Waiting | Status::Held { .. }) if issue.is_some() => {
                    text.insert_str(0, "Шаг остаётся в ожидании. ")
                }
                _ => {}
            }
        }
        data["resolution"] = json!(text);
    }

    pub fn wait(
        &self,
        id: &str,
        live: bool,
        attention: bool,
        now: u64,
        open: Option<super::activity::Open>,
    ) -> Option<(u8, Value)> {
        if self.closed() || attention && !self.attention(live).is_empty() {
            return Some((self.exit_code(), self.snapshot(id, live, now, open)));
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

    pub fn inspect(&self, name: &str, run: &str, live: bool) -> Result<Value, String> {
        let (job, ids) = self.selection(name)?;
        let mut nodes = json!({});

        let waits = self.waits(live);
        let attention = self.attention(live);
        let selected = if name != job && ids.len() == 1 {
            ids.first().unwrap().as_str()
        } else {
            name
        };
        let issue = attention
            .iter()
            .find(|item| item["nodeId"].as_str().is_some_and(|id| ids.contains(id)))
            .or_else(|| attention.first());

        let mut by_node = Map::<Vec<_>>::new();
        for a in self.current_attempts() {
            by_node.entry(a.action.node_id.clone()).or_default().push(a);
        }
        for id in &ids {
            let step = &self.plan.nodes[id];
            let attempts = by_node.remove(id).unwrap_or_default();
            let keys: Vec<_> = attempts.iter().map(|a| &a.action.attempt_id).collect();
            let mut info = json!({
                "attemptIds":keys,
                "state":self.state.nodes[id], "waits":waits.get(id).map_or(&[][..],Vec::as_slice), "lastAttempt":self.state.latest.get(id),
                "currentTurn":self.state.turns.get(id), "operation":step.uses,
                "planned":step, "executor":self.plan.definitions[&step.uses].operation,
                "requestId":self.state.requests.values().find(|q| q.node_id == *id && self.answerable()).map(|q| &q.request_id)
            });
            if let Some(a) = attempts.last() {
                info["executor"] = a.source.executor();
                if let Some(result) = a.result {
                    info["diagnostics"] = json!(result.diagnostics);
                    if let super::Outcome::Completed { message, .. } = result.outcome {
                        info["message"] = json!(message);
                    }
                }
            }
            for (author, review) in &self.plan.reviews {
                if author != id && !review.repeat.contains(id) {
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
            nodes[id] = info;
        }

        let result = if job == self.plan.job_id {
            self.state.result()
        } else {
            &self.state.nodes[&job]
        };

        let mut data = json!({"jobId":job,"result":result,"mode":self.state.mode,"nodes":nodes});
        self.advise(&mut data, run, live, issue, Some(selected));
        Ok(data)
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
            .issues()
            .filter(|(_, _, a)| selected(&a.node_id))
            .map(|(_, _, a)| a.attempt_id.as_str())
            .collect::<std::collections::BTreeSet<_>>();

        let mut lines = Vec::new();
        for result in self.completions().rev() {
            let super::steps::Completion {
                id: attempt_id,
                outcome,
                diagnostics,
                ..
            } = result;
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
            if lines.len() == tail {
                break;
            }
        }
        lines.reverse();
        Ok(json!(lines))
    }
}
