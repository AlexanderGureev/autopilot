use super::{
    Memory, clients,
    queue::{change, ensure, failed, ok, send},
};
use crate::app::{
    Answer, Catalog, Diagnostics, Document, Edit, Error, Event, Map, Names, Outcome, Plan,
    ProgramStart, Session, Status, Storage,
    queue::Add,
    receipt,
    sources::{Inventory, Record},
};

const PROJECT: &str = r#"version=2
[execution]
maxParallel=2
[sources.first]
adapter="files"
directory="inbox"
workflow="read"
inputs.prompt={from="text"}
[sources.second]
adapter="files"
directory="other"
workflow="read"
inputs.prompt={from="text"}
[operations.'read@1']
kind="external"
argv=["read"]
inputs.prompt={type="string",minLength=1}
[operations.'child@1']
kind="workflow"
workflow="read"
"#;
const READ: &str = r#"version=1
inputs=["prompt"]
[[nodes]]
id="step"
uses="read@1"
inputs.prompt={from="input.prompt"}
"#;

fn record(text: &str, key: &str) -> Record {
    Record {
        revision: receipt::digest(text.as_bytes()),
        fields: Map::from([("text".into(), text.into())]),
        document: Some(Document {
            path: format!("inbox/{key}"),
            size: text.len() as u64,
        }),
        ..Default::default()
    }
}

fn inventory(text: &str) -> Inventory {
    let mut items = Inventory {
        provenance: "project:inbox".into(),
        ..Default::default()
    };
    for key in ["z.txt", "J1", "A"] {
        items.items.insert(key.into(), record(text, key));
    }
    items
}

fn add(key: &str) -> Add {
    Add {
        source: Some("first".into()),
        keys: vec![key.into()],
        ..Default::default()
    }
}

fn all() -> Add {
    Add {
        source: Some("first".into()),
        all: true,
        ..Default::default()
    }
}

fn local(c: &Catalog) -> Session {
    Session::new(Plan::empty("/virtual".into(), None, c))
}

fn import(s: &mut Session, c: &Catalog, items: &Inventory, a: Add) -> Result<(), String> {
    change(s, c, s.select(c, &mut items.clone(), a)?)
}

fn limits(c: &Catalog) -> Result<(), String> {
    let text = "я".repeat(65536);
    for count in [1, 64] {
        let mut items = Inventory {
            provenance: "project:inbox".into(),
            ..Default::default()
        };
        for i in 0..count {
            let key = format!("{i:02}");
            items.items.insert(key.clone(), record(&text, &key));
        }
        let mut s = local(c);
        import(&mut s, c, &items, all())?;
        ensure(
            s.history.len() == 1 && s.plan.inputs.len() == count,
            "exact byte limit",
        )?;
        drop(s);
        let (key, limit) = if count == 1 {
            items
                .items
                .insert("01".into(), record(&format!("{text}x"), "01"));
            ("J2", "131072")
        } else {
            items.items.insert("64".into(), record("x", "64"));
            ("J65", "8388608")
        };
        let mut empty = local(c);
        let reason = import(&mut empty, c, &items, all()).unwrap_err();
        ensure(
            reason.contains(key)
                && reason.contains(limit)
                && reason.contains("prompt")
                && empty.history.is_empty()
                && empty.plan.inputs.is_empty(),
            &reason,
        )?;
    }
    Ok(())
}

fn selection(c: &Catalog) -> Result<(), String> {
    let mut mixed = inventory("valid");
    mixed.items.insert("A".into(), record("", "A"));
    mixed
        .items
        .get_mut("J1")
        .unwrap()
        .references
        .insert("A".into());
    let mut subset = local(c);
    let mut listed = mixed.clone();
    listed.diagnose(subset.plan.queue.as_ref().unwrap(), "first", c, "read")?;
    ensure(
        listed.items["A"]
            .problem
            .as_ref()
            .is_some_and(|p| p.contains("input.prompt") && p.contains("minLength"))
            && listed.items["J1"]
                .problem
                .as_ref()
                .is_some_and(|p| p.contains("J1 → A")),
        "available missed an invalid input or its dependency",
    )?;
    let explicit = Add {
        keys: vec!["z.txt".into(), "A".into()],
        ..add("A")
    };
    ensure(
        import(&mut subset, c, &mixed, explicit).is_err() && subset.history.is_empty(),
        "explicit import silently excluded an invalid record",
    )?;
    import(&mut subset, c, &mixed, all())?;
    let q = subset.plan.queue.as_ref().unwrap();
    ensure(
        q.jobs.len() == 1 && q.producer("first", "z.txt").is_some(),
        "--all did not preserve the independent valid record",
    )?;

    let mut s = local(c);
    let mut items = inventory("## Зависимости\n- 123: data\r\n");
    let manual = Add {
        workflow: Some("read".into()),
        input: vec!["prompt=manual".into()],
        ..Default::default()
    };
    import(&mut s, c, &items, manual)?;
    clients::confirm(&s, &items, all())?;
    for invalid in [
        Add {
            source: None,
            ..add("J1")
        },
        Add {
            workflow: Some("incompatible".into()),
            ..add("J1")
        },
        Add {
            keys: vec!["J1".into(), "J1".into()],
            ..add("J1")
        },
        add("z"),
    ] {
        ensure(
            import(&mut s, c, &items, invalid).is_err() && s.history.len() == 1,
            "invalid selection",
        )?;
    }
    import(&mut s, c, &items, all())?;
    import(&mut s, c, &items, all())?;
    import(&mut s, c, &items, add("J1"))?;
    let q = s.plan.queue.as_ref().unwrap();
    ensure(
        q.revision == 2
            && q.jobs
                .iter()
                .filter_map(|j| j.source.as_ref().map(|src| src.key.as_str()))
                .eq(["A", "J1", "z.txt"])
            && q.jobs.iter().all(|j| q.dependencies(j).unwrap().is_empty())
            && q.jobs[0].source.is_none()
            && s.plan.inputs["J3/prompt"] == "## Зависимости\n- 123: data\r\n",
        "unstable selection or implicit edges",
    )?;
    let from_second = || Add {
        source: Some("second".into()),
        workflow: Some("outer".into()),
        ..add("J1")
    };
    ensure(
        import(&mut s, c, &items, from_second()).is_err(),
        "accepted snapshot from another directory",
    )?;
    let mut other = items.clone();
    other.provenance = "project:other".into();
    ensure(
        import(&mut s, c, &other, from_second()).is_err(),
        "accepted path from another directory",
    )?;
    for (key, item) in &mut other.items {
        item.document.as_mut().unwrap().path = format!("other/{key}");
    }
    import(&mut s, c, &other, from_second())?;
    ensure(
        s.plan.queue.as_ref().unwrap().jobs.len() == 5 && s.plan.nodes.contains_key("J5/step/step"),
        "source identity lost",
    )?;
    change(
        &mut s,
        c,
        Edit::Remove {
            key: "J1".into(),
            abandon: false,
        },
    )?;
    ensure(
        s.plan
            .queue
            .as_ref()
            .unwrap()
            .producer("first", "J1")
            .unwrap()
            .job_id
            == "J3",
        "key treated as job",
    )?;

    let mut cycle = local(c);
    items
        .items
        .get_mut("A")
        .unwrap()
        .references
        .insert("J1".into());
    items
        .items
        .get_mut("J1")
        .unwrap()
        .references
        .insert("A".into());
    ensure(
        import(&mut cycle, c, &items, all()).is_err() && cycle.history.is_empty(),
        "cycle accepted",
    )?;
    items.items.get_mut("J1").unwrap().references.clear();
    import(
        &mut cycle,
        c,
        &items,
        Add {
            with_deps: true,
            workflow: Some("outer".into()),
            ..add("A")
        },
    )?;
    ensure(
        cycle
            .plan
            .queue
            .as_ref()
            .unwrap()
            .jobs
            .iter()
            .all(|j| j.workflow == "outer"),
        "default leaked into closure",
    )?;
    let mut indirect = local(c);
    import(&mut indirect, c, &items, add("J1"))?;
    items
        .items
        .get_mut("z.txt")
        .unwrap()
        .references
        .insert("A".into());
    let error = import(
        &mut indirect,
        c,
        &items,
        Add {
            workflow: Some("outer".into()),
            with_deps: true,
            ..add("z.txt")
        },
    )
    .unwrap_err();
    ensure(
        ["z.txt → A → J1", "outer", "read"]
            .iter()
            .all(|part| error.contains(part))
            && indirect.history.len() == 1,
        &error,
    )?;
    items.accepted.insert("J1".into(), Default::default());
    let before = cycle.plan.clone();
    ensure(
        import(
            &mut cycle,
            c,
            &items,
            Add {
                replace: true,
                ..add("J1")
            },
        )
        .is_err()
            && before == cycle.plan,
        "archive bypass",
    )?;
    s.replay()
}

fn finish(s: &mut Session, node: &str, outcome: Outcome) -> Result<(), String> {
    let attempt_id = s
        .state
        .latest(node)
        .ok_or_else(|| format!("{node} not issued"))?
        .attempt_id
        .clone();
    send(
        s,
        Event::Finished {
            attempt_id,
            outcome,
            diagnostics: Diagnostics {
                program_start: Some(ProgramStart::Confirmed),
                ..super::stopped()
            },
        },
    )
}

fn completed_dependencies() -> Result<(), String> {
    let project = r#"version=2
[sources.first]
adapter="files"
directory="inbox"
workflow="empty"
[operations.'ask@1']
kind="external"
argv=["ask"]
"#;
    let c = Catalog::read(
        project,
        &Map::from([
            ("empty".into(), "version=1\nnodes=[]".into()),
            (
                "ask".into(),
                "version=1\n[[nodes]]\nid='ask'\nuses='ask@1'".into(),
            ),
        ]),
    )?;
    let mut direct = Session::new(c.plan("/virtual".into(), "empty", &[])?);
    send(
        &mut direct,
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    ensure(
        direct.exit_code() == 0,
        "INV-018: empty workflow did not finish",
    )?;

    let mut s = local(&c);
    for (key, workflow, after) in [
        ("A", "empty", None),
        ("J1", "empty", Some("J1")),
        ("z.txt", "ask", Some("J2")),
    ] {
        import(
            &mut s,
            &c,
            &inventory("initial"),
            Add {
                workflow: Some(workflow.into()),
                after: after.into_iter().map(String::from).collect(),
                ..add(key)
            },
        )?;
    }
    send(
        &mut s,
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    finish(
        &mut s,
        "J3/ask",
        Outcome::Blocked {
            message: "clarify".into(),
        },
    )?;
    send(&mut s, Event::Stop)?;

    let question = request(&s)?;
    let cursor = s.history.len();
    for key in ["A", "J1", "z.txt"] {
        let edit = Add {
            workflow: Some("ask".into()),
            replace: true,
            ..add(key)
        };
        ensure(
            import(&mut s, &c, &inventory("changed"), edit).is_err()
                && s.history.len() == cursor
                && request(&s)? == question
                && s.attempts().len() == 1,
            "replaced a completed dependency without actions or a job awaiting an answer",
        )?;
    }
    change(
        &mut s,
        &c,
        Edit::Remove {
            key: "J3".into(),
            abandon: true,
        },
    )?;
    ensure(
        s.exit_code() == 0
            && s.state.finished()
            && s.state.requests().is_empty()
            && ["J1", "J2"]
                .iter()
                .all(|id| matches!(s.state.status(id), Some(Status::Succeeded { .. })))
            && s.plan.queue.as_ref().unwrap().retired["first"].contains("z.txt"),
        "INV-018: remaining completed jobs must close without the removed question",
    )?;
    s.replay()
}

fn failure(c: &Catalog, outcome: Outcome) -> Result<Session, String> {
    let mut s = local(c);
    let items = inventory("original");
    import(
        &mut s,
        c,
        &items,
        Add {
            keys: vec!["A".into(), "J1".into()],
            ..add("A")
        },
    )?;
    import(
        &mut s,
        c,
        &items,
        Add {
            after: Names::from(["J1".into()]),
            ..add("z.txt")
        },
    )?;
    send(
        &mut s,
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    finish(&mut s, "J2/step", ok())?;
    finish(&mut s, "J1/step", outcome)?;
    send(&mut s, Event::Stop)?;
    Ok(s)
}

fn replace(s: &mut Session, c: &Catalog) -> Result<(), String> {
    import(
        s,
        c,
        &inventory("fixed"),
        Add {
            replace: true,
            ..add("A")
        },
    )
}

fn approval(key: &str) -> Event {
    Event::Answer {
        request_id: key.into(),
        answer: Answer::Approve,
    }
}

fn request(s: &Session) -> Result<String, String> {
    ensure(s.state.requests().len() == 1, "expected one request")?;
    Ok(s.state.requests().keys().next().unwrap().clone())
}

fn races(c: &Catalog, seed: u64) -> Result<(), String> {
    let mut s = failure(
        c,
        Outcome::Unknown {
            message: "interrupted".into(),
        },
    )?;
    ensure(replace(&mut s, c).is_err(), "unknown outcome replaced")?;
    let stale = request(&s)?;
    let late = |effect| Event::Reconciled {
        attempt_id: "J1:J1/step:1".into(),
        outcome: failed(),
        diagnostics: Diagnostics {
            irreversible_effect: effect,
            program_start: Some(ProgramStart::Confirmed),
            ..super::stopped()
        },
    };
    if seed.is_multiple_of(2) {
        send(&mut s, approval(&stale))?;
    }
    send(&mut s, late(false))?;
    send(&mut s, Event::Resume)?;
    send(&mut s, Event::Stop)?;
    let retry = request(&s)?;
    let mut store = Memory::snapshot(&s);
    let mut other = store.read("run")?;
    let edit = s.select(
        c,
        &mut inventory("fixed"),
        Add {
            replace: true,
            ..add("A")
        },
    )?;
    let next = s.plan.propose(&s.state, c, edit)?;
    if seed.is_multiple_of(2) {
        other.apply(&mut store.journal(), "run", approval(&retry), 1)?;
        ensure(
            matches!(
                s.revise(&mut store.journal(), "run", next, 1, || Ok(())),
                Err(Error::Conflict(_))
            ) && replace(&mut other, c).is_err(),
            "replacement superseded authorized retry",
        )?;
    } else {
        s.revise(&mut store.journal(), "run", next, 1, || Ok(()))?;
        ensure(
            matches!(
                other.apply(&mut store.journal(), "run", approval(&retry), 1),
                Err(Error::Stale)
            ),
            "retry survived withdrawal",
        )?;
        let withdraw = request(&s)?;
        if seed % 4 == 1 {
            send(&mut s, approval(&withdraw))?;
        }
        send(&mut s, late(true))?;
        ensure(
            s.state.requests().is_empty()
                && s.state.withdrawals().is_empty()
                && replace(&mut s, c).is_err(),
            "late effect ignored",
        )?;
        s.replay()?;
    }
    Ok(())
}

fn later_evidence(c: &Catalog, seed: u64) -> Result<(), String> {
    if seed.is_multiple_of(2) {
        let mut s = failure(c, super::queue::out("unexpected", true.into()))?;
        ensure(
            matches!(s.state.status("J1"), Some(Status::Failed { .. })),
            "invalid output did not fail job",
        )?;
        replace(&mut s, c)?;
        request(&s)?;
        return s.replay();
    }
    let mut s = failure(c, failed())?;
    send(&mut s, Event::Resume)?;
    let retry = request(&s)?;
    send(&mut s, approval(&retry))?;
    send(&mut s, Event::Wake)?;
    finish(&mut s, "J1/step", failed())?;
    send(&mut s, Event::Stop)?;
    replace(&mut s, c)?;
    let review = request(&s)?;
    ensure(
        super::public("show", s.show(&review).unwrap())?["replacement"]["attempts"]
            .as_array()
            .unwrap()
            .len()
            == 2,
        "missing earlier attempt",
    )?;
    send(&mut s, approval(&review))?;
    send(
        &mut s,
        Event::Reconciled {
            attempt_id: "J1:J1/step:1".into(),
            outcome: failed(),
            diagnostics: Diagnostics {
                irreversible_effect: true,
                ..super::stopped()
            },
        },
    )?;
    ensure(
        replace(&mut s, c).is_err()
            && s.state.withdrawals().is_empty()
            && !s
                .state
                .receipt("J1:J1/step:2")
                .unwrap()
                .1
                .irreversible_effect,
        "earlier receipt credited to wrong attempt",
    )?;
    s.replay()
}

fn cancel_withdrawal(c: &Catalog, mut stopped: Session) -> Result<(), String> {
    let id = stopped
        .state
        .latest("J2/step")
        .ok_or("missing neighbor")?
        .attempt_id
        .clone();
    send(&mut stopped, Event::Stop)?;
    replace(&mut stopped, c)?;
    let key = request(&stopped)?;
    let review = stopped.state.requests()[&key]
        .replacement
        .clone()
        .ok_or("missing review")?;
    for approved in [false, true] {
        let mut s = Memory::snapshot(&stopped).read("run")?;
        if approved {
            send(&mut s, approval(&key))?;
            ensure(
                !s.state.withdrawals().is_empty(),
                "expected withdrawal consent",
            )?;
        }
        send(&mut s, Event::Cancel)?;
        let mut db = Memory::snapshot(&s);
        let mut restored = db.read("run")?;
        ensure(
            !restored.closed()
                && restored.state.running().eq([&id])
                && !restored.state.pending(&id)
                && restored.state.requests().is_empty()
                && restored.state.withdrawals().is_empty(),
            "INV-017: cancellation lost active neighbor or retained withdrawal",
        )?;
        let answer = restored.apply(&mut db.journal(), "run", approval(&key), 2);
        let reopen = Event::ReviewReplacement {
            revision: s.history.len(),
            review: review.clone(),
        };
        ensure(
            matches!(
                (approved, answer),
                (true, Ok(())) | (false, Err(Error::Stale))
            ) && matches!(restored.apply(&mut db.journal(), "run", reopen, 2), Err(Error::Request(message)) if message.contains("окончательной отмен"))
                && replace(&mut restored, c).is_err()
                && restored.history == s.history
                && restored.plan == s.plan,
            "INV-017: stale withdrawal allowed replacement",
        )?;
        finish(
            &mut restored,
            "J2/step",
            Outcome::Unknown {
                message: "lost".into(),
            },
        )?;
        ensure(
            restored.closed()
                && restored.exit_code() == 4
                && restored.state.unresolved("J2/step") == Some(&id),
            "INV-017: missing cancellation or unknown outcome after release",
        )?;
    }
    Ok(())
}

fn multiple(c: &Catalog) -> Result<(), String> {
    let mut s = local(c);
    let mut batch = add("A");
    batch.keys.push("J1".into());
    import(&mut s, c, &inventory("original"), batch)?;
    send(
        &mut s,
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    finish(&mut s, "J1/step", failed())?;
    cancel_withdrawal(c, Memory::snapshot(&s).read("run")?)?;
    finish(&mut s, "J2/step", failed())?;
    send(&mut s, Event::Stop)?;
    for key in ["A", "J1"] {
        import(
            &mut s,
            c,
            &inventory("fixed"),
            Add {
                replace: true,
                ..add(key)
            },
        )?;
    }
    for job in ["J1", "J2"] {
        let request = s
            .state
            .requests()
            .values()
            .find(|r| r.job_id == job)
            .ok_or("missing withdrawal")?
            .request_id
            .clone();
        if job == "J2" {
            let mut cut = Session::restore(s.plan.clone(), s.history.clone())?;
            send(
                &mut cut,
                Event::Answer {
                    request_id: request.clone(),
                    answer: Answer::Reject,
                },
            )?;
            let view = cut.summary("run", false, cut.time());
            ensure(
                !cut.answer_result(false, &request).needs_resume
                    && view.advice.next_step.is_none()
                    && view.advice.resolution.contains("J1"),
                "resume would discard consent",
            )?;
        }
        send(&mut s, approval(&request))?;
        let data = super::public(
            "answer",
            s.answer_result(false, &request).data(&request, "run"),
        )?;
        ensure(
            job != "J1" || data["remainingRequests"] == 1 && data["nextRead"][0] == "inbox",
            "other withdrawal hidden",
        )?;
        ensure(
            data["replaceAssignment"] == job,
            "withdrawal addressed to wrong job",
        )?;
    }
    s.replay()
}

pub(super) fn run(seed: u64) -> Result<Session, String> {
    let files = Map::from([
        ("read".into(), READ.into()),
        ("outer".into(), READ.replace("read@1", "child@1")),
        (
            "incompatible".into(),
            READ.replace("prompt", "other")
                .replace("inputs.other", "inputs.prompt"),
        ),
    ]);
    for bad in [
        PROJECT.replace("files", "missing"),
        PROJECT.replace("from=\"text\"", "from=\"text\",value=\"x\""),
        PROJECT.replace("text", "file"),
    ] {
        ensure(
            Catalog::read(&bad, &files).is_err(),
            "invalid source accepted",
        )?;
    }
    let c = Catalog::read(PROJECT, &files)?;
    if seed == 42 {
        limits(&c)?;
    }
    selection(&c)?;
    completed_dependencies()?;
    multiple(&c)?;
    later_evidence(&c, seed)?;
    races(&c, seed)?;
    let mut s = failure(&c, failed())?;
    for request in [
        Add {
            replace: true,
            ..add("J1")
        },
        Add {
            replace: true,
            workflow: Some("outer".into()),
            ..add("A")
        },
        Add {
            replace: true,
            after: Names::from(["J2".into()]),
            ..add("A")
        },
    ] {
        ensure(
            import(&mut s, &c, &inventory("new"), request).is_err(),
            "changed issued contract",
        )?;
    }
    replace(&mut s, &c)?;
    let old = request(&s)?;
    let summary = super::public("status", s.summary("run", false, s.time()))?;
    ensure(
        summary["jobs"][0]["generation"] == 0 && summary.get("gitResult").is_none(),
        "bad local replacement view",
    )?;
    if seed.is_multiple_of(2) {
        send(&mut s, approval(&old))?;
    }
    send(&mut s, Event::Resume)?;
    let retry = request(&s)?;
    ensure(
        retry != old && s.state.withdrawals().is_empty(),
        "resume reused consent",
    )?;
    send(&mut s, Event::Stop)?;
    replace(&mut s, &c)?;
    let review = request(&s)?;
    send(&mut s, approval(&review))?;
    replace(&mut s, &c)?;
    ensure(
        s.state.finished()
            && s.state.requests().is_empty()
            && s.attempts().len() == 2
            && s.plan.queue.as_ref().unwrap().jobs[0].generation == 1,
        "replacement launched a program",
    )?;
    import(
        &mut s,
        &c,
        &inventory("final"),
        Add {
            replace: true,
            ..add("A")
        },
    )?;
    ensure(
        s.state.requests().is_empty() && s.plan.queue.as_ref().unwrap().jobs[0].generation == 2,
        "unissued generation required consent",
    )?;
    send(&mut s, Event::Resume)?;
    send(&mut s, Event::Wake)?;
    let latest = s.state.latest("J1/step").ok_or("missing new attempt")?;
    ensure(
        latest.attempt_id == "J1:J1/step:2"
            && latest.inputs["prompt"].value == "final"
            && s.state.latest("J3/step").is_none(),
        "wrong replacement dispatch",
    )?;
    finish(&mut s, "J1/step", ok())?;
    finish(&mut s, "J3/step", ok())?;
    ensure(
        matches!(s.state.result(), Status::Succeeded { .. }) && s.attempts().len() == 4,
        "reran neighbor",
    )?;
    Ok(s)
}
