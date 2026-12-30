// Only the selected attempt has a reader. A slow read may finish after a
// selection change, but its private receiver goes away with the old view.
use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};

use super::steps::Attempt;
use crate::message::{Message, msg};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub(crate) const RECORD: usize = 32 * 1024;

pub(crate) fn record_text(text: &str) -> std::borrow::Cow<'_, str> {
    const SUFFIX: &str = "… [truncated]";
    if text.len() <= RECORD {
        return text.into();
    }
    let end = text.floor_char_boundary(RECORD - SUFFIX.len());
    format!("{}{SUFFIX}", &text[..end]).into()
}

#[derive(Clone, Copy)]
pub(crate) enum Range {
    Window,
    Tail(usize),
    All,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CallId {
    Opaque(String),
    Step(String),
}

pub(crate) enum Activity {
    Stdout(String),
    Stderr(String),
    Message(String),
    Tool {
        name: String,
        target: String,
        id: Option<CallId>,
    },
    Result {
        success: Option<bool>,
        output: String,
        id: Option<CallId>,
    },
    Damage(Message),
}

pub(crate) struct Entry {
    pub time: Option<u64>,
    pub activity: Activity,
}

#[derive(Default)]
pub(crate) struct Batch {
    pub entries: Vec<Entry>,
    pub message_from_result: bool,
    pub partial: Vec<(usize, Entry)>,
    pub session: Option<String>,
    pub gap: Option<Message>,
    pub error: Option<Message>,
    pub reset: bool,
    pub more: bool,
    pub last_output: Option<u64>,
    pub sizes: [u64; 2],
    pub hidden: bool,
    pub missing: [bool; 2],
}

pub(crate) type Read = Box<dyn FnMut(bool) -> Batch + Send>;
pub(crate) type Open = fn(&str, &Attempt, Range) -> Result<Read, Message>;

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
    pub error: Option<Message>,
    pub gap: Option<Message>,
    pub missing: [bool; 2],
    pub last_output: Option<u64>,
    sizes: [u64; 2],
    pub dropped: usize,
    bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "status", rename_all = "camelCase")]
pub(crate) enum Missing {
    Pending,
    Empty,
    NotApplicable,
    Unknown { reason: Message },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum Observed<T> {
    Known(T),
    Missing(Missing),
}

impl<T> Observed<T> {
    pub fn get(&self) -> Option<&T> {
        match self {
            Self::Known(v) => Some(v),
            Self::Missing(_) => None,
        }
    }
}
pub(super) fn unknown<T>(reason: Message) -> Observed<T> {
    Observed::Missing(Missing::Unknown { reason })
}
use Observed::Known;
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Line {
    pub attempt_id: String,
    pub kind: String,
    pub line: Message,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<Observed<u64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<Message>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub success: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clock_skew: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub historical: Option<bool>,
    pub directory: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt_ids: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Observation<T = Line> {
    pub last_output_at: Observed<u64>,
    pub last_activity: Observed<T>,
    pub current: Observed<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gap: Option<Message>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<Message>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Marker {
    pub kind: String,
    pub time: Observed<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub success: Option<bool>,
}

impl Entry {
    pub fn marker(&self) -> Marker {
        let kind = match &self.activity {
            Activity::Stdout(_) => "stdout",
            Activity::Stderr(_) => "stderr",
            Activity::Message(_) => "message",
            Activity::Damage(_) => "gap",
            Activity::Tool { .. } => "tool",
            Activity::Result { .. } => "result",
        };
        Marker {
            kind: kind.into(),
            time: self
                .time
                .map_or_else(|| unknown(msg!("No receipt mark")), Known),
            success: match self.activity {
                Activity::Result { success, .. } => success,
                _ => None,
            },
        }
    }
}

impl Line {
    fn new(attempt: &str, kind: &str, line: impl Into<Message>) -> Self {
        Self {
            attempt_id: attempt.into(),
            kind: kind.into(),
            line: line.into(),
            ..Self::default()
        }
    }
}

impl Entry {
    pub fn data(&self, attempt: &str) -> Line {
        let m = self.marker();
        let (line, call_id, reason) = match &self.activity {
            Activity::Stdout(s) | Activity::Stderr(s) | Activity::Message(s) => {
                (s.as_str().into(), None, None)
            }
            Activity::Damage(s) => (s.clone(), None, Some(s.clone())),
            Activity::Tool { name, target, id } => {
                let line = if target.is_empty() {
                    name.clone()
                } else {
                    format!("{name} {target}")
                };
                (line.into(), id.as_ref(), None)
            }
            Activity::Result { output, id, .. } => (output.as_str().into(), id.as_ref(), None),
        };
        Line {
            attempt_id: attempt.into(),
            time: Some(m.time),
            kind: m.kind,
            success: m.success,
            call_id: call_id.map(|id| match id {
                CallId::Opaque(id) | CallId::Step(id) => id.clone(),
            }),
            reason,
            line,
            ..Line::default()
        }
    }

    fn size(&self) -> usize {
        match &self.activity {
            Activity::Tool { name, target, .. } => name.len() + target.len(),
            Activity::Result { output, .. }
            | Activity::Message(output)
            | Activity::Stdout(output)
            | Activity::Stderr(output) => output.len(),
            Activity::Damage(reason) => reason.english().len(),
        }
    }
}

impl Feed {
    pub fn open(run: &str, attempt: &Attempt, open: Open) -> Self {
        let start = || -> Result<Reader, Message> {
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
                self.error = Some(msg!("Reading was interrupted"));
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

use super::steps::{Source, hidden};
use super::{Outcome, Status};

impl Attempt<'_> {
    fn absent(&self, live: bool) -> Missing {
        if matches!(self.source, Source::Git) || self.transferred() {
            Missing::NotApplicable
        } else if !self.active {
            Missing::Empty
        } else if !live {
            Missing::Unknown {
                reason: msg!("There is no driver, reconciliation is needed"),
            }
        } else {
            Missing::Pending
        }
    }

    pub fn agent_message(&self) -> Option<&str> {
        let result = self.result?;
        if !matches!(self.source, Source::Agent { .. }) || result.session.is_none() {
            return None;
        }
        match result.outcome {
            Outcome::Completed { message, .. } | Outcome::Blocked { message } => Some(message),
            Outcome::Failed { message }
                if result.diagnostics.agent_fact == Some(super::AgentFact::ReportedFailure) =>
            {
                Some(message)
            }
            _ => None,
        }
    }

    pub fn log_fallback(&self, missing: [bool; 2]) -> Vec<Line> {
        self.fallback(missing, true)
    }

    fn fallback(&self, missing: [bool; 2], log: bool) -> Vec<Line> {
        let mut lines = Vec::new();
        let Some(result) = self.result else {
            return lines;
        };
        let d = result.diagnostics;
        let mut add = |kind: &str, text: &str| {
            let row = |line: &str| Line {
                time: Some(unknown(msg!("From diagnostics, without a receipt time"))),
                source: Some("diagnostics".into()),
                ..Line::new(result.id, kind, line)
            };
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
                (Source::Agent { .. }, Outcome::Failed { .. }) if log => {}
                (Source::Agent { .. }, _) if let Some(message) = self.agent_message() => {
                    add("message", message)
                }
                _ => {}
            }
        }
        if missing[1] && matches!(self.source, Source::Command(_) | Source::External(_)) {
            add("stderr", d.stderr_tail.as_deref().unwrap_or(&d.stderr));
        }
        lines
    }

    pub fn observe<T>(
        &self,
        run: &str,
        live: bool,
        open: Open,
        session: Option<&mut Observed<String>>,
        project: impl Fn(&Entry) -> T,
        fallback: impl FnOnce(Line) -> T,
    ) -> Observation<T> {
        let absent = self.absent(live);
        let mut data = Observation {
            last_output_at: Observed::Missing(absent.clone()),
            last_activity: Observed::Missing(absent),
            current: Observed::Missing(Missing::NotApplicable),
            gap: None,
            notice: None,
        };
        if matches!(self.source, Source::Git) || self.before_program() {
            return data;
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
            data.notice = Some(hidden());
        }
        if let Some(current) = session
            && current.get().is_none()
            && let Some(value) = self.session(batch.session.as_deref())
        {
            *current = Known(value.into());
        }
        if let Some(gap) = batch.error.as_ref().or(batch.gap.as_ref()) {
            data.gap = Some(gap.clone());
            data.last_activity = unknown(gap.clone());
        }
        if batch.sizes != [0, 0] || batch.error.is_some() {
            data.last_output_at = batch.last_output.map_or_else(
                || unknown(msg!("The receipt time could not be confirmed")),
                Known,
            );
        }

        let mut calls = std::collections::BTreeMap::new();
        let mut last = None;
        for entry in &batch.entries {
            match &entry.activity {
                Activity::Damage(reason) => {
                    data.gap = Some(reason.clone());
                    calls.clear();
                    continue;
                }
                Activity::Tool { id: Some(key), .. } => {
                    calls.insert(key, entry);
                }
                Activity::Result { id: Some(key), .. } => {
                    calls.remove(key);
                }
                Activity::Result { id: None, .. } => calls.clear(),
                _ => {}
            }
            last = Some(entry);
        }
        if batch.message_from_result
            && let Some(line) = self.message_line()
        {
            data.last_activity = Known(fallback(line));
        } else if let Some(entry) = last {
            data.last_activity = Known(project(entry));
        } else if let Some(entry) = self.fallback(batch.missing, false).pop() {
            data.last_activity = Known(fallback(entry));
        }

        if matches!(self.source, Source::Agent { .. }) && self.active {
            data.current = if live && calls.len() == 1 && batch.error.is_none() {
                Known(project(calls.values().next().unwrap()))
            } else {
                unknown(msg!("The current agent operation is not confirmed"))
            };
        }
        data
    }

    fn message_line(&self) -> Option<Line> {
        let r = self.result?;
        let mut row = Line::new(r.id, "message", &*record_text(self.agent_message()?));
        row.time = Some(Known(r.record.time));
        row.source = Some("outcome".into());
        Some(row)
    }
}

// One reader stays attached to the original files even if a new action is
// issued for the node. A batch never crosses its captured file boundaries.
pub(crate) struct Output {
    log: bool,
    read: Option<Read>,
    pub more: bool,
    gap: Option<Message>,
    hidden: bool,
    received: [bool; 2],
    seen: bool,
    waiting: bool,
    shown: Shown,
}

impl Output {
    pub fn new(run: &str, a: &Attempt, range: Range, open: Open) -> Self {
        let read = if matches!(a.source, Source::Git) || a.transferred() {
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

    pub(super) fn batch(&mut self, a: &Attempt, live: bool) -> VecDeque<Line> {
        let mut lines = self.read_batch(a, live);
        if self.log {
            if !self.more
                && let Some(problem) = a.notice()
            {
                lines.push_back(problem);
            }

            for row in &mut lines {
                if a.historical && matches!(row.kind.as_str(), "notice" | "gap") {
                    row.historical = Some(true);
                }
                if matches!(row.time, Some(Observed::Missing(Missing::Unknown { .. }))) {
                    row.order = Some("unknown".into());
                }
            }
        }
        lines
    }

    fn read_batch(&mut self, a: &Attempt, live: bool) -> VecDeque<Line> {
        let mut lines = VecDeque::new();
        let id = &a.action.attempt_id;
        let done = a.output_done(live);
        let notice = |line: Message, status: &str| Line {
            status: Some(status.into()),
            ..Line::new(id, "notice", line)
        };
        if a.before_program() {
            self.more = false;
            if a.transferred() {
                lines.push_back(notice(
                    msg!("Reused outputs have no program streams"),
                    "notApplicable",
                ));
            } else if a.active && !self.waiting {
                lines.push_back(if live {
                    notice(msg!("Waiting for output"), "pending")
                } else {
                    notice(
                        msg!("The driver is gone, reconciliation is needed"),
                        "unknown",
                    )
                });
                self.waiting = true;
            }
            return lines;
        }
        let Some(read) = &mut self.read else {
            self.more = false;
            let mut row = notice(msg!("Git has no output stream"), "notApplicable");
            row.source = Some("git".into());
            lines.push_back(row);
            return lines;
        };

        let batch = read(done);
        self.more = batch.more;
        if !self.hidden && (batch.hidden || a.hidden()) {
            lines.push_back(notice(hidden(), "notApplicable"));
            self.hidden = true;
        }
        if let Some(message) = batch.error.or(batch.gap)
            && self.gap.as_ref() != Some(&message)
        {
            lines.push_back(Line {
                reason: Some(message.clone()),
                time: Some(unknown(msg!("The overall order is unknown"))),
                ..Line::new(id, "gap", message.clone())
            });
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
        if !a.active && !batch.message_from_result && batch.missing.iter().any(|v| *v) {
            let missing = std::array::from_fn(|i| batch.missing[i] && !self.received[i]);
            let extra = a.fallback(missing, self.log);
            self.seen |= !extra.is_empty();
            lines.extend(extra);
            for (seen, lost) in self.received.iter_mut().zip(missing) {
                *seen |= lost;
            }
        }
        if !self.more {
            if self.log
                && batch.message_from_result
                && let Some(message) = a.message_line()
            {
                self.seen = true;
                // Failures already carry this message in the refusal notice.
                if !a
                    .result
                    .is_some_and(|r| matches!(r.outcome, Outcome::Failed { .. }))
                {
                    lines.push_back(message);
                }
            }
            if !live && a.active {
                lines.push_back(notice(
                    msg!("The driver is gone, reconciliation is needed"),
                    "unknown",
                ));
            } else if !self.seen && (!self.waiting || done) {
                let (status, message) = if done
                    && self.log
                    && matches!(a.source, Source::Agent { .. })
                {
                    (
                        "empty",
                        msg!(
                            "No visible agent events. The process may have ended before its first message."
                        ),
                    )
                } else if self.gap.is_some() {
                    ("unknown", msg!("Part of the output is unavailable"))
                } else if done {
                    ("empty", msg!("There are no output records"))
                } else {
                    ("pending", msg!("Waiting for output"))
                };
                lines.push_back(notice(message, status));
                self.waiting = true;
            }
        }
        lines
    }

    pub fn tail(&mut self, a: &Attempt, live: bool, limit: usize) -> Vec<Line> {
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

    pub fn follow(&mut self, a: &Attempt, live: bool) -> VecDeque<Line> {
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
pub(super) enum Shown {
    #[default]
    Nothing,
    Stream(String),
    Outcome,
}

impl Shown {
    pub fn present(&mut self, row: &mut Line, rejection: Option<&str>) {
        if row.kind == "message" {
            *self = if row.source.as_deref() == Some("outcome") {
                Self::Outcome
            } else {
                Self::Stream(row.line.english())
            };
        } else if row.kind == "notice" && row.status.as_deref() == Some("rejected") {
            match self {
                Self::Outcome => {}
                Self::Stream(text) => include_feedback(row, rejection, Some(text)),
                Self::Nothing => include_feedback(row, rejection, None),
            }
        }
    }
}

fn include_feedback(row: &mut Line, rejection: Option<&str>, shown: Option<&str>) {
    if let Some(message) = rejection
        && Some(message) != shown
    {
        let line = std::mem::take(&mut row.line);
        row.line = Message::joined(" · ", [line, message.into()]);
    }
}

impl<'a> Attempt<'a> {
    pub fn rejection(&self) -> Option<&'a str> {
        let r = self.result?;
        let node = &self.action.node_id;
        let Outcome::Completed { outputs, message } = r.outcome else {
            return None;
        };
        if !self.plan.step(node).check || outputs.get("accepted") != Some(&Value::Bool(false)) {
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

    pub fn problem(&self, shown: Option<&str>) -> Option<Line> {
        let mut row = self.notice()?;
        include_feedback(&mut row, self.rejection(), shown);
        Some(row)
    }

    fn notice(&self) -> Option<Line> {
        let r = self.result?;
        let id = &self.action.attempt_id;
        let node = &self.action.node_id;
        let decision = r.record.changes.get(node);
        let told = |message: &String| Some(Message::from(message.as_str()));
        let (status, label, reason) = match r.outcome {
            Outcome::Unknown { message } => (
                "unknown",
                msg!("The outcome is unknown, reconciliation is needed"),
                told(message),
            ),
            Outcome::Unstarted { message, .. } => {
                ("unstarted", msg!("Could not start"), told(message))
            }
            Outcome::Lost { message } => ("lost", msg!("The session is lost"), told(message)),
            Outcome::Failed { message } if self.agent_message().is_some() => (
                "failed",
                msg!("The agent reported a failure"),
                told(message),
            ),
            Outcome::Failed { message } => ("failed", msg!("Executor error"), told(message)),
            Outcome::Fact {
                fact: super::Fact::Defect(message),
            } => ("rejected", msg!("Submission defect"), told(message)),
            Outcome::Completed { .. } if self.rejection().is_some() => {
                ("rejected", msg!("The check returned accepted=false"), None)
            }
            _ => match decision {
                Some(Status::Failed { reason }) => (
                    "rejected",
                    msg!("The engine rejected the result"),
                    Some(reason.clone()),
                ),
                _ => return None,
            },
        };
        let mut line = vec![label];
        line.extend(r.diagnostics.exit_code.map(|n| format!("exit {n}").into()));
        line.extend(
            self.action
                .inputs
                .get("subject")
                .map(|m| format!("{} v{}", m.source, m.version).into()),
        );
        if let Some(Status::Failed { reason: why }) = decision
            && reason.as_ref() != Some(why)
        {
            line.extend(reason);
            line.push(why.clone());
        } else {
            line.extend(reason);
        }
        Some(Line {
            status: Some(status.into()),
            ..Line::new(id, "notice", Message::joined(" · ", line))
        })
    }
}

// Diagnostics never displace activity. A damaged stream can emit the same
// gap for every line, so keep one copy per attempt and reason.
pub(super) struct Tail {
    limit: usize,
    entries: VecDeque<Line>,
    notes: Vec<(usize, Line)>,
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

    pub fn push(&mut self, row: Line) {
        if row.kind == "gap"
            && !self
                .gaps
                .insert((row.attempt_id.clone(), row.line.english()))
        {
            return;
        }

        if matches!(row.kind.as_str(), "gap" | "notice") {
            self.notes.push((self.dropped + self.entries.len(), row));
        } else {
            self.entries.push_back(row);
            if self.entries.len() > self.limit {
                self.entries.pop_front();
                self.dropped += 1;
            }
        }
    }

    pub fn rows(self) -> Vec<Line> {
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
