use super::{Effect, Examples, Frontier, begin, explore, probe, starts};
use crate::app::{
    Action, Answer, Catalog, Diagnostics, Edit, Event, Fact, Material, Mode, Names, Operation,
    Outcome, Phase, Phase::*, Plan, ProgramStart, RequestKind, Session, Status, Target, WaitKind,
    steps::Attempt,
};
use crate::message::Message;
use crate::simulation::{
    accepted,
    queue::{self, ensure},
    site,
};
use Effect::{Recorded, Redundant, Rejected, Stale};

pub(in crate::simulation) const NAME: &str = "model-check-delivery";
const BASE: &str = "initial";
const DELIVERY: &str = "J1/deliver";
const JOBS: [&str; 2] = ["J1", "J2"];

fn admit(s: &Session, a: &Action) -> Event {
    Event::Admit {
        attempt_id: a.attempt_id.clone(),
        site: site(&s.plan, a),
    }
}

fn record(s: &Session, run: &str, event: Event) -> Result<Session, Message> {
    let (effect, branch) = probe(s, run, &event)?;
    if effect != Effect::Recorded {
        return Err(format!(
            "at {} ms expected Recorded, got {effect:?}",
            s.history.len()
        )
        .into());
    }
    Ok(branch)
}

type Last<'a> = Option<(&'a str, Phase)>;

// Admit and finish the reservations of one job in turn. The given phase of a
// step stays admitted. The other job keeps its slot and its reservation.
fn work(mut s: Session, run: &str, job: &str, until: Last) -> Result<Session, Message> {
    let order = |s: &Session| s.summary(run, true, s.time()).order;
    let mut completed = Vec::new();
    loop {
        let Some(a) = s.state.reservations().find(|a| a.job_id == job).cloned() else {
            ensure(until.is_none(), &format!("{job} did not reach {until:?}"))?;
            return Ok(s);
        };
        let phase = a.work.as_ref().unwrap().phase;
        let context = |e: Message| e.within(format!("{} {phase:?}", a.attempt_id));
        let step = (a.node_id.clone(), phase);
        if completed.contains(&step) {
            return Err(context("unexpected repeat during preparation".into()));
        }
        completed.push(step);
        let live = record(&s, run, admit(&s, &a)).map_err(context)?;
        if until.is_some_and(|(node, last)| last == phase && a.node_id == format!("{job}/{node}")) {
            return Ok(live);
        }
        let before = order(&s);
        s = record(&live, run, queue::success(&live, &a)).map_err(context)?;
        for prefix in [&live, &s] {
            let accepted = order(prefix);
            if accepted != before && phase != CheckTarget {
                return Err(context("unexpected acceptance during preparation".into()));
            }
            let accepted: Vec<_> = accepted.iter().map(String::as_str).collect();
            queue::deliveries(prefix, &accepted).map_err(context)?;
            if let Some(q) = prefix
                .state
                .requests()
                .values()
                .find(|q| q.node_id != "J1/approve")
            {
                let early = format!("unexpected early question {}", q.request_id);
                return Err(context(early.into()));
            }
        }
    }
}

// Both slots confirm the checked copies that make their jobs ready.
fn prepare(run: &str) -> Result<Session, Message> {
    let mut s = begin(&queue::delivery_queue(run)?, run)?;
    let q = s.plan.queue.as_ref().unwrap();
    ensure(
        s.plan.execution.max_parallel == 2
            && q.jobs
                .iter()
                .map(|j| (j.job_id.as_str(), j.workflow.as_str()))
                .eq([("J1", "implement-heavy"), ("J2", "implement")])
            && q.jobs
                .iter()
                .all(|j| j.generation == 0 && j.after.is_empty())
            && q.editions["J1"].owner_criteria == [3, 7]
            && q.git().base == BASE
            && s.state.reservations().count() == 2,
        "expected two independent assignments at generation 0, J1 has the priority",
    )?;
    for job in JOBS {
        s = work(s, run, job, Some(("verify", AcceptCopy)))?;
    }
    ensure(
        s.state.running().count() == 2 && queue::integrations(&s)?.is_empty(),
        "expected both checked commits in progress and a free integration",
    )?;
    Ok(s)
}

fn commit<'a>(s: &'a Session, job: &str) -> &'a Action {
    s.state
        .latest(&format!("{job}/verify"))
        .expect("prepared commit")
}

// The step makes a commit first and confirms its checked copy last. The
// material belongs to the confirmation.
fn checked<'a>(s: &'a Session, job: &str) -> Result<&'a Material, Message> {
    let action = commit(s, job);
    let node = &action.node_id;
    let material = match s.state.status(node) {
        Some(Status::Succeeded { outputs }) => outputs.get("commit"),
        _ => None,
    };
    let recorded = |m: &Material| {
        let record = &s.history[m.version as usize - 1];
        matches!(&record.event, Event::Finished { attempt_id, outcome: Outcome::Completed { .. }, .. }
            if attempt_id == &action.attempt_id)
            && record.changes.get(node) == s.state.status(node)
    };
    material
        .filter(|m| {
            let w = action.work.as_ref().unwrap();
            w.phase == AcceptCopy
                && m.value == w.candidate
                && m.source == format!("{node}.commit")
                && m.attempt_id.as_ref() == Some(&action.attempt_id)
                && recorded(m)
        })
        .ok_or_else(|| format!("INV-022: {node}.commit without its confirmation").into())
}

// The two jobs in the order in which their integrations begin.
struct Order {
    jobs: [&'static str; 2],
    candidate: Material,
    neighbor: Material,
}

impl Order {
    fn read(s: &Session, jobs: [&'static str; 2]) -> Result<Self, Message> {
        let [first, second] = jobs;
        let candidate = match s.state.status(&format!("{first}/candidate")) {
            Some(Status::Succeeded { outputs }) => outputs["commit"].clone(),
            _ => return Err("missing confirmed candidate".into()),
        };
        Ok(Self {
            jobs,
            candidate,
            neighbor: checked(s, second)?.clone(),
        })
    }

    fn delivery(&self) -> String {
        format!("{}/deliver", self.jobs[0])
    }
}

struct Evidence {
    graph: String,
    order: Order,
}

fn completed<'a>(
    attempts: &'a [Attempt<'a>],
    node: &str,
    phase: Phase,
) -> Result<&'a Attempt<'a>, Message> {
    let mut matching = attempts.iter().filter(|a| {
        a.action.node_id == node && a.action.work.as_ref().is_some_and(|w| w.phase == phase)
    });
    let a = matching
        .next()
        .ok_or_else(|| format!("expected {node} {phase:?}, got no assignment"))?;
    if matching.next().is_some()
        || a.site.is_none()
        || a.result.is_none_or(|r| {
            r.diagnostics.group_stopped != Some(true)
                || !matches!(
                    r.outcome,
                    Outcome::Completed { .. }
                        | Outcome::Fact {
                            fact: Fact::Candidate { .. }
                        }
                )
        })
    {
        return Err(format!(
            "expected one admitted success for {phase:?}, got inconsistent {}",
            a.action.attempt_id
        )
        .into());
    }
    Ok(a)
}

fn copy_check(
    s: &Session,
    attempts: &[Attempt],
    node: &str,
    material: &Material,
    port: &str,
) -> Result<u64, Message> {
    let copy = completed(attempts, node, Copy)?;
    let check = completed(attempts, node, Execute)?;
    let confirm = completed(attempts, node, AcceptCopy)?;
    let slot = &copy.action.work.as_ref().unwrap().slot;
    let review = port == "subject";
    let result = check.result.unwrap();
    let confirmed = confirm.result.unwrap();
    if copy.start < material.version - 1
        || copy.end() > Some(check.start)
        || check.end() > Some(confirm.start)
        || [copy, check, confirm].iter().any(|a| {
            let w = a.action.work.as_ref().unwrap();
            a.action.inputs.get(port) != Some(material)
                || &w.slot != slot
                || &material.value != if review { &w.tree } else { &w.base }
        })
        || check.action.assignment.operation
            != s.plan.definitions[&s.plan.nodes[node].uses].operation
        || !matches!(result.outcome, Outcome::Completed { outputs, .. }
            if !review || outputs.get("accepted").is_some_and(|v| v == true))
        || !matches!(confirmed.record.changes.get(node), Some(Status::Succeeded { outputs })
            if !review || outputs.get("accepted").is_some_and(|v| v.value == true))
        || s.state.status(node) != confirmed.record.changes.get(node)
    {
        return Err(format!(
            "expected confirmed {node} on {} v{}, got inconsistent {} / {}",
            material.source, material.version, check.action.attempt_id, confirm.action.attempt_id
        )
        .into());
    }
    Ok(confirmed.record.time)
}

// All continuations share this immutable prefix. Check actual inputs and
// receipts once, before trusting the candidate in either approval.
fn evidence(s: &Session) -> Result<Evidence, Message> {
    let attempts = s.attempts();
    let snapshot = completed(&attempts, "J1/snapshot", Capture)?;
    let tree = accepted(s, snapshot.action, "tree")?;
    let commit = completed(&attempts, "J1/verify", Commit)?;
    for node in ["J1/architecture", "J1/performance"] {
        ensure(
            copy_check(s, &attempts, node, tree, "subject")? <= commit.start,
            "Commit issued before confirmed review",
        )?;
    }

    let copy = completed(&attempts, "J1/verify", Copy)?;
    let verify = completed(&attempts, "J1/verify", Verify)?;
    let clean = completed(&attempts, "J1/verify", AcceptCopy)?;
    let source = checked(s, "J1")?;
    let integration = completed(&attempts, "J1/candidate", Integrate)?;
    let Outcome::Fact {
        fact: Fact::Candidate { commit: sha, .. },
    } = integration.result.unwrap().outcome
    else {
        return Err("expected direct candidate fact".into());
    };
    let confirm = completed(&attempts, "J1/candidate", Confirm)?;
    let id = &confirm.action.attempt_id;
    let pair = format!("J1/candidate {BASE} → {sha} {id}");
    let candidate = s
        .state
        .status("J1/candidate")
        .and_then(|status| match status {
            Status::Succeeded { outputs } => outputs.get("commit"),
            _ => None,
        })
        .ok_or("missing confirmed candidate")?;
    let confirmation = confirm.result.unwrap().record;
    let queue = s.plan.queue.as_ref().unwrap();
    let argv = &queue.settings.as_ref().unwrap().git.verify;
    let place = |a: &Attempt| a.site.unwrap().workspace.clone();
    let action = verify.action;
    if !matches!(&action.assignment.operation, Operation::Command { argv: actual } if actual == argv)
        || place(commit) != place(snapshot)
        || place(copy) == place(commit)
        || [verify, clean].iter().any(|a| place(a) != place(copy))
        || attempts.iter().any(|a| {
            a.action.node_id == "J1/candidate"
                && a.action.work.as_ref().is_some_and(|w| w.phase == Recheck)
        })
    {
        return Err(format!(
            "{pair}: expected the only git.verify in the clean copy of {}, got {} in {}",
            copy.action.attempt_id,
            action.attempt_id,
            place(verify)
        )
        .into());
    }
    if confirm.site.unwrap().workspace != integration.site.unwrap().workspace
        || verify.action.inputs.get("subject") != Some(tree)
        || commit.action.work.as_ref().unwrap().tree != tree.value
        || commit.end() > Some(copy.start)
        || copy.end() > Some(verify.start)
        || verify.end() > Some(clean.start)
        || clean.end() > Some(integration.start)
        || [copy, verify, clean].iter().any(|a| {
            let w = a.action.work.as_ref().unwrap();
            w.base != *sha || w.candidate != *sha || w.target != BASE
        })
        || source.value != *sha
        || integration.end() > Some(confirm.start)
        || [integration, confirm].iter().any(|a| {
            let w = a.action.work.as_ref().unwrap();
            a.action.job_id != "J1"
                || a.action.inputs.get("source") != Some(source)
                || w.target != BASE
                || w.source != source.value
                || w.phase != Integrate && w.candidate != *sha
        })
        || candidate.value != *sha
        || candidate.source != "J1/candidate.commit"
        || candidate.attempt_id.as_ref() != Some(id)
        || candidate.version != confirmation.time + 1
        || confirmation.changes.get("J1/candidate") != s.state.status("J1/candidate")
    {
        return Err(format!(
            "{pair}: expected a verified commit taken without a merge, got inconsistent evidence"
        )
        .into());
    }
    copy_check(s, &attempts, "J1/audit", candidate, "commit")?;
    let g = s.state.requests().values().next().ok_or("missing G")?;
    let revision = format!(
        "{id}:{}:{} {BASE},{sha}",
        candidate.source, candidate.version
    );
    ensure(
        g.job_id == "J1"
            && g.node_id == "J1/approve"
            && g.inputs.get("subject") == Some(candidate)
            && matches!(&g.kind, RequestKind::Approval { revision: r, retry: false, .. } if r == &revision),
        &format!(
            "{pair}: expected G on {revision}, got inconsistent {}",
            g.request_id
        ),
    )?;
    let neighbor = completed(&attempts, "J2/verify", AcceptCopy)?;
    let other = completed(&attempts, "J2/verify", Verify)?;
    ensure(
        other.end() <= Some(neighbor.start)
            && neighbor.end() > clean.end()
            && neighbor.end() < confirm.end()
            && neighbor.action.work.as_ref().unwrap().target == BASE
            && queue::integrations(s)? == ["J1"],
        "expected J2 verified on A while J1 is integrated",
    )?;
    Ok(Evidence {
        graph: g.request_id.clone(),
        order: Order::read(s, JOBS)?,
    })
}

fn approved(s: &Session, id: &str) -> bool {
    s.history.iter().any(|r| {
        matches!(&r.event, Event::Answer {request_id, answer: Answer::Approve} if request_id == id)
    })
}

fn criteria(s: &Session) -> Option<&str> {
    s.step(DELIVERY)
        .questions
        .into_iter()
        .find(|q| !q.retry)
        .map(|q| q.id.as_str())
}

fn gates(s: &Session, proof: &Evidence) -> Result<(), Message> {
    let b = &proof.order.candidate;
    let graph = approved(s, &proof.graph);
    let open = |id: &str| {
        !s.history.iter().any(|r| match &r.event {
            Event::Cancel => true,
            Event::Answer { request_id, .. } => request_id == id,
            _ => false,
        })
    };
    if !matches!(s.state.status("J1/candidate"), Some(Status::Succeeded { outputs })
        if outputs.get("commit") == Some(b))
        || open(&proof.graph) != s.state.requests().contains_key(&proof.graph)
    {
        return Err("expected stable candidate and G until answer or cancellation".into());
    }
    let questions = s.step(DELIVERY).questions;
    let docs = delivery(s, CheckCriteria);
    let checked = docs.and_then(|a| {
        s.history.iter().position(|r| {
            matches!(&r.event, Event::Finished {
                attempt_id, outcome: Outcome::Completed { .. }, ..
            } if attempt_id == &a.attempt_id)
        })
    });
    let decisions: Vec<_> = questions.into_iter().filter(|q| !q.retry).collect();
    if docs.is_some() && !graph || decisions.len() != usize::from(checked.is_some()) {
        let ids: Vec<_> = decisions.iter().map(|q| &q.id).collect();
        return Err(format!(
            "expected one K only after G and successful CheckCriteria, got G approved={graph}, CheckCriteria {:?} completed at {checked:?}, K {ids:?}",
            docs.map(|a| &a.attempt_id)
        ).into());
    }
    let decision = decisions.first();
    if let Some(q) = decision {
        let sha = b.value.as_str().unwrap();
        let revision = format!("J1/0/010,{BASE},{sha}");
        if q.id == proof.graph
            || Some(q.index) != checked
            || q.attempt.as_ref() != docs.map(|a| &a.attempt_id)
            || !matches!(&q.approval, Some((name, r)) if name == "accept-criteria" && r == &revision)
            || !q.message.english().contains("[3, 7]")
            || q.closed.is_none() != open(&q.id)
            || open(&q.id) != s.state.requests().contains_key(&q.id)
            || q.closed.is_none()
                && !s.state.requests().get(&q.id).is_some_and(|k| {
                    k.job_id == "J1"
                        && k.node_id == DELIVERY
                        && k.inputs.get("candidate") == Some(b)
                })
        {
            return Err(
                format!("expected K on {revision} [3, 7], got inconsistent {}", q.id).into(),
            );
        }
    }

    let consent = decision.is_some_and(|q| approved(s, &q.id));
    for a in s
        .history
        .iter()
        .flat_map(starts)
        .filter(|a| a.node_id == DELIVERY)
    {
        let w = a.work.as_ref().unwrap();
        if a.job_id != "J1"
            || w.target != BASE
            || w.candidate != b.value
            || a.inputs.get("candidate") != Some(b)
            || !graph
            || w.phase == CheckTarget && !consent
        {
            return Err(format!(
                "expected G, documents and K before CheckTarget, got {:?} {} (G={graph}, K={consent})",
                w.phase, a.attempt_id
            ).into());
        }
    }
    Ok(())
}

fn assigned<'a>(s: &'a Session, node: &str, phase: Phase) -> Option<&'a Action> {
    s.history
        .iter()
        .flat_map(starts)
        .find(|a| a.node_id == node && a.work.as_ref().is_some_and(|w| w.phase == phase))
}

fn delivery(s: &Session, phase: Phase) -> Option<&Action> {
    assigned(s, DELIVERY, phase)
}

fn admitted(s: &Session, id: &str) -> bool {
    s.history
        .iter()
        .any(|r| matches!(&r.event, Event::Admit { attempt_id, .. } if attempt_id == id))
}

fn check_request(
    parent: &Session,
    event: &Event,
    effect: Effect,
    revoked: bool,
    node: &str,
) -> Result<(), Message> {
    let mode = parent.state.mode();
    let expected = match event {
        Event::Answer { request_id, answer } => {
            let prior = parent.history.iter().find_map(|r| match &r.event {
                Event::Answer {
                    request_id: key,
                    answer,
                } if key == request_id => Some(answer),
                _ => None,
            });
            match prior {
                Some(old) if old == answer => Redundant,
                Some(_) => Stale,
                None if !parent.state.requests().contains_key(request_id) => Stale,
                None if matches!(answer, Answer::Text(_)) => Rejected,
                None => Recorded,
            }
        }
        Event::Pause if mode != Mode::Normal => Redundant,
        Event::Stop if matches!(mode, Mode::Stopped | Mode::Abandon) => Redundant,
        Event::Resume | Event::Cancel if mode == Mode::Abandon => Redundant,
        Event::Wake if parent.closed() => Rejected,
        Event::Admit { attempt_id, .. } if revoked || admitted(parent, attempt_id) => Rejected,
        Event::Finished { attempt_id, .. }
            if !admitted(parent, attempt_id) || parent.state.receipt(attempt_id).is_some() =>
        {
            Rejected
        }
        // First evidence and late success of an active attempt must be recorded.
        // Repeated or withdrawn evidence must preserve the decision either way.
        Event::Reconciled {
            attempt_id,
            outcome,
            ..
        } if parent.state.receipt(attempt_id).is_some()
            && (revoked
                || matches!(outcome, Outcome::Unknown { .. })
                || matches!(parent.state.status(node), Some(Status::Succeeded { .. }))) =>
        {
            return Ok(());
        }
        _ => Recorded,
    };
    if expected != effect {
        return Err(format!("expected {expected:?}, got {effect:?}").into());
    }
    Ok(())
}

// Unknown already confirms release. A later Stop cannot withdraw that attempt.
fn revoked(parent: &Session, id: &str) -> bool {
    parent.history.iter().any(|r| r.event == Event::Cancel)
        || parent
            .history
            .iter()
            .take_while(
                |r| !matches!(&r.event, Event::Reconciled { attempt_id, .. } if attempt_id == id),
            )
            .any(|r| r.event == Event::Stop)
}

// The attempt of the target check, once it is dispatched.
fn target(s: &Session, node: &str) -> String {
    assigned(s, node, CheckTarget).map_or_else(String::new, |a| a.attempt_id.clone())
}

fn suspended(s: &Session) -> bool {
    s.history
        .iter()
        .rev()
        .find_map(|r| match r.event {
            Event::Pause | Event::Stop | Event::Cancel => Some(true),
            Event::Resume => Some(false),
            _ => None,
        })
        .unwrap_or(false)
}

// A job is ready once its checked commit is recorded. The next permitted dispatch
// takes the ready job with the higher priority, and nobody displaces it.
fn selection(parent: &Session, event: &Event, effect: Effect, s: &Session) -> Result<(), Message> {
    check_request(parent, event, effect, false, DELIVERY)?;
    if effect != Recorded {
        return Ok(());
    }
    let ready = |job: &&str| {
        let id = &commit(s, job).attempt_id;
        s.state.receipt(id).is_some()
    };
    let paused = suspended(s);
    let before = queue::integrations(parent)?;
    let mut expected = before.clone();
    if before.is_empty() && !paused && matches!(event, Event::Finished { .. } | Event::Wake) {
        expected.extend(JOBS.iter().find(|job| ready(job)).map(|j| j.to_string()));
    }
    let actual = queue::integrations(s)?;
    if actual != expected {
        return Err(format!("INV-028: expected integrations {expected:?}, got {actual:?}").into());
    }
    queue::deliveries(s, &[])?;

    let cancelled = s.history.iter().any(|r| r.event == Event::Cancel);
    if let Some(holder) = actual.first()
        && !cancelled
        && let Some(other) = JOBS.iter().find(|job| *job != holder && ready(job))
    {
        let node = format!("{other}/candidate");
        let summary = s.summary("run", true, s.time());
        let reason = &summary.waits[&node][0];
        ensure(
            s.state.status(&node) == Some(&Status::Waiting)
                && reason.kind == WaitKind::Barrier
                && reason.node_id.as_deref() == Some(format!("{holder}/deliver").as_str()),
            &format!("INV-028: {node} does not wait for the integration of {holder}"),
        )?;
    }
    Ok(())
}

fn check(
    parent: &Session,
    event: &Event,
    effect: Effect,
    s: &Session,
    proof: &Evidence,
) -> Result<(), Message> {
    let withdrawn = revoked(parent, &target(parent, DELIVERY));
    check_request(parent, event, effect, withdrawn, DELIVERY)?;
    if effect != Recorded {
        return Ok(());
    }
    gates(s, proof).map_err(|e| format!("INV-027: {}", e.english()))?;
    let record = s.history.last().unwrap();
    let paused = suspended(s);
    ensure(
        s.state.paused() == paused,
        "INV-027: unexpected pause or resumption",
    )?;
    let wake = *event == Event::Wake && !paused;
    let consent = criteria(parent).is_some_and(|k| approved(parent, k));
    let issue = wake && consent && delivery(parent, CheckTarget).is_none();
    let targets: Vec<_> = starts(record)
        .filter(|a| a.work.as_ref().is_some_and(|w| w.phase == CheckTarget))
        .map(|a| &a.attempt_id)
        .collect();
    if targets.len() != usize::from(issue) || targets.iter().any(|id| !s.state.pending(id)) {
        return Err(
            format!("INV-027: expected CheckTarget reservation={issue}, got {targets:?}").into(),
        );
    }
    if let Event::Admit { attempt_id, .. } = event
        && (s.state.pending(attempt_id) || !s.state.running().any(|id| id == attempt_id))
    {
        return Err(format!(
            "INV-027: expected live {attempt_id} after Admit, got no active admission"
        )
        .into());
    }
    acceptance(parent, event, s, &proof.order.delivery(), consent)?;
    continuity(parent, s, &proof.order)
}

fn accepts(s: &Session, node: &str) -> bool {
    matches!(s.state.status(node), Some(Status::Succeeded { .. }))
}

// Only a live successful check of the target accepts the pair.
fn acceptance(
    parent: &Session,
    event: &Event,
    s: &Session,
    node: &str,
    consent: bool,
) -> Result<(), Message> {
    let success = match event {
        Event::Finished {
            attempt_id,
            outcome: Outcome::Completed { .. },
            ..
        }
        | Event::Reconciled {
            attempt_id,
            outcome: Outcome::Completed { .. },
            ..
        } => Some(attempt_id),
        _ => None,
    };
    let accept = !accepts(parent, node)
        && !revoked(parent, &target(parent, node))
        && consent
        && assigned(parent, node, CheckTarget)
            .is_some_and(|a| success == Some(&a.attempt_id) && admitted(parent, &a.attempt_id));
    let changes = &s.history.last().unwrap().changes;
    if matches!(changes.get(node), Some(Status::Succeeded { .. })) != accept
        || accepts(s, node) != (accepts(parent, node) || accept)
    {
        return Err(format!(
            "INV-027: expected acceptance={accept} of {node}, got inconsistent decision on {success:?}"
        )
        .into());
    }
    Ok(())
}

fn continuity(parent: &Session, s: &Session, order: &Order) -> Result<(), Message> {
    let [_, second] = order.jobs;
    let accepted = accepts(s, &order.delivery());
    queue::deliveries(s, &order.jobs[..usize::from(accepted)])?;
    ensure(
        !s.closed() || s.history.iter().any(|r| r.event == Event::Cancel),
        "INV-028: expected an open run with the second job, got premature closure",
    )?;
    let node = format!("{second}/candidate");
    let last = s.history.last().unwrap();
    let issue = accepted
        && !s.state.paused()
        && matches!(last.event, Event::Wake | Event::Finished { .. })
        && parent.state.latest(&node).is_none();
    let mut integrations =
        starts(last).filter(|a| a.work.as_ref().is_some_and(|w| w.phase == Integrate));
    let actual = integrations.next();
    if actual.is_some() != issue
        || integrations.next().is_some()
        || actual.is_some_and(|a| {
            let w = a.work.as_ref().unwrap();
            a.job_id != second
                || a.node_id != node
                || a.inputs.get("source") != Some(&order.neighbor)
                || w.source != order.neighbor.value
                || w.base != BASE
                || w.target != order.candidate.value
                || !s.state.pending(&a.attempt_id)
        })
    {
        return Err(format!(
            "INV-028: expected {second} Integrate issue={issue}, base {BASE}, target {}, got {:?}",
            order.candidate.value,
            actual.map(|a| (&a.attempt_id, &a.work.as_ref().unwrap().target))
        )
        .into());
    }
    Ok(())
}

fn answer(id: &str, answer: Answer) -> Event {
    Event::Answer {
        request_id: id.into(),
        answer,
    }
}

fn advance(s: &mut Session, run: &str, proof: &Evidence, event: Event) -> Result<(), Message> {
    let next = record(s, run, event.clone())?;
    check(s, &event, Effect::Recorded, &next, proof)?;
    *s = next;
    Ok(())
}

fn reserve(
    s: &mut Session,
    run: &str,
    proof: &Evidence,
    id: &str,
    phase: Phase,
) -> Result<Action, Message> {
    advance(s, run, proof, answer(id, Answer::Approve))?;
    advance(s, run, proof, Event::Wake)?;
    let a = delivery(s, phase)
        .ok_or_else(|| format!("expected {phase:?} after {id}, got no assignment"))?
        .clone();
    advance(s, run, proof, admit(s, &a))?;
    Ok(a)
}

const OPEN_K: &[&str] = &["Approve(G)", "Wake", "Admit", "Finished"];
const ISSUE: &[&str] = &["Approve(K)", "Wake"];
const UNKNOWN: &str = "Reconciled(Unknown)";
const SUCCESS: &str = "Reconciled(Success)";
const REPORT: &[&str] = &[UNKNOWN, SUCCESS, "Wake"];

const FIRST: &str = "Finished(J1)";
const SECOND: &str = "Finished(J2)";

#[derive(Clone, Copy)]
enum Start {
    Checks,
    Ready,
    Reverse,
    Graph,
    Criteria,
    Target,
}

impl Start {
    fn examples(self) -> Examples<'static> {
        let (required, report) = match self {
            Self::Checks => (
                vec![
                    (&[FIRST, SECOND][..], Recorded),
                    (&[SECOND, FIRST], Recorded),
                    (&[FIRST, FIRST], Rejected),
                    (&["Pause", SECOND, "Resume", FIRST], Recorded),
                ],
                &[SECOND, FIRST][..],
            ),
            Self::Ready => (
                vec![
                    (&["Resume", "Wake"][..], Recorded),
                    (&["Wake", "Resume", "Wake"], Recorded),
                    (&["Stop", "Resume", "Wake"], Recorded),
                ],
                &["Resume", "Wake"][..],
            ),
            Self::Graph => (
                vec![
                    (OPEN_K, Recorded),
                    (&["Reject(G)", "Wake"], Recorded),
                    (&["Approve(G)", "Wake", "Finished"], Rejected),
                ],
                OPEN_K,
            ),
            Self::Criteria => (
                vec![
                    (ISSUE, Recorded),
                    (&["Approve(G)"], Redundant),
                    (&["Reject(G)"], Stale),
                    (&["Text(K)"], Rejected),
                    (&["Reject(K)", "Resume", "Wake"], Recorded),
                    (&["Pause", "Approve(K)", "Wake"], Recorded),
                ],
                ISSUE,
            ),
            Self::Reverse | Self::Target => (
                vec![
                    (REPORT, Recorded),
                    (&["Cancel", "Finished"], Recorded),
                    (&["Finished", "Cancel"], Recorded),
                    (&["Finished", SUCCESS], Recorded),
                    (&[UNKNOWN, "Stop", SUCCESS], Recorded),
                    (&["Stop", "Finished"], Recorded),
                    (&[SUCCESS, "Wake", SUCCESS], Recorded),
                ],
                REPORT,
            ),
        };
        Examples {
            required,
            report,
            saved: None,
        }
    }

    // Requests before the first candidate need no evidence about it.
    fn choices(self, s: &Session) -> (usize, Vec<(String, Event)>) {
        let mut requests: Vec<_> = [
            ("Pause", Event::Pause),
            ("Resume", Event::Resume),
            ("Wake", Event::Wake),
            ("Cancel", Event::Cancel),
        ]
        .map(|(name, event)| (name.to_owned(), event))
        .into();
        if matches!(self, Self::Ready) {
            requests.push(("Stop".into(), Event::Stop));
            return (5, requests);
        }
        for (job, name) in JOBS.into_iter().zip([FIRST, SECOND]) {
            requests.push((name.into(), queue::success(s, commit(s, job))));
        }
        (6, requests)
    }

    fn requests(self, s: &Session, proof: &Evidence) -> (usize, Vec<(String, Event)>) {
        let wake = ("Wake".into(), Event::Wake);
        let cancel = ("Cancel".into(), Event::Cancel);
        if matches!(self, Self::Reverse | Self::Target) {
            let job = if matches!(self, Self::Target) {
                "J1"
            } else {
                "J2"
            };
            let a = assigned(s, &format!("{job}/deliver"), CheckTarget).unwrap();
            let finished = queue::success(s, a);
            let Event::Finished {
                attempt_id,
                outcome,
                diagnostics,
            } = &finished
            else {
                unreachable!()
            };
            let reconcile = |outcome| Event::Reconciled {
                attempt_id: attempt_id.clone(),
                outcome,
                diagnostics: diagnostics.clone(),
            };
            let success = reconcile(outcome.clone());
            let unknown = reconcile(Outcome::Unknown {
                message: "result missing".into(),
            });
            return (
                6,
                vec![
                    ("Finished".into(), finished),
                    (SUCCESS.into(), success),
                    (UNKNOWN.into(), unknown),
                    ("Stop".into(), Event::Stop),
                    cancel,
                    wake,
                ],
            );
        }
        let mut requests = vec![
            ("Approve(G)".into(), answer(&proof.graph, Answer::Approve)),
            ("Reject(G)".into(), answer(&proof.graph, Answer::Reject)),
        ];
        if matches!(self, Self::Criteria) {
            let id = criteria(s).unwrap();
            requests.extend([
                ("Approve(K)".into(), answer(id, Answer::Approve)),
                ("Reject(K)".into(), answer(id, Answer::Reject)),
                ("Text(K)".into(), answer(id, Answer::Text("yes".into()))),
                wake,
                ("Pause".into(), Event::Pause),
                ("Resume".into(), Event::Resume),
                cancel,
            ]);
            return (9, requests);
        }
        requests.extend([wake, cancel]);
        if let Some(a) = delivery(s, CheckCriteria) {
            requests.push(("Admit".into(), admit(s, a)));
            requests.push(("Finished".into(), queue::success(s, a)));
        }
        (
            if s.state.latest(DELIVERY).is_some() {
                6
            } else {
                4
            },
            requests,
        )
    }
}

// Two jobs whose target checks are admitted together. At least one of them is
// independent, so the checks may finish in any order.
struct Pair {
    label: &'static str,
    root: Session,
    jobs: [&'static str; 2],
}

const PAIR_DEPTH: usize = 3;

impl Pair {
    fn open(run: &str, label: &'static str, workflows: &[&str]) -> Result<Self, Message> {
        let mut root = begin(&queue::independent::neighbors(run, workflows)?, run)?;
        let mut jobs = ["J1", "J2"];
        if workflows.len() == 3 {
            // The first integration moves the head, so the second one merges.
            root = work(root, run, "J1", None)?;
            jobs = ["J2", "J3"];
        }
        for job in jobs {
            root = work(root, run, job, Some(("deliver", CheckTarget)))?;
        }
        let pair = Self { label, root, jobs };
        ensure(
            pair.root.state.running().count() == 2
                && pair
                    .targets()
                    .iter()
                    .all(|a| admitted(&pair.root, &a.attempt_id)),
            "expected two admitted target checks",
        )?;
        Ok(pair)
    }

    fn targets(&self) -> [&Action; 2] {
        self.jobs
            .map(|job| assigned(&self.root, &format!("{job}/deliver"), CheckTarget).unwrap())
    }

    // The step that checked the commit which waits for its acceptance.
    fn checked_by(&self, index: usize) -> Result<(&str, bool), Message> {
        let work = self.targets()[index].work.as_ref().unwrap();
        let checks = queue::project_checks(&self.root, self.jobs[index], &work.candidate);
        let [check] = checks.as_slice() else {
            return Err(format!("expected one check of {}", work.candidate).into());
        };
        let step = check.node_id.rsplit('/').next().unwrap();
        Ok((step, work.source != work.candidate))
    }

    fn requests(&self) -> (usize, Vec<(String, Event)>) {
        let mut requests: Vec<_> = [
            ("Stop", Event::Stop),
            ("Cancel", Event::Cancel),
            ("Wake", Event::Wake),
        ]
        .map(|(name, event)| (name.to_owned(), event))
        .into();
        for (name, a) in ["A", "B"].into_iter().zip(self.targets()) {
            let finished = queue::success(&self.root, a);
            let Event::Finished {
                attempt_id,
                outcome,
                diagnostics,
            } = &finished
            else {
                unreachable!()
            };
            let reconcile = |outcome| Event::Reconciled {
                attempt_id: attempt_id.clone(),
                outcome,
                diagnostics: diagnostics.clone(),
            };
            let success = reconcile(outcome.clone());
            let unknown = reconcile(Outcome::Unknown {
                message: "result missing".into(),
            });
            requests.extend([
                (format!("Finished({name})"), finished),
                (format!("Success({name})"), success),
                (format!("Unknown({name})"), unknown),
            ]);
        }
        (9, requests)
    }

    fn check(
        &self,
        parent: &Session,
        event: &Event,
        effect: Effect,
        s: &Session,
    ) -> Result<(), Message> {
        let targets = self.targets();
        let own = |a: &&&Action| match event {
            Event::Finished { attempt_id, .. } | Event::Reconciled { attempt_id, .. } => {
                *attempt_id == a.attempt_id
            }
            _ => false,
        };
        let subject = targets.iter().find(own).unwrap_or(&targets[0]);
        let withdrawn = revoked(parent, &subject.attempt_id);
        check_request(parent, event, effect, withdrawn, &subject.node_id)?;
        if effect != Recorded {
            return Ok(());
        }

        for a in targets {
            acceptance(parent, event, s, &a.node_id, true)?;
        }
        let q = s.plan.queue.as_ref().unwrap();
        let fresh = targets
            .iter()
            .find(|a| accepts(s, &a.node_id) && !accepts(parent, &a.node_id));
        let accepted = queue::acceptances(parent)?;
        let mut series: Vec<_> = accepted
            .iter()
            .filter(|a| a.series)
            .map(|a| a.job)
            .collect();
        if let Some(a) = fresh {
            if q.chains[&a.job_id].candidate.is_some() {
                series.push(&a.job_id);
            } else {
                // The commit, its range and its statistics stay the same.
                let result = |s: &Session| {
                    let result = s.summary("run", true, s.time()).git_result;
                    result.map(|r| (r.result_sha, r.comparison))
                };
                ensure(
                    result(parent) == result(s),
                    "INV-028: an independent acceptance changed the common result",
                )?;
            }
        }
        queue::deliveries(s, &series)?;
        let again = starts(s.history.last().unwrap())
            .any(|a| a.work.as_ref().is_some_and(|w| w.phase == CheckTarget));
        ensure(!again, "INV-027: a target check was dispatched again")
    }

    fn explore(&self, run: &str) -> Result<(), Message> {
        let mut examples = Examples {
            required: vec![
                (&["Finished(A)", "Finished(B)"][..], Recorded),
                (&["Finished(B)", "Finished(A)"], Recorded),
                (&["Finished(A)", "Finished(A)"], Rejected),
                (&["Finished(B)", "Success(B)", "Finished(A)"], Recorded),
                (&["Unknown(A)", "Finished(B)", "Success(A)"], Recorded),
                (&["Unknown(B)", "Stop", "Success(B)"], Recorded),
                (&["Stop", "Finished(B)", "Finished(A)"], Recorded),
                (&["Finished(B)", "Cancel", "Finished(A)"], Recorded),
                (&["Unknown(A)", "Cancel", "Success(A)"], Recorded),
            ],
            report: &["Finished(B)", "Finished(A)"],
            saved: None,
        };
        let both = |s: &Session| self.targets().iter().all(|a| accepts(s, &a.node_id));
        let mut reached = false;
        explore(
            self.root.clone(),
            run,
            PAIR_DEPTH,
            |_| self.requests(),
            |path, parent, event, effect, branch| {
                self.check(parent, event, effect, branch)?;
                reached |= both(branch);
                examples.observe(path, effect, branch).map(|_| ())
            },
        )?;
        ensure(reached, "expected both jobs accepted in one history")?;
        examples.finish(run).map(|_| ())
    }
}

fn pairs(run: &str) -> Result<(), Message> {
    let open = |label, workflows: &[&str]| {
        Pair::open(run, label, workflows).map_err(|e| e.within(format!("INV-027 setup of {label}")))
    };
    let starts = [
        open("two independent jobs", &["fix", "fix"])?,
        open(
            "an integration without a merge and an independent job",
            &["implement", "fix"],
        )?,
        open(
            "a merge and an independent job",
            &["implement", "implement", "fix"],
        )?,
    ];
    for (pair, expected) in starts.iter().zip([
        [("verify", false), ("verify", false)],
        [("verify", false), ("verify", false)],
        [("candidate", true), ("verify", false)],
    ]) {
        ensure(
            [pair.checked_by(0)?, pair.checked_by(1)?] == expected,
            &format!(
                "INV-027 setup of {}: another step checked the commit",
                pair.label
            ),
        )?;
    }
    for pair in &starts {
        pair.explore(run).map_err(|e| {
            e.within(format!(
                "INV-027/INV-028: {}, depth {PAIR_DEPTH}",
                pair.label
            ))
        })?;
    }
    Ok(())
}

fn group_worktree(run: &str) -> Result<(), Message> {
    use serde_json::json;

    const DEPTH: usize = 5;
    let project = r#"version = 2
[execution]
queueWorkspace = "git"
maxParallel = 2
[git]
prepare = ["setup"]
verify = ["check"]
[operations."discover@1"]
kind = "external"
argv = ["discover"]
outputs.modules = { type = "array", items = { type = "string" } }
[operations."analyze@1"]
kind = "external"
argv = ["analyze"]
inputs.module = { type = "string" }
outputs.report = { type = "string", format = "artifact" }
[operations."combine@1"]
kind = "external"
argv = ["combine"]
inputs.reports = { type = "array", items = { type = "string", format = "artifact" } }
"#;
    let graph = r#"version = 1
[[nodes]]
id = "discover"
uses = "discover@1"
[[nodes]]
id = "analyze"
uses = "analyze@1"
foreach = { from = "discover.modules", as = "module" }
[[nodes]]
id = "combine"
uses = "combine@1"
inputs.reports = { from = "analyze.report" }
"#;
    let c = Catalog::read(
        project,
        &crate::app::Map::from([("analyze".into(), graph.into())]),
    )?;
    let initial = Session::new(Plan::empty(
        "/virtual".into(),
        Some(Target {
            base: BASE.into(),
            repository: "repo".into(),
            repository_id: "virtual".into(),
            branch: "refs/heads/main".into(),
        }),
        &c,
    ));
    let proposal = initial.plan.propose(
        &initial.state,
        &c,
        Edit::Manual {
            workflow: "analyze".into(),
            input: vec![],
            after: Names::new(),
        },
    )?;
    let mut root = begin(&Session::new(proposal.plan), run)?;

    let finish_step = |_s: &Session, a: &Action, outcome: Outcome| {
        let mut diagnostics = Diagnostics {
            workspace: Some(format!("/virtual/{}", a.work.as_ref().unwrap().slot)),
            group_stopped: Some(true),
            program_start: Some(ProgramStart::Confirmed),
            ..Default::default()
        };
        if let Outcome::Completed { outputs, .. } = &outcome {
            for port in a.artifact_ports() {
                if outputs.contains_key(port) {
                    diagnostics.artifacts.insert(
                        port.clone(),
                        format!("digest-{}", a.attempt_id.replace(':', "-")),
                    );
                }
            }
        }
        Event::Finished {
            attempt_id: a.attempt_id.clone(),
            outcome,
            diagnostics,
        }
    };

    // Drive through @base, discover, and @prepare until both group members are reserved.
    for _ in 0..8 {
        if root.state.latest("J1/analyze/0").is_some()
            && root.state.latest("J1/analyze/1").is_some()
        {
            break;
        }
        let a = root
            .state
            .reservation()
            .ok_or("INV-030 setup: missing reservation")?
            .clone();
        root = record(&root, run, admit(&root, &a))?;
        let outcome = match a.work.as_ref().unwrap().phase {
            Checkout | GroupCheckout => queue::out("base", json!(a.work.as_ref().unwrap().base)),
            Execute if a.node_id == "J1/discover" => queue::out("modules", json!(["a", "b"])),
            _ => queue::ok(),
        };
        root = record(&root, run, finish_step(&root, &a, outcome))?;
    }

    let a0 = root
        .state
        .latest("J1/analyze/0")
        .ok_or("INV-030 setup: missing member 0")?
        .clone();
    let a1 = root
        .state
        .latest("J1/analyze/1")
        .ok_or("INV-030 setup: missing member 1")?
        .clone();
    let release_node = root
        .plan
        .nodes
        .keys()
        .find(|id| id.starts_with("J1/analyze/@release/"))
        .ok_or("INV-030 setup: missing group release node")?
        .clone();

    // Admit member 0 and keep sibling member 1 as a pending reservation.
    root = record(&root, run, admit(&root, &a0))?;
    ensure(
        !root.state.pending(&a0.attempt_id)
            && root.state.pending(&a1.attempt_id)
            && root.state.latest(&release_node).is_none(),
        "INV-030 setup: expected one admitted member and one sibling reservation",
    )?;

    let unstarted_1 = Event::Reconciled {
        attempt_id: a1.attempt_id.clone(),
        outcome: Outcome::Unstarted {
            message: "withdrawn before admission".into(),
            temporary: false,
        },
        diagnostics: Diagnostics {
            program_start: Some(ProgramStart::NotStarted),
            ..Default::default()
        },
    };
    let done_0 = finish_step(&root, &a0, queue::out("report", json!("r0")));
    let done_1 = finish_step(&root, &a1, queue::out("report", json!("r1")));
    let admit_1 = admit(&root, &a1);

    let mut reached_complete = false;
    let mut reached_cancel = false;
    let mut examples = Examples {
        required: vec![
            (
                &[
                    "Admit(1)",
                    "Finished(0)",
                    "Finished(1)",
                    "Admit(release)",
                    "Finished(release)",
                ][..],
                Recorded,
            ),
            (
                &[
                    "Admit(1)",
                    "Finished(1)",
                    "Finished(0)",
                    "Admit(release)",
                    "Finished(release)",
                ],
                Recorded,
            ),
            (
                &[
                    "Cancel",
                    "Reconcile(1)",
                    "Finished(0)",
                    "Admit(release)",
                    "Finished(release)",
                ],
                Recorded,
            ),
            (
                &[
                    "Cancel",
                    "Finished(0)",
                    "Reconcile(1)",
                    "Admit(release)",
                    "Finished(release)",
                ],
                Recorded,
            ),
            (&["Stop", "Admit(1)"], Rejected),
            (&["Cancel", "Admit(1)"], Rejected),
            (&["Stop", "Finished(0)"], Recorded),
        ],
        report: &[
            "Cancel",
            "Reconcile(1)",
            "Finished(0)",
            "Admit(release)",
            "Finished(release)",
        ],
        saved: None,
    };

    explore(
        root,
        run,
        DEPTH,
        |s| {
            let mut reqs = vec![
                ("Admit(1)".into(), admit_1.clone()),
                ("Finished(0)".into(), done_0.clone()),
                ("Finished(1)".into(), done_1.clone()),
                ("Stop".into(), Event::Stop),
                ("Cancel".into(), Event::Cancel),
            ];
            if s.state.withdrawn(&a1.attempt_id) && s.state.pending(&a1.attempt_id) {
                reqs.push(("Reconcile(1)".into(), unstarted_1.clone()));
            }
            if let Some(rel) = s.state.latest(&release_node) {
                reqs.push(("Admit(release)".into(), admit(s, rel)));
                reqs.push(("Finished(release)".into(), finish_step(s, rel, queue::ok())));
            }
            (reqs.len(), reqs)
        },
        |path, parent, event, effect, branch| {
            let withdrawn = parent
                .history
                .iter()
                .any(|r| matches!(r.event, Event::Stop | Event::Cancel));
            if let Event::Admit { attempt_id, .. } = event
                && *attempt_id == a1.attempt_id
                && withdrawn
            {
                ensure(
                    effect == Rejected,
                    "INV-030: admitted sibling reservation after Stop or Cancel",
                )?;
            }
            if effect == Recorded {
                let last = branch.history.last().unwrap();
                let released_now =
                    starts(last).any(|a| a.work.as_ref().is_some_and(|w| w.phase == GroupRelease));
                let m0_running = matches!(
                    branch.state.status("J1/analyze/0"),
                    Some(Status::Running { .. })
                );
                let m1_running = matches!(
                    branch.state.status("J1/analyze/1"),
                    Some(Status::Running { .. })
                );
                if released_now {
                    ensure(
                        !m0_running && !m1_running,
                        "INV-030: GroupRelease dispatched while temporary worktree is still occupied",
                    )?;
                    ensure(
                        branch.state.mode() != Mode::Stopped,
                        "INV-030: GroupRelease dispatched while stopped instead of preserving worktree",
                    )?;
                }
                let release_count = branch
                    .history
                    .iter()
                    .flat_map(starts)
                    .filter(|a| a.work.as_ref().is_some_and(|w| w.phase == GroupRelease))
                    .count();
                ensure(
                    release_count <= 1,
                    "INV-030: GroupRelease dispatched more than once",
                )?;

                if let Some(Status::Succeeded { outputs }) = branch.state.status("J1/analyze") {
                    let report = outputs
                        .get("report")
                        .ok_or("INV-030: missing collected report")?;
                    let members = report
                        .collection
                        .as_ref()
                        .ok_or("INV-030: missing collection metadata")?;
                    ensure(
                        !withdrawn
                            && matches!(
                                branch.state.status(&release_node),
                                Some(Status::Succeeded { .. })
                            )
                            && report.value == json!(["r0", "r1"])
                            && members.members.len() == 2
                            && members.members[0].source == "J1/analyze/0.report"
                            && members.members[1].source == "J1/analyze/1.report",
                        "INV-030: partial or premature array emitted from group",
                    )?;
                }
                if let Some(combine) = branch.state.latest("J1/combine") {
                    ensure(
                        matches!(
                            branch.state.status("J1/analyze"),
                            Some(Status::Succeeded { .. })
                        ) && combine.inputs["reports"].value == json!(["r0", "r1"]),
                        "INV-030: consumer dispatched with incomplete array",
                    )?;
                    reached_complete = true;
                }
                if branch.state.mode() == Mode::Abandon && branch.closed() {
                    ensure(
                        branch.state.result() == &Status::Cancelled
                            && !m0_running
                            && !m1_running
                            && matches!(
                                branch.state.status(&release_node),
                                Some(Status::Succeeded { .. })
                            ),
                        "INV-030: cancelled run closed before GroupRelease completed",
                    )?;
                    reached_cancel = true;
                }
            }
            examples.observe(path, effect, branch).map(|_| ())
        },
    )?;
    ensure(
        reached_complete && reached_cancel,
        &format!(
            "INV-030: missing reachable branch (complete={reached_complete}, cancel={reached_cancel})"
        ),
    )?;
    examples.finish(run).map(|_| ())
}

pub(in crate::simulation) fn run(seed: u64) -> Result<Session, Message> {
    let run = &format!("{NAME}-{seed}");
    group_worktree(run).map_err(|e| format!("INV-030: {}", e.english()))?;
    pairs(run)?;
    let checks = prepare(run).map_err(|e| format!("INV-028 setup: {}", e.english()))?;
    let finish = |s: &Session, job: &str| record(s, run, queue::success(s, commit(s, job)));
    let explore = |start: Start, s: &Session, depth| -> Result<(), Message> {
        let mut frontier = Frontier::new(s.clone(), depth);
        let mut examples = start.examples();
        for _ in 0..depth {
            frontier.advance(
                run,
                1,
                |s| start.choices(s),
                |path, parent, event, effect, branch| {
                    selection(parent, event, effect, branch)?;
                    examples.observe(path, effect, branch).map(|_| ())
                },
            )?;
        }
        frontier.finish()?;
        examples.finish(run).map(|_| ())
    };
    explore(Start::Checks, &checks, 4)
        .map_err(|e| format!("INV-028: both checks in progress: {}", e.english()))?;
    let mut ready = record(&checks, run, Event::Pause)?;
    for job in ["J2", "J1"] {
        ready = finish(&ready, job)?;
    }
    explore(Start::Ready, &ready, 3)
        .map_err(|e| format!("INV-028: both jobs ready: {}", e.english()))?;

    // J2 becomes ready first and is accepted before J1.
    let reverse = finish(&finish(&checks, "J2")?, "J1")
        .and_then(|s| work(s, run, "J2", Some(("deliver", CheckTarget))))
        .map_err(|e| format!("INV-028 setup of J2 before J1: {}", e.english()))?;
    let reverse_order = Order::read(&reverse, ["J2", "J1"])?;

    let mut s = finish(&finish(&checks, "J1")?, "J2")
        .and_then(|s| work(s, run, "J1", None))
        .map_err(|e| format!("INV-027 setup G: {}", e.english()))?;
    ensure(
        s.state.finished() && s.state.requests().len() == 1,
        "INV-027 setup G: expected open G after audit",
    )?;
    let proof = evidence(&s).map_err(|e| format!("INV-027 setup G: {}", e.english()))?;
    gates(&s, &proof).map_err(|e| format!("INV-027 setup G: {}", e.english()))?;
    let pair = format!(
        "J1 generation 0 {BASE} → {} G={}",
        proof.order.candidate.value.as_str().unwrap(),
        proof.graph
    );
    let mut cases = Vec::new();
    let mut push = |phase: Start, label, s: &Session, depth| {
        cases.push((
            phase,
            label,
            Frontier::new(s.clone(), depth),
            phase.examples(),
        ));
    };
    push(
        Start::Reverse,
        "CheckTarget of J2 before J1 (6 requests)".to_owned(),
        &reverse,
        3,
    );
    push(Start::Graph, "G (4–6 requests)".to_owned(), &s, 4);
    // A defect may also prevent building a later start. Prefer the shortest
    // failing continuation over a failure to construct that start.
    let setup = (|| -> Result<(), Message> {
        let docs = reserve(&mut s, run, &proof, &proof.graph, CheckCriteria)?;
        let success = queue::success(&s, &docs);
        advance(&mut s, run, &proof, success)?;
        let k = criteria(&s)
            .ok_or("missing K after CheckCriteria")?
            .to_owned();
        push(Start::Criteria, format!("K={k} (9 requests)"), &s, 3);
        let a = reserve(&mut s, run, &proof, &k, CheckTarget)?;
        push(
            Start::Target,
            format!("CheckTarget {} (6 requests)", a.attempt_id),
            &s,
            3,
        );
        Ok(())
    })();

    for depth in 1..=4 {
        for (phase, label, frontier, examples) in &mut cases {
            let limit = frontier.limit;
            if depth > limit {
                continue;
            }
            frontier
                .advance(
                    run,
                    1,
                    |s| phase.requests(s, &proof),
                    |path, parent, event, effect, branch| {
                        if matches!(phase, Start::Reverse) {
                            let node = &reverse_order.delivery();
                            let withdrawn = revoked(parent, &target(parent, node));
                            check_request(parent, event, effect, withdrawn, node)?;
                            if effect == Recorded {
                                acceptance(parent, event, branch, node, true)?;
                                continuity(parent, branch, &reverse_order)?;
                            }
                        } else {
                            check(parent, event, effect, branch, &proof)?;
                        }
                        examples.observe(path, effect, branch)?;
                        Ok(())
                    },
                )
                .map_err(|e| {
                    format!(
                        "INV-027/INV-028: {pair}, start {label}, depth {limit}: {}",
                        e.english()
                    )
                })?;
        }
    }
    let mut report = None;
    for (phase, label, frontier, examples) in cases {
        let branch = frontier
            .finish()
            .and_then(|()| examples.finish(run))
            .map_err(|e| format!("INV-027/INV-028: {pair}, start {label}: {}", e.english()))?;
        if matches!(phase, Start::Target) {
            report = Some(branch);
        }
    }
    setup.map_err(|e| format!("INV-027: {pair}, setup: {}", e.english()))?;
    report.ok_or_else(|| "INV-028: missing J2 report".into())
}
