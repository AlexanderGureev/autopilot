pub(super) mod admission;
pub(super) mod cancel;
pub(super) mod delivery;
mod protocol;
pub(super) mod replacement;
pub(super) mod resources;
pub(super) mod retry;
pub(super) mod review;
pub(super) mod timeout;

use super::{Memory, Simulation, site};
use crate::app::{
    Action, Error, Event, Intent, Outcome, ProgramStart, Record, RequestKind, Session, Storage,
    protocol::request,
};
use crate::message::Message;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Effect {
    Recorded,
    Rejected,
    Stale,
    Conflict,
    Redundant,
}

fn probe(parent: &Session, run: &str, event: &Event) -> Result<(Effect, Session), Message> {
    probe_at(parent, run, event, parent.history.len() as u64)
}

fn probe_at(
    parent: &Session,
    run: &str,
    event: &Event,
    time: u64,
) -> Result<(Effect, Session), Message> {
    probe_from(&restore(parent, run)?, run, event, time)
}

fn restore(parent: &Session, run: &str) -> Result<Session, Message> {
    let replay = Memory::snapshot(parent)
        .read(run)
        .map_err(|_| "expected parent replay, got a replay error")?;
    if replay.state != parent.state || replay.plan != parent.plan || replay.pinned != parent.pinned
    {
        return Err("expected identical parent state and plan, got replay mismatch".into());
    }
    Ok(replay)
}

fn probe_from(
    parent: &Session,
    run: &str,
    event: &Event,
    time: u64,
) -> Result<(Effect, Session), Message> {
    let mut db = Memory::snapshot(parent);
    let mut branch = parent.clone();
    let result = branch.apply(&mut db.journal(), run, event.clone(), time);
    let effect = match result {
        Ok(()) if branch.history.len() > parent.history.len() => Effect::Recorded,
        Ok(()) => Effect::Redundant,
        Err(Error::Request(_)) => Effect::Rejected,
        Err(Error::Stale) if matches!(event, Event::Answer { .. }) => Effect::Stale,
        Err(Error::Conflict(_)) => Effect::Conflict,
        Err(Error::Storage(_)) => return Err("expected in-memory commit, got storage error".into()),
        Err(_) => return Err("expected a decision, got application error".into()),
    };

    let outdated = matches!(event,
        Event::Revise {revision, ..} | Event::ReviewReplacement {revision, ..} | Event::Retry {cursor:revision,..}
        if *revision != parent.history.len());
    if outdated != (effect == Effect::Conflict) {
        return Err(format!("expected version conflict={outdated}, got {effect:?}").into());
    }

    let expected_pinned = match (effect, event) {
        (Effect::Recorded, Event::Revise { plan, .. }) => plan.as_ref(),
        _ => &parent.pinned,
    };
    if &branch.pinned != expected_pinned
        || branch.plan != branch.state.effective_plan(&branch.pinned)
    {
        return Err("expected plan from committed revisions, got inconsistent branch plan".into());
    }
    if db.records != branch.history
        || db.receipts != branch.receipts
        || !branch.history.starts_with(&parent.history)
    {
        return Err("expected journal prefix and receipts, got inconsistent branch".into());
    }
    if effect == Effect::Recorded {
        let [record] = &branch.history[parent.history.len()..] else {
            return Err("expected one decision, got multiple records".into());
        };
        if record.event != *event || record.time != time {
            return Err("expected submitted event and time, got different record".into());
        }
        let mut copy = parent.clone();
        copy.extend(vec![record.clone()])
            .map_err(|_| "expected identical decisions, got replay mismatch")?;
        if copy.state != branch.state || copy.plan != branch.plan {
            return Err("expected identical state and plan, got replay mismatch".into());
        }
    } else if branch.history != parent.history
        || branch.state != parent.state
        || branch.receipts != parent.receipts
    {
        return Err(
            format!("expected unchanged journal and state, got changes on {effect:?}").into(),
        );
    }
    Ok((effect, branch))
}

fn begin(initial: &Session, run: &str) -> Result<Session, Message> {
    let (effect, session) = probe(initial, run, &Event::Begin { run_id: run.into() })?;
    if effect != Effect::Recorded {
        return Err(format!(
            "expected Begin at {} ms, got {effect:?}",
            initial.history.len()
        )
        .into());
    }
    Ok(session)
}

fn starts(record: &Record) -> impl Iterator<Item = &Action> {
    record.actions.iter().filter_map(|action| match action {
        Intent::Start(a) => Some(a.as_ref()),
        Intent::Stop { .. } => None,
    })
}

fn original<'a>(root: &'a Session, node: &str) -> Result<&'a Action, Message> {
    let action = starts(root.history.last().ok_or("missing Begin")?)
        .find(|a| a.node_id == node)
        .ok_or_else(|| format!("expected {node} at Begin, got no assignment"))?;
    if !root.state.pending(&action.attempt_id)
        || root.state.assigned(&action.attempt_id) != Some(action)
    {
        return Err(format!(
            "expected reservation, got invalid attempt {}",
            action.attempt_id
        )
        .into());
    }
    Ok(action)
}

fn retry_question(session: &Session, node: &str, id: &str) -> bool {
    let requests = session.state.requests();
    requests.len() == 1
        && requests.values().any(|q| {
            q.node_id == node
                && q.attempt_id.as_deref() == Some(id)
                && matches!(q.kind, RequestKind::Approval { retry: true, .. })
        })
}

fn events(
    sim: &mut Simulation,
    root: &Session,
    action: &Action,
) -> Result<(Event, Event), Message> {
    let site = site(&root.plan, action);
    let external = request(&site.workspace, &sim.run_id, action).is_some();
    let attempt = &action.attempt_id;
    let reply = sim
        .replies
        .remove(&action.node_id)
        .ok_or_else(|| format!("expected reply for {attempt}, got none"))?;
    let finished = reply.event(attempt, external);
    if !matches!(&finished, Event::Finished {
        attempt_id, outcome: Outcome::Completed { outputs, .. }, diagnostics
    } if attempt_id == attempt && outputs.contains_key("text") && diagnostics.program_start == Some(ProgramStart::Confirmed)
        && diagnostics.group_stopped == Some(true))
    {
        return Err(
            format!("expected success and stopped group for {attempt}, got invalid reply").into(),
        );
    }
    Ok((
        Event::Admit {
            attempt_id: attempt.clone(),
            site,
        },
        finished,
    ))
}

struct Examples<'a> {
    required: Vec<(&'a [&'a str], Effect)>,
    report: &'a [&'a str],
    saved: Option<Memory>,
}

impl Examples<'_> {
    fn observe(
        &mut self,
        path: &[String],
        effect: Effect,
        branch: &Session,
    ) -> Result<bool, Message> {
        if effect != Effect::Recorded
            && self
                .required
                .iter()
                .any(|(p, _)| p.len() > path.len() && p[..path.len()] == *path)
        {
            return Err(format!("required prefix: expected Recorded, got {effect:?}").into());
        }
        let Some(index) = self.required.iter().position(|(p, _)| *p == path) else {
            return Ok(false);
        };
        let (_, expected) = self.required.remove(index);
        if expected != effect {
            return Err(format!("required example: expected {expected:?}, got {effect:?}").into());
        }
        if path == self.report {
            self.saved = Some(Memory::snapshot(branch));
        }
        Ok(true)
    }

    fn finish(self, run: &str) -> Result<Session, Message> {
        if let Some((example, expected)) = self.required.first() {
            return Err(format!(
                "missing required example {}: expected {expected:?}, got no probe",
                example.join(" → ")
            )
            .into());
        }
        self.saved
            .ok_or("expected report example, got no branch")?
            .read(run)
            .map_err(|_| "expected report replay, got replay error".into())
    }
}

// Breadth first, preserving request order within each prefix. Equal states
// reached by different histories must still have separate continuations.
fn explore(
    root: Session,
    run: &str,
    limit: usize,
    requests: impl Fn(&Session) -> (usize, Vec<(String, Event)>),
    mut check: impl FnMut(&[String], &Session, &Event, Effect, &Session) -> Result<(), Message>,
) -> Result<(), Message> {
    let mut frontier = Frontier::new(root, limit);
    for _ in 1..=limit {
        frontier.advance(run, 1, &requests, &mut check)?;
    }
    frontier.finish()
}

// Models with several starting histories advance one level at a time in
// start order. No failure at depth d + 1 can mask a shorter one at depth d.
struct Frontier {
    histories: Vec<(Vec<String>, Session)>,
    parents: usize,
    completed: usize,
    limit: usize,
}

impl Frontier {
    fn new(root: Session, limit: usize) -> Self {
        Self {
            histories: vec![(Vec::new(), root)],
            parents: 1,
            completed: 0,
            limit,
        }
    }

    fn advance(
        &mut self,
        run: &str,
        tick_ms: u64,
        requests: impl Fn(&Session) -> (usize, Vec<(String, Event)>),
        mut check: impl FnMut(&[String], &Session, &Event, Effect, &Session) -> Result<(), Message>,
    ) -> Result<(), Message> {
        let depth = self.completed + 1;
        let parents = self.parents;
        let mut visited = 0;
        let mut next = Vec::new();
        let mut expected = 0;
        let mut probes = 0;
        let mut recorded = 0;
        for (prefix, parent) in self.histories.drain(..) {
            // Replay the common prefix once. Each child extends an independent
            // copy of that replay with its own committed decision.
            let replay = restore(&parent, run)
                .map_err(|e| format!("after [{}]: {}", prefix.join(" → "), e.english()))?;
            let time = parent.history.len() as u64 * tick_ms;
            let (width, variants) = requests(&parent);
            if variants.len() != width {
                return Err(format!(
                    "incomplete coverage at depth {depth} after [{}]: expected {width} requests, got {}",
                    prefix.join(" → "),
                    variants.len()
                ).into());
            }
            expected += width;
            visited += 1;
            for (i, (label, event)) in variants.iter().enumerate() {
                if variants[..i]
                    .iter()
                    .any(|(name, input)| name == label || input == event)
                {
                    return Err(format!(
                        "incomplete coverage at depth {depth}: expected distinct requests, got duplicate {label}"
                    ).into());
                }

                let mut path = prefix.clone();
                path.push(label.clone());
                let trace = |reason: Message| {
                    let ids: Vec<_> = parent
                        .history
                        .iter()
                        .flat_map(starts)
                        .map(|a| a.attempt_id.as_str())
                        .collect();
                    let position = parent.plan.queue.as_ref().map_or_else(String::new, |q| {
                        let generations: Vec<_> =
                            q.jobs.iter().map(|j| (&j.job_id, j.generation)).collect();
                        let submitted = match event {
                            Event::ReviewReplacement {revision,..} | Event::Revise {revision,..} => format!("submitted {revision}, "),
                            _ => String::new()
                        };
                        format!(
                            "cursor {}, {submitted}queue revision {}, generations {generations:?}, ",
                            parent.history.len(),
                            q.revision
                        )
                    });
                    Message::from(format!(
                        "{}: {} ({position}assignments [{}])",
                        path.join(" → "),
                        reason.english(),
                        ids.join(", ")
                    ))
                };
                let (effect, branch) = probe_from(&replay, run, event, time).map_err(trace)?;
                check(&path, &parent, event, effect, &branch).map_err(trace)?;
                probes += 1;
                if effect == Effect::Recorded {
                    recorded += 1;
                    if depth < self.limit {
                        next.push((path, branch));
                    }
                }
            }
        }

        if visited != parents {
            return Err(format!(
                "incomplete coverage at depth {depth}: expected {parents} histories, got {}",
                visited
            )
            .into());
        }
        if probes != expected {
            return Err(format!(
                "incomplete coverage at depth {depth}: expected {expected} probes, got {probes}"
            )
            .into());
        }
        self.histories = next;
        self.parents = recorded;
        self.completed = depth;
        Ok(())
    }

    fn finish(self) -> Result<(), Message> {
        let Self {
            completed, limit, ..
        } = self;
        if completed != limit {
            return Err(
                format!("incomplete coverage: expected depth {limit}, got {completed}").into(),
            );
        }
        Ok(())
    }
}

fn agent_plan() -> Result<crate::app::Plan, Message> {
    use crate::app::{Catalog, Map};
    let c = Catalog::read(
        "version=2\n[execution]\nretry={limit=1,delay='2s',on=['invalidResponse']}\n[agents.codex]\nexecutor='codex'\n[operations.'ask@1']\nkind='agent'\nagent='codex'\ninstruction='ask'",
        &Map::from([(
            "review".into(),
            "version=1\n[[nodes]]\nid='one'\nuses='ask@1'".into(),
        )]),
    )?;
    Ok(c.plan("/simulation".into(), "review", &[])?)
}
