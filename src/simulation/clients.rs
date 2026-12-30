use crate::app::WriteCheck;
use crate::locale::Locale;
use crate::message::Message;
// Two independent front ends open the same in-memory journal. The real
// operator still selects the address, checks rights and commits each change.
use serde_json::{Value, json};
use std::cell::RefCell;

use super::{Memory, Simulation};
use crate::app::{
    Answer, Build, Catalog, Delivery, Error, Event, Map, Plan, Recovery, Runtime, Session, Storage,
    Target, WriteError,
    activity::Open,
    control::{Change, Host, Operator, Registry, Reply, Request},
    runs::{Address, Destination, Entry, Selection, Use},
    sources::{Basis, Inventory, Reading},
};

const ID: &str = "simulation";

#[derive(Clone, Copy)]
struct Client<'a> {
    journal: &'a RefCell<Memory>,
    build: &'a Build,
    root: &'a str,
    project: &'a Plan,
    executor: bool,
    live: bool,
    inventory: Option<&'a Inventory>,
    agents: Option<&'a str>,
    // The project as it is now, when it has moved on from the queue.
    current: Option<&'a crate::app::Sources>,
    // What another client does while this one reads its source.
    meanwhile: Option<&'a dyn Fn() -> Change>,
}

impl<'a> Client<'a> {
    fn new(journal: &'a RefCell<Memory>, build: &'a Build, project: &'a Plan) -> Self {
        Self {
            journal,
            build,
            root: &project.workspace,
            project,
            executor: false,
            live: false,
            inventory: None,
            agents: None,
            current: None,
            meanwhile: None,
        }
    }

    fn change(&self, observed: Option<(&str, usize)>, change: Change) -> Result<Reply, Error> {
        self.targeted(Some(ID.into()), observed, change)
    }

    fn targeted(
        &self,
        run: Option<String>,
        observed: Option<(&str, usize)>,
        change: Change,
    ) -> Result<Reply, Error> {
        let mut run_id = None;
        let outbox = matches!(change, Change::Retry { .. }).then(crate::app::Outbox::default);
        let mut operator = Operator {
            host: self,
            run_id: &mut run_id,
            observed,
            outbox: outbox.as_ref(),
        };
        operator.execute(
            Request::Change { run, change },
            |_, _| crate::app::Monitor::Batch,
            || {},
        )
    }
}

// State equality includes running attempts, reservations, requests and results.
// Compare the next committed decision too, including its actions and notices.
pub(super) fn continuation(
    db: &Memory,
    id: &str,
    mut local: Session,
    next: Event,
) -> Result<Session, Message> {
    db.sync(id, &mut local)?;
    let mut full = db.read(id)?;
    let same = |a: &Session, b: &Session| {
        a.plan == b.plan && a.history == b.history && a.state == b.state && a.receipts == b.receipts
    };
    if !same(&local, &full) || full.history != db.records {
        return Err("INV-025: synchronization and full replay disagree".into());
    }

    let now = full.time() + 1;
    for s in [&mut local, &mut full] {
        let mut copy = Memory::snapshot(s);
        s.apply(&mut copy.journal(), id, next.clone(), now)?;
        if copy.records != s.history || s.history.len() != db.records.len() + 1 {
            return Err("INV-025: expected one published continuation".into());
        }
    }
    if !same(&local, &full) {
        return Err("INV-025: different decisions after synchronization and replay".into());
    }
    Ok(full)
}

fn competing_answers(session: &Session, key: &str) -> Result<(), Message> {
    let answer = |value: &str| Event::Answer {
        request_id: key.into(),
        answer: Answer::Text(value.into()),
    };
    let now = session.time() + 1;
    for value in ["go", "other"] {
        let mut db = Memory::snapshot(session);
        let mut winner = db.read(ID)?;
        let mut peer = db.read(ID)?;
        winner.apply(&mut db.journal(), ID, answer("go"), now)?;
        let result = peer.apply(&mut db.journal(), ID, answer(value), now);
        if !matches!(
            (value, result),
            ("go", Ok(())) | ("other", Err(Error::Stale))
        ) || db.conflicts != 1
            || db.records.len() != session.history.len() + 1
            || db.records != winner.history
            || peer.history != db.records
            || !db
                .records
                .last()
                .is_some_and(|r| r.event == answer("go") && r.actions.is_empty())
        {
            return Err(
                format!("INV-025: expected one published answer after competing {value}").into(),
            );
        }
        continuation(&db, ID, peer, Event::Wake)?;
    }
    Ok(())
}

pub(super) fn retry_takeover(s: &Session, step: &str) -> Result<(), Message> {
    let db = RefCell::new(Memory::snapshot(s));
    let build = Build {
        version: "local".into(),
        sha256: "fixture".into(),
    };
    let client = Client {
        live: true,
        ..Client::new(&db, &build, &s.plan)
    };
    let proposal = s.retry_proposal(ID, step)?;
    let reply = client.change(None, proposal.confirm(1))?;
    let restored = client.read(ID)?;
    let consent = &restored.history[proposal.cursor];
    if consent.notifications.len() != 1
        || !restored
            .receipts
            .iter()
            .any(|(key, d)| !s.receipts.contains_key(key) && *d == Delivery::Delivered)
    {
        return Err("independent retry lost long-running notification".into());
    }
    if !matches!(reply, Reply::Report(..))
        || restored
            .history
            .iter()
            .filter(|r| matches!(r.event, Event::Retry { .. }))
            .count()
            != 1
    {
        return Err("client left a reservation after driver exit".into());
    }
    let attempts = restored.step(step).attempts;
    if attempts.len() != 3
        || attempts[1].site.is_some()
        || attempts[2].site.is_none()
        || attempts[2].action.retry.is_some()
        || attempts[2].action.session.is_some()
        || attempts[2].action.recovery.is_empty()
    {
        return Err("takeover failed to reissue T2 as T3".into());
    }
    Ok(())
}

// Only the client that committed the answer can offer that exact version
// to a new driver. Another job in the same queue may need a withdrawal.
pub(super) fn resume_after_answer(
    s: &Session,
    items: &Inventory,
    add: crate::app::queue::Add,
) -> Result<(), Message> {
    let build = Build {
        version: "local".into(),
        sha256: "fixture".into(),
    };
    let store = RefCell::new(Memory::snapshot(s));
    let screen = Client::new(&store, &build, &s.plan);
    let peer = Client {
        inventory: Some(items),
        ..screen
    };
    let key = s
        .state
        .requests()
        .keys()
        .next()
        .ok_or("missing question")?
        .clone();
    let shown_card = s.approval(&key, false).ok_or("missing approval")?;
    let approve = || Change::Decide {
        shown: shown_card.clone(),
        approve: true,
    };
    let withdraw = || {
        peer.change(
            None,
            Change::Add {
                add: add.clone(),
                preview: false,
            },
        )
    };
    let shown = Some((ID, 0));
    let before = s.history.len();
    store.borrow_mut().lose_reply = true;
    if !matches!(screen.change(shown, approve()), Err(Error::Storage(m)) if m.english().contains("Approval is recorded"))
        || store.borrow().records.len() != before + 1
    {
        return Err("ambiguous consent was repeated or lost".into());
    }

    *store.borrow_mut() = Memory::snapshot(s);
    let Reply::Continue { cursor, .. } = screen.change(shown, approve())? else {
        return Err("missing resume after consent".into());
    };
    if cursor != before + 1 || screen.change(shown, approve()).is_ok() {
        return Err("duplicate approval allowed takeover".into());
    }
    withdraw()?;
    let saved = peer.read(ID)?;
    if !matches!(
        screen.change(None, Change::ResumeAfter(cursor)),
        Err(Error::Conflict(_))
    ) || saved.history != peer.read(ID)?.history
        || !matches!(&saved.history[before..], [a,b] if matches!(&a.event, Event::Answer {request_id, answer: Answer::Approve} if request_id == &key)
            && matches!(b.event, Event::ReviewReplacement { .. }) && a.actions.is_empty() && b.actions.is_empty())
    {
        return Err("resume overrode another client's withdrawal".into());
    }

    *store.borrow_mut() = Memory::snapshot(s);
    withdraw()?;
    let pending = peer.read(ID)?;
    let request = pending
        .state
        .requests()
        .values()
        .find(|q| q.replacement.is_some())
        .ok_or("missing withdrawal")?;
    peer.change(
        None,
        Change::Answer {
            request: request.request_id.clone(),
            read: Box::new(|| Ok(Answer::Approve)),
        },
    )?;
    let approved = peer.read(ID)?;
    if pending.retry_and_resume(false).is_some()
        || approved.retry_and_resume(false).is_some()
        || approved.state.withdrawals().is_empty()
        || approved.state.requests().len() != 1
        || screen.change(shown, approve()).is_ok()
        || peer.read(ID)?.history != approved.history
    {
        return Err("joint approval bypassed a withdrawal".into());
    }
    Ok(())
}

pub(super) fn invalid_retry_job(s: &Session) -> Result<(), Message> {
    let db = RefCell::new(Memory::snapshot(s));
    let build = Build {
        version: "local".into(),
        sha256: "fixture".into(),
    };
    let client = Client::new(&db, &build, &s.plan);
    for confirmation in [None, Some("token".into())] {
        let change = Change::Retry {
            step: "J1".into(),
            confirmation,
        };
        if !matches!(client.change(None, change), Err(Error::Request(_))) {
            return Err("job ID accepted as retry target".into());
        }
    }
    Ok(())
}

pub(super) fn answers(session: &Session) -> Result<Memory, Message> {
    let store = RefCell::new(Memory::snapshot(session));
    let build = Build {
        version: "local".into(),
        sha256: "fixture".into(),
    };
    let cli = Client::new(&store, &build, &session.plan);
    let screen = Client { ..cli };
    let key = session
        .state
        .requests()
        .keys()
        .next()
        .ok_or("expected question")?;
    competing_answers(session, key)?;
    let answer = |value: &str| {
        let text = value.to_owned();
        Change::Answer {
            request: key.clone(),
            read: Box::new(move || Ok(Answer::Text(text))),
        }
    };

    let observed_store = RefCell::new(Memory::snapshot(session));
    let owner = Client {
        journal: &observed_store,
        ..cli
    };
    let peer = Client {
        live: true,
        ..owner
    };
    peer.change(None, Change::Pause)?;
    let Reply::Snapshot(snapshot) = peer.change(None, Change::Resume)? else {
        return Err("live resume did not return a snapshot".into());
    };
    super::public("resume", snapshot)?;
    let Reply::Snapshot(report) = owner.change(None, Change::Cancel { clean: false })? else {
        return Err("abandon did not return the final report".into());
    };
    super::public("cancel", serde_json::json!({"status":report}))?;
    let cursor = owner.read(ID)?.history.len();
    owner.change(None, Change::Cancel { clean: false })?;
    if owner.read(ID)?.history.len() != cursor
        || !matches!(
            owner.change(None, Change::Cancel { clean: true }),
            Err(Error::Request(_))
        )
        || owner.change(None, answer("late")).is_ok()
    {
        return Err("closed cancellation accepted a stale decision".into());
    }

    let initial = cli.journal.borrow().records.len();
    let observed = Some((ID, 0));
    let outside = Client {
        root: "/elsewhere",
        ..cli
    };
    let executor = Client {
        executor: true,
        ..cli
    };
    for client in [outside, executor] {
        for source in [None, observed] {
            if !matches!(client.change(source, answer("go")), Err(Error::Request(_))) {
                return Err("write from unauthorized client".into());
            }
        }
    }
    if !matches!(
        screen.change(Some(("other", 0)), answer("go")),
        Err(Error::Conflict(_))
    ) || cli.journal.borrow().records.len() != initial
    {
        return Err("changed the wrong run".into());
    }

    let mut observer = cli.read(ID)?;
    for (client, source) in [(cli, None), (screen, observed)] {
        let Reply::Answer(request, result) = client.change(source, answer("go"))? else {
            return Err("missing answer result".into());
        };
        if request != *key
            || !result.needs_resume
            || !matches!(client.change(source, answer("other")), Err(Error::Stale))
            || client.journal.borrow().records.len() != initial + 1
        {
            return Err("two clients disagreed on an answer".into());
        }
        cli.sync(ID, &mut observer)?;
        let full = cli.read(ID)?;
        if observer.history != full.history
            || observer.state != full.state
            || serde_json::json!(observer.inbox()) != serde_json::json!(full.inbox())
            || observer.answer_result(false, key).next != full.answer_result(false, key).next
            || observer.summary(ID, false, observer.time()) != full.summary(ID, false, full.time())
        {
            return Err("incremental and full replay disagree after an answer".into());
        }
    }
    Ok(store.into_inner())
}

// Exercise the operator against a copy, keeping wall-clock timestamps out of the scenario.
pub(super) fn edit(s: &mut Session, items: &Inventory, change: Change) -> Result<Value, Message> {
    let command = match change {
        Change::Add { .. } => "add",
        Change::Move { .. } => "move",
        Change::Remove { .. } => "remove",
        _ => unreachable!(),
    };
    let store = RefCell::new(Memory::snapshot(s));
    let build = Build {
        version: "local".into(),
        sha256: "fixture".into(),
    };
    let client = Client {
        inventory: Some(items),
        ..Client::new(&store, &build, &s.plan)
    };
    let result = client.change(None, change);
    let saved = client.read(ID)?;
    if result.is_err() && saved.history != s.history {
        return Err("partial edit after rejection".into());
    }
    let Reply::Edited(edit) = result? else {
        return Err("missing queue edit".into());
    };
    let data = super::public(command, &edit)?;
    let compare = |listing: &Value, state: &Session| {
        let view = state.summary(ID, false, state.time()).into_queue();
        let jobs = listing["jobs"].as_array().unwrap();
        listing["order"] == json!(view.order)
            && listing["revision"] == view.revision
            && jobs.len() == view.jobs.len()
            && jobs.iter().zip(&view.jobs).all(|(job, row)| {
                job["jobId"] == row.job_id
                    && job["generation"] == row.generation.unwrap()
                    && job["workflow"] == row.workflow
                    && job["source"] == json!(row.source)
            })
    };
    let delta = &data["change"];
    if !compare(&delta["before"], s)
        || delta.as_object().unwrap().len() != 4
        || data.get("confirmation").is_some()
        || data.get("request").is_some() != data.get("requestCreated").is_some()
        || data.get("plan").is_some() == data.get("queue").is_some()
        || if data.get("plan").is_some() {
            saved.history != s.history || data.get("request").is_some()
        } else {
            !compare(&data["queue"], &saved)
        }
    {
        return Err(format!("{command}: reply disagrees with queue").into());
    }
    *s = saved;
    Ok(data)
}

pub(super) fn add(
    s: &mut Session,
    items: &Inventory,
    add: crate::app::queue::Add,
    preview: bool,
) -> Result<Value, Message> {
    edit(s, items, Change::Add { add, preview })
}

pub(super) fn edits(session: &Session) -> Result<(), Message> {
    let store = RefCell::new(Memory::snapshot(session));
    let build = Build {
        version: "local".into(),
        sha256: "fixture".into(),
    };
    let cli = Client::new(&store, &build, &session.plan);
    let screen = Client { ..cli };
    let revision = session.plan.queue.as_ref().unwrap().revision;
    let first = |id: &str| Change::Move {
        key: id.into(),
        before: None,
    };

    let Reply::Edited(edit) = cli.change(None, first("J2"))? else {
        return Err("missing revision".into());
    };
    let cursor = cli.journal.borrow().records.len();
    if !matches!(
        screen.change(Some((ID, revision)), first("J1")),
        Err(Error::Conflict(_))
    ) || cli.journal.borrow().records.len() != cursor
    {
        return Err("stale edit reached storage".into());
    }

    let Reply::Edited(next) = screen.change(Some((ID, edit.after().revision)), first("J1"))? else {
        return Err("missing second revision".into());
    };
    if super::public("move", &next)?["change"]["before"] != super::public("move", &edit)?["queue"]
        || next.after().jobs[0].job_id != "J1"
        || cli.journal.borrow().records.len() != cursor + 1
    {
        return Err("queue views diverged".into());
    }
    Ok(())
}

pub(super) fn controls(s: &Session) -> Result<(), Message> {
    let build = Build {
        version: "local".into(),
        sha256: "fixture".into(),
    };
    let store = RefCell::new(Memory::snapshot(s));
    let peer = Client {
        live: true,
        ..Client::new(&store, &build, &s.plan)
    };
    let selected = peer.index()?.remove(0);
    let mut other = selected.clone();
    other.address.id = "other".into();
    let request = Selection::Project(
        peer.root.into(),
        s.plan.queue.as_ref().unwrap().target.clone(),
    );
    let usage = Use::Cancel { clean: false };
    if !matches!(crate::app::runs::select(&[selected.clone(),other.clone()], &request, usage),
        Err(e) if e.contains(ID) && e.contains("other") && e.contains("--run"))
        || Destination::Saved(selected.clone())
            .confirm(&Selection::Id(other.address.id), usage)
            .is_ok()
    {
        return Err("ambiguous selection or redirected cancellation".into());
    }
    for screen in [false, true] {
        let copy = RefCell::new(Memory::snapshot(s));
        let client = Client {
            journal: &copy,
            live: screen,
            ..peer
        };
        if screen && !s.state.finished() {
            client.change(Some((ID, 0)), Change::Stop)?;
            if client.change(Some((ID, 0)), Change::Resume).is_ok() {
                return Err("late toggle resumed a stopped run".into());
            }
        }
        let cancel = Change::Cancel { clean: false };
        if screen {
            client.change(Some((ID, 0)), cancel)?;
        } else {
            let result = client.targeted(None, None, cancel);
            if s.state.finished() {
                result?;
            } else if !matches!(result, Err(Error::Runtime(_))) {
                return Err("lost driver falsely confirmed release".into());
            }
        }
        let after = client.read(ID)?;
        if after.state.mode() != crate::app::Mode::Abandon
            || !after.state.requests().is_empty()
            || screen && !s.state.finished() && after.closed()
        {
            return Err("cancellation lost requests or reservations".into());
        }
        if after.closed()
            && client
                .targeted(None, None, Change::Cancel { clean: false })
                .is_ok()
        {
            return Err("implicit cancellation selected history".into());
        }
    }
    Ok(())
}

pub(super) fn cancellation(s: &Session, job: crate::app::queue::Add) -> Result<(), Message> {
    use crate::app::queue::Add;

    if s.state.finished() || s.state.issued("J3") {
        return Err("expected occupied slots and waiting J3".into());
    }
    let build = Build {
        version: "local".into(),
        sha256: "fixture".into(),
    };
    let store = RefCell::new(Memory::snapshot(s));
    let client = Client::new(&store, &build, &s.plan);
    let observed = Some((ID, s.plan.queue.as_ref().unwrap().revision));
    let add = |preview, confirmation| Change::Add {
        add: Add {
            confirmation,
            ..job.clone()
        },
        preview,
    };
    let edits = || {
        [
            Change::Move {
                key: "J3".into(),
                before: None,
            },
            Change::Remove {
                key: "J3".into(),
                abandon: false,
            },
        ]
    };
    let Reply::Edited(preview) = client.change(observed, add(true, None))? else {
        return Err("missing preview before Cancel".into());
    };
    let token = preview
        .confirmation()
        .ok_or("missing confirmation")?
        .to_owned();
    for stopped in [false, true] {
        let copy = RefCell::new(Memory::snapshot(s));
        let peer = Client {
            journal: &copy,
            ..client
        };
        if stopped {
            peer.read(ID)?
                .apply(&mut copy.borrow_mut().journal(), ID, Event::Stop, 1)?;
        }
        for edit in edits() {
            if !matches!(peer.change(None, edit)?, Reply::Edited(_)) {
                return Err("valid queue edit refused".into());
            }
        }
    }

    let mut cancelled = client.read(ID)?;
    cancelled.apply(&mut store.borrow_mut().journal(), ID, Event::Cancel, 2)?;
    if cancelled.closed() {
        return Err("INV-017: premature cancellation".into());
    }
    for edit in edits()
        .into_iter()
        .chain([add(true, None), add(false, None)])
    {
        if !matches!(client.change(None, edit), Err(Error::Request(message)) if message.english().contains("final cancellation"))
        {
            return Err(
                "INV-017: expected invalid_request for a fresh edit during cancellation".into(),
            );
        }
    }
    if !matches!(
        client.change(observed, add(false, Some(token))),
        Err(Error::Conflict(_))
    ) {
        return Err("INV-017: expected version conflict for stale confirmation".into());
    }
    let restored = client.read(ID)?;
    if restored.history != cancelled.history || restored.plan != s.plan {
        return Err("INV-017: rejected edit changed journal or queue".into());
    }
    Ok(())
}

impl Storage for Client<'_> {
    fn read(&self, id: &str) -> Result<Session, Message> {
        self.journal.borrow().read(id)
    }

    fn sync(&self, id: &str, session: &mut Session) -> Result<(), Message> {
        self.journal.borrow().sync(id, session)
    }

    fn receipt(&mut self, id: &str, key: &str, d: &Delivery) -> Result<(), Message> {
        self.journal.borrow_mut().receipt(id, key, d)
    }

    fn append(
        &mut self,
        id: &str,
        commit: crate::app::Commit<'_>,
        check: WriteCheck<'_>,
    ) -> Result<(), WriteError> {
        // The other driver observed consent and reserved T2 but dropped
        // its lease before admission, before the client can refresh.
        let race = self.live && matches!(commit.record.event, Event::Retry { .. });
        let mut db = self.journal.borrow_mut();
        db.append(id, commit, check)?;
        if race {
            let mut driver = db.read(id)?;
            driver
                .apply(&mut db.journal(), id, Event::Wake, driver.time())
                .map_err(Message::from)?;
            self.live = false;
        }
        Ok(())
    }
}

impl Registry for Client<'_> {
    type Access = ();
    type Election = ();
    type Driver = ();

    fn index(&self) -> Result<Vec<Entry>, Message> {
        let s = self.read(ID)?;
        let address = Address {
            id: ID.into(),
            workspace: s.plan.workspace.clone(),
            scope: s.plan.scope(),
            build: self.build.clone(),
        };
        Ok(vec![Entry {
            address,
            version: s.history.len(),
            closed: s.closed(),
            created: 1,
        }])
    }

    fn catalog(&self) -> Result<Vec<Entry>, Message> {
        self.index()
    }

    fn bind(&mut self, _: &Entry) -> Result<&(), Message> {
        Ok(&())
    }

    fn recover_creation(&self, _: &Entry) -> Result<(), Message> {
        Ok(())
    }

    fn create(&mut self, _: &str, _: &Plan, _: Build, _: Option<String>) -> Result<(), Message> {
        Err("unexpected creation".into())
    }

    fn election(&self, _: &str) -> Result<(), Message> {
        Ok(())
    }

    fn driver(&self, _: &str) -> Result<Option<()>, Message> {
        Ok((!self.live).then_some(()))
    }

    fn live(&self, _: &str) -> Result<bool, Message> {
        Ok(self.live)
    }

    fn refresh(&self, id: &str, session: &mut Session) -> Result<bool, Message> {
        self.sync(id, session)?;
        self.live(id)
    }
}

impl Host for Client<'_> {
    fn agents(&self) -> Result<crate::app::Project, Error> {
        let source = self
            .agents
            .or_else(|| {
                self.project
                    .queue
                    .as_ref()
                    .map(|q| q.catalog.project.as_str())
            })
            .ok_or_else(|| Error::Request("missing simulation project".into()))?;
        crate::app::Project::read_agents(source).map_err(|e| Error::project(e.into()))
    }

    fn check_program(&self, _: &str, _: &crate::app::AgentAssignment) -> Result<(), Error> {
        Ok(())
    }

    fn warn(&self, _: &Message) {}

    type Database = Self;
    type Transfer = ();

    fn database(&self, _: Use) -> Result<Self, Message> {
        Ok(*self)
    }

    fn retained(&self, _: &str, _: &Session) -> Result<(), Message> {
        Ok(())
    }

    fn reopen(&self, _: &Self, _: &Entry) -> Result<(), Message> {
        Ok(())
    }

    fn workspace(&self) -> Result<String, Error> {
        Ok(self.root.into())
    }

    fn executor(&self) -> bool {
        self.executor
    }

    fn build(&self) -> Option<&Build> {
        Some(self.build)
    }

    fn receive(&self) -> Result<Option<(Destination, ())>, Error> {
        Ok(None)
    }

    fn accept(&self, _: (), _: Option<&()>) -> Result<(), Error> {
        Err(Error::Build("unexpected transfer".into()))
    }

    fn pin(&self, _: Selection, _: Option<String>) -> Error {
        Error::Build("unexpected pin".into())
    }

    fn forward(&self, _: &Entry, _: &()) -> Error {
        Error::Build("unexpected transfer".into())
    }

    fn runtime<'a>(&'a self, _: &'a str) -> Result<impl Runtime + Recovery + 'a, Error> {
        Ok(Simulation::default())
    }

    fn program(&self, _: &str) -> Option<&'static str> {
        None
    }

    fn journal<'a>(&self, db: &'a mut Self) -> crate::app::Journal<'a> {
        let channel = crate::app::Channel::Async(|_| Ok(Box::new(|| Ok(true))));
        crate::app::Journal::new(
            db,
            Map::from([("desktop".into(), channel)]),
            Locale::ENGLISH,
        )
    }

    fn deliver_answer(&self, _: &Self, _: &str, _: usize, _: usize) -> Result<(), Message> {
        unreachable!("no asynchronous channels registered")
    }

    fn output(&self) -> Open {
        super::missing_output().open
    }

    fn catalog(&self) -> Result<Catalog, Error> {
        let source = self.sources()?;
        Catalog::read_sources(&source).map_err(Error::Project)
    }

    fn queue_workspace(&self) -> Result<crate::app::QueueWorkspace, Error> {
        Ok(self.project.execution.queue_workspace)
    }

    fn sources(&self) -> Result<crate::app::Sources, Error> {
        let saved = &self.project.queue.as_ref().unwrap().catalog;
        Ok(self.current.unwrap_or(saved).clone())
    }

    fn scope(&self, _: &str) -> Result<Target, Error> {
        self.project
            .queue
            .as_ref()
            .and_then(|q| q.target.clone())
            .ok_or_else(|| Error::Git("no target".into()))
    }

    fn ensure_base(&self, _: &str, _: &str, _: &Target, _: bool) -> Result<(), Error> {
        Ok(())
    }

    fn read_source(&self, _: &Basis) -> Result<Reading, Error> {
        if let Some(change) = self.meanwhile {
            let peer = Self {
                meanwhile: None,
                ..*self
            };
            peer.change(None, change())?;
        }
        self.inventory
            .cloned()
            .map(Reading::Ready)
            .ok_or_else(|| Error::Request("unexpected inventory".into()))
    }
}

// The run may go on while a source is read. The queue may not change.
pub(super) fn meanwhile(
    session: &Session,
    items: &Inventory,
    add: &crate::app::queue::Add,
    waiting: &str,
) -> Result<(), Message> {
    let build = Build {
        version: "local".into(),
        sha256: "fixture".into(),
    };
    let edits: [(&dyn Fn() -> Change, bool); 2] = [
        (&|| Change::Pause, true),
        (
            &|| Change::Remove {
                key: waiting.into(),
                abandon: false,
            },
            false,
        ),
    ];
    for (edit, accepted) in edits {
        let store = RefCell::new(Memory::snapshot(session));
        let client = Client {
            inventory: Some(items),
            live: true,
            meanwhile: Some(edit),
            ..Client::new(&store, &build, &session.plan)
        };
        let result = client.change(
            None,
            Change::Add {
                add: add.clone(),
                // A write to a started queue looks for its programs in PATH.
                preview: accepted,
            },
        );
        let written = store.borrow().records.len() - session.history.len();
        let expected = match &result {
            Ok(Reply::Edited(_)) => accepted,
            Err(Error::Conflict(_)) => !accepted,
            _ => false,
        };
        if !expected || written != 1 {
            let reason = result.err().map(Message::from).unwrap_or_default();
            return Err(reason.within(format!("{written} records after a slow reading")));
        }
    }
    Ok(())
}

pub(super) fn confirm(
    session: &Session,
    items: &Inventory,
    add: crate::app::queue::Add,
) -> Result<(), Message> {
    let store = RefCell::new(Memory::snapshot(session));
    let build = Build {
        version: "local".into(),
        sha256: "fixture".into(),
    };
    let screen = Client {
        inventory: Some(items),
        ..Client::new(&store, &build, &session.plan)
    };
    let revision = session.plan.queue.as_ref().unwrap().revision;
    let observed = Some((ID, revision));
    let version = screen.journal.borrow().records.len();
    let Reply::Edited(preview) = screen.change(
        observed,
        Change::Add {
            add: add.clone(),
            preview: true,
        },
    )?
    else {
        return Err("missing preview".into());
    };
    let shown = super::public("add", &preview)?;
    if shown.get("confirmation").is_some()
        || shown.get("queue").is_some()
        || shown["change"]["excluded"]["excluded"] != "unavailable"
        || screen.journal.borrow().records.len() != version
    {
        return Err("preview exposed a token, lost exclusions or wrote a record".into());
    }
    let mut add = add;
    add.confirmation = preview.confirmation().map(str::to_owned);
    let commit = || Change::Add {
        add: add.clone(),
        preview: false,
    };

    for key in [None, Some("J1"), Some("excluded")] {
        let mut changed = items.clone();
        if let Some(key) = key {
            let item = changed.items.get_mut(key).unwrap();
            item.revision = crate::app::receipt::digest(b"new");
            item.document.as_mut().unwrap().size = 3;
            item.fields.insert("text".into(), "new".into());
        } else {
            changed.items.remove("J1");
        }
        let other = Client {
            inventory: Some(&changed),
            ..screen
        };
        if !matches!(other.change(observed, commit()), Err(Error::Conflict(_)))
            || screen.journal.borrow().records.len() != version
        {
            return Err("accepted a stale set of documents".into());
        }
        if key == Some("J1") {
            let mut fresh = add.clone();
            fresh.confirmation = None;
            let actual = self::add(&mut session.clone(), &changed, fresh, false)?;
            let jobs = actual["queue"]["jobs"].as_array().unwrap();
            if !jobs.iter().any(|j| {
                j["source"]["key"] == "J1"
                    && j["source"]["revision"] == changed.items["J1"].revision
            }) {
                return Err("independent CLI add reused a stale document".into());
            }
        }
    }

    let Reply::Edited(actual) = screen.change(observed, commit())? else {
        return Err("missing edit".into());
    };
    let saved = super::public("add", &actual)?;
    if saved.get("plan").is_some()
        || saved.get("confirmation").is_some()
        || saved["queue"].get("catalog").is_some()
        || saved["change"].get("jobs").is_some()
    {
        return Err("expected committed queue metadata only".into());
    }
    if preview.after() != actual.after() || screen.journal.borrow().records.len() != version + 1 {
        return Err("preview differs from committed revision".into());
    }
    Ok(())
}

// The queue goes on with its saved sources and says when the project has
// others. Agents have a command of their own, so their edits do not count.
pub(super) fn definitions(s: &Session) -> Result<(), Message> {
    let store = RefCell::new(Memory::snapshot(s));
    let build = Build {
        version: "local".into(),
        sha256: "fixture".into(),
    };
    let saved = &s.plan.queue.as_ref().unwrap().catalog;
    let names = Catalog::read_sources(saved)?.config.sources;
    let read = |current: &crate::app::Sources| {
        let client = Client {
            current: Some(current),
            ..Client::new(&store, &build, &s.plan)
        };
        let mut run_id = None;
        let mut operator = Operator {
            host: &client,
            run_id: &mut run_id,
            observed: None,
            outbox: None,
        };
        let reply = operator.execute(Request::Queue, |_, _| crate::app::Monitor::Batch, || {})?;
        let Reply::Queue(data) = reply else {
            return Err(Message::from("missing queue"));
        };
        let data = super::public("queue", &data)?;
        if data["sources"] != serde_json::json!(names.keys().collect::<Vec<_>>()) {
            return Err(format!("sources of another project: {data}").into());
        }
        Ok(data["definitionsChanged"] == true)
    };

    let edited = |change: &dyn Fn(&mut crate::app::Sources)| {
        let mut next = saved.clone();
        change(&mut next);
        read(&next)
    };
    let other =
        "\n[sources.later]\nadapter = \"files\"\ndirectory = \"later\"\nworkflow = \"read\"\n";
    let agent = "\n[agents.later]\nexecutor = \"codex\"\n";
    let found = [
        edited(&|_| ())?,
        edited(&|c| c.project.push_str(agent))?,
        edited(&|c| c.project.push_str(other))?,
        edited(&|c| c.workflows.values_mut().for_each(|text| text.push('\n')))?,
    ];
    if found != [false, false, true, true] {
        return Err(format!("changed definitions reported as {found:?}").into());
    }
    Ok(())
}

pub(super) fn switch(
    s: &mut Session,
    config: Option<&str>,
    request: crate::app::control::SwitchRequest,
) -> Result<Value, Message> {
    let store = RefCell::new(Memory::snapshot(s));
    let build = Build {
        version: "local".into(),
        sha256: "fixture".into(),
    };
    let client = Client {
        agents: config,
        ..Client::new(&store, &build, &s.plan)
    };
    let command = |preview| Change::Switch {
        request: Box::new(request.clone()),
        preview,
        confirmation: None,
    };
    let version = s.history.len();
    let preview = client.change(None, command(true));
    if client.read(ID)?.history != s.history {
        return Err("switch preview wrote a record".into());
    }
    let result = client.change(None, command(false));
    let actual = client.read(ID)?;
    if result.is_err() && (actual.history != s.history || preview.is_ok()) {
        return Err("switch rejection changed state or differed from preview".into());
    }
    let (Reply::Switched(shown), Reply::Switched(written)) = (preview?, result?) else {
        return Err("missing switch proposal".into());
    };
    if shown.recorded
        || shown.confirmation != written.confirmation
        || actual.history.len() != version + usize::from(written.recorded)
        || actual.pinned != s.pinned
    {
        return Err("switch disagrees with its preview or rewrites the plan".into());
    }
    if written.recorded {
        let event = actual.history[version].event.clone();
        // Replay the operator decision on the virtual clock.
        s.apply(&mut Memory::snapshot(s).journal(), ID, event, s.time())?;
    }
    Ok(json!(written))
}

pub(super) fn confirm_agents(
    s: &Session,
    items: &Inventory,
    add: crate::app::queue::Add,
) -> Result<(), Message> {
    let store = RefCell::new(Memory::snapshot(s));
    let build = Build {
        version: "local".into(),
        sha256: "fixture".into(),
    };
    let screen = Client {
        inventory: Some(items),
        ..Client::new(&store, &build, &s.plan)
    };
    let revision = s.plan.queue.as_ref().unwrap().revision;
    let observed = Some((ID, revision));
    let preview = || {
        let Reply::Edited(edit) = screen.change(
            observed,
            Change::Add {
                add: add.clone(),
                preview: true,
            },
        )?
        else {
            return Err(Message::from("missing add preview"));
        };
        Ok(edit)
    };
    let confirm = |token: &str| {
        screen.change(
            observed,
            Change::Add {
                add: crate::app::queue::Add {
                    confirmation: Some(token.into()),
                    ..add.clone()
                },
                preview: false,
            },
        )
    };
    let before = preview()?;
    let command = |agent: &str, preview, confirmation| Change::Switch {
        request: Box::new(crate::app::control::SwitchRequest {
            scope: crate::app::SwitchScope {
                from: Some("codex".into()),
                ..Default::default()
            },
            agent: Some(agent.into()),
            ..Default::default()
        }),
        preview,
        confirmation,
    };
    let Reply::Switched(proposed) = screen.change(observed, command("claude", true, None))? else {
        return Err("missing switch preview".into());
    };
    let peer = Client::new(&store, &build, &s.plan);
    peer.change(None, command("claude", false, None))?;
    let version = store.borrow().records.len();
    if !matches!(
        confirm(before.confirmation().unwrap()),
        Err(Error::Conflict(_))
    ) || !matches!(
        screen.change(
            observed,
            command("claude", false, Some(proposed.confirmation))
        ),
        Err(Error::Conflict(_))
    ) || store.borrow().records.len() != version
        || screen.read(ID)?.plan.queue.as_ref().unwrap().revision != revision
    {
        return Err("a stale confirmation survived the switch".into());
    }
    let after = preview()?;
    let data = super::public("add", &after)?;
    for node in ["J4/impl", "M1-1/audit"] {
        if data["plan"]["nodes"][node]["nextAgent"]["args"] != json!(["--additional-permissions"]) {
            return Err(format!("missing rights on {node}").into());
        }
    }
    confirm(after.confirmation().unwrap())?;
    if screen.read(ID)?.plan.queue.as_ref().unwrap().jobs.len() != 4 {
        return Err("fresh confirmation did not add J4".into());
    }
    Ok(())
}
