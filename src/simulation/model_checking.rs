pub(super) mod admission;

use super::Memory;
use crate::app::{Error, Event, Session, Storage};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Effect {
    Recorded,
    Rejected,
    Redundant,
}

fn probe(
    parent: &Session,
    run: &str,
    event: &Event,
    time: u64,
) -> Result<(Effect, Session), String> {
    let mut db = Memory::snapshot(parent);
    let mut branch = db
        .read(run)
        .map_err(|_| "expected parent replay, got a replay error")?;
    let result = branch.apply(&mut db.journal(), run, event.clone(), time);
    let effect = match result {
        Ok(()) if branch.history.len() > parent.history.len() => Effect::Recorded,
        Ok(()) => Effect::Redundant,
        Err(Error::Request(_)) => Effect::Rejected,
        Err(Error::Storage(_)) => return Err("expected in-memory commit, got storage error".into()),
        Err(_) => return Err("expected a decision, got application error".into()),
    };

    if db.records != branch.history
        || db.receipts != branch.receipts
        || branch.plan != parent.plan
        || !branch.history.starts_with(&parent.history)
    {
        return Err("expected original plan and journal prefix, got inconsistent branch".into());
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
    let (effect, session) = probe(initial, run, &Event::Begin { run_id: run.into() }, 0)?;
    if effect != Effect::Recorded {
        return Err(format!("expected Begin at 0 ms, got {effect:?}"));
    }
    Ok(session)
}

// Breadth first, preserving request order within each prefix. Equal states
// reached by different histories must still have separate continuations.
fn explore(
    root: Session,
    run: &str,
    requests: &[(&str, Event)],
    limit: usize,
    mut check: impl FnMut(&[&str], Effect, &Session) -> Result<(), String>,
) -> Result<(), String> {
    for (i, (label, event)) in requests.iter().enumerate() {
        if requests[..i]
            .iter()
            .any(|(name, input)| name == label || input == event)
        {
            return Err(format!(
                "incomplete coverage: expected distinct requests, got duplicate {label}"
            ));
        }
    }

    let mut frontier = vec![(Vec::new(), root)];
    let mut parents = 1;
    let mut completed = 0;
    for depth in 1..=limit {
        let mut next = Vec::new();
        let mut records = 0;
        let mut rejected = 0;
        let mut redundant = 0;

        for (prefix, parent) in frontier {
            for (label, event) in requests {
                let mut path = prefix.clone();
                path.push(*label);
                let trace = |reason: String| format!("{}: {reason}", path.join(" → "));
                let (effect, branch) = probe(&parent, run, event, depth as u64).map_err(trace)?;
                check(&path, effect, &branch).map_err(trace)?;

                match effect {
                    Effect::Recorded => {
                        records += 1;
                        if depth < limit {
                            next.push((path, branch));
                        }
                    }
                    Effect::Rejected => rejected += 1,
                    Effect::Redundant => redundant += 1,
                }
            }
        }

        let probes = records + rejected + redundant;
        let expected = parents * requests.len();
        if probes != expected {
            return Err(format!(
                "incomplete coverage at depth {depth}: expected {expected} probes, got {probes}"
            ));
        }
        frontier = next;
        parents = records;
        completed += 1;
    }
    if completed != limit {
        return Err(format!(
            "incomplete coverage: expected depth {limit}, got {completed}"
        ));
    }
    Ok(())
}
