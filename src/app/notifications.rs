use super::view::Notification;

use super::{Delivery, Journal, Map, Session, State, Status};
use crate::core::{Notice, NoticeKind, Record};

impl Session {
    fn long_running(&self, at: u64) -> impl Iterator<Item = Notice> + '_ {
        let threshold = self.plan.notifications.long_running_ms;
        let delta = self.active_delta(at);

        self.state.nodes().filter_map(move |(node, status)| {
            let threshold_ms = threshold?;
            if !self.executing(status) {
                return None;
            }
            let prior = self.active_ms.get(node).copied().unwrap_or_default();
            let duration_ms = prior + delta;
            if prior >= threshold_ms || duration_ms < threshold_ms {
                return None;
            }

            Some(Notice {
                kind: NoticeKind::LongRunning { threshold_ms },
                job_id: Some(self.plan.job(node).into()),
                node_id: Some(node.clone()),
                duration_ms,
                last_activity: self
                    .history
                    .iter()
                    .rev()
                    .find(|r| r.changes.contains_key(node))
                    .map_or(self.time(), |r| r.time),
            })
        })
    }

    pub(super) fn due(&self, now: u64) -> bool {
        !self.plan.notifications.channels.is_empty()
            && self.plan.notifications.long_running_ms.is_some()
            && self.long_running(now).next().is_some()
    }

    pub(super) fn notices(
        &self,
        next: &State,
        record: &Record,
        active: &Map<u64>,
        busy_ms: u64,
    ) -> Vec<Notice> {
        if self.plan.notifications.channels.is_empty() {
            return vec![];
        }
        let mut notices: Vec<_> = self.long_running(record.time).collect();
        let notice = |node: &str, kind| Notice {
            kind,
            job_id: Some(self.plan.job(node).into()),
            node_id: Some(node.into()),
            duration_ms: active.get(node).copied().unwrap_or_default(),
            last_activity: record.time,
        };

        if !next.closed() {
            for (id, q) in next.requests() {
                if !self.state.requests().contains_key(id) {
                    notices.push(notice(
                        &q.node_id,
                        NoticeKind::Decision {
                            request_id: id.clone(),
                        },
                    ));
                }
            }

            for (node, status) in &record.changes {
                match status {
                    Status::Failed { .. } if self.primary_failure(next, node) => {
                        notices.push(notice(node, NoticeKind::Failed))
                    }
                    Status::Blocked { .. }
                        if self.primary_block(next, node) && next.obstacle(node) =>
                    {
                        notices.push(notice(node, NoticeKind::Obstacle))
                    }
                    _ => {}
                }
            }
        }

        let terminal = match next.result() {
            Status::Succeeded { .. } => NoticeKind::Completed,
            Status::Cancelled => NoticeKind::Cancelled,
            Status::Failed { .. }
                if !matches!(self.state.result(), Status::Failed { .. })
                    && !next
                        .nodes()
                        .map(|(_, s)| s)
                        .any(|s| matches!(s, Status::Failed { .. })) =>
            {
                NoticeKind::Failed
            }
            _ => return notices,
        };
        notices.push(Notice {
            kind: terminal,
            job_id: self.plan.queue.is_none().then(|| self.plan.job_id.clone()),
            node_id: None,
            duration_ms: busy_ms,
            last_activity: record.time,
        });
        notices
    }

    // Only the successful appender owns the send. A missing receipt stays
    // unknown, including after a crash between send and acknowledgement.
    pub(super) fn deliver(&mut self, journal: &mut Journal, run: &str) {
        let seq = self.history.len();
        let record = &self.history[seq - 1];
        for (index, notice) in record.notifications.iter().enumerate() {
            for name in &self.plan.notifications.channels {
                let key = format!("{seq}:{index}:{name}");
                let message = notice.message(run);
                let result = match journal.channels.get(name).copied() {
                    None => Err("channel unavailable".into()),
                    Some(send) if let Some(tasks) = &mut journal.pending => {
                        match std::thread::Builder::new().spawn(move || send(&message)) {
                            Ok(task) => {
                                tasks.push((key, task));
                                continue;
                            }
                            Err(e) => Err(e.to_string()),
                        }
                    }
                    Some(send) => send(&message),
                };
                journal.acknowledge(&mut self.receipts, run, key, result);
            }
        }
    }

    pub(super) fn collect(&mut self, journal: &mut Journal, run: &str, finish: bool) {
        let Some(mut tasks) = journal.pending.take() else {
            return;
        };
        for (key, task) in tasks.extract_if(.., |(_, task)| finish || task.is_finished()) {
            let result = task
                .join()
                .unwrap_or_else(|_| Err("notification worker panicked".into()));
            journal.acknowledge(&mut self.receipts, run, key, result);
        }
        if !finish {
            journal.pending = Some(tasks);
        }
    }

    pub fn pending_receipts(&self) -> bool {
        let channels = self.plan.notifications.channels.len();
        channels != 0
            && self
                .history
                .iter()
                .map(|r| r.notifications.len())
                .sum::<usize>()
                * channels
                > self.receipts.len()
    }

    pub(super) fn delivery_status(&self) -> Vec<Notification> {
        let mut entries = Vec::new();
        for (i, record) in self.history.iter().enumerate() {
            let cursor = i + 1;
            for (index, notice) in record.notifications.iter().enumerate() {
                for channel in &self.plan.notifications.channels {
                    let key = format!("{cursor}:{index}:{channel}");
                    let receipt = self.receipts.get(&key).unwrap_or(&Delivery::Unknown);
                    entries.push(Notification {
                        cursor,
                        channel: channel.clone(),
                        notice: notice.clone(),
                        delivery: receipt.clone(),
                    });
                }
            }
        }
        entries
    }
}

impl Notice {
    fn message(&self, run: &str) -> String {
        let what = match self.kind {
            NoticeKind::LongRunning { .. } => "Long running",
            NoticeKind::Decision { .. } => "Owner decision",
            NoticeKind::Failed => "Failed",
            NoticeKind::Obstacle => "Needs attention",
            NoticeKind::Completed => "Completed",
            NoticeKind::Cancelled => "Cancelled",
        };
        let job = self.job_id.as_deref().unwrap_or("run");
        let read = match &self.kind {
            NoticeKind::Decision { request_id } => format!("show {request_id}"),
            _ => "status".into(),
        };
        format!(
            "{what} · {job} · {} ms active · last activity {} ms UTC · autopilot {read} --run {run}",
            self.duration_ms, self.last_activity
        )
    }
}

impl<'a> Journal<'a> {
    pub fn new(storage: &'a mut dyn super::Storage, channels: Map<super::Channel>) -> Self {
        Self {
            storage,
            channels,
            pending: None,
        }
    }

    fn acknowledge(
        &mut self,
        receipts: &mut Map<Delivery>,
        run: &str,
        key: String,
        result: Result<(), String>,
    ) {
        let delivery = match result {
            Ok(()) => Delivery::Delivered,
            Err(message) => Delivery::Failed { message },
        };
        match self.storage.receipt(run, &key, &delivery) {
            Ok(()) => {
                receipts.insert(key, delivery);
            }
            Err(e) => eprintln!("notification {key}: delivery unknown ({e})"),
        }
    }
}
