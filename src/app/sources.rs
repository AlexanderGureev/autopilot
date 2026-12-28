use super::{
    Binding, Catalog, Document, Edition, Error, Location, Map, Names, Proof, Source, Target, Values,
};
use crate::core::input_size;
use crate::message::{Message, msg};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

#[derive(Default, Clone)]
pub(crate) struct Documents {
    pub files: Map<String>,
    pub executable: Names,
    pub problems: Map<String>,
}

pub(crate) struct Adapter {
    pub name: &'static str,
    pub fields: &'static [(&'static str, &'static str)],
    pub reader: Reader,
}

// The two kinds of sources. Each one takes its own location in the project.
pub(crate) enum Reader {
    Directory {
        protected: Option<fn(&str) -> [String; 3]>,
        read: fn(&str, &Basis) -> Result<Inventory, Error>,
    },
    Program(fn(&str, &[String], Start<'_>) -> Result<Reading, Error>),
}

pub(crate) type Start<'a> = &'a dyn Fn(&str, &[String]) -> std::io::Result<Box<dyn Program>>;

// A program that writes one reply. Dropping it stops everything it started.
pub(crate) trait Program {
    // The complete output of a successful program. Never waits.
    fn poll(&mut self) -> Result<Option<Vec<u8>>, Error>;
    // Sleep until another poll makes sense. A stop signal is an error.
    fn wait(&mut self) -> Result<(), Error>;
}

// What a source is read for. The import refuses a queue that has moved on.
#[derive(Clone, PartialEq)]
pub(crate) struct Basis {
    pub name: String,
    pub source: Source,
    pub target: Option<Target>,
    // The ID and the revision of an open queue, nothing for a new one.
    pub queue: Option<(String, usize)>,
}

pub(crate) enum Reading {
    Running {
        name: String,
        program: Box<dyn Program>,
        parse: fn(&str, &[u8]) -> Result<Inventory, String>,
    },
    Ready(Inventory),
}

impl Reading {
    // True once the records are here. Never waits.
    pub fn poll(&mut self) -> Result<bool, Error> {
        if let Self::Running {
            name,
            program,
            parse,
        } = self
        {
            let Some(reply) = program.poll().map_err(|e| e.within(name))? else {
                return Ok(false);
            };
            let items = parse(name, &reply).map_err(|reason| {
                Error::Runtime(msg!("Invalid reply of the program: {reason}", reason)).within(name)
            })?;
            *self = Self::Ready(items);
        }
        Ok(true)
    }

    pub fn finish(mut self) -> Result<Inventory, Error> {
        loop {
            self.poll()?;
            match &mut self {
                Self::Running { name, program, .. } => {
                    program.wait().map_err(|e| e.within(name))?;
                }
                Self::Ready(items) => return Ok(std::mem::take(items)),
            }
        }
    }
}

// Complete records and the state they belong to.
pub(crate) struct Snapshot {
    pub basis: Basis,
    pub items: Inventory,
}

impl Adapter {
    pub fn protected(&self) -> Option<fn(&str) -> [String; 3]> {
        match self.reader {
            Reader::Directory { protected, .. } => protected,
            Reader::Program(_) => None,
        }
    }

    // The field of [sources.NAME] that only this kind of source has.
    pub fn location(&self) -> &'static str {
        match self.reader {
            Reader::Directory { .. } => "directory",
            Reader::Program(_) => "argv",
        }
    }

    pub fn get(name: &str) -> Result<&'static Self, String> {
        Self::ALL
            .iter()
            .find(|a| a.name == name)
            .ok_or_else(|| format!("unknown source adapter {name}"))
    }
}

#[derive(Default, Clone)]
pub(crate) struct Record {
    // The place in the reply of the source. Equal places go by key.
    pub place: usize,
    pub revision: String,
    pub fields: Values,
    pub references: Names,
    pub problem: Option<String>,
    // Kept by the source as history. It explains refusals and is no task to offer.
    pub archived: bool,
    pub document: Option<Document>,
    pub edition: Option<Edition>,
}

impl Record {
    fn change(&self, queue: &super::Queue, job: &crate::core::Job) -> Option<Message> {
        if self.revision.is_empty() {
            return None;
        }
        let reason = queue.material_change(job, &self.revision, self.edition.as_ref())?;
        Some(if job.source.as_ref().unwrap().revision != self.revision {
            msg!("The revision differs from the assigned one")
        } else {
            reason.into()
        })
    }

    fn assignment_problem(&self, queue: &super::Queue, job: &crate::core::Job) -> Option<Message> {
        let problem = self.problem.as_deref().map(Message::from);
        problem.or_else(|| self.change(queue, job))
    }
}

#[derive(Default, Clone)]
pub(crate) struct Inventory {
    pub provenance: String,
    pub items: Map<Record>,
    pub accepted: Map<Proof>,
    pub alias: Option<fn(&str, &str) -> bool>,
}

// Only source metadata crosses the listing boundary. In particular neither
// the input fields nor the body of a specification are part of this response.
#[derive(Serialize, JsonSchema)]
pub(crate) struct Available {
    pub source: String,
    pub target: Option<Target>,
    pub provenance: String,
    pub items: Vec<Item>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Item {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<String>,
    pub references: Names,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<Message>,
    #[serde(skip_serializing_if = "Option::is_none")]
    document: Option<Document>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    generation: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
}

impl Source {
    pub fn fields(&self) -> Map<String> {
        self.inputs
            .iter()
            .filter_map(|(port, binding)| match binding {
                Binding::From { from } => Some((port.clone(), from.clone())),
                Binding::Literal { .. } => None,
            })
            .collect()
    }
}

impl Inventory {
    // Every view and every choice goes through these records in this order. An
    // archived one is there only while it is assigned.
    pub fn listed(&self, name: &str, queue: &super::Queue) -> Vec<(&String, &Record)> {
        let mut items: Vec<_> = self
            .items
            .iter()
            .filter(|(key, item)| !item.archived || queue.producer(name, key).is_some())
            .collect();
        items.sort_by_key(|(_, item)| item.place);
        items
    }

    fn validate(&self, name: &str, source: &Source, target: Option<&Target>) -> Result<(), String> {
        let adapter = Adapter::get(&source.adapter)?;
        let managed = adapter.protected().is_some();
        let (provenance, directory) = match (&source.location, target) {
            (Location::Argv(_), _) => (format!("external:{name}"), None),
            (Location::Directory(dir), Some(t)) if managed => {
                (format!("git:{}", t.base), Some(dir))
            }
            (Location::Directory(dir), _) => (format!("project:{dir}"), Some(dir)),
        };
        if self.provenance != provenance {
            return Err(format!("expected source {provenance}"));
        }
        for (key, item) in self.items.iter().filter(|(_, i)| i.problem.is_none()) {
            if key.is_empty() || item.revision.is_empty() || self.provenance.is_empty() {
                return Err(format!("{key}: missing source identity"));
            }
            if managed != item.edition.is_some() {
                return Err(format!("{key}: missing or unexpected assignment"));
            }
            let Some(directory) = directory else {
                if item.document.is_some() {
                    return Err(format!("{key}: unexpected document"));
                }
                continue;
            };
            if let Some(file) = &item.document
                && (key.contains('/')
                    || matches!(key.as_str(), "." | "..")
                    || !managed
                        && (file.path != format!("{directory}/{key}")
                            || item.fields.get("path").is_some_and(|v| v != key))
                    || item.fields.get("file").is_some_and(|v| v != &file.path)
                    || item.fields.get("text").is_some_and(|v| {
                        v.as_str().is_none_or(|s| {
                            s.len() as u64 != file.size
                                || super::receipt::digest(s.as_bytes()) != item.revision
                        })
                    }))
            {
                return Err(format!(
                    "{key}: document does not match the requested directory or revision"
                ));
            }
            if let Some(edition) = &item.edition
                && (edition.id != *key
                    || edition
                        .path
                        .rsplit_once('/')
                        .is_none_or(|(dir, _)| dir != directory)
                    || item.document.as_ref().is_none_or(|d| {
                        d.path != edition.path || d.size != edition.text.len() as u64
                    })
                    || item.fields.get("path").and_then(Value::as_str) != Some(&edition.path)
                    || item.fields.get("text").and_then(Value::as_str) != Some(&edition.text))
            {
                return Err(format!("{key}: edition does not match the source"));
            }
        }
        Ok(())
    }

    pub fn find(&self, key: &str) -> Result<&str, String> {
        if let Some((id, _)) = self.items.get_key_value(key) {
            return Ok(id);
        }

        let completed = |id: &str| format!("{id}: already completed in the source archive");
        if self.accepted.contains_key(key) {
            return Err(completed(key));
        }

        if let Some(alias) = self.alias {
            let active = self.items.iter().filter_map(|(id, item)| {
                alias(item.fields.get("path")?.as_str()?, key).then_some(id.as_str())
            });
            let archived = self
                .accepted
                .iter()
                .filter_map(|(id, proof)| alias(&proof.path, key).then_some(id.as_str()));
            let ids: Vec<_> = active.chain(archived).collect();
            match ids.as_slice() {
                [id] if self.accepted.contains_key(*id) => return Err(completed(id)),
                [id] => return Ok(id),
                [] => (),
                _ => return Err(format!("ambiguous {key}: {ids:?}")),
            }
        }
        Err(format!("unknown source key {key}"))
    }

    pub fn diagnose(
        &mut self,
        queue: &super::Queue,
        name: &str,
        catalog: &Catalog,
        workflow: &str,
    ) -> Result<(), Message> {
        let source = &catalog.config.sources[name];
        self.validate(name, source, queue.target.as_ref())?;

        let fields = source.fields();
        let graph = catalog.workflow(workflow)?;
        let inputs = &graph.contract.inputs;
        for item in self
            .items
            .values_mut()
            .filter(|item| item.problem.is_none())
        {
            item.problem = fields.iter().find_map(|(port, from)| {
                let Some(value) = item.fields.get(from) else {
                    return Some(format!("input.{port}: missing field {from}"));
                };
                let schema = &inputs[port];
                if schema.artifact() && item.document.as_ref().is_none_or(|d| value != &d.path) {
                    return Some(format!("input.{port} requires verified bytes"));
                }
                let mut check = graph.validate_input(port, value);
                if !schema.artifact() {
                    let file = item.document.is_some();
                    check = check.and_then(|()| input_size(value, file).map(|_| ()));
                }
                check.err().map(|e| {
                    let route = if workflow == source.workflow {
                        workflow.to_owned()
                    } else {
                        format!("{} → {workflow}", source.workflow)
                    };
                    format!("{route} input.{port}: {e}")
                })
            });
        }

        // Resolve unavailable chains before the automatic selection. Cycles
        // among usable records are checked by the same compiler as --after.
        let delivery = catalog.requires_assignment(workflow);
        let mut problems = Map::new();
        loop {
            let prior = problems.len();
            for (key, item) in &self.items {
                if item.problem.is_some() || problems.contains_key(key) {
                    continue;
                }
                for dep in &item.references {
                    let record = self.items.get(dep);
                    let producer = queue.producer(name, dep);
                    let assigned = producer.map(|job| job.workflow.as_str());
                    let separate = catalog.separate(std::iter::once(workflow).chain(assigned));
                    let problem = if let Some(job) = producer {
                        separate.or_else(|| {
                            queue
                                .incompatibility(job, workflow, &fields, item.edition.is_some())
                                .or_else(|| Some(record?.assignment_problem(queue, job)?.english()))
                                .map(|why| {
                                    format!(
                                        "{why}, requires {workflow}, {} assigned {}",
                                        job.job_id, job.workflow
                                    )
                                })
                        })
                    } else if queue
                        .retired
                        .get(name)
                        .is_some_and(|keys| keys.contains(dep))
                    {
                        Some("issued and removed".into())
                    } else if self.accepted.contains_key(dep) {
                        (!delivery)
                            .then(|| format!("archive cannot supply the result of {workflow}"))
                    } else if let Some(chain) = problems.get(dep) {
                        problems.insert(key.clone(), format!("{key} → {chain}"));
                        break;
                    } else if let Some(record) = record {
                        record.problem.clone().or(separate)
                    } else {
                        Some("missing".into())
                    };
                    if let Some(problem) = problem {
                        problems.insert(key.clone(), format!("{key} → {dep}: {problem}"));
                        break;
                    }
                }
            }
            if problems.len() == prior {
                break;
            }
        }
        for (key, why) in problems {
            self.items.get_mut(&key).unwrap().problem = Some(why);
        }
        Ok(())
    }

    pub fn excluded(&self, queue: &super::Queue, name: &str, key: &str) -> Option<Message> {
        if let Some(job) = queue.producer(name, key) {
            let assigned = Message::from(format!("assigned {}", job.job_id));
            return Some(match self.items[key].assignment_problem(queue, job) {
                Some(why) => why.within(assigned),
                None => assigned,
            });
        }
        if queue.retired.get(name).is_some_and(|set| set.contains(key)) {
            return Some("already issued and removed".into());
        }
        self.items[key].problem.as_deref().map(Message::from)
    }

    pub fn summary(&self, name: &str, queue: &super::Queue) -> Available {
        let items = self
            .listed(name, queue)
            .into_iter()
            .map(|(key, item)| {
                let job = queue.producer(name, key);
                let revision = (!item.revision.is_empty()).then_some(&item.revision);
                let change = job.and_then(|j| item.change(queue, j));
                let changed = (job.is_none() || revision.is_some()).then_some(change.is_some());
                Item {
                    key: key.clone(),
                    revision: revision.cloned(),
                    references: item.references.clone(),
                    problem: if job.is_some() {
                        item.problem.as_deref().map(Message::from).or(change)
                    } else {
                        self.excluded(queue, name, key)
                    },
                    document: item.document.clone(),
                    job_id: job.map(|j| j.job_id.clone()),
                    workflow: job.map(|j| j.workflow.clone()),
                    generation: job.map(|j| j.generation),
                    changed,
                    title: item
                        .edition
                        .as_ref()
                        .and_then(Edition::title)
                        .map(str::to_owned),
                    path: item
                        .fields
                        .get("path")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                }
            })
            .collect();
        Available {
            source: name.into(),
            provenance: self.provenance.clone(),
            target: queue.target.clone(),
            items,
        }
    }
}

impl Catalog {
    pub(crate) fn check_sources(&mut self) -> Result<(), String> {
        for (name, source) in &self.config.sources {
            let context = |e| format!("autopilot.toml sources.{name}: {e}");
            let adapter = Adapter::get(&source.adapter).map_err(context)?;
            if name.is_empty() {
                return Err(context("expected source name".into()));
            }
            if source.location.field() != adapter.location() {
                return Err(context(format!(
                    "{}: adapter {} requires {}",
                    source.location.field(),
                    adapter.name,
                    adapter.location()
                )));
            }
            if let Location::Directory(dir) = &source.location
                && dir.split('/').any(|s| {
                    matches!(s, "" | ".." | ".")
                        || s.eq_ignore_ascii_case(".git")
                        || s.contains('\0')
                })
            {
                return Err(context(
                    "directory: expected relative directory under project root".into(),
                ));
            }
            if let (Some(protected), Location::Directory(dir)) =
                (adapter.protected(), &source.location)
            {
                for dir in protected(dir) {
                    if let Some(other) = self.protected.iter().find(|other| {
                        std::path::Path::new(&dir).starts_with(other)
                            || std::path::Path::new(other).starts_with(&dir)
                    }) {
                        return Err(context(format!(
                            "overlapping protected paths {dir} and {other}"
                        )));
                    }
                    self.protected.insert(dir);
                }
            }
            self.check_bindings(source, &source.workflow)
                .map_err(|e| context(e.english()))?;
        }
        Ok(())
    }

    pub fn source(&self, name: Option<&str>) -> Result<(&str, &Source), String> {
        let sources = &self.config.sources;
        if let Some(name) = name {
            return sources
                .get_key_value(name)
                .map(|(k, v)| (k.as_str(), v))
                .ok_or_else(|| format!("unknown --source {name}"));
        }
        if sources.len() == 1 {
            let (key, source) = sources.first_key_value().unwrap();
            return Ok((key, source));
        }
        Err(if sources.is_empty() {
            "configure [sources.NAME] in autopilot.toml".into()
        } else {
            format!("choose --source from {:?}", sources.keys())
        })
    }

    pub fn check_bindings(&self, source: &Source, workflow: &str) -> Result<(), Message> {
        let graph = self.workflow(workflow)?;
        let adapter = Adapter::get(&source.adapter)?;
        let expected = &graph.contract.inputs;
        if expected.keys().ne(source.inputs.keys()) {
            return Err(format!(
                "{workflow} expects {:?}, source binds {:?}",
                expected.keys(),
                source.inputs.keys()
            )
            .into());
        }
        for (name, binding) in &source.inputs {
            let schema = &expected[name];
            let check = match binding {
                Binding::From { from } => {
                    let (_, kind) = adapter
                        .fields
                        .iter()
                        .find(|(k, _)| k == from)
                        .ok_or_else(|| format!("{workflow} input.{name}: unknown field {from}"))?;
                    schema.accepts(kind)
                }
                Binding::Literal { .. } if schema.artifact() => {
                    Err("artifact requires a verified file field".into())
                }
                Binding::Literal { value } => graph
                    .validate_input(name, value)
                    .and_then(|()| input_size(value, false).map(|_| ())),
            };
            check.map_err(|e| format!("{workflow} input.{name}: {e}"))?;
        }
        Ok(())
    }
}
