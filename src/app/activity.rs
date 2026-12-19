// Only the selected attempt has a reader. A slow read may finish after a
// selection change, but its private receiver goes away with the old view.
use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};

use super::steps::Attempt;
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub(crate) enum Range {
    Window,
    Tail(usize),
    All,
}

pub(crate) enum Activity {
    Stdout(String),
    Stderr(String),
    Message(String),
    Tool {
        name: String,
        target: String,
        id: Option<String>,
    },
    Result {
        success: Option<bool>,
        output: String,
        id: Option<String>,
    },
    Damage(String),
}

pub(crate) struct Entry {
    pub time: Option<u64>,
    pub activity: Activity,
}

#[derive(Default)]
pub(crate) struct Batch {
    pub entries: Vec<Entry>,
    pub partial: Vec<(usize, Entry)>,
    pub session: Option<String>,
    pub gap: Option<String>,
    pub error: Option<String>,
    pub reset: bool,
    pub more: bool,
    pub last_output: Option<u64>,
    pub sizes: [u64; 2],
    pub hidden: bool,
    pub missing: [bool; 2],
}

pub(crate) type Read = Box<dyn FnMut(bool) -> Batch + Send>;
pub(crate) type Open = fn(&str, &Attempt, Range) -> Result<Read, String>;

struct Reader {
    request: SyncSender<bool>,
    replies: Receiver<Batch>,
    pending: bool,
}

#[derive(Default)]
pub(crate) struct Feed {
    reader: Option<Reader>,
    pub entries: VecDeque<Entry>,
    pub partial: Vec<(usize, Entry)>,
    pub session: Option<String>,
    pub error: Option<String>,
    pub gap: Option<String>,
    pub missing: [bool; 2],
    pub last_output: Option<u64>,
    sizes: [u64; 2],
    pub dropped: usize,
    bytes: usize,
}

pub(super) fn unknown(reason: &str) -> Value {
    json!({"status":"unknown","reason":reason})
}

impl Entry {
    pub fn data(&self, attempt: &str) -> Value {
        let mut v = json!({"attemptId":attempt,"time":self.time.map_or_else(||unknown("Нет метки приёма"),|t|json!(t))});
        let (kind, line) = match &self.activity {
            Activity::Stdout(line) => ("stdout", line.clone()),
            Activity::Stderr(line) => ("stderr", line.clone()),
            Activity::Message(line) => ("message", line.clone()),
            Activity::Damage(line) => {
                v["reason"] = json!(line);
                ("gap", line.clone())
            }
            Activity::Tool { name, target, id } => {
                if let Some(id) = id {
                    v["callId"] = json!(id);
                }
                ("tool", format!("{name} {target}"))
            }
            Activity::Result {
                success,
                output,
                id,
            } => {
                if let Some(id) = id {
                    v["callId"] = json!(id);
                }
                if let Some(success) = success {
                    v["success"] = json!(success);
                }
                ("result", output.clone())
            }
        };
        v["kind"] = json!(kind);
        v["line"] = json!(line);
        v
    }

    fn size(&self) -> usize {
        match &self.activity {
            Activity::Tool { name, target, .. } => name.len() + target.len(),
            Activity::Result { output, .. }
            | Activity::Message(output)
            | Activity::Stdout(output)
            | Activity::Stderr(output)
            | Activity::Damage(output) => output.len(),
        }
    }
}

impl Feed {
    pub fn open(run: &str, attempt: &Attempt, open: Open) -> Self {
        let start = || -> Result<Reader, String> {
            let mut read = open(run, attempt, Range::Window)?;
            let (request, requests) = mpsc::sync_channel(1);
            let (reply, replies) = mpsc::sync_channel(1);
            std::thread::Builder::new()
                .spawn(move || {
                    while let Ok(done) = requests.recv() {
                        if reply.send(read(done)).is_err() {
                            break;
                        }
                    }
                })
                .map_err(|e| e.to_string())?;

            Ok(Reader {
                request,
                replies,
                pending: false,
            })
        };
        let mut feed = Self::default();
        match start() {
            Ok(reader) => feed.reader = Some(reader),
            Err(e) => feed.error = Some(e),
        }
        feed
    }

    pub fn poll(&mut self, done: bool) {
        let Some(reader) = &mut self.reader else {
            return;
        };
        let batch = match reader.replies.try_recv() {
            Ok(batch) => {
                reader.pending = false;
                Some(batch)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.error = Some("Чтение прервано".into());
                self.reader = None;
                return;
            }
        };
        if !reader.pending {
            reader.pending = reader.request.try_send(done).is_ok();
        }

        if let Some(batch) = batch {
            self.append(batch);
        }
    }

    fn append(&mut self, batch: Batch) {
        if batch.reset {
            self.dropped += self.entries.len();
            self.entries.clear();
            self.bytes = 0;
            self.session = None;
        }
        if let Some(session) = batch.session {
            self.session = Some(session);
        }
        self.partial = batch.partial;
        self.error = batch.error;
        self.missing = batch.missing;
        if batch.last_output.is_some() || batch.sizes != self.sizes {
            self.last_output = batch.last_output;
            self.sizes = batch.sizes;
        }
        if batch.gap.is_some() {
            self.gap = batch.gap;
        }
        for entry in batch.entries {
            self.bytes += entry.size();
            self.entries.push_back(entry);
            while self.entries.len() > 1024 || self.bytes > 128 * 1024 {
                self.bytes -= self.entries.pop_front().unwrap().size();
                self.dropped += 1;
            }
        }
    }
}

use super::steps::{HIDDEN, Source};
use super::{Outcome, Status};

impl Attempt<'_> {
    fn absent(&self, live: bool) -> Value {
        if matches!(self.source, Source::Git) {
            json!({"status":"notApplicable"})
        } else if !self.active {
            json!({"status":"empty"})
        } else if !live {
            unknown("Нет ведущего процесса, нужна сверка")
        } else {
            json!({"status":"pending"})
        }
    }

    pub fn log_fallback(&self, missing: [bool; 2]) -> Vec<Value> {
        self.fallback(missing, true)
    }

    fn fallback(&self, missing: [bool; 2], log: bool) -> Vec<Value> {
        let mut lines = Vec::new();
        let Some(result) = self.result else {
            return lines;
        };
        let d = result.diagnostics;
        let mut add = |kind: &str, text: &str| {
            let row = |line: &str| json!({"kind":kind,"attemptId":result.id,"time":unknown("Из диагностики, без времени приёма"),"line":line,"source":"diagnostics"});
            if log && kind == "message" {
                lines.push(row(text));
            } else {
                lines.extend(text.lines().map(row));
            }
        };
        if missing[0] {
            match (self.source, result.outcome) {
                (Source::Command(_), _) => {
                    add("stdout", d.stdout_tail.as_deref().unwrap_or(&d.stdout))
                }
                // A failed response can be an adapter error, already shown
                // as a notice even if the session was known before validation.
                (Source::Agent(_), Outcome::Failed { .. }) if log => {}
                (
                    Source::Agent(_),
                    Outcome::Completed { message, .. }
                    | Outcome::Blocked { message }
                    | Outcome::Failed { message },
                ) if d.session.is_some() => add("message", message),
                _ => {}
            }
        }
        if missing[1] && matches!(self.source, Source::Command(_) | Source::External(_)) {
            add("stderr", d.stderr_tail.as_deref().unwrap_or(&d.stderr));
        }
        lines
    }

    pub fn observe(&self, run: &str, live: bool, open: Open, data: &mut Value) {
        let id = &self.action.attempt_id;
        let absent = self.absent(live);
        let na = json!({"status":"notApplicable"});
        data["lastOutputAt"] = absent.clone();
        data["lastActivity"] = absent;
        data["current"] = na.clone();
        if matches!(self.source, Source::Git) {
            return;
        }

        let batch = match open(run, self, Range::Window) {
            Ok(mut read) => read(self.output_done(live)),
            Err(error) => Batch {
                error: Some(error),
                missing: [true, true],
                ..Default::default()
            },
        };
        if batch.hidden || self.hidden() {
            data["notice"] = json!(HIDDEN);
        }
        if !data["session"].is_string()
            && data.get("session").is_some()
            && let Some(session) = self.session(batch.session.as_deref())
        {
            data["session"] = json!(session);
        }
        if let Some(gap) = batch.error.as_ref().or(batch.gap.as_ref()) {
            data["gap"] = json!(gap);
            data["lastActivity"] = unknown(gap);
        }
        if batch.sizes != [0, 0] || batch.error.is_some() {
            data["lastOutputAt"] = batch.last_output.map_or_else(
                || unknown("Не удалось подтвердить время приёма"),
                |t| json!(t),
            );
        }

        let mut calls = super::Map::new();
        let mut last = None;
        for entry in &batch.entries {
            match &entry.activity {
                Activity::Damage(reason) => {
                    data["gap"] = json!(reason);
                    calls.clear();
                    continue;
                }
                Activity::Tool { id: Some(key), .. } => {
                    calls.insert(key.clone(), entry);
                }
                Activity::Result { id: Some(key), .. } => {
                    calls.remove(key);
                }
                Activity::Result { id: None, .. } => calls.clear(),
                _ => {}
            }
            last = Some(entry);
        }
        if let Some(entry) = last {
            data["lastActivity"] = entry.data(id);
        } else if let Some(entry) = self.fallback(batch.missing, false).pop() {
            data["lastActivity"] = entry;
        }

        if matches!(self.source, Source::Agent(_)) && self.active {
            data["current"] = if live && calls.len() == 1 && batch.error.is_none() {
                calls.values().next().unwrap().data(id)
            } else {
                unknown("Нет подтверждения текущей операции агента")
            };
        }
    }
}

// One reader stays attached to the original files even if a new action is
// issued for the node. A batch never crosses its captured file boundaries.
pub(crate) struct Output {
    log: bool,
    read: Option<Read>,
    pub more: bool,
    gap: Option<String>,
    hidden: bool,
    received: [bool; 2],
    seen: bool,
    waiting: bool,
    shown: Shown,
}

impl Output {
    pub fn new(run: &str, a: &Attempt, range: Range, open: Open) -> Self {
        let read = if matches!(a.source, Source::Git) {
            None
        } else {
            Some(open(run, a, range).unwrap_or_else(|message| {
                Box::new(move |_| Batch {
                    error: Some(message.clone()),
                    missing: [true, true],
                    ..Default::default()
                })
            }))
        };
        Self {
            log: matches!(range, Range::Tail(_)),
            read,
            more: true,
            gap: None,
            hidden: false,
            received: [matches!(range, Range::Tail(0)); 2],
            seen: matches!(range, Range::Tail(0)),
            waiting: false,
            shown: Shown::default(),
        }
    }

    pub(super) fn batch(&mut self, a: &Attempt, live: bool) -> VecDeque<Value> {
        let mut lines = self.read_batch(a, live);
        if self.log {
            if !self.more
                && let Some(problem) = a.notice()
            {
                lines.push_back(problem);
            }

            for row in &mut lines {
                if a.historical && matches!(row["kind"].as_str(), Some("notice" | "gap")) {
                    row["historical"] = json!(true);
                }
                if row["time"]["status"] == "unknown" {
                    row["order"] = json!("unknown");
                }
            }
        }
        lines
    }

    fn read_batch(&mut self, a: &Attempt, live: bool) -> VecDeque<Value> {
        let mut lines = VecDeque::new();
        let id = &a.action.attempt_id;
        let done = a.output_done(live);
        let notice = |line: &str, status: &str| json!({"kind":"notice","attemptId":id,"line":line,"status":status});
        let Some(read) = &mut self.read else {
            self.more = false;
            let mut row = notice("У Git нет потока вывода", "notApplicable");
            row["source"] = json!("git");
            lines.push_back(row);
            return lines;
        };

        let batch = read(done);
        self.more = batch.more;
        if !self.hidden && (batch.hidden || a.hidden()) {
            lines.push_back(notice(HIDDEN, "notApplicable"));
            self.hidden = true;
        }
        if let Some(message) = batch.error.or(batch.gap)
            && self.gap.as_ref() != Some(&message)
        {
            lines.push_back(json!({"kind":"gap","attemptId":id,"line":message,"reason":message,"time":unknown("Общий порядок неизвестен")}));
            self.gap = Some(message);
        }

        for entry in batch.entries {
            match &entry.activity {
                Activity::Stderr(_) => self.received[1] = true,
                Activity::Damage(_) => {}
                _ => self.received[0] = true,
            }
            self.seen |= !matches!(entry.activity, Activity::Damage(_));
            lines.push_back(entry.data(id));
        }
        if !a.active && batch.missing.iter().any(|v| *v) {
            let missing = std::array::from_fn(|i| batch.missing[i] && !self.received[i]);
            let extra = a.fallback(missing, self.log);
            self.seen |= !extra.is_empty();
            lines.extend(extra);
            for (seen, lost) in self.received.iter_mut().zip(missing) {
                *seen |= lost;
            }
        }
        if !self.more {
            if !live && a.active {
                lines.push_back(notice(
                    "Ведущий процесс отсутствует, нужна сверка",
                    "unknown",
                ));
            } else if !self.seen && (!self.waiting || done) {
                let (status, message) = if done && self.log && matches!(a.source, Source::Agent(_))
                {
                    (
                        "empty",
                        "Нет видимых событий агента. Процесс мог завершиться до первого сообщения.",
                    )
                } else if self.gap.is_some() {
                    ("unknown", "Часть вывода недоступна")
                } else if done {
                    ("empty", "Доступных записей вывода нет")
                } else {
                    ("pending", "Ожидание вывода")
                };
                lines.push_back(notice(message, status));
                self.waiting = true;
            }
        }
        lines
    }

    pub fn tail(&mut self, a: &Attempt, live: bool, limit: usize) -> Vec<Value> {
        let mut tail = Tail::new(limit);
        while self.more {
            for row in self.batch(a, live) {
                tail.push(row);
            }
        }
        let mut rows = tail.rows();
        for row in &mut rows {
            self.shown.present(row, a.rejection());
        }
        rows
    }

    pub fn follow(&mut self, a: &Attempt, live: bool) -> VecDeque<Value> {
        let mut rows = self.batch(a, live);
        for row in &mut rows {
            self.shown.present(row, a.rejection());
        }
        rows
    }
}

// Keep just the last message actually delivered for this attempt. The
// shared tail can evict it even after its own stream has finished.
#[derive(Default)]
pub(super) struct Shown {
    message: Option<String>,
}

impl Shown {
    pub fn present(&mut self, row: &mut Value, rejection: Option<&str>) {
        if row["kind"] == "message" {
            self.message = row["line"].as_str().map(str::to_owned);
        } else if row["kind"] == "notice" && row["status"] == "rejected" {
            include_feedback(row, rejection, self.message.as_deref());
        }
    }
}

fn include_feedback(row: &mut Value, rejection: Option<&str>, shown: Option<&str>) {
    if let Some(message) = rejection
        && Some(message) != shown
    {
        row["line"] = json!(format!("{} · {message}", row["line"].as_str().unwrap()));
    }
}

impl<'a> Attempt<'a> {
    pub fn rejection(&self) -> Option<&'a str> {
        let r = self.result?;
        let node = &self.action.node_id;
        let Outcome::Completed { outputs, message } = r.outcome else {
            return None;
        };
        if !self.plan.nodes[node].check || outputs.get("accepted") != Some(&Value::Bool(false)) {
            return None;
        }

        let checks_copy = self
            .plan
            .queue
            .as_ref()
            .and_then(|q| q.routes.get(node))
            .is_some_and(|route| route.contains(&super::Phase::AcceptCopy));
        let confirmed = if checks_copy {
            self.confirmation
        } else {
            Some(r)
        };
        confirmed
            .filter(|c| {
                !c.withdrawn
                    && matches!(c.outcome, Outcome::Completed { .. })
                    && !matches!(
                        c.record.changes.get(node),
                        Some(Status::Failed { .. } | Status::Cancelled)
                    )
            })
            .map(|_| message.as_str())
    }

    pub fn problem(&self, shown: Option<&str>) -> Option<Value> {
        let mut row = self.notice()?;
        include_feedback(&mut row, self.rejection(), shown);
        Some(row)
    }

    fn notice(&self) -> Option<Value> {
        let r = self.result?;
        let id = &self.action.attempt_id;
        let node = &self.action.node_id;
        let decision = r.record.changes.get(node);
        let (status, label, reason) = match r.outcome {
            Outcome::Unknown { message } => {
                ("unknown", "Исход неизвестен, нужна сверка", Some(message))
            }
            Outcome::Unstarted { message, .. } => {
                ("unstarted", "Не удалось запустить", Some(message))
            }
            Outcome::Lost { message } => ("lost", "Сессия потеряна", Some(message)),
            Outcome::Failed { message } => ("failed", "Ошибка исполнителя", Some(message)),
            Outcome::Fact {
                fact: super::Fact::Defect(message),
            } => ("rejected", "Дефект сдачи", Some(message)),
            Outcome::Completed { .. } if self.rejection().is_some() => {
                ("rejected", "Проверка вернула accepted=false", None)
            }
            _ => match decision {
                Some(Status::Failed { reason }) => {
                    ("rejected", "Движок отклонил результат", Some(reason))
                }
                _ => return None,
            },
        };
        let code = r
            .diagnostics
            .exit_code
            .map_or(String::new(), |n| format!(" · exit {n}"));
        let version = self
            .action
            .inputs
            .get("subject")
            .map_or(String::new(), |m| format!(" · {} v{}", m.source, m.version));
        let mut line = format!("{label}{code}{version}");
        if let Some(reason) = reason {
            line.push_str(&format!(" · {reason}"));
        }

        if let Some(Status::Failed { reason: why }) = decision
            && Some(why) != reason
        {
            line.push_str(&format!(" · {why}"));
        }
        Some(json!({"kind":"notice","attemptId":id,"status":status,"line":line}))
    }
}

// Diagnostics never displace activity. A damaged stream can emit the same
// gap for every line, so keep one copy per attempt and reason.
pub(super) struct Tail {
    limit: usize,
    entries: VecDeque<Value>,
    notes: Vec<(usize, Value)>,
    dropped: usize,
    gaps: std::collections::BTreeSet<(String, String)>,
}

impl Tail {
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            entries: VecDeque::new(),
            notes: Vec::new(),
            dropped: 0,
            gaps: Default::default(),
        }
    }

    pub fn push(&mut self, row: Value) {
        if row["kind"] == "gap"
            && !self.gaps.insert((
                row["attemptId"].as_str().unwrap().into(),
                row["line"].as_str().unwrap().into(),
            ))
        {
            return;
        }

        if matches!(row["kind"].as_str(), Some("gap" | "notice")) {
            self.notes.push((self.dropped + self.entries.len(), row));
        } else {
            self.entries.push_back(row);
            if self.entries.len() > self.limit {
                self.entries.pop_front();
                self.dropped += 1;
            }
        }
    }

    pub fn rows(self) -> Vec<Value> {
        // Positions count activity, including evicted rows. Keep the merge
        // order even when timestamps are unavailable or the clock moved.
        let mut notes = self.notes.into_iter().peekable();
        let mut rows = Vec::with_capacity(self.entries.len() + notes.len());
        for (i, entry) in self.entries.into_iter().enumerate() {
            while let Some((_, note)) = notes.next_if(|(at, _)| *at <= i + self.dropped) {
                rows.push(note);
            }
            rows.push(entry);
        }
        rows.extend(notes.map(|(_, row)| row));
        rows
    }
}
