// The adapter owns names, pair identity and format. Markdown is opaque.
use super::sources::{Documents, Inventory, Record};
use super::{Document, Edition, Map, Names, Proof, receipt::digest};

pub(crate) fn folders(dir: &str) -> [String; 3] {
    let parent = dir.rsplit_once('/').map_or("", |(p, _)| &dir[..=p.len()]);
    [
        dir.into(),
        format!("{parent}archive"),
        format!("{parent}draft"),
    ]
}

fn log(path: &str) -> String {
    format!("{}-log.md", path.strip_suffix(".md").unwrap())
}

fn number(s: &str) -> bool {
    s.len() == 3 && s.bytes().all(|b| b.is_ascii_digit())
}

fn series_id(prefix: &str, suffix: &str) -> bool {
    // Keep legacy title segments such as "audit" and "task1" out of the ID.
    number(prefix)
        && suffix.len() == 5
        && suffix.as_bytes()[0].is_ascii_lowercase()
        && suffix.as_bytes()[4].is_ascii_lowercase()
        && suffix
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && suffix.bytes().any(|b| b.is_ascii_digit())
}

fn valid(id: &str) -> bool {
    if let Some((prefix, suffix)) = id.split_once('-') {
        return series_id(prefix, suffix);
    }
    let numeric = id.trim_end_matches(|c: char| c.is_ascii_lowercase());
    (number(numeric) && id.len() <= 4)
        || (id.len() == 8
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && id.bytes().any(|b| b.is_ascii_lowercase()))
}

fn name(path: &str) -> Option<(&str, &str)> {
    let stem = path.rsplit_once('/')?.1.strip_suffix(".md")?;
    let (prefix, rest) = stem.split_once('-')?;
    let (suffix, slug) = rest.split_once('-').unwrap_or((rest, ""));
    if series_id(prefix, suffix) {
        Some((&stem[..prefix.len() + 1 + suffix.len()], slug))
    } else {
        Some((prefix, rest))
    }
}

impl Edition {
    pub(crate) fn review(&self, candidate: &str) -> String {
        self.review_paths
            .iter()
            .map(|path| {
                let object = format!("{candidate}:{path}");
                format!(
                    "git --no-replace-objects cat-file blob {}",
                    shlex::try_quote(&object).expect("Git path without NUL")
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub(crate) fn title(&self) -> Option<&str> {
        Some(name(&self.path)?.1)
    }
}

enum Header {
    Task { depends: Names, criteria: Vec<i64> },
    Log(String),
}

fn parse(text: &str) -> Result<Header, String> {
    let mut lines = text.lines();
    if lines.next() != Some("+++") {
        return Err("format: expected +++ on line 1 (UTF-8 without BOM)".into());
    }
    let mut body = String::new();
    loop {
        let line = lines.next().ok_or("format: missing closing +++")?;
        if line == "+++" {
            break;
        }
        // No valid key, ID or state can contain '#'. A TOML comment may
        // mention triple quotes, but even a one-line multiline literal is invalid.
        let code = line.split('#').next().unwrap();
        if code.contains("\"\"\"") || code.contains("'''") {
            return Err(format!(
                "line {}: multiline string",
                body.lines().count() + 2
            ));
        }
        body.push_str(line);
        body.push('\n');
    }
    let mut table = body.parse::<toml::Table>().map_err(|e| {
        let pos = e.span().map_or(0, |s| s.start);
        format!("header byte {pos}: {}", e.message())
    })?;
    if table.remove("format").and_then(|v| v.as_integer()) != Some(1) {
        return Err("format: expected integer 1".into());
    }
    if let Some(state) = table.remove("state") {
        if let Some(key) = table.keys().next() {
            return Err(format!("unexpected field {key} with state"));
        }
        return match state.as_str() {
            Some(s @ ("working" | "awaiting-owner" | "completed" | "deferred" | "rejected")) => {
                Ok(Header::Log(s.into()))
            }
            _ => Err(
                "state: expected working, awaiting-owner, completed, deferred or rejected".into(),
            ),
        };
    }
    if let Some(key) = table
        .keys()
        .find(|k| !matches!(k.as_str(), "depends" | "ownerCriteria"))
    {
        return Err(format!("unknown field {key}"));
    }
    let array = |key: &str| {
        table
            .get(key)
            .and_then(toml::Value::as_array)
            .ok_or_else(|| format!("{key}: required array"))
    };
    let mut depends = Names::new();
    for (index, entry) in array("depends")?.iter().enumerate() {
        let id = entry
            .as_str()
            .filter(|s| valid(s))
            .ok_or_else(|| format!("depends[{index}]: expected full ID"))?;
        if !depends.insert(id.into()) {
            return Err(format!("depends: duplicate {id}"));
        }
    }
    let mut criteria = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for (index, entry) in array("ownerCriteria")?.iter().enumerate() {
        let n = entry
            .as_integer()
            .filter(|n| *n > 0)
            .ok_or_else(|| format!("ownerCriteria[{index}]: expected positive integer"))?;
        if !seen.insert(n) {
            return Err(format!("ownerCriteria: duplicate {n}"));
        }
        criteria.push(n);
    }
    Ok(Header::Task { depends, criteria })
}

struct Pair<'a> {
    path: &'a str,
    depends: Names,
    criteria: Vec<i64>,
    state: Option<String>,
}

fn pair<'a>(id: &str, paths: &'a Names, docs: &Documents) -> Result<Pair<'a>, String> {
    let mut task = None;
    let mut report = None;
    for path in paths {
        if !valid(id)
            || !name(path).is_some_and(|(_, slug)| {
                slug.split('-')
                    .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_alphanumeric()))
            })
        {
            return Err(format!("{path}: expected <ID>-<slug>.md"));
        }
        match parse(&docs.files[path]).map_err(|e| format!("{path}: {e}"))? {
            Header::Task { depends, criteria } => {
                if task.replace((path, depends, criteria)).is_some() {
                    return Err(format!("duplicate {id}: {paths:?}"));
                }
            }
            Header::Log(state) => {
                if report.replace((path, state)).is_some() {
                    return Err(format!("duplicate log {id}: {paths:?}"));
                }
            }
        }
    }
    let Some((path, depends, criteria)) = task else {
        return Err(format!("orphan log {paths:?}"));
    };
    let expected = log(path);
    if report.as_ref().is_some_and(|(p, _)| **p != expected) {
        return Err(format!("{paths:?}: expected {expected}"));
    }
    Ok(Pair {
        path,
        depends,
        criteria,
        state: report.map(|(_, state)| state),
    })
}

impl Inventory {
    // Include historical pairs in the same graph before separating evidence
    // from assignments. An invalid component cannot hide an independent task.
    fn check_graph(&mut self) {
        let mut done = Names::new();
        let mut inherited = Map::new();
        for root in self.items.keys().cloned().collect::<Vec<_>>() {
            let mut stack = vec![(root, false)];
            let mut chain = Vec::new();
            let mut active = Names::new();
            while let Some((key, exiting)) = stack.pop() {
                if done.contains(&key) {
                    continue;
                }
                let item = &self.items[&key];
                if exiting {
                    let problem = item.references.iter().find_map(|dep| {
                        let reason = match self.items.get(dep) {
                            Some(record) => record
                                .problem
                                .as_ref()
                                .or_else(|| inherited.get(dep))?
                                .as_str(),
                            None => "missing",
                        };
                        Some(format!(
                            "{key} ({} depends) → {dep}: {reason}",
                            item.fields["path"]
                        ))
                    });
                    if let Some(message) = problem
                        && item.problem.is_none()
                    {
                        inherited.insert(key.clone(), message);
                    }
                    chain.pop();
                    active.remove(&key);
                    done.insert(key);
                } else if !active.insert(key.clone()) {
                    let reason = format!(
                        "{} depends: cycle {} → {key}",
                        item.fields["path"],
                        chain.join(" → ")
                    );
                    self.items.get_mut(&key).unwrap().problem = Some(reason);
                } else {
                    chain.push(key.clone());
                    stack.push((key, true));
                    for dep in item
                        .references
                        .iter()
                        .rev()
                        .filter(|k| self.items.contains_key(*k))
                    {
                        stack.push((dep.clone(), false));
                    }
                }
            }
        }

        // Historical evidence must stand on its own. For a live record the
        // queue may still supply a missing predecessor from its saved inputs.
        for (key, problem) in inherited {
            if self.accepted.contains_key(&key) {
                self.items.get_mut(&key).unwrap().problem = Some(problem);
            }
        }
    }
}

pub(crate) fn read(dir: &str, docs: &Documents, dirty: &Names, base: Option<&str>) -> Inventory {
    let [_, archive, _] = folders(dir);
    let mut groups: Map<Names> = Map::new();
    for path in docs.files.keys().chain(docs.problems.keys()).chain(dirty) {
        if let Some((folder, file)) = path.rsplit_once('/')
            && (folder == dir || folder == archive)
            && file.ends_with(".md")
        {
            let key = name(path).map_or(file, |(id, _)| id);
            groups.entry(key.into()).or_default().insert(path.clone());
        }
    }
    let mut result = Inventory {
        provenance: base.map_or_else(|| format!("project:{dir}"), |b| format!("git:{b}")),
        alias: Some(|path, key| {
            path == key
                || path.rsplit_once('/').is_some_and(|(_, file)| file == key)
                || name(path).is_some_and(|(id, slug)| id.starts_with(key) || slug == key)
        }),
        ..Default::default()
    };
    for (id, paths) in groups {
        let archived = paths
            .iter()
            .all(|p| p.rsplit_once('/').unwrap().0 == archive);
        let parsed = if let Some((path, why)) = paths
            .iter()
            .find_map(|p| docs.problems.get(p).map(|why| (p, why)))
        {
            Err(format!("{path}: {why}"))
        } else if !paths.is_disjoint(dirty) {
            Err(format!("uncommitted spec or log {paths:?}"))
        } else {
            pair(&id, &paths, docs)
        };
        let pair = match parsed {
            Ok(pair) => pair,
            Err(why) => {
                result.items.insert(
                    id.clone(),
                    Record {
                        fields: Map::from([("path".into(), paths.first().unwrap().clone().into())]),
                        problem: Some(format!("{id}: {why}")),
                        archived,
                        ..Default::default()
                    },
                );
                continue;
            }
        };
        let path = pair.path;
        let file = path.rsplit_once('/').unwrap().1;
        let text = &docs.files[path];
        let executable = docs.executable.contains(path);
        let mut record = Record {
            fields: Map::from([("path".into(), path.into())]),
            revision: digest(text.as_bytes()),
            references: pair.depends,
            archived,
            ..Default::default()
        };
        if archived {
            let report = log(path);
            if pair.state.as_deref() == Some("completed") {
                result.accepted.insert(
                    id.clone(),
                    Proof {
                        revision: record.revision.clone(),
                        path: path.into(),
                        executable,
                        log_revision: digest(docs.files[&report].as_bytes()),
                        log_executable: docs.executable.contains(&report),
                    },
                );
            } else {
                record.problem = Some(format!("{report}: expected state = \"completed\""));
            }
        } else if let Some(state) = pair.state {
            record.problem = Some(format!(
                "manual work started {} (state = {state})",
                log(path)
            ));
        } else {
            let dest = format!("{archive}/{file}");
            record.fields.insert("file".into(), path.into());
            record.fields.insert("text".into(), text.clone().into());
            record.document = Some(Document {
                path: path.into(),
                size: text.len() as u64,
            });
            record.edition = Some(Edition {
                id: id.clone(),
                path: path.into(),
                text: text.clone(),
                executable,
                owner_criteria: pair.criteria,
                review_paths: [dest.clone(), log(&dest)],
            });
        }
        result.items.insert(id, record);
    }
    result.check_graph();
    result
        .accepted
        .retain(|id, _| result.items[id].problem.is_none());
    result
        .items
        .retain(|id, _| !result.accepted.contains_key(id));
    result
}

fn same_id(path: &str, spec: &Edition) -> bool {
    fn dir(p: &str) -> Option<&str> {
        p.rsplit_once('/').map(|(d, _)| d)
    }
    name(path).is_some_and(|(key, _)| {
        key == spec.id
            && [&spec.path, &spec.review_paths[0]]
                .iter()
                .any(|p| dir(path) == dir(p))
    })
}

pub(crate) fn original(spec: &Edition, docs: &Documents, continuing: bool) -> Result<(), String> {
    let [archive, report] = &spec.review_paths;
    let active_log = log(&spec.path);
    let mut found = None;
    let mut found_log = false;
    for path in docs
        .files
        .keys()
        .chain(docs.problems.keys())
        .filter(|p| same_id(p, spec))
    {
        if continuing && (path == &active_log || path == report) {
            if found_log {
                return Err(format!(
                    "{}: duplicate logs {active_log} and {report}",
                    spec.id
                ));
            }
            found_log = true;
            if docs
                .files
                .get(path)
                .is_some_and(|t| matches!(parse(t), Ok(Header::Task { .. })))
            {
                return Err(format!("{}: duplicate task {path}", spec.id));
            }
            continue;
        }
        if path != &spec.path && !(continuing && path == archive) || found.replace(path).is_some() {
            return Err(format!(
                "{}: unexpected or duplicate {path}, expected one original {}",
                spec.id, spec.path
            ));
        }
        if docs.files.get(path) != Some(&spec.text)
            || docs.executable.contains(path) != spec.executable
        {
            return Err(format!("{path}: assigned bytes or mode changed"));
        }
    }
    if found.is_none() {
        return Err(format!(
            "{}: missing original {} (archive {archive})",
            spec.id, spec.path
        ));
    }
    Ok(())
}

pub(super) fn working_copy(spec: &Edition, root: &str, continuing: bool) -> Result<(), String> {
    let dir = spec.path.rsplit_once('/').unwrap().0;
    let [_, archive, _] = folders(dir);
    let docs =
        super::materials::documents(std::path::Path::new(root), &[dir, &archive], None, |path| {
            same_id(path, spec)
        })?;
    original(spec, &docs, continuing)
}

pub(crate) fn changes(spec: Option<&Edition>, changed: &Names) -> Result<(), String> {
    let allowed = spec
        .map(|s| {
            Names::from([
                s.path.clone(),
                s.review_paths[0].clone(),
                s.review_paths[1].clone(),
            ])
        })
        .unwrap_or_default();
    if let Some(path) = changed.difference(&allowed).next() {
        return Err(format!("preserve protected path {path}"));
    }
    if let Some(path) = allowed.difference(changed).next() {
        return Err(format!("incomplete transfer, expected change to {path}"));
    }
    Ok(())
}

pub(crate) fn validate(
    spec: &Edition,
    docs: &Documents,
    submitted: bool,
    required: &Map<Proof>,
) -> Result<(), String> {
    if !submitted {
        original(spec, docs, false)?;
    }
    if !submitted && required.is_empty() {
        return Ok(());
    }
    let dir = spec.path.rsplit_once('/').unwrap().0;
    let inventory = read(dir, docs, &Names::new(), None);
    let completed = |id: &str| {
        inventory.accepted.get(id).ok_or_else(|| {
            let why = inventory
                .items
                .get(id)
                .and_then(|r| r.problem.as_deref())
                .unwrap_or("missing completed pair");
            format!("{} → {id}: {why}", spec.path)
        })
    };
    for (id, proof) in required {
        if completed(id)? != proof {
            return Err(format!(
                "{} depends → {id}: archived dependency changed",
                spec.path
            ));
        }
    }
    if submitted {
        completed(&spec.id)?;
        let path = &spec.review_paths[0];
        if docs.files.get(path) != Some(&spec.text)
            || docs.executable.contains(path) != spec.executable
        {
            return Err(format!(
                "{path}: preserve the assigned name, bytes and mode"
            ));
        }
    }
    Ok(())
}
