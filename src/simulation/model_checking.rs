pub(super) mod admission;
pub(super) mod cancel;
pub(super) mod resources;
pub(super) mod retry;

use super::{Memory, Simulation, site};
use crate::app::{
    Action, Error, Event, Intent, Outcome, ProgramStart, Record, RequestKind, Session, Storage,
    protocol,
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Effect {
    Recorded,
    Rejected,
    Stale,
    Redundant,
}

fn probe(parent: &Session, run: &str, event: &Event) -> Result<(Effect, Session), String> {
    let time = parent.history.len() as u64;
    let mut db = Memory::snapshot(parent);
    let mut branch = db
        .read(run)
        .map_err(|_| "expected parent replay, got a replay error")?;
    let result = branch.apply(&mut db.journal(), run, event.clone(), time);
    let effect = match result {
        Ok(()) if branch.history.len() > parent.history.len() => Effect::Recorded,
        Ok(()) => Effect::Redundant,
        Err(Error::Request(_)) => Effect::Rejected,
        Err(Error::Stale) if matches!(event, Event::Answer { .. }) => Effect::Stale,
        Err(Error::Storage(_)) => return Err("expected in-memory commit, got storage error".into()),
        Err(_) => return Err("expected a decision, got application error".into()),
    };

    let expected_plan = match (effect, event) {
        (Effect::Recorded, Event::Revise { plan, .. }) => plan.as_ref(),
        _ => &parent.plan,
    };
    if &branch.plan != expected_plan {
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
        branch
            .replay()
            .map_err(|_| "expected identical decisions and state, got replay mismatch")?;
    } else if branch.history != parent.history
        || branch.state != parent.state
        || branch.receipts != parent.receipts
    {
        return Err(format!(
            "expected unchanged journal and state, got changes on {effect:?}"
        ));
    }
    Ok((effect, branch))
}

fn begin(initial: &Session, run: &str) -> Result<Session, String> {
    let (effect, session) = probe(initial, run, &Event::Begin { run_id: run.into() })?;
    if effect != Effect::Recorded {
        return Err(format!(
            "expected Begin at {} ms, got {effect:?}",
            initial.history.len()
        ));
    }
    Ok(session)
}

fn starts(record: &Record) -> impl Iterator<Item = &Action> {
    record.actions.iter().filter_map(|action| match action {
        Intent::Start(a) => Some(a.as_ref()),
        Intent::Stop { .. } => None,
    })
}

fn original<'a>(root: &'a Session, node: &str) -> Result<&'a Action, String> {
    let action = starts(root.history.last().ok_or("missing Begin")?)
        .find(|a| a.node_id == node)
        .ok_or_else(|| format!("expected {node} at Begin, got no assignment"))?;
    if !root.state.pending(&action.attempt_id)
        || root.state.assigned(&action.attempt_id) != Some(action)
    {
        return Err(format!(
            "expected reservation, got invalid attempt {}",
            action.attempt_id
        ));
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

fn events(sim: &mut Simulation, root: &Session, action: &Action) -> Result<(Event, Event), String> {
    let site = site(&root.plan, action);
    let external = protocol::request(&site.workspace, &sim.run_id, action).is_some();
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
        return Err(format!(
            "expected success and stopped group for {attempt}, got invalid reply"
        ));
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
    ) -> Result<bool, String> {
        let Some(index) = self.required.iter().position(|(p, _)| *p == path) else {
            return Ok(false);
        };
        let (_, expected) = self.required.remove(index);
        if expected != effect {
            return Err(format!(
                "required example: expected {expected:?}, got {effect:?}"
            ));
        }
        if path == self.report {
            self.saved = Some(Memory::snapshot(branch));
        }
        Ok(true)
    }

    fn finish(self, run: &str) -> Result<Session, String> {
        if let Some((example, expected)) = self.required.first() {
            return Err(format!(
                "missing required example {}: expected {expected:?}, got no probe",
                example.join(" → ")
            ));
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
    mut check: impl FnMut(&[String], &Session, &Event, Effect, &Session) -> Result<(), String>,
) -> Result<(), String> {
    let mut frontier = vec![(Vec::new(), root)];
    let mut parents = 1;
    let mut completed = 0;
    for depth in 1..=limit {
        let mut visited = 0;
        let mut next = Vec::new();
        let mut expected = 0;
        let mut probes = 0;
        let mut recorded = 0;
        for (prefix, parent) in frontier {
            let (width, variants) = requests(&parent);
            if variants.len() != width {
                return Err(format!(
                    "incomplete coverage at depth {depth} after [{}]: expected {width} requests, got {}",
                    prefix.join(" → "),
                    variants.len()
                ));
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
                    ));
                }

                let mut path = prefix.clone();
                path.push(label.clone());
                let trace = |reason: String| format!("{}: {reason}", path.join(" → "));
                let (effect, branch) = probe(&parent, run, event).map_err(trace)?;
                check(&path, &parent, event, effect, &branch).map_err(trace)?;
                probes += 1;
                if effect == Effect::Recorded {
                    recorded += 1;
                    if depth < limit {
                        next.push((path, branch));
                    }
                }
            }
        }

        if visited != parents {
            return Err(format!(
                "incomplete coverage at depth {depth}: expected {parents} histories, got {}",
                visited
            ));
        }
        if probes != expected {
            return Err(format!(
                "incomplete coverage at depth {depth}: expected {expected} probes, got {probes}"
            ));
        }
        frontier = next;
        parents = recorded;
        completed += 1;
    }
    if completed != limit {
        return Err(format!(
            "incomplete coverage: expected depth {limit}, got {completed}"
        ));
    }
    Ok(())
}
