use serde_json::{Value, json};

use super::{Event, Map, Mode, Names, Plan, Session, Status, Turn};
use crate::core::Operation;

impl Plan {
    pub fn display_order(&self) -> Result<(Vec<&String>, Map<Names>), String> {
        let mut ancestors = self.predecessors()?;
        let mut depths = Map::new();

        for (id, step) in &self.nodes {
            let mut depth = 0;
            let mut parent = step.parent.as_ref();
            while let Some(p) = parent {
                ancestors.get_mut(id).unwrap().insert(p.clone());
                parent = self.nodes[p].parent.as_ref();
                depth += 1;
            }
            depths.insert(id.clone(), depth);
        }
        // Prefer the deepest ready group so its children stay together.
        let mut pending = self.nodes.keys().collect::<Vec<_>>();
        let mut blocked = Map::<usize>::new();
        let mut dependents = Map::<Vec<&String>>::new();
        for &id in &pending {
            for a in &ancestors[id] {
                *blocked.entry(id.clone()).or_default() += 1;
                dependents.entry(a.clone()).or_default().push(id);
            }
        }

        // Candidate steps cross job boundaries. Present their enclosing groups
        // in delivery order without adding dependencies to the graph.
        if let Some(queue) = &self.queue {
            for pair in queue.order.windows(2) {
                *blocked.entry(pair[1].clone()).or_default() += 1;
                dependents
                    .entry(pair[0].clone())
                    .or_default()
                    .push(&pair[1]);
            }
        }

        let mut order = Vec::with_capacity(pending.len());
        while !pending.is_empty() {
            let next = pending
                .iter()
                .enumerate()
                .filter(|(_, id)| blocked.get(**id).is_none_or(|n| *n == 0))
                .min_by_key(|(_, id)| (std::cmp::Reverse(depths[**id]), ancestors[**id].len()))
                .expect("acyclic plan")
                .0;

            let id = pending.remove(next);
            for d in dependents.get(id).into_iter().flatten() {
                *blocked.get_mut(*d).unwrap() -= 1;
            }
            order.push(id);
        }
        Ok((order, ancestors))
    }
}

fn inspect_args(run: &str, key: &str) -> Value {
    if key.starts_with('-') {
        json!(["inspect", "--run", run, "--json", "--", key])
    } else {
        json!(["inspect", key, "--run", run, "--json"])
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum AfterAnswer {
    Questions(usize),
    Replace(String),
    Status,
    Resume { rejected: bool },
    None,
}

pub(crate) struct AnswerResult {
    pub next: AfterAnswer,
    pub needs_resume: bool,
}

impl AnswerResult {
    pub fn data(&self, request: &str, run: &str) -> Value {
        let mut data = json!({"requestId":request,"accepted":true,"needsResume":self.needs_resume});
        if let AfterAnswer::Replace(job) = &self.next {
            data["replaceAssignment"] = json!(job);
        }
        if let AfterAnswer::Questions(count) = self.next {
            data["remainingRequests"] = json!(count);
            data["nextRead"] = json!(["inbox", "--run", run]);
        }
        data
    }
}

impl Session {
    pub fn answer_result(&self, live: bool, request: &str) -> AnswerResult {
        if let Some(r) = self.state.withdrawals().get(request) {
            return AnswerResult {
                next: AfterAnswer::Replace(r.job_id.clone()),
                needs_resume: false,
            };
        }
        let needs_resume = !self.closed() && (!live || self.state.paused());
        let next = if self.answerable() && !self.state.requests().is_empty() {
            AfterAnswer::Questions(self.state.requests().len())
        } else if self
            .attention(live)
            .iter()
            .any(|item| self.barrier(item).is_some())
        {
            AfterAnswer::Status
        } else if needs_resume {
            AfterAnswer::Resume {
                rejected: self.pending_rejection(),
            }
        } else {
            AfterAnswer::None
        };

        AnswerResult { next, needs_resume }
    }

    fn pending_rejection(&self) -> bool {
        self.questions.iter().any(|(id, questions)| {
            let Some(q) = questions.last() else {
                return false;
            };
            matches!(self.state.status(id), Some(Status::Blocked { .. }))
                && q.generation == super::steps::generation(&self.plan, id)
                && matches!(q.resolution(self), Some((_, Some(super::Answer::Reject))))
                && !self.history[q.closed.unwrap()..]
                    .iter()
                    .any(|r| matches!(r.event, Event::Resume))
        })
    }

    fn barrier(&self, item: &Value) -> Option<&'static str> {
        let node = item["nodeId"].as_str();
        if item["kind"] == "failed"
            && node.is_none_or(|n| self.plan.is_call(n) || self.state.latest(n).is_none())
        {
            Some(
                "Ошибка зафиксированного входа или обязательного выхода. Повтор с тем же входом не поможет. Оператору нужен исправленный план.",
            )
        } else if node.is_some_and(|id| self.state.obstacle(id)) {
            Some("Оператору нужно устранить препятствие и продолжить запуск.")
        } else {
            None
        }
    }

    pub fn show(&self, key: &str) -> Option<Value> {
        self.state
            .requests()
            .get(key)
            .filter(|_| self.answerable())
            .map(|q| {
                let mut data = json!(q);
                if let Some(info) = self.delivery(&q.job_id) {
                    data["delivery"] = info;
                }
                data
            })
    }

    pub fn answerable(&self) -> bool {
        !self.closed() && self.state.mode() != Mode::Abandon
    }

    pub(super) fn primary_failure(&self, state: &super::State, id: &str) -> bool {
        // A call may fail on its own required export, even if every child
        // succeeded or was skipped. Suppress only propagated failures.
        !state.nodes().any(|(child, status)| {
            matches!(status, Status::Failed { .. })
                && self.plan.nodes[child].parent.as_deref() == Some(id)
        })
    }

    pub(super) fn primary_block(&self, state: &super::State, id: &str) -> bool {
        !matches!(
            self.plan.definitions[&self.plan.nodes[id].uses].operation,
            Operation::Workflow { .. }
        ) && !state.requests().values().any(|q| q.node_id == id)
    }

    pub(super) fn attention(&self, live: bool) -> Vec<Value> {
        if self.closed() || !self.state.begun() {
            return vec![];
        }

        if self.state.mode() == Mode::Abandon {
            return vec![json!({"kind":"paused","reason":"abandoning"})];
        }

        let mut items: Vec<_> = self.state.requests().values().map(|q| {
            let reason = if self.state.unresolved(&q.node_id).is_some() {
                "unknown outcome"
            } else {
                "owner decision"
            };
            json!({"kind":"needsAttention","requestId":q.request_id,"attemptId":q.attempt_id,"jobId":q.job_id,"nodeId":q.node_id,"reason":reason})
        }).collect();

        let mut obstacles = Vec::new();
        for (id, status) in self.state.nodes() {
            let job = self.plan.job(id);
            match status {
                Status::Blocked { reason } if self.primary_block(&self.state, id) => {
                    obstacles.push(
                        json!({"kind":"needsAttention","jobId":job,"nodeId":id,"reason":reason}),
                    );
                }
                Status::Failed { reason } if self.primary_failure(&self.state, id) => {
                    let attempt = self.state.latest(id).map(|a| &a.attempt_id);
                    items.push(json!({"kind":"failed","jobId":job,"nodeId":id,"attemptId":attempt,"reason":reason}))
                }
                _ => {}
            }
        }
        items.extend(obstacles);

        if items.is_empty() {
            if let Status::Failed { reason } = self.state.result() {
                items.push(json!({"kind":"failed","jobId":self.plan.job_id,"reason":reason}));
            } else if self.state.paused() {
                items.push(json!({"kind":"paused","reason":self.state.mode()}));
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
        order: &[&String],
        live: bool,
    ) -> Value {
        let belongs = |node: &str| job.is_none_or(|j| self.plan.job(node) == j);
        let matches_job = |item: &&Value| job.is_none_or(|j| item["jobId"] == j);
        let result = job
            .and_then(|j| self.state.status(j))
            .unwrap_or(self.state.result());

        if matches!(result, Status::Succeeded { .. })
            && (job.is_none()
                || self
                    .state
                    .nodes()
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
            return json!({"kind":"paused","reason":self.state.mode()});
        }
        if let Some(step) = active.iter().find(matches_job) {
            if !live {
                return json!({"kind":"paused","nodeId":step["nodeId"],"reason":"no driver, resume for reconciliation"});
            }
            return json!({"kind":"running","nodeId":step["nodeId"],"durationMs":step["durationMs"]});
        }

        if let Some(node) = order.iter().copied().find(|id| belongs(id)) {
            return json!({"kind":"waiting","nodeId":node,"reason":waits[node][0]["reason"]});
        }
        json!({"kind":"waiting","reason":if live {"scheduler"} else {"resume"}})
    }

    pub(super) fn wait_reasons(&self) -> Map<String> {
        if !self.state.begun() {
            return Map::new();
        }

        self.graph_waits()
            .0
            .into_iter()
            .filter_map(|(id, reasons)| Some((id, reasons.first()?["reason"].as_str()?.to_owned())))
            .collect()
    }

    fn graph_waits(&self) -> (Map<Vec<Value>>, Vec<&String>) {
        if self.closed() {
            return (Map::new(), Vec::new());
        }
        let (mut order, ancestors) = self.plan.display_order().expect("checked plan");
        let waits = crate::core::waits(&self.plan, &self.state.statuses(), &ancestors);
        order.retain(|id| waits.contains_key(*id));
        (waits, order)
    }

    fn waits(&self, live: bool) -> (Map<Vec<Value>>, Vec<&String>) {
        let (mut waits, order) = self.graph_waits();
        for reasons in waits.values_mut() {
            if !self.state.begun() {
                if reasons.is_empty() {
                    reasons.push(json!({"kind":"queued","reason":"Запуск ещё не начат"}));
                }
                continue;
            }
            if self.state.paused() {
                reasons.push(json!({"kind":"pause","reason":format!("Выдача остановлена ({:?})",self.state.mode())}));
            }
            if !live {
                reasons.push(json!({"kind":"noDriver","reason":"Нет ведущего процесса"}));
            }
            if reasons.is_empty() {
                reasons.push(json!({"kind":"dispatch","reason":"Ожидается выдача"}));
            }
        }
        (waits, order)
    }

    pub(super) fn exports(&self, job: Option<&str>) -> Vec<Value> {
        let mut rows = Vec::new();
        let mut collect = |id: &str, status: Option<&Status>| {
            if job.is_some_and(|key| key != id) {
                return;
            }
            if let Some(Status::Succeeded { outputs }) = status {
                for (name, material) in outputs {
                    if let Some(hash) = &material.artifact {
                        rows.push(json!({"jobId":id,"name":name,"sha256":hash}));
                    }
                }
            }
        };
        if let Some(q) = &self.plan.queue {
            for j in &q.jobs {
                collect(&j.job_id, self.state.status(&j.job_id));
            }
        } else {
            collect(&self.plan.job_id, Some(self.state.result()));
        }
        rows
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
            .filter(|a| a.active)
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
        let (waits, order) = self.waits(live);
        let progress = self.progress(None, &attention, &active, &waits, &order, live);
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
            "waits":waits, "waitOrder":order, "startedAt":started.map_or_else(||json!({"status":"pending"}),|t|json!(t)),
            "finishedAt":finished.map_or_else(||json!({"status":"pending"}),|t|json!(t)),
            "durationMs":started.map_or_else(||json!({"status":"pending"}),|t|json!(finished.unwrap_or(now).saturating_sub(t))),
            "artifacts":self.exports(None),
            "workspace":self.plan.workspace,"state":state,"active":!self.closed(),"workflow":self.plan.workflow,"progress":progress,
            "mode":self.state.mode(),"planVersion":self.plan.version,"storageVersion":super::FORMAT,
            "notifications":self.delivery_status(),
            "cursor":self.history.len(),"attention":attention,"running":running,"executors":active,
            "unknown":self.state.unknown(),"live":live,
            "counts":{"jobs":self.plan.queue.as_ref().map_or(1, |q|q.jobs.len()),"active":active.len(),"nodes":self.plan.nodes.len(),"attempts":self.state.attempts().values().sum::<usize>(),
            "succeeded":self.state.nodes().map(|(_, s)| s).filter(|s|matches!(s,Status::Succeeded{..})).count(),
            "waiting":waits.len(),"requests":if self.answerable(){self.state.requests().len()}else{0},"repairs":self.state.repairs(),"retries":self.state.retries()}
        });
        if !self.state.withdrawals().is_empty() {
            summary["approvedReplacements"] = json!(self.state.withdrawals());
        }
        if !self.history.is_empty() {
            summary["runId"] = json!(id);
            if let Some(build) = &self.build {
                summary["build"] = json!(build);
            }
        }
        if self.plan.queue.is_some() {
            let mut queue = self.queue_data();
            for key in ["jobs", "audits"] {
                for job in queue[key].as_array_mut().unwrap() {
                    let fields = job.as_object_mut().unwrap();
                    if key == "audits" {
                        fields.remove("inputs");
                    }
                    let p = self.progress(
                        job["jobId"].as_str(),
                        &attention,
                        &active,
                        &waits,
                        &order,
                        live,
                    );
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
            data["queueWorkspace"] = json!(self.plan.execution.queue_workspace);
        }

        if self.closed() {
            data["resolution"] = if self.state.unknown().is_empty() {
                json!("Запуск закрыт. Продолжение не требуется.")
            } else {
                json!(format!(
                    "Запуск закрыт. Проверьте неизвестные внешние эффекты {:?}. Продолжение не требуется.",
                    self.state.unknown()
                ))
            };
            return;
        }
        if self.state.mode() == Mode::Abandon {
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
                    "Очередь пуста. Оператору нужно выбрать задачу в проекте и выполнить add КЛЮЧ или add --workflow ИМЯ."
                )
            } else {
                data["nextStep"] = json!(["run"]);
                json!("Оператору нужно запустить очередь проекта.")
            };
            return;
        }

        if let Some(key) = node.or_else(|| (item["kind"] == "failed").then_some(&self.plan.job_id))
            && Some(key) != selected
        {
            data["nextRead"] = inspect_args(run, key);
        }

        let count = self.state.requests().len();
        let mut text = if count > 1 && selected.is_none() && item["requestId"].is_string() {
            data["nextRead"] = json!(["inbox", "--run", run]);
            let resume = if self
                .state
                .requests()
                .values()
                .any(|q| q.replacement.is_some())
                || !self.state.withdrawals().is_empty()
            {
                " После одобрения отзывов повторите add --replace для каждого файла до resume."
            } else if !live || self.state.paused() {
                " После ответов потребуется resume."
            } else {
                ""
            };
            format!(
                "Открытых вопросов: {count}. Проверьте последствия и предмет каждого решения через show.{resume}"
            )
        } else if let Some(request) = item["requestId"].as_str() {
            data["nextRead"] = json!(["show", request, "--run", run, "--json"]);
            let question = &self.state.requests()[request];
            let mut text = if let Some(a) = self.state.unresolved(&question.node_id) {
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
            if question.replacement.is_some() {
                text.push_str(" После согласия повторите add --replace до resume.");
            } else if !live || self.state.paused() {
                text.push_str(" После ответа потребуется resume.");
            }
            text
        } else if let Some(r) = self.state.withdrawals().values().find(|r| {
            selected
                .map(|id| self.plan.job(id))
                .or_else(|| item["jobId"].as_str())
                == Some(r.job_id.as_str())
        }) {
            format!(
                "Отзыв {} одобрен. Повторите add --replace до resume. Продолжение без замены отменит согласие.",
                r.job_id
            )
        } else if let Some(barrier) = self.barrier(item) {
            if node.is_some_and(|n| self.state.obstacle(n)) {
                data["nextStep"] = resume.clone();
            }
            barrier.into()
        } else if let Some(n) = node {
            data["nextStep"] = resume.clone();
            if self.state.verifying(n) {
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
            && selected.is_some_and(|n| matches!(self.state.status(n), Some(Status::Waiting)))
            && issue.is_none()
        {
            text.insert_str(0, "Шаг будет выбран автоматически после выполнения зависимостей и освобождения ресурсов. ");
        }
        if let Some(n) = selected {
            match self.state.status(n) {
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

    pub(super) fn selection(&self, name: &str) -> Result<(String, super::Names), String> {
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

        let (waits, _) = self.waits(live);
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
                "state":self.state.status(id).unwrap(), "waits":waits.get(id).map_or(&[][..],Vec::as_slice), "lastAttempt":self.state.latest(id),
                "currentTurn":self.state.turn(id), "operation":step.uses,
                "planned":step, "executor":self.plan.definitions[&step.uses].operation,
                "requestId":self.state.requests().values().find(|q| q.node_id == *id && self.answerable()).map(|q| &q.request_id)
            });
            if super::steps::redact_recovery(&mut info["lastAttempt"]) {
                info["notice"] = json!(super::steps::HIDDEN);
            }
            if let Some(a) = attempts.last() {
                info["executor"] = a.source.executor();
                info["site"] = json!(a.site);
                if a.expired {
                    info["stopReason"] = json!("attempt_timeout");
                }
                if let Some(result) = a.result {
                    info["diagnostics"] = a.diagnostics(result);
                    let report = attempts
                        .iter()
                        .rev()
                        .find(|prior| prior.confirmation.is_some_and(|r| r.id == result.id));
                    if let Some(problem) = a.problem(None).or_else(|| report?.problem(None)) {
                        info["problem"] = problem;
                    }
                    let outcome = report
                        .and_then(|prior| prior.result)
                        .unwrap_or(result)
                        .outcome;
                    if let super::Outcome::Completed { message, .. } = outcome {
                        info["message"] = json!(message);
                    }
                }
            }
            for (author, review) in &self.plan.reviews {
                let owner = &review.owner;
                if owner != id && author != id && !review.repeat.contains(id) {
                    continue;
                }
                let mut verdicts = json!({});
                let mut pending = Vec::new();
                let queue = self.plan.queue.as_ref();
                let chain = queue.and_then(|q| q.chains.get(self.plan.job(author)));
                let integration = chain.filter(|c| &c.candidate == author);
                let used = integration.map_or_else(
                    || self.state.author_repairs(owner),
                    |c| {
                        self.state
                            .repairs()
                            .get(c.owner())
                            .copied()
                            .unwrap_or_default()
                    },
                );
                let turn = self.state.turn(owner);
                let (versions, current) = match (self.state.status(author).unwrap(), turn) {
                    (Status::Succeeded { outputs }, _) => (Some(outputs), true),
                    (
                        _,
                        Some(Turn::Repair {
                            previous_outputs, ..
                        }),
                    ) if owner == author => (Some(previous_outputs), false),
                    _ => (None, false),
                };
                for group in &review.groups {
                    for (check, port) in group {
                        let verdict = match self.state.status(check).unwrap() {
                            Status::Succeeded { outputs } => outputs["accepted"].value.clone(),
                            _ => match turn {
                                Some(Turn::Repair { repair, .. })
                                    if !current
                                        && owner != author
                                        && repair.iter().any(|f| f.node_id == *check) =>
                                {
                                    json!(false)
                                }
                                Some(Turn::Repair {
                                    previous_outputs,
                                    repair,
                                }) if !matches!(
                                    self.state.status(author).unwrap(),
                                    Status::Succeeded { .. }
                                ) && self.state.latest(check).is_some_and(|a| {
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
                        verdicts[check] = json!({"output":port,"accepted":verdict,"status":self.state.status(check).unwrap(),
                            "version":versions.and_then(|v| v.get(port)).map(|m| m.version)});
                    }
                }

                info["review"] = json!({"author":owner,"submission":self.state.status(author).unwrap(),
                    "used":used,"remaining":review.max_repairs.saturating_sub(used),"maxRepairs":review.max_repairs,
                    "current":current,"pending":pending,
                    "verdicts":verdicts,"groups":review.groups,"repair":turn});
                if integration.is_some() {
                    info["review"]["resolver"] =
                        json!(queue.and_then(|q| q.resolver()).unwrap_or("manual"));
                }
            }
            nodes[id] = info;
        }

        let result = if job == self.plan.job_id {
            self.state.result()
        } else {
            self.state.status(&job).unwrap()
        };

        let mut data = json!({"jobId":job,"result":result,"mode":self.state.mode(),"nodes":nodes});
        if let Some(info) = self.delivery(&job) {
            data["delivery"] = info;
        }
        self.advise(&mut data, run, live, issue, Some(selected));
        Ok(data)
    }
}
