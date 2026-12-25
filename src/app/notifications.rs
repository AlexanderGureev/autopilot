use super::view::Notification;
use std::time::{Duration, Instant};

use super::{
    Channel, Delivery, DeliveryTask, Dispatch, Journal, Map, Outbox, Pending, Session, State,
    Status,
};
use crate::core::{Notice, NoticeKind, Record};
use crate::locale::Locale;
use crate::message::{Message, msg};

const SEND_LIMIT: Duration = if cfg!(feature = "pinned-fixture") {
    Duration::from_secs(8)
} else {
    Duration::from_secs(2)
};

impl super::Catalog {
    pub(crate) fn check_channels(&self, registered: &Map<Channel>) -> Result<(), Message> {
        for channel in &self.notifications.channels {
            if !registered.contains_key(channel) {
                return Err(format!(
                    "autopilot.toml notifications: unavailable channel {channel}, choose {:?}",
                    registered.keys()
                )
                .into());
            }
        }
        Ok(())
    }
}

impl Session {
    fn reminders(&self, at: u64) -> impl Iterator<Item = (&String, u64, u64)> {
        let delta = self.active_delta(at);
        self.state.nodes().filter_map(move |(node, status)| {
            let threshold = self.plan.notifications.long_running_ms?;
            let prior = self.active_ms.get(node).copied().unwrap_or_default();
            (self.executing(status) && prior < threshold).then_some((
                node,
                prior + delta,
                threshold,
            ))
        })
    }

    pub(super) fn reminder(&self, now: u64) -> Duration {
        let settings = &self.plan.notifications;
        if self.state.paused() || settings.channels.is_empty() || settings.long_running_ms.is_none()
        {
            return Duration::MAX;
        }
        self.reminders(now)
            .map(|(_, active, limit)| Duration::from_millis(limit.saturating_sub(active)))
            .min()
            .unwrap_or(Duration::MAX)
    }

    fn long_running(&self, at: u64) -> impl Iterator<Item = Notice> + '_ {
        self.reminders(at)
            .filter(|(_, active, limit)| active >= limit)
            .map(move |(node, duration_ms, threshold_ms)| Notice {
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
    }

    pub(super) fn notices(
        &self,
        plan: &super::Plan,
        next: &State,
        record: &Record,
        active: &Map<u64>,
        busy_ms: u64,
    ) -> Vec<Notice> {
        if plan.notifications.channels.is_empty() {
            return vec![];
        }
        let mut notices: Vec<_> = self.long_running(record.time).collect();
        let notice = |node: &str, kind| Notice {
            kind,
            job_id: Some(plan.job(node).into()),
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
                    Status::Failed { .. } if self.primary_failure(plan, next, node) => {
                        notices.push(notice(node, NoticeKind::Failed))
                    }
                    Status::Blocked { .. }
                        if self.primary_block(plan, next, node) && next.obstacle(node) =>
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

    pub(crate) fn submit_answer(
        &mut self,
        mut journal: Journal<'_>,
        run: &str,
        request_id: String,
        answer: super::Answer,
        now: u64,
        expected: Option<usize>,
    ) -> Result<Option<usize>, super::Error> {
        if matches!(journal.dispatch, Dispatch::Wait) {
            journal.dispatch = Dispatch::Answer { deferred: None };
        }
        self.apply_checked(
            &mut journal,
            run,
            super::Event::Answer { request_id, answer },
            now,
            super::WriteCheck::None,
            expected.map(super::Expected::Cursor),
        )?;
        Ok(match journal.dispatch {
            Dispatch::Answer { deferred } => deferred,
            _ => None,
        })
    }

    // Only the successful appender owns the send. A missing receipt stays
    // unknown, including after a crash between send and acknowledgement.
    pub(super) fn deliver(&mut self, journal: &mut Journal, run: &str) {
        self.send_notices(journal, run, self.history.len());
    }

    pub(crate) fn deliver_answer(
        &mut self,
        journal: &mut Journal,
        run: &str,
        seq: usize,
        slots: usize,
    ) -> Result<(), Message> {
        if !matches!(
            seq.checked_sub(1)
                .and_then(|i| self.history.get(i))
                .map(|r| &r.event),
            Some(super::Event::Answer { .. })
        ) {
            return Err("expected a committed answer".into());
        }
        journal.dispatch = Dispatch::Worker {
            slots: Journal::reserve(0, slots)?,
        };
        self.send_notices(journal, run, seq);
        Ok(())
    }

    pub(super) fn delivery_failed(
        &mut self,
        journal: &mut Journal,
        run: &str,
        seq: usize,
        error: String,
    ) {
        for index in 0..self.history[seq - 1].notifications.len() {
            for name in &self.plan.notifications.channels {
                if matches!(journal.channels.get(name), Some(Channel::Async(_))) {
                    journal.acknowledge(
                        &mut self.receipts,
                        run,
                        delivery_key(seq, index, name),
                        Err(error.clone()),
                    );
                }
            }
        }
    }

    fn send_notices(&mut self, journal: &mut Journal, run: &str, seq: usize) {
        let record = &self.history[seq - 1];
        for (index, notice) in record.notifications.iter().enumerate() {
            let message = journal
                .locale
                .text(&self.plan.signal(notice))
                .replace(char::is_control, " ");
            for name in &self.plan.notifications.channels {
                let key = delivery_key(seq, index, name);
                let asynchronous = matches!(journal.channels.get(name), Some(Channel::Async(_)));
                match &mut journal.dispatch {
                    Dispatch::Answer { deferred } if asynchronous => {
                        *deferred = Some(seq);
                        continue;
                    }
                    Dispatch::Worker { .. }
                        if !asynchronous || self.receipts.contains_key(&key) =>
                    {
                        continue;
                    }
                    _ => {}
                }
                let result = match journal.start(name, &message) {
                    Ok(Some(poll)) => {
                        journal.pending.borrow_mut().push(DeliveryTask {
                            cursor: seq,
                            channel: name.clone(),
                            key,
                            poll,
                            deadline: None,
                        });
                        continue;
                    }
                    Ok(None) => Ok(()),
                    Err(e) => Err(e),
                };
                journal.acknowledge(&mut self.receipts, run, key, result);
            }
        }
        if !matches!(journal.dispatch, Dispatch::Driver) {
            self.finish_notifications(journal, run);
        }
    }

    pub(super) fn collect(&mut self, journal: &mut Journal, run: &str, now: Instant) {
        let mut tasks = journal.pending.take();
        tasks.retain_mut(|task| {
            let result = match (task.poll)() {
                Ok(true) => Ok(()),
                Err(e) => Err(e),
                Ok(false)
                    if now < *task.deadline.get_or_insert_with(|| now + SEND_LIMIT)
                        && !self.history.get(task.cursor - 1..).is_some_and(|later| {
                            later.iter().any(|r| matches!(r.event, super::Event::Stop))
                        }) =>
                {
                    return true;
                }
                // The receiver may already have displayed the message.
                Ok(false) => return false,
            };
            journal.acknowledge(
                &mut self.receipts,
                run,
                std::mem::take(&mut task.key),
                result,
            );
            false
        });
        journal.pending.replace(tasks);
    }

    pub(super) fn finish_notifications(&mut self, journal: &mut Journal, run: &str) {
        while !journal.pending.borrow().is_empty() {
            self.collect(journal, run, Instant::now());
            if let Some(limit) = journal.delivery_wait(Instant::now()) {
                std::thread::sleep(limit.min(Duration::from_millis(20)));
            }
        }
    }

    fn deliveries(&self) -> impl Iterator<Item = (usize, &Notice, &String, String)> {
        self.history
            .iter()
            .enumerate()
            .flat_map(move |(i, record)| {
                record
                    .notifications
                    .iter()
                    .enumerate()
                    .flat_map(move |(index, notice)| {
                        self.plan.notifications.channels.iter().map(move |channel| {
                            (i + 1, notice, channel, delivery_key(i + 1, index, channel))
                        })
                    })
            })
    }

    pub(crate) fn check_deliveries(&self, receipts: &Map<Delivery>) -> Result<(), Message> {
        if self
            .receipts
            .iter()
            .any(|(k, v)| receipts.get(k) != Some(v))
        {
            return Err("delivery receipt changed".into());
        }
        if !receipts.is_empty()
            && self
                .deliveries()
                .filter(|(_, _, _, k)| receipts.contains_key(k))
                .count()
                != receipts.len()
        {
            return Err("unexpected delivery receipt".into());
        }
        Ok(())
    }

    pub(crate) fn restore_deliveries(&mut self, receipts: Map<Delivery>) -> Result<(), Message> {
        self.check_deliveries(&receipts)?;
        self.receipts = receipts;
        Ok(())
    }

    pub(super) fn delivery_status(&self) -> Vec<Notification> {
        self.deliveries()
            .map(|(cursor, notice, channel, key)| Notification {
                cursor,
                channel: channel.clone(),
                notice: notice.clone(),
                delivery: self
                    .receipts
                    .get(&key)
                    .unwrap_or(&Delivery::Unknown)
                    .clone(),
            })
            .collect()
    }
}

fn delivery_key(cursor: usize, index: usize, channel: &str) -> String {
    format!("{cursor}:{index}:{channel}")
}

impl super::Plan {
    // People read a notification away from the run, often on a locked screen.
    // Name the event, the task and the project. Questions, answers and results
    // may be private and stay out, exact facts are in the journal.
    pub(crate) fn signal(&self, notice: &Notice) -> Message {
        let step = notice.node_id.as_deref().map(|id| self.step_name(id));
        let step = step.unwrap_or_default();
        let what = match notice.kind {
            NoticeKind::Decision { .. } => msg!("An answer is needed"),
            NoticeKind::Obstacle => msg!("Step {step} is blocked", step),
            NoticeKind::LongRunning { threshold_ms } => msg!(
                "Step {step} has been running longer than {time}",
                step,
                time = threshold(threshold_ms)
            ),
            NoticeKind::Failed if step.is_empty() => msg!("Error"),
            NoticeKind::Failed => msg!("Error in step {step}", step),
            NoticeKind::Completed => msg!("Completed"),
            NoticeKind::Cancelled => msg!("Cancelled"),
        };

        let mut parts = vec![what];
        parts.extend(notice.job_id.as_deref().map(|job| {
            match (self.task_key(job), self.task_title(job)) {
                (key, title) if self.queue.is_some() && key != title => {
                    format!("{key} {title}").into()
                }
                (_, title) => title.into(),
            }
        }));
        parts.push(self.project().into());
        Message::joined(" · ", parts)
    }
}

// The setting is a whole number of seconds, minutes or hours.
fn threshold(ms: u64) -> Message {
    match ms / 1000 {
        s if s % 3600 == 0 => msg!("{n} h", n = s / 3600),
        s if s % 60 == 0 => msg!("{n} min", n = s / 60),
        s => msg!("{n} s", n = s),
    }
}

impl<'a> Journal<'a> {
    const MAX_IN_FLIGHT: usize = 8;

    pub(crate) fn reserve(used: usize, requested: usize) -> Result<usize, Message> {
        let slots = Self::MAX_IN_FLIGHT.saturating_sub(used).min(requested);
        if slots == 0 {
            return Err("channel busy".into());
        }
        Ok(slots)
    }

    pub fn new(
        storage: &'a mut dyn super::Storage,
        channels: Map<Channel>,
        locale: Locale,
    ) -> Self {
        Self {
            storage,
            channels,
            locale,
            dispatch: Dispatch::Wait,
            pending: Outbox::default(),
        }
    }

    pub(super) fn with_driver(mut self, outbox: Option<&Outbox>) -> Self {
        if let Some(outbox) = outbox {
            self.pending = outbox.clone();
            self.dispatch = Dispatch::Driver;
        }
        self
    }

    fn start(&self, name: &str, message: &str) -> Result<Option<Pending>, String> {
        let send = self.channels.get(name).ok_or("channel unavailable")?;
        let limit = match self.dispatch {
            Dispatch::Worker { slots } => slots,
            _ => Self::MAX_IN_FLIGHT,
        };
        if self
            .pending
            .borrow()
            .iter()
            .filter(|task| task.channel == name)
            .count()
            >= limit
        {
            return Err("channel busy".into());
        }
        match send {
            Channel::Immediate(send) => send(message).map(|()| None),
            Channel::Async(send) => send(message).map(Some),
        }
    }

    pub(super) fn delivery_wait(&self, now: Instant) -> Option<Duration> {
        self.pending
            .borrow()
            .iter()
            .map(|task| task.deadline.unwrap_or(now).saturating_duration_since(now))
            .min()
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
            Err(e) => super::diagnostic(format_args!(
                "notification {key}: delivery unknown ({})",
                e.english()
            )),
        }
    }
}
