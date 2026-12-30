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
use crate::message::Message;

const PROJECT: &str = r#"version=2
[execution]
maxParallel=2
retry={limit=1,on=['unstarted']}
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
[sources.jira]
adapter="external"
argv=["./issues"]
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
        fields: Map::from([("text".into(), text.into()), ("path".into(), key.into())]),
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

fn import(s: &mut Session, c: &Catalog, items: &Inventory, a: Add) -> Result<(), Message> {
    change(s, c, s.select(c, &mut items.clone(), a)?.edit)
}

// A reply of a program instead of a directory. It gives no file and no path.
fn program(records: &[(&str, &str)]) -> Inventory {
    let items = records.iter().enumerate().map(|(place, (key, text))| {
        let record = Record {
            place,
            revision: receipt::digest(text.as_bytes()),
            fields: Map::from([
                ("key".into(), (*key).into()),
                ("text".into(), (*text).into()),
            ]),
            ..Default::default()
        };
        ((*key).into(), record)
    });
    Inventory {
        provenance: "external:jira".into(),
        items: items.collect(),
        ..Default::default()
    }
}

fn choose(source: &str, keys: &[&str]) -> Add {
    Add {
        source: Some(source.into()),
        keys: keys.iter().map(|key| (*key).into()).collect(),
        all: keys.is_empty(),
        ..Default::default()
    }
}

fn keys(s: &Session) -> Vec<&str> {
    let jobs = &s.plan.queue.as_ref().unwrap().jobs;
    jobs.iter()
        .filter_map(|j| Some(j.source.as_ref()?.key.as_str()))
        .collect()
}

// The bound of one value belongs to its record, the bound of the plan to the
// whole batch. Both are the same for a file and for a program.
fn limits(c: &Catalog) -> Result<(), Message> {
    let text = "\u{44f}".repeat(65536);
    let large = format!("{text}x");
    let files = |records: &[(&str, &str)]| Inventory {
        provenance: "project:inbox".into(),
        items: records
            .iter()
            .map(|(key, text)| ((*key).into(), record(text, key)))
            .collect(),
        ..Default::default()
    };
    let numbers: Vec<_> = (0..64).map(|i| format!("{i:02}")).collect();
    let full: Vec<_> = numbers.iter().map(|key| (key.as_str(), &*text)).collect();

    type Build<'a> = &'a dyn Fn(&[(&str, &str)]) -> Inventory;
    let sources: [(&str, Build, bool); 2] = [("first", &files, true), ("jira", &program, false)];
    for (source, build, file) in sources {
        let mut s = local(c);
        import(&mut s, c, &build(&full), choose(source, &[]))?;
        ensure(
            s.history.len() == 1 && s.plan.inputs.len() == 64,
            "exact byte limits",
        )?;
        // The queue is full already. The new record is refused, not an old one.
        let mut more = full.clone();
        more.push(("64", "x"));
        for add in [choose(source, &[]), choose(source, &["64"])] {
            let reason = import(&mut s, c, &build(&more), add).unwrap_err().english();
            ensure(
                reason.contains(&format!("{source}:64 input.prompt: limit 8388608 bytes"))
                    && reason.contains("artifact") == file
                    && s.history.len() == 1,
                &reason,
            )?;
        }

        let mixed = build(&[("00", &text), ("01", &large), ("02", "x")]);
        let mut s = local(c);
        let q = s.plan.queue.as_ref().unwrap();
        let mut listed = mixed.clone();
        listed.diagnose(q, source, c, "read")?;
        let listed = super::public("available", listed.summary(source, q))?;
        let problem = listed["items"][1]["problem"].as_str().unwrap_or_default();
        ensure(
            problem.contains("input.prompt: limit 131072 bytes")
                && problem.contains("artifact") == file
                && listed["items"][0].get("problem").is_none()
                && listed["items"][2].get("problem").is_none(),
            &listed.to_string(),
        )?;
        let reason = import(&mut s, c, &mixed, choose(source, &["00", "01"]))
            .unwrap_err()
            .english();
        ensure(
            reason.contains(&format!("{source}:01: {problem}")) && s.history.is_empty(),
            &reason,
        )?;
        import(&mut s, c, &mixed, manual("first"))?;
        let added = clients::add(&mut s, &mixed, choose(source, &[]), false)?;
        ensure(
            added["change"]["excluded"] == serde_json::json!({"01":problem})
                && keys(&s) == ["00", "02"],
            "a large record has to be left out alone, for the listed reason",
        )?;
    }
    Ok(())
}

fn manual(prompt: &str) -> Add {
    Add {
        workflow: Some("read".into()),
        input: vec![format!("prompt={prompt}")],
        ..Default::default()
    }
}

// The order of a reply sets the priority of new jobs and nothing else.
fn ranked(c: &Catalog) -> Result<(), Message> {
    let reply = program(&[("Z-101", "Fix checkout"), ("A-20", "Fix search")]);
    let mut s = local(c);
    import(&mut s, c, &Inventory::default(), manual("first"))?;
    clients::definitions(&s)?;

    let mut s = local(c);
    import(&mut s, c, &program(&[]), choose("jira", &[]))?;
    ensure(s.history.is_empty(), "an empty reply created a run")?;
    let mut chosen = s.clone();
    import(&mut chosen, c, &reply, choose("jira", &["A-20", "Z-101"]))?;
    ensure(
        keys(&chosen) == ["A-20", "Z-101"],
        "an explicit choice lost the order of the owner",
    )?;

    let q = s.plan.queue.as_ref().unwrap();
    let mut listed = reply.clone();
    listed.diagnose(q, "jira", c, "read")?;
    let listed = super::public("available", listed.summary("jira", q))?;
    let row = |key: &str, text: &str| {
        serde_json::json!({"key":key,"revision":receipt::digest(text.as_bytes()),
            "references":[],"changed":false})
    };
    ensure(
        listed["provenance"] == "external:jira"
            && listed["items"]
                == serde_json::json!([row("Z-101", "Fix checkout"), row("A-20", "Fix search")]),
        &listed.to_string(),
    )?;
    import(&mut s, c, &reply, choose("jira", &[]))?;
    let origin = s.plan.queue.as_ref().unwrap().jobs[0]
        .source
        .clone()
        .unwrap();
    ensure(
        keys(&s) == ["Z-101", "A-20"]
            && s.plan.inputs["J1/prompt"] == "Fix checkout"
            && origin.provenance == "external:jira"
            && origin.document.is_none(),
        "--all lost the order or the provenance of the reply",
    )?;

    // Another rank is not another version. New records go to the end.
    let next = program(&[
        ("B-7", "Fix menu"),
        ("A-20", "Fix search"),
        ("Z-101", "Fix checkout"),
        ("C-1", "Fix title"),
    ]);
    let q = s.plan.queue.as_ref().unwrap();
    let rows = super::public("available", next.summary("jira", q))?["items"].take();
    ensure(
        rows[1]["key"] == "A-20" && rows[1]["jobId"] == "J2" && rows[1]["changed"] == false,
        "a new rank reads as a change",
    )?;
    let mut ranked = s.clone();
    import(&mut ranked, c, &next, choose("jira", &["A-20", "Z-101"]))?;
    ensure(ranked.history == s.history, "a new rank changed the queue")?;
    import(&mut s, c, &next, choose("jira", &[]))?;
    ensure(
        keys(&s) == ["Z-101", "A-20", "B-7", "C-1"],
        "the saved jobs were reordered",
    )?;

    // A record that is gone withdraws nothing, a new text needs --replace.
    let edited = program(&[("A-20", "Fix the search page")]);
    let q = s.plan.queue.as_ref().unwrap();
    ensure(
        super::public("available", edited.summary("jira", q))?["items"][0]["changed"] == true,
        "a changed text is hidden",
    )?;
    let before = s.history.len();
    import(&mut s, c, &edited, choose("jira", &[]))?;
    ensure(
        s.history.len() == before && keys(&s).len() == 4,
        "a missing record withdrew its job",
    )?;
    let replace = |key| Add {
        replace: true,
        ..choose("jira", &[key])
    };
    ensure(
        import(&mut s, c, &edited, choose("jira", &["A-20"])).is_err(),
        "a changed text was accepted without --replace",
    )?;
    import(&mut s, c, &edited, replace("A-20"))?;
    let job = &s.plan.queue.as_ref().unwrap().jobs[1];
    ensure(
        job.generation == 1 && s.plan.inputs["J2/prompt"] == "Fix the search page",
        "a replacement before the start kept the old text",
    )?;

    // Once dispatched, the saved input is the only one a retry can get.
    send(
        &mut s,
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    let late = program(&[("D-3", "Fix footer")]);
    clients::meanwhile(&s, &late, &choose("jira", &[]), "J4")?;
    finish(
        &mut s,
        "J1/step",
        Outcome::Failed {
            message: "exit 1".into(),
        },
    )?;
    send(&mut s, Event::Stop)?;
    let changed = program(&[("Z-101", "Something else")]);
    let before = s.history.len();
    ensure(
        import(&mut s, c, &changed, replace("Z-101")).is_err() && s.history.len() == before,
        "a dispatched record was replaced",
    )?;
    let restored = Session::restore(Plan::empty("/virtual".into(), None, c), s.history.clone())?;
    let action = restored.state.latest("J1/step").ok_or("missing attempt")?;
    ensure(
        action.inputs["prompt"].value == "Fix checkout" && restored.plan.inputs == s.plan.inputs,
        "recovery lost the original input",
    )
}

fn selection(c: &Catalog) -> Result<(), Message> {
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

    let mut files = inventory("valid");
    let listed = super::public("available", files.summary("first", q))?;
    let rows = &listed["items"];
    ensure(
        rows[0].get("jobId").is_none()
            && rows[0].get("problem").is_none()
            && rows[0]["references"] == serde_json::json!([])
            && rows[0]["changed"] == false
            && rows[2]["jobId"] == "J1"
            && rows[2]["generation"] == 0
            && rows[2]["workflow"] == "read"
            && rows[2]["path"] == "z.txt"
            && rows[2]["document"]["path"] == "inbox/z.txt"
            && rows[2]["changed"] == false,
        "assigned and available files confused",
    )?;
    files.items.insert("z.txt".into(), record("new", "z.txt"));
    let changed = super::public("available", files.summary("first", q))?;
    ensure(
        changed["items"][2]["changed"] == true,
        "changed file hidden",
    )?;
    let empty = Inventory {
        provenance: "project:other".into(),
        ..Default::default()
    };
    let second = super::public("available", empty.summary("second", q))?;
    ensure(
        second["source"] == "second"
            && second["provenance"] == "project:other"
            && second["items"] == serde_json::json!([]),
        "empty second source",
    )?;

    let mut s = local(c);
    let mut items = inventory("## D\u{e9}pendances\n- 123: data\r\n");
    import(&mut s, c, &items, manual("manual"))?;
    let mut checked = items.clone();
    checked.items.insert(
        "excluded".into(),
        Record {
            problem: Some("unavailable".into()),
            ..record("old", "excluded")
        },
    );
    clients::confirm(&s, &checked, all())?;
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
            && s.plan.inputs["J3/prompt"] == "## D\u{e9}pendances\n- 123: data\r\n",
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
            .all(|part| error.english().contains(part))
            && indirect.history.len() == 1,
        &error.english(),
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

fn finish(s: &mut Session, node: &str, outcome: Outcome) -> Result<(), Message> {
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

fn completed_dependencies() -> Result<(), Message> {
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

    ensure(
        s.state.issued("J3") && s.plan.queue.as_ref().unwrap().jobs[2].after.contains("J2"),
        "INV-026: expected issued consumer J3 of J2",
    )?;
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

fn failure(c: &Catalog, outcome: Outcome) -> Result<Session, Message> {
    failure_in(c, outcome, "run")
}

fn failure_in(c: &Catalog, outcome: Outcome, run: &str) -> Result<Session, Message> {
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
    send(&mut s, Event::Begin { run_id: run.into() })?;
    finish(&mut s, "J2/step", ok())?;
    finish(&mut s, "J1/step", outcome)?;
    send(&mut s, Event::Stop)?;
    Ok(s)
}

fn correction() -> Add {
    Add {
        replace: true,
        ..add("A")
    }
}

fn replace(s: &mut Session, c: &Catalog) -> Result<(), Message> {
    import(s, c, &inventory("fixed"), correction())
}

pub(super) fn replacement(run: &str) -> Result<(Session, impl Fn(usize) -> [Event; 2]), Message> {
    let catalog = Catalog::read(PROJECT, &workflows())?;
    let mut s = failure_in(&catalog, failed(), run)?;
    send(&mut s, Event::Resume)?;
    send(&mut s, Event::Stop)?;

    let edit = s
        .select(&catalog, &mut inventory("fixed"), correction())?
        .edit;
    let proposal = s.plan.propose(&s.state, &catalog, edit)?;
    let review = proposal.review.ok_or("expected a withdrawal subject")?;
    let old = s.plan.queue.as_ref().ok_or("expected local queue")?;
    let new = proposal
        .plan
        .queue
        .as_ref()
        .ok_or("expected revised queue")?;
    let job = old.producer("first", "A").ok_or("missing document A")?;
    let fixed = new.producer("first", "A").ok_or("missing correction")?;
    let source = job.source.as_ref().unwrap();
    let changed = fixed.source.as_ref().unwrap();
    ensure(
        old.target.is_none()
            && old.jobs.len() == 3
            && job.job_id == "J1"
            && job.generation == 0
            && job.workflow == "read"
            && old.dependencies(&old.jobs[1])?.is_empty()
            && old.dependencies(&old.jobs[2])? == Names::from(["J1".into()])
            && new.revision == old.revision + 1
            && fixed.generation == 1
            && fixed.job_id == job.job_id
            && fixed.workflow == job.workflow
            && fixed.inputs == job.inputs
            && fixed.after == job.after
            && changed.fields == source.fields
            && changed.requires == source.requires
            && changed
                .document
                .as_ref()
                .is_some_and(|d| d.path == "inbox/A")
            && source
                .document
                .as_ref()
                .is_some_and(|d| d.path == "inbox/A")
            && source.revision != changed.revision
            && s.plan.inputs["J1/prompt"] == "original"
            && proposal.plan.inputs["J1/prompt"] == "fixed"
            && review.run_id == run
            && review.job_id == "J1"
            && review.generation == 0
            && review.attempts == ["J1:J1/step:1"],
        "expected only the text revision of first/A to change, with a review of J1 generation 0",
    )?;
    Ok((s, move |revision| {
        [
            Event::ReviewReplacement {
                revision,
                review: review.clone(),
            },
            Event::Revise {
                revision,
                plan: Box::new(proposal.plan.clone()),
            },
        ]
    }))
}

fn approval(key: &str) -> Event {
    Event::Answer {
        request_id: key.into(),
        answer: Answer::Approve,
    }
}

fn request(s: &Session) -> Result<String, Message> {
    ensure(s.state.requests().len() == 1, "expected one request")?;
    Ok(s.state.requests().keys().next().unwrap().clone())
}

pub(super) fn late(effect: bool) -> Event {
    Event::Reconciled {
        attempt_id: "J1:J1/step:1".into(),
        outcome: failed(),
        diagnostics: Diagnostics {
            irreversible_effect: effect,
            program_start: Some(ProgramStart::Confirmed),
            ..super::stopped()
        },
    }
}

fn races(c: &Catalog, seed: u64) -> Result<(), Message> {
    let mut s = failure(
        c,
        Outcome::Unknown {
            message: "interrupted".into(),
        },
    )?;
    let before = s.clone();
    ensure(
        s.state.unresolved("J1/step").is_some()
            && replace(&mut s, c).is_err()
            && s.plan == before.plan
            && s.history == before.history
            && s.state == before.state,
        "INV-026: unknown outcome replaced",
    )?;
    let stale = request(&s)?;
    if seed.is_multiple_of(2) {
        send(&mut s, approval(&stale))?;
    }
    send(&mut s, late(false))?;
    send(&mut s, Event::Resume)?;
    send(&mut s, Event::Stop)?;
    let retry = request(&s)?;
    let mut store = Memory::snapshot(&s);
    let mut other = store.read("run")?;
    s = store.read("run")?;
    let initial = s.plan.clone();
    let cursor = s.history.len();
    let edit = s.select(c, &mut inventory("fixed"), correction())?.edit;
    let next = s.plan.propose(&s.state, c, edit)?;
    if seed.is_multiple_of(2) {
        other.apply(&mut store.journal(), "run", approval(&retry), 1)?;
        ensure(
            matches!(
                s.revise(&mut store.journal(), "run", next, 1, || Ok(())),
                Err(Error::Conflict(_))
            ) && s.history.len() == cursor
                && replace(&mut other, c).is_err(),
            "INV-025: replacement superseded authorized retry",
        )?;
        clients::continuation(&store, "run", s, Event::Resume)?;
    } else {
        s.revise(&mut store.journal(), "run", next, 1, || Ok(()))?;
        ensure(
            matches!(
                other.apply(&mut store.journal(), "run", approval(&retry), 1),
                Err(Error::Stale)
            ) && other.history == store.records,
            "INV-025: retry survived withdrawal",
        )?;
        let withdraw = request(&s)?;
        clients::continuation(&store, "run", other, approval(&withdraw))?;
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
    let published = store.read("run")?;
    ensure(
        store.conflicts == 1
            && published.plan == initial
            && store.records.len() == cursor + 1
            && store.records[cursor].actions.is_empty()
            && if seed.is_multiple_of(2) {
                store.records[cursor].event == approval(&retry)
                    && published.state.requests().is_empty()
            } else {
                matches!(store.records[cursor].event, Event::ReviewReplacement { .. })
                    && published
                        .state
                        .requests()
                        .values()
                        .any(|q| q.replacement.is_some())
            },
        "INV-025: expected one answer or withdrawal request without changing the queue",
    )
}

fn later_evidence(c: &Catalog, seed: u64) -> Result<(), Message> {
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

fn cancel_withdrawal(c: &Catalog, mut stopped: Session) -> Result<(), Message> {
    let id = stopped
        .state
        .latest("J2/step")
        .ok_or("missing neighbor")?
        .attempt_id
        .clone();
    send(&mut stopped, Event::Stop)?;
    let mut interrupted = stopped.clone();
    finish(
        &mut interrupted,
        "J2/step",
        Outcome::Unknown {
            message: "lost".into(),
        },
    )?;
    clients::resume_after_answer(&interrupted, &inventory("fixed"), correction())?;
    let cursor = stopped.history.len();
    ensure(
        stopped.state.running().eq([&id])
            && import(
                &mut stopped,
                c,
                &inventory("fixed"),
                Add {
                    replace: true,
                    ..add("J1")
                },
            )
            .is_err()
            && stopped.history.len() == cursor
            && stopped.state.running().eq([&id]),
        "INV-026: replaced J2 before release",
    )?;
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
            ) && matches!(restored.apply(&mut db.journal(), "run", reopen, 2), Err(Error::Request(message)) if message.english().contains("final cancellation"))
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

fn budgets(c: &Catalog, mut s: Session) -> Result<(), Message> {
    let temporary = |s: &mut Session, node: &str| {
        let attempt_id = s
            .state
            .latest(node)
            .ok_or("missing attempt")?
            .attempt_id
            .clone();
        send(
            s,
            Event::Finished {
                attempt_id,
                outcome: super::agents::temporary(),
                diagnostics: Diagnostics {
                    program_start: Some(ProgramStart::NotStarted),
                    ..super::stopped()
                },
            },
        )
    };
    for node in ["J1/step", "J2/step"] {
        temporary(&mut s, node)?;
    }
    finish(&mut s, "J2/step", ok())?;
    finish(&mut s, "J1/step", failed())?;
    send(&mut s, Event::Stop)?;
    let both = Map::from([("J1/step".into(), 1), ("J2/step".into(), 1)]);
    ensure(
        s.state.retries() == both,
        "INV-026: expected one retry per job",
    )?;
    replace(&mut s, c)?;
    let review = request(&s)?;
    send(&mut s, approval(&review))?;
    ensure(
        s.state.retries() == both,
        "INV-026: consent reset retry budgets",
    )?;
    replace(&mut s, c)?;
    ensure(
        s.state.retries() == Map::from([("J2/step".into(), 1)]) && s.attempts().len() == 4,
        "INV-026: expected only the J1 budget to reset, keeping both histories",
    )?;

    send(&mut s, Event::Resume)?;
    send(&mut s, Event::Wake)?;
    temporary(&mut s, "J1/step")?;
    ensure(
        s.state.retries() == both
            && s.state.latest("J1/step").is_some_and(|a| {
                a.attempt_id == "J1:J1/step:4" && a.inputs["prompt"].value == "fixed"
            })
            && s.step("J1/step").attempts.len() == 2,
        "INV-026: new generation did not receive its own retry",
    )?;
    s.replay()
}

fn multiple(c: &Catalog) -> Result<(), Message> {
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
    budgets(c, s.clone())?;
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
                    && view.advice.resolution.english().contains("J1")
                    && view.advice.resolution.english().contains("add --replace")
                    && view
                        .advice
                        .next_read
                        .as_ref()
                        .is_some_and(|a| a[0] == "queue")
                    && view
                        .into_queue()
                        .advice
                        .next_read
                        .as_ref()
                        .is_some_and(|a| a[0] == "status"),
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

fn workflows() -> Map<String> {
    Map::from([
        ("read".into(), READ.into()),
        ("outer".into(), READ.replace("read@1", "child@1")),
        (
            "incompatible".into(),
            READ.replace("prompt", "other")
                .replace("inputs.other", "inputs.prompt"),
        ),
    ])
}

fn replacement_history() -> Result<(), Message> {
    use super::queue::out;
    use serde_json::json;
    let project = format!(
        r#"{}
[operations."review@1"]
kind="external"
argv=["review"]
inputs.subject={{type="string"}}
outputs.accepted={{type="boolean"}}
[operations."recheck@1"]
kind="external"
argv=["recheck"]
inputs.subject={{type="string"}}
inputs.issues={{type="array"}}
outputs.accepted={{type="boolean"}}"#,
        PROJECT.replace(
            "argv=[\"read\"]",
            "argv=['read']\noutputs.text={type='string'}"
        )
    );
    let graph = format!(
        r#"{READ}
maxRepairs=1
[[nodes]]
id="review"
uses="review@1"
check=true
inputs.subject={{from="step.text"}}
[[nodes]]
id="recheck"
uses="recheck@1"
check=true
inputs.subject={{from="step.text"}}
inputs.issues={{rejections=["review"]}}"#
    );
    let c = Catalog::read(&project, &Map::from([("read".into(), graph)]))?;
    let mut s = local(&c);
    import(&mut s, &c, &inventory("original"), add("A"))?;
    send(
        &mut s,
        Event::Begin {
            run_id: "run".into(),
        },
    )?;
    finish(&mut s, "J1/step", out("text", json!("same")))?;
    finish(&mut s, "J1/review", out("accepted", json!(false)))?;
    for generation in 0..=1 {
        finish(&mut s, "J1/step", out("text", json!("same")))?;
        finish(&mut s, "J1/review", out("accepted", json!(true)))?;
        let a = s.state.latest("J1/recheck").ok_or("missing recheck")?;
        ensure(
            a.inputs["issues"]
                .value
                .as_array()
                .is_some_and(|v| v.len() == 1 - generation),
            "INV-024: stale feedback after replacement",
        )?;
        if generation == 0 {
            finish(&mut s, "J1/recheck", failed())?;
            send(&mut s, Event::Stop)?;
            replace(&mut s, &c)?;
            let consent = approval(&request(&s)?);
            send(&mut s, consent)?;
            replace(&mut s, &c)?;
            send(&mut s, Event::Resume)?;
            send(&mut s, Event::Wake)?;
        }
    }
    s.replay()
}

pub(super) fn run(seed: u64) -> Result<Session, Message> {
    replacement_history()?;
    let agents = Catalog::read(
        &PROJECT.replace(
            "[operations.'read@1']\nkind=\"external\"\nargv=[\"read\"]",
            "[agents.codex]\nexecutor='codex'\n[operations.'read@1']\nkind='agent'\nagent='codex'\ninstruction='read'",
        ),
        &workflows(),
    )?;
    let mut branch = failure(&agents, failed())?;
    let step = "J1/step";
    let old = branch.retry_proposal("run", step)?;
    let switch = super::switch_to(&branch, step, "claude");
    send(&mut branch, switch)?;
    let mut changed = branch.clone();
    send(&mut changed, Event::Resume)?;
    ensure(
        send(&mut changed, old.event(0)).is_err(),
        "retry after mode change",
    )?;
    replace(&mut branch, &agents)?;
    let review = request(&branch)?;
    clients::invalid_retry_job(&branch)?;
    for approved in [false, true] {
        if approved {
            send(&mut branch, approval(&review))?;
        }
        let history = branch.report();
        ensure(
            branch.retry_proposal("run", step).is_err()
                && send(&mut branch, old.event(0)).is_err()
                && branch.report() == history,
            "INV-026: retry cancelled withdrawal",
        )?;
    }
    replace(&mut branch, &agents)?;
    send(&mut branch, Event::Resume)?;
    send(&mut branch, Event::Wake)?;
    ensure(
        branch.state.latest(step).unwrap().assignment.provider() == Some("claude"),
        "switch did not survive a new generation",
    )?;
    finish(&mut branch, step, failed())?;
    ensure(
        send(&mut branch, old.event(0)).is_err()
            && branch.retry_proposal("run", step)?.attempt_id != old.attempt_id,
        "retry crossed generation",
    )?;
    let files = workflows();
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
    ranked(&c)?;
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
    if seed == 42 {
        let mut copy = s.clone();
        let cursor = s.history.len();
        let files = inventory("fixed");
        let preview = clients::add(&mut copy, &files, correction(), true)?;
        let first = clients::add(&mut copy, &files, correction(), false)?;
        ensure(
            copy.history.len() == cursor + 1
                && first["requestCreated"] == true
                && first["started"] == true
                && first["queue"] == first["change"]["before"]
                && first["queue"]["jobs"][0]["generation"] == 0
                && first["change"]["reused"] == serde_json::json!([])
                && first["request"]["replacement"] == preview["change"]["replacement"]
                && first["request"]["requestId"] == request(&copy)?
                && preview["plan"]["queue"]["jobs"][0]["generation"] == 1,
            "withdrawal confused with replacement",
        )?;
        let again = clients::add(&mut copy, &files, correction(), false)?;
        ensure(
            copy.history.len() == cursor + 1
                && again["requestCreated"] == false
                && again["request"] == first["request"]
                && again["change"] == first["change"]
                && again["queue"] == first["queue"],
            "withdrawal repeated or changed assignment",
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
    let expected = if seed.is_multiple_of(2) {
        import(&mut s, &c, &inventory("final"), correction())?;
        ensure(
            s.state.requests().is_empty() && s.plan.queue.as_ref().unwrap().jobs[0].generation == 2,
            "unissued generation required consent",
        )?;
        "final"
    } else {
        "fixed"
    };
    send(&mut s, Event::Resume)?;
    // Keep the reservation visible until the late receipt and duplicate answer.
    let mut db = Memory::snapshot(&s);
    s.apply(&mut db.journal(), "run", Event::Wake, s.time())?;
    let latest = s
        .state
        .latest("J1/step")
        .ok_or("missing new attempt")?
        .clone();
    ensure(
        latest.attempt_id == "J1:J1/step:2"
            && latest.inputs["prompt"].value == expected
            && s.state.latest("J3/step").is_none()
            && s.state.reservations().eq([&latest])
            && s.state.requests().is_empty()
            && s.state.withdrawals().is_empty(),
        "INV-026: wrong replacement dispatch",
    )?;
    let before = db.read("run")?;
    ensure(
        matches!(
            s.apply(&mut db.journal(), "run", late(true), s.time()),
            Err(Error::Request(_))
        ),
        "INV-026: old receipt accepted after replacement",
    )?;
    s.apply(&mut db.journal(), "run", approval(&review), s.time())?;
    ensure(
        db.records == before.history
            && s.history == before.history
            && s.plan == before.plan
            && s.state == before.state,
        "INV-026: old receipt or consent changed the new reservation",
    )?;
    let site = super::site(&s.plan, &latest);
    send(
        &mut s,
        Event::Admit {
            attempt_id: latest.attempt_id,
            site,
        },
    )?;
    finish(&mut s, "J1/step", ok())?;
    ensure(
        s.state.running().eq(["J3:J3/step:1"])
            && matches!(s.state.status("J1"), Some(Status::Succeeded { .. })),
        "INV-026: expected J3 after corrected J1",
    )?;
    finish(&mut s, "J3/step", ok())?;
    ensure(
        matches!(s.state.result(), Status::Succeeded { .. }) && s.attempts().len() == 4,
        "reran neighbor",
    )?;
    Ok(s)
}
