use std::collections::VecDeque;

use serde_json::{Value, json};

use super::activity::{Open, Output, Range, Shown, Tail};
use super::steps::{Attempt, HIDDEN, Source, redact_recovery};
use super::{Event, Intent, Record, Session};

pub(crate) struct Timeline<'a> {
    pub run: &'a str,
    pub live: bool,
    pub open: Open,
}

struct Stream<'a> {
    attempt: Attempt<'a>,
    output: Output,
    pending: VecDeque<Value>,
    prior: u64,
}

impl<'a> Stream<'a> {
    fn new(attempt: Attempt<'a>, timeline: &Timeline, range: Range) -> Self {
        let output = Output::new(timeline.run, &attempt, range, timeline.open);
        let mut stream = Self {
            prior: attempt.start,
            attempt,
            output,
            pending: VecDeque::new(),
        };

        // Freeze the boundary of live files before any potentially slow write.
        if stream.attempt.result.is_none() {
            stream.pending = stream.output.batch(&stream.attempt, timeline.live);
        }
        stream
    }

    fn fill(&mut self, live: bool) {
        while self.pending.is_empty() && self.output.more {
            self.pending = self.output.batch(&self.attempt, live);
        }
    }

    fn pop(&mut self, bound: u64) -> Value {
        let mut v = self.pending.pop_front().unwrap();
        if let Some(time) = v["time"].as_u64() {
            if time < self.prior || time > bound {
                v["clockSkew"] = json!(true);
            }
            self.prior = self.prior.max(time);
        } else if v["kind"] != "notice" {
            v["order"] = json!("unknown");
        }
        v
    }
}

fn result(record: &Record) -> Option<&str> {
    match &record.event {
        Event::Finished { attempt_id, .. } | Event::Reconciled { attempt_id, .. } => {
            Some(attempt_id)
        }
        _ => None,
    }
}

fn matches_attempt(record: &Record, key: &str, questions: &[Value]) -> bool {
    matches!(&record.event, Event::Admit {attempt_id, ..} | Event::AttemptTimeout{attempt_id,..} if attempt_id == key)
        || result(record) == Some(key)
        || questions.iter().any(|q| q["attemptId"] == key)
        || record.actions.iter().any(|intent| match intent {
            Intent::Start(a) => a.attempt_id == key,
            Intent::Stop { attempt_id } => attempt_id == key,
        })
}

impl Session {
    fn question_events(&self) -> Vec<Vec<Value>> {
        let mut events = vec![Vec::new(); self.history.len()];
        for (node, questions) in &self.questions {
            for q in questions {
                let mut address = json!({"nodeId":node,"requestId":q.id});
                if let Some(id) = &q.attempt {
                    address["attemptId"] = json!(id);
                }
                if let Some(i) = q.closed {
                    address["status"] = json!(if q.resolution(self).unwrap().1.is_some() {
                        "answered"
                    } else {
                        "withdrawn"
                    });
                    events[i].push(address.clone());
                }
                address["status"] = json!("opened");
                address["message"] = json!(q.message);
                if let Some((subject, revision)) = &q.approval {
                    address["subject"] = json!(subject);
                    address["revision"] = json!(revision);
                }
                events[q.index].push(address);
            }
        }
        events
    }

    pub fn logs(&self, name: &str, limit: usize, timeline: Timeline) -> Result<Vec<Value>, String> {
        let attempts = self.attempts();
        let (job, ids) = match self.selection(name) {
            Ok(selection) => selection,
            // A revision may have removed the original job or step.
            Err(_)
                if attempts
                    .iter()
                    .any(|a| a.plan.job(&a.action.node_id) == name) =>
            {
                (name.into(), super::Names::new())
            }
            Err(_) if attempts.iter().any(|a| a.action.node_id == name) => (
                self.plan.job(name).into(),
                super::Names::from([name.into()]),
            ),
            Err(e) => return Err(e),
        };

        let mut logs = super::Map::new();
        let mut streams = Vec::new();
        for attempt in attempts {
            let node = &attempt.action.node_id;
            let selected = if name == job {
                job == self.plan.job_id || attempt.plan.job(node) == job
            } else {
                ids.contains(node)
            };
            if selected {
                let directory = attempt
                    .result
                    .and_then(|r| r.diagnostics.directory.as_deref());
                logs.insert(
                    attempt.action.attempt_id.clone(),
                    (directory, attempt.rejection(), Shown::default()),
                );
                streams.push(Stream::new(attempt, &timeline, Range::Tail(limit)));
            }
        }

        let mut tail = Tail::new(limit);
        let mut collect = |row| {
            tail.push(row);
            true
        };
        for (index, record) in self.history.iter().enumerate() {
            drain(
                &mut streams,
                index,
                record.time,
                result(record),
                timeline.live,
                &mut collect,
            );
        }
        drain(
            &mut streams,
            self.history.len(),
            u64::MAX,
            None,
            timeline.live,
            &mut collect,
        );

        let mut rows = tail.rows();
        let mut git = Vec::new();
        rows.retain_mut(|row| {
            let id = row["attemptId"].as_str().unwrap();
            if row["source"] == "git" {
                git.push(id.to_owned());
                if git.len() > 1 {
                    return false;
                }
            }
            let (directory, rejection, shown) = logs.get_mut(id).unwrap();
            shown.present(row, *rejection);
            row["directory"] = json!(directory);
            true
        });
        if git.len() > 1 {
            let note = rows.iter_mut().find(|v| v["source"] == "git").unwrap();
            note["attemptIds"] = json!(git);
        }
        Ok(rows)
    }

    pub fn events(
        &self,
        filter: Option<&str>,
        since: usize,
        timeline: Option<Timeline>,
        mut emit: impl FnMut(Value) -> bool,
    ) {
        let questions = self.question_events();
        let run = self.history.iter().find_map(|r| match &r.event {
            Event::Begin { run_id } => Some(run_id),
            _ => None,
        });
        let mut streams = Vec::new();
        let mut agents = super::Names::new();
        if let Some(t) = &timeline {
            for attempt in self.attempts() {
                let id = &attempt.action.attempt_id;
                if matches!(attempt.source, Source::Agent(_)) {
                    agents.insert(id.clone());
                }
                if filter.is_some_and(|key| key != id) || matches!(attempt.source, Source::Git) {
                    continue;
                }
                streams.push(Stream::new(attempt, t, Range::All));
            }
        }

        for (index, r) in self.history.iter().enumerate().skip(since) {
            if filter.is_some_and(|key| !matches_attempt(r, key, &questions[index])) {
                continue;
            }
            let mut data = json!(r);
            data["cursor"] = json!(index + 1);
            if let Some(id) = result(r)
                && self.state.expired.contains(id)
            {
                data["stopReason"] = json!("attempt_timeout");
                data["resultKnown"] = json!(data["event"]["outcome"]["status"] != "unknown");
                data["nextRead"] = json!(["inspect", "--run", run, "--attempt", id, "--json"]);
            }
            if r.event == Event::Cancel {
                data["reason"] = json!("run abandoned");
            }
            if let Some(t) = &timeline {
                if !drain(&mut streams, index, r.time, result(r), t.live, &mut emit) {
                    return;
                }
                if !questions[index].is_empty() {
                    data["questions"] = json!(questions[index]);
                }

                let mut hidden = false;
                if let Some(d) = data["event"]
                    .get_mut("diagnostics")
                    .and_then(Value::as_object_mut)
                {
                    hidden = result(r).is_some_and(|id| agents.contains(id))
                        && (d["stderr"] != "" || d.contains_key("stderrTail"));
                    for key in ["stdout", "stderr", "stdoutTail", "stderrTail"] {
                        d.remove(key);
                    }
                }
                for action in data["actions"].as_array_mut().unwrap() {
                    hidden |= redact_recovery(action);
                }
                if hidden {
                    data["notice"] = json!(HIDDEN);
                }
            }
            if !emit(data) {
                return;
            }
        }
        if let Some(t) = timeline {
            drain(
                &mut streams,
                self.history.len(),
                u64::MAX,
                None,
                t.live,
                &mut emit,
            );
        }
    }
}

// Merge one head per issued attempt. A completion is a hard upper bound
// for its own stream even if a clock has moved past the commit time.
fn drain(
    streams: &mut Vec<Stream>,
    index: usize,
    time: u64,
    finishing: Option<&str>,
    live: bool,
    emit: &mut impl FnMut(Value) -> bool,
) -> bool {
    loop {
        let mut choice = None;
        for (i, stream) in streams.iter_mut().enumerate() {
            if stream.attempt.issued >= index {
                break;
            }
            stream.fill(live);
            let Some(v) = stream.pending.front() else {
                continue;
            };
            let at = v["time"].as_u64().unwrap_or(stream.prior);
            let forced = finishing == Some(&stream.attempt.action.attempt_id);
            if (forced || at <= time) && choice.is_none_or(|(best, _)| at < best) {
                choice = Some((at, i));
            }
        }
        let Some((_, i)) = choice else {
            streams.retain(|s| s.output.more || !s.pending.is_empty());
            return true;
        };
        if !emit(streams[i].pop(time)) {
            return false;
        }
    }
}
