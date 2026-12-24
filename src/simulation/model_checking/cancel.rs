use super::{Effect, Examples, begin, explore, original, probe, starts};
use crate::app::{Edit, Event, Mode, Plan, Session};
use crate::message::Message;
use crate::simulation::{Reply, checks, site};

use Effect::{Recorded, Redundant, Rejected};
use std::collections::BTreeSet;

pub(in crate::simulation) const NAME: &str = "model-check-cancel";
const DEPTH: usize = 3;
const ADD: &str = "Add(J2)";
const FINISH: &str = "Finished(format)";
const REPORT: [&str; 2] = ["Cancel", FINISH];

pub(in crate::simulation) fn run(seed: u64) -> Result<Session, Message> {
    verify(&format!("{NAME}-{seed}")).map_err(|reason| {
        reason.within(format!(
            "checks local, Cancel, Add(J2) until recorded, Finished(format), Resume, depth {DEPTH} after Add(J1) → Begin → Admit(J1/format)"
        ))
    })
}

fn verify(run: &str) -> Result<Session, Message> {
    let catalog = checks().map_err(|_| "expected checks catalog, got fixture error")?;
    let initial = Session::new(Plan::empty("/simulation".into(), None, &catalog));
    let add = |s: &Session| {
        let edit = Edit::Manual {
            workflow: "checks".into(),
            input: Vec::new(),
            after: Default::default(),
        };
        s.plan
            .propose(&s.state, &catalog, edit)
            .map(|p| Box::new(p.plan))
            .map_err(|_| "expected compiled checks job, got fixture error")
    };
    let first = Event::Revise {
        revision: 0,
        plan: add(&initial)?,
    };
    let (effect, queued) = probe(&initial, run, &first)?;
    if effect != Recorded || queued.state.begun() {
        return Err(format!("expected queued J1, got {effect:?} or unexpected start").into());
    }

    let started = begin(&queued, run)?;
    let action = original(&started, "J1/format")?;
    let id = &action.attempt_id;
    let admit = Event::Admit {
        attempt_id: id.clone(),
        site: site(&started.plan, action),
    };
    let (effect, root) = probe(&started, run, &admit)?;
    if effect != Recorded || root.state.pending(id) || !root.state.running().eq([id]) {
        return Err(format!(
            "expected only admitted {id}, got {effect:?} or different reservations"
        )
        .into());
    }

    // Freeze the compiled edit, but submit it against each parent's current cursor.
    let second = add(&root)?;
    if !second.queue.as_ref().is_some_and(|q| {
        q.jobs
            .iter()
            .map(|job| job.job_id.as_str())
            .eq(["J1", "J2"])
    }) {
        return Err("expected J1 and J2 in the compiled plan, got different jobs".into());
    }
    let prefix = root.history.len();
    let finish = Reply {
        exit: 1,
        ..Default::default()
    }
    .event(id, false);
    let mut examples = Examples {
        required: vec![
            (&[ADD, "Cancel"], Recorded),
            (&[ADD, "Cancel", FINISH], Recorded),
            (&["Cancel", ADD], Rejected),
            (&REPORT, Recorded),
            (&["Cancel", FINISH, "Resume"], Redundant),
            (&["Cancel", FINISH, ADD], Rejected),
            (&["Cancel", FINISH, FINISH], Rejected),
            (&["Cancel", FINISH, "Cancel"], Redundant),
        ],
        report: &REPORT,
        saved: None,
    };
    explore(
        root,
        run,
        DEPTH,
        |parent| {
            let added = parent
                .history
                .iter()
                .skip(prefix)
                .any(|r| matches!(r.event, Event::Revise { .. }));
            let mut requests = vec![("Cancel".into(), Event::Cancel)];
            if !added {
                requests.push((
                    ADD.into(),
                    Event::Revise {
                        revision: parent.history.len(),
                        plan: second.clone(),
                    },
                ));
            }
            requests.push((FINISH.into(), finish.clone()));
            requests.push(("Resume".into(), Event::Resume));
            (if added { 3 } else { 4 }, requests)
        },
        |path, parent, event, effect, branch| {
            check(parent, event, effect, branch, id)?;
            examples.observe(path, effect, branch)?;
            Ok(())
        },
    )?;
    examples.finish(run)
}

fn check(
    parent: &Session,
    event: &Event,
    effect: Effect,
    branch: &Session,
    id: &str,
) -> Result<(), Message> {
    let violation =
        |reason: &str| Message::from(format!("INV-017: {reason} (J1, J2, {id}, {effect:?})"));
    let Some(cancel) = branch.history.iter().position(|r| r.event == Event::Cancel) else {
        if matches!(event, Event::Cancel | Event::Revise { .. }) && effect != Recorded {
            return Err(violation(
                "expected a recorded command before cancellation, got no change",
            ));
        }
        return Ok(());
    };

    if branch.plan != parent.plan || matches!(event, Event::Revise { .. }) && effect != Rejected {
        return Err(violation("expected frozen queue after Cancel, got an edit"));
    }
    if parent.closed() && effect == Recorded {
        return Err(violation("expected final cancellation, got a new record"));
    }
    if branch.state.mode() != Mode::Abandon
        || !branch.state.requests().is_empty()
        || !branch.state.withdrawals().is_empty()
        || branch.history[cancel..]
            .iter()
            .flat_map(starts)
            .next()
            .is_some()
    {
        return Err(violation(
            "expected cancellation without new work or questions, got active decisions",
        ));
    }

    let released = branch.history.iter().any(|r| {
        matches!(
            &r.event, Event::Finished {attempt_id, diagnostics, ..}
                if attempt_id == id && diagnostics.group_stopped == Some(true)
        )
    });
    if matches!(event, Event::Finished { .. }) && !released {
        return Err(violation(
            "expected release of format, got no recorded confirmation",
        ));
    }
    let reserved: BTreeSet<_> = branch.history[..cancel]
        .iter()
        .flat_map(starts)
        .map(|a| &a.attempt_id)
        .filter(|attempt| !released || *attempt != id)
        .collect();
    let running = branch.state.running().collect::<BTreeSet<_>>();
    if running != reserved
        || running.iter().any(|id| !branch.state.withdrawn(id))
        || branch.closed() != reserved.is_empty()
        || (branch.exit_code() == 4) != reserved.is_empty()
    {
        return Err(violation(&format!(
            "expected cancellation only after release, revoked reservations {reserved:?}, got exit {} and reservations {running:?}",
            branch.exit_code(),
        )));
    }
    Ok(())
}
