use super::{
    Archive, Binding, Catalog, Document, Edition, Error, Map, Names, QueueWorkspace, Source,
    Target, Values,
};
use serde_json::{Value, json};

pub(crate) struct Adapter {
    pub name: &'static str,
    pub fields: &'static [(&'static str, &'static str)],
    pub git: bool,
    pub read: fn(&Source, Option<&Target>, bool) -> Result<Inventory, Error>,
}

impl Adapter {
    pub fn get(name: &str) -> Result<&'static Self, String> {
        Self::ALL
            .iter()
            .find(|a| a.name == name)
            .ok_or_else(|| format!("unknown source adapter {name}"))
    }
}

#[derive(Default, Clone)]
pub(crate) struct Record {
    pub revision: String,
    pub fields: Values,
    pub references: Names,
    pub problem: Option<String>,
    pub document: Option<Document>,
    pub edition: Option<Edition>,
}

#[derive(Default, Clone)]
pub(crate) struct Inventory {
    pub provenance: String,
    pub items: Map<Record>,
    pub accepted: Map<Archive>,
    pub alias: Option<fn(&Record, &str) -> bool>,
}

impl Inventory {
    pub fn validate(&self, source: &Source, target: Option<&Target>) -> Result<(), String> {
        let adapter = Adapter::get(&source.adapter)?;
        if adapter.git && target.is_none_or(|t| self.provenance != format!("git:{}", t.base)) {
            return Err("source does not match the assigned Git base".into());
        }
        for (key, item) in self.items.iter().filter(|(_, i)| i.problem.is_none()) {
            if key.is_empty() || item.revision.is_empty() || self.provenance.is_empty() {
                return Err(format!("{key}: missing source identity"));
            }
            if let Some(file) = &item.document
                && (self.provenance != format!("project:{}", source.directory)
                    || key.contains('/')
                    || matches!(key.as_str(), "." | "..")
                    || file.path != format!("{}/{key}", source.directory)
                    || item.fields.get("path").is_some_and(|v| v != key)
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
                && (!adapter.git
                    || edition.id != *key
                    || edition
                        .path
                        .rsplit_once('/')
                        .is_none_or(|(dir, _)| dir != source.directory)
                    || edition.dependencies != item.references
                    || item.fields.get("path").and_then(Value::as_str) != Some(&edition.path)
                    || super::receipt::digest(edition.text.as_bytes()) != item.revision)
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

        if let Some(alias) = self.alias {
            let ids: Vec<_> = self
                .items
                .iter()
                .filter(|(_, item)| alias(item, key))
                .map(|(id, _)| id.as_str())
                .collect();
            match ids.as_slice() {
                [id] => return Ok(id),
                [] => (),
                _ => return Err(format!("ambiguous {key}: {ids:?}")),
            }
        }
        Err(format!("unknown source key {key}"))
    }

    pub fn diagnose(&mut self, queue: &super::Queue, name: &str) {
        // Resolve unavailable chains before the automatic selection. Cycles
        // among usable records are checked by the same compiler as --after.
        loop {
            let mut problems = Map::new();
            for (key, item) in &self.items {
                if item.problem.is_some() {
                    continue;
                }
                for dep in &item.references {
                    let assigned = queue.producer(name, dep).is_some();
                    let problem = if !assigned
                        && queue
                            .retired
                            .get(name)
                            .is_some_and(|keys| keys.contains(dep))
                    {
                        Some("issued and removed")
                    } else if !assigned && self.accepted.contains_key(dep) {
                        None
                    } else if let Some(record) = self.items.get(dep) {
                        record.problem.as_deref()
                    } else if assigned {
                        None
                    } else {
                        Some("missing")
                    };
                    if let Some(problem) = problem {
                        problems.insert(key.clone(), format!("{key} → {dep}: {problem}"));
                        break;
                    }
                }
            }
            if problems.is_empty() {
                break;
            }
            for (key, why) in problems {
                self.items.get_mut(&key).unwrap().problem = Some(why);
            }
        }
    }

    pub fn excluded(&self, queue: &super::Queue, name: &str, key: &str) -> Option<String> {
        if let Some(job) = queue.producer(name, key) {
            return Some(format!("assigned {}", job.job_id));
        }
        if queue.retired.get(name).is_some_and(|set| set.contains(key)) {
            return Some("already issued and removed".into());
        }
        self.items[key].problem.clone()
    }

    pub fn summary(&self, name: &str, queue: &super::Queue) -> Value {
        let items: Vec<_> = self.items.iter().map(|(key, item)| {
            let job = queue.producer(name, key);
            let problem = item.problem.clone().or_else(||job.is_none().then(||self.excluded(queue,name,key)).flatten());
            json!({"source":name, "key":key, "revision":item.revision, "provenance":self.provenance,
                "references":item.references, "problem":problem, "document":item.document,
                "jobId":job.map(|j| &j.job_id), "workflow":job.map(|j| &j.workflow),
                "generation":job.map(|j|j.generation),
                "changed":job.and_then(|j|j.source.as_ref()).is_some_and(|s|s.revision != item.revision),
                "title":item.edition.as_ref().and_then(Edition::title), "path":item.fields.get("path")})
        }).collect();
        json!({"source": name, "target":queue.target, "items":items})
    }
}

impl Catalog {
    pub(super) fn check_sources(&self) -> Result<(), String> {
        for (name, source) in &self.config.sources {
            let context = |e| format!("autopilot.toml sources.{name}: {e}");
            let adapter = Adapter::get(&source.adapter).map_err(context)?;
            if name.is_empty()
                || source.directory.split('/').any(|s| {
                    matches!(s, "" | ".." | ".")
                        || s.eq_ignore_ascii_case(".git")
                        || s.contains('\0')
                })
            {
                return Err(context(
                    "expected name and relative directory under project root".into(),
                ));
            }
            if adapter.git && self.config.execution.queue_workspace != QueueWorkspace::Git {
                return Err(context("requires execution.queueWorkspace = git".into()));
            }
            self.check_bindings(source, &source.workflow)
                .map_err(context)?;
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

    pub fn check_bindings(&self, source: &Source, workflow: &str) -> Result<(), String> {
        let graph = self.workflow(workflow)?;
        let adapter = Adapter::get(&source.adapter)?;
        let expected = &graph.contract.inputs;
        let delivery = self.requires_assignment(workflow);
        if delivery
            && (!adapter.git
                || !matches!(source.inputs.get("spec"),Some(Binding::From{from}) if from=="path"))
        {
            return Err(format!(
                "{workflow}: delivery requires assigned spec path and Git base"
            ));
        }

        let supplied = |name: &str| adapter.git && name == "base";
        if expected
            .keys()
            .filter(|k| !supplied(k))
            .ne(source.inputs.keys())
        {
            return Err(format!(
                "{workflow} expects {:?}, source binds {:?}",
                expected.keys(),
                source.inputs.keys()
            ));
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
                Binding::Literal { value } => schema.validate(value),
            };
            check.map_err(|e| format!("{workflow} input.{name}: {e}"))?;
        }
        if adapter.git
            && let Some(base) = expected.get("base")
        {
            base.accepts("string")?;
        }
        Ok(())
    }
}
