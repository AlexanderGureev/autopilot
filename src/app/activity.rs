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

impl Attempt<'_> {
    fn absent(&self, live: bool) -> Value {
        if matches!(self.source, Source::Git) {
            json!({"status":"notApplicable"})
        } else if self.result.is_some() {
            json!({"status":"empty"})
        } else if !live {
            unknown("Нет ведущего процесса, нужна сверка")
        } else {
            json!({"status":"pending"})
        }
    }

    pub fn fallback(&self, missing: [bool; 2]) -> Vec<Value> {
        let mut lines = Vec::new();
        let Some(result) = self.result else {
            return lines;
        };
        let d = result.diagnostics;
        let mut add = |kind: &str, text: &str| {
            for line in text.lines() {
                lines.push(json!({"kind":kind,"attemptId":result.id,"time":unknown("Из диагностики, без времени приёма"),"line":line,"source":"diagnostics"}));
            }
        };
        if missing[0] {
            match (self.source, result.outcome) {
                (Source::Command(_), _) => {
                    add("stdout", d.stdout_tail.as_deref().unwrap_or(&d.stdout))
                }
                (
                    Source::Agent(_),
                    super::Outcome::Completed { message, .. }
                    | super::Outcome::Blocked { message }
                    | super::Outcome::Failed { message },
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
            && let Some(session) = batch.session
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
        } else if let Some(entry) = self.fallback(batch.missing).pop() {
            data["lastActivity"] = entry;
        }

        if matches!(self.source, Source::Agent(_)) && self.result.is_none() {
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
    read: Option<Read>,
    pub more: bool,
    gap: Option<String>,
    hidden: bool,
    received: [bool; 2],
    seen: bool,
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
            read,
            more: true,
            gap: None,
            hidden: false,
            received: [false; 2],
            seen: false,
        }
    }

    pub fn batch(&mut self, a: &Attempt, live: bool) -> VecDeque<Value> {
        let mut lines = VecDeque::new();
        let id = &a.action.attempt_id;
        let done = a.output_done(live);
        let notice = |line: &str, status: &str| json!({"kind":"notice","attemptId":id,"line":line,"status":status});
        let Some(read) = &mut self.read else {
            self.more = false;
            lines.push_back(notice("У Git нет потока вывода", "notApplicable"));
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
        if a.result.is_some() && batch.missing.iter().any(|v| *v) {
            let missing = std::array::from_fn(|i| batch.missing[i] && !self.received[i]);
            let extra = a.fallback(missing);
            self.seen |= !extra.is_empty();
            lines.extend(extra);
            for (seen, lost) in self.received.iter_mut().zip(missing) {
                *seen |= lost;
            }
        }
        if !self.more {
            if !live && a.result.is_none() {
                lines.push_back(notice(
                    "Ведущий процесс отсутствует, нужна сверка",
                    "unknown",
                ));
            } else if !self.seen {
                let (status, message) = if self.gap.is_some() {
                    ("unknown", "Часть вывода недоступна")
                } else if done {
                    ("empty", "Доступных записей вывода нет")
                } else {
                    ("pending", "Ожидание вывода")
                };
                lines.push_back(notice(message, status));
                self.seen = true;
            }
        }
        lines
    }

    pub fn tail(&mut self, a: &Attempt, live: bool, limit: usize) -> Vec<Value> {
        let mut rows = Vec::new();
        if limit == 0 {
            self.seen = true;
        }
        loop {
            rows.extend(self.batch(a, live));
            if !self.more {
                break;
            }
        }
        let mut left = limit;
        rows.reverse();
        rows.retain(|v| {
            if matches!(v["kind"].as_str(), Some("gap" | "notice")) {
                return true;
            }
            if left == 0 {
                return false;
            }
            left -= 1;
            true
        });
        rows.reverse();
        rows
    }
}
