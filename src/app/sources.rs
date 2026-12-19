use super::{
    Binding, Catalog, Document, Edition, Error, Map, Names, Proof, Source, Target, Values,
};
use serde_json::{Value, json};

#[derive(Default, Clone)]
pub(crate) struct Documents {
    pub files: Map<String>,
    pub executable: Names,
    pub problems: Map<String>,
}

pub(crate) struct Adapter {
    pub name: &'static str,
    pub fields: &'static [(&'static str, &'static str)],
    pub protected: Option<fn(&str) -> [String; 3]>,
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
    pub accepted: Map<Proof>,
    pub alias: Option<fn(&str, &str) -> bool>,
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
    pub fn validate(&self, source: &Source, target: Option<&Target>) -> Result<(), String> {
        let adapter = Adapter::get(&source.adapter)?;
        let managed = adapter.protected.is_some();
        let provenance = match target {
            Some(t) if managed => format!("git:{}", t.base),
            _ => format!("project:{}", source.directory),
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
            if let Some(file) = &item.document
                && (key.contains('/')
                    || matches!(key.as_str(), "." | "..")
                    || !managed
                        && (file.path != format!("{}/{key}", source.directory)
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
                        .is_none_or(|(dir, _)| dir != source.directory)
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
    ) {
        let delivery = catalog.requires_assignment(workflow);
        let fields = catalog.config.sources[name].fields();

        // Resolve unavailable chains before the automatic selection. Cycles
        // among usable records are checked by the same compiler as --after.
        loop {
            let mut problems = Map::new();
            for (key, item) in &self.items {
                if item.problem.is_some() {
                    continue;
                }
                for dep in &item.references {
                    let record = self.items.get(dep);
                    let problem = if let Some(job) = queue.producer(name, dep) {
                        let assigned = job.source.as_ref().unwrap();
                        let revision = record.map_or(&assigned.revision, |r| &r.revision);
                        queue
                            .incompatibility(
                                job,
                                workflow,
                                revision,
                                &fields,
                                item.edition.is_some(),
                            )
                            .map(|why| {
                                format!(
                                    "{why}, requires {workflow}, {} assigned {}",
                                    job.job_id, job.workflow
                                )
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
                    } else if let Some(record) = record {
                        record.problem.clone()
                    } else {
                        Some("missing".into())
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
    pub(crate) fn check_sources(&mut self) -> Result<(), String> {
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
            if let Some(protected) = adapter.protected {
                for dir in protected(&source.directory) {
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
        if expected.keys().ne(source.inputs.keys()) {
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
        Ok(())
    }
}
