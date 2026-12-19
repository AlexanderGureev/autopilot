use crate::app::WriteCheck;
// Two independent front ends open the same in-memory journal. The real
// operator still selects the address, checks rights and commits each change.
use std::cell::RefCell;

use super::{Memory, Simulation};
use crate::app::{
    Answer, Build, Catalog, Channel, Delivery, Error, Map, Plan, Record, Recovery, Runtime,
    Session, Storage, Target, WriteError,
    activity::Open,
    control::{Change, Host, Operator, Registry, Reply, Request},
    runs::{Address, Destination, Entry, Selection, Use},
    specs::Inventory,
};

const ID: &str = "simulation";

#[derive(Clone, Copy)]
struct Client<'a> {
    journal: &'a RefCell<Memory>,
    build: &'a Build,
    root: &'a str,
    project: &'a Plan,
    executor: bool,
}

impl<'a> Client<'a> {
    fn new(journal: &'a RefCell<Memory>, build: &'a Build, project: &'a Plan) -> Self {
        Self {
            journal,
            build,
            root: &project.workspace,
            project,
            executor: false,
        }
    }

    fn change(&self, observed: Option<(&str, usize)>, change: Change) -> Result<Reply, Error> {
        let mut run_id = None;
        let mut operator = Operator {
            host: self,
            run_id: &mut run_id,
            observed,
        };
        operator.execute(
            Request::Change {
                run: Some(ID.into()),
                change,
            },
            |_, _| false,
            || {},
        )
    }
}

pub(super) fn answers(session: &Session) -> Result<Memory, String> {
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
    let answer = |value: &str| {
        let text = value.to_owned();
        Change::Answer {
            request: key.clone(),
            read: Box::new(move || Ok(Answer::Text(text))),
        }
    };

    let initial = cli.version(ID)?;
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
    ) || cli.version(ID)? != initial
    {
        return Err("changed the wrong run".into());
    }

    for (client, source) in [(cli, None), (screen, observed)] {
        let Reply::Answer(request, result) = client.change(source, answer("go"))? else {
            return Err("missing answer result".into());
        };
        if request != *key
            || !result.needs_resume
            || !matches!(client.change(source, answer("other")), Err(Error::Stale))
            || client.version(ID)? != initial + 1
        {
            return Err("two clients disagreed on an answer".into());
        }
    }
    Ok(store.into_inner())
}

pub(super) fn edits(session: &Session) -> Result<(), String> {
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
    let cursor = cli.version(ID)?;
    if !matches!(
        screen.change(Some((ID, revision)), first("J1")),
        Err(Error::Conflict(_))
    ) || cli.version(ID)? != cursor
    {
        return Err("stale edit reached storage".into());
    }

    let Reply::Edited(next) = screen.change(Some((ID, edit.after.revision)), first("J1"))? else {
        return Err("missing second revision".into());
    };
    if next.before != edit.after
        || next.after.jobs[0].job_id != "J1"
        || cli.version(ID)? != cursor + 1
    {
        return Err("queue views diverged".into());
    }
    Ok(())
}

impl Storage for Client<'_> {
    fn read(&self, id: &str) -> Result<Session, String> {
        self.journal.borrow().read(id)
    }

    fn version(&self, id: &str) -> Result<usize, String> {
        self.journal.borrow().version(id)
    }

    fn receipt(&mut self, id: &str, key: &str, d: &Delivery) -> Result<(), String> {
        self.journal.borrow_mut().receipt(id, key, d)
    }

    fn append(
        &mut self,
        id: &str,
        plan: &Plan,
        version: usize,
        record: &Record,
        closed: bool,
        check: WriteCheck<'_>,
    ) -> Result<(), WriteError> {
        self.journal
            .borrow_mut()
            .append(id, plan, version, record, closed, check)
    }
}

impl Registry for Client<'_> {
    type Access = ();
    type Driver = ();

    fn index(&self) -> Result<Vec<Entry>, String> {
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

    fn catalog(&self) -> Result<Vec<Entry>, String> {
        self.index()
    }

    fn bind(&mut self, _: &Entry) -> Result<&(), String> {
        Ok(&())
    }

    fn recover_creation(&self, _: &Entry) -> Result<(), String> {
        Ok(())
    }

    fn create(&mut self, _: &str, _: &Plan, _: Build, _: Option<String>) -> Result<(), String> {
        Err("unexpected creation".into())
    }

    fn driver(&self, _: &str) -> Result<Option<()>, String> {
        Ok(Some(()))
    }

    fn refresh(&self, id: &str, session: &mut Session) -> Result<bool, String> {
        *session = self.read(id)?;
        Ok(false)
    }
}

impl Host for Client<'_> {
    type Database = Self;
    type Transfer = ();

    fn database(&self, _: Use) -> Result<Self, String> {
        Ok(*self)
    }

    fn reopen(&self, _: &Self, _: &Entry) -> Result<(), String> {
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

    fn channels(&self) -> Map<Channel> {
        Map::new()
    }

    fn output(&self) -> Open {
        super::missing_output().open
    }

    fn catalog(&self) -> Result<Catalog, Error> {
        let source = self.sources()?;
        Catalog::read(&source.project, &source.workflows).map_err(Error::Project)
    }

    fn queue_workspace(&self) -> Result<crate::app::QueueWorkspace, Error> {
        Ok(self.project.execution.queue_workspace)
    }

    fn sources(&self) -> Result<crate::app::Sources, Error> {
        Ok(self.project.queue.as_ref().unwrap().catalog.clone())
    }

    fn scope(&self, _: &str) -> Result<Target, Error> {
        self.project
            .queue
            .as_ref()
            .and_then(|q| q.target.clone())
            .ok_or_else(|| Error::Git("no target".into()))
    }

    fn ensure_base(&self, _: &str, _: &str, _: &Target) -> Result<(), Error> {
        Ok(())
    }

    fn inventory(&self, _: &Catalog, _: &Target) -> Result<Inventory, Error> {
        Err(Error::Git("unexpected inventory".into()))
    }
}
