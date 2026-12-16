// Markdown belongs to the source. Inputs are immutable snapshots supplied
// by the project, so selection and acceptance can also run in Simulation.
use super::{Edition, Map, Names};
use serde::Serialize;

pub(crate) fn archive(directory: &str) -> String {
    directory
        .rsplit_once('/')
        .map_or("archive".into(), |(parent, _)| format!("{parent}/archive"))
}

pub(crate) fn archived(path: &str) -> String {
    let (dir, name) = path.rsplit_once('/').unwrap();
    format!("{}/{name}", archive(dir))
}

pub(crate) fn log(path: &str) -> String {
    format!("{}-log.md", path.trim_end_matches(".md"))
}

fn valid(id: &str) -> bool {
    let numeric = id.trim_end_matches(|c: char| c.is_ascii_lowercase());
    (numeric.len() == 3 && id.len() <= 4 && numeric.bytes().all(|b| b.is_ascii_digit()))
        || (id.len() == 8
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && id.bytes().any(|b| b.is_ascii_lowercase()))
}

fn section<'a>(text: &'a str, name: &str) -> impl Iterator<Item = &'a str> {
    text.lines()
        .map(str::trim)
        .skip_while(move |s| s.strip_prefix("## ") != Some(name))
        .skip(1)
        .take_while(|s| !s.starts_with("## "))
}

fn state(text: &str) -> Option<&str> {
    let mut states = text
        .lines()
        .filter_map(|s| s.trim().strip_prefix("Состояние — "));
    let s = states.next()?;
    states.next().is_none().then_some(s)
}

fn title<'a>(text: &'a str, id: &str) -> Option<&'a str> {
    text.lines()
        .find(|s| !s.trim().is_empty())?
        .strip_prefix(&format!("# {id}. "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

#[derive(Serialize)]
pub(crate) struct Item {
    pub id: String,
    pub path: String,
    pub slug: String,
    pub title: String,
    pub problem: Option<String>,
    pub dependencies: Names,
    #[serde(skip)]
    pub edition: Edition,
}

#[derive(Default)]
pub(crate) struct Inventory {
    pub items: Map<Item>,
    pub accepted: Map<super::Archive>,
}

impl Inventory {
    pub fn read(dir: &str, files: &Map<String>, dirty: &Names) -> Self {
        let mut result = Self::default();
        let archive = archive(dir);
        let mut problems = Map::new();
        let mut groups: Map<Names> = Map::new();
        for path in files.keys().chain(dirty) {
            let Some((folder, file)) = path.rsplit_once('/') else {
                continue;
            };
            if folder != dir && folder != archive {
                continue;
            }
            let Some((id, slug)) = file.strip_suffix(".md").and_then(|s| s.split_once('-')) else {
                continue;
            };
            if !valid(id) || slug.is_empty() {
                continue;
            }
            groups.entry(id.into()).or_default().insert(path.clone());
        }
        for (id, paths) in groups {
            let text = |path: &str| files.get(path).map_or("", String::as_str);
            let specs: Vec<_> = paths
                .iter()
                .filter(|path| {
                    let t = text(path);
                    !path.ends_with("-log.md")
                        || !t.is_empty()
                            && state(t).is_none()
                            && !title(t, &id).is_some_and(|s| s.ends_with(": лог"))
                })
                .collect();
            let path = specs
                .first()
                .copied()
                .unwrap_or_else(|| paths.first().unwrap());
            let source = text(path);
            let pair = log(path);
            let mut dependencies = Names::new();
            let mut problem = None;
            for line in section(source, "Зависимости").filter(|l| !l.is_empty()) {
                if let Some((name, why)) = line.strip_prefix("- ").and_then(|s| s.split_once(':'))
                    && valid(name)
                    && !why.trim().is_empty()
                {
                    dependencies.insert(name.into());
                } else {
                    problem = Some(format!("invalid dependency {line}"));
                }
            }

            let heading = title(source, &id);
            if specs.len() != 1 || paths.iter().any(|p| p != path && p != &pair) {
                problem = Some(format!("duplicate or orphan pair {paths:?}"));
            } else if !paths.is_disjoint(dirty) {
                problem = Some(format!("uncommitted spec or manual log {paths:?}"));
            } else if heading.is_none() || state(source).is_some() {
                problem = Some(format!("inconsistent title or log {path}"));
            } else if source.lines().any(|l| l.trim() == "## Открытые вопросы") {
                problem = Some("Открытые вопросы".into());
            } else if paths.contains(&pair)
                && !title(text(&pair), &id).is_some_and(|s| s.ends_with(": лог"))
            {
                problem = Some(format!("inconsistent log {pair}"));
            } else if path.starts_with(&format!("{archive}/")) {
                if state(text(&pair)) == Some("выполнена") {
                    result.accepted.insert(
                        id,
                        super::Archive {
                            text: source.into(),
                            log: text(&pair).into(),
                        },
                    );
                    continue;
                }
                problem = Some(format!("archive not completed: {:?}", state(text(&pair))));
            } else if paths.contains(&pair) {
                problem = Some(format!("manual work started {pair}"));
            }
            if let Some(p) = &problem {
                problems.insert(id.clone(), p.clone());
            }
            let slug = path
                .rsplit_once('/')
                .unwrap()
                .1
                .split_once('-')
                .unwrap()
                .1
                .trim_end_matches(".md");
            let edition = Edition {
                id: id.clone(),
                path: path.clone(),
                text: source.into(),
                dependencies: dependencies.clone(),
                archived: Map::new(),
            };
            result.items.insert(
                id.clone(),
                Item {
                    id,
                    path: path.clone(),
                    title: heading.unwrap_or_default().into(),
                    slug: slug.into(),
                    problem,
                    dependencies,
                    edition,
                },
            );
        }
        loop {
            let n = problems.len();
            for (id, item) in &result.items {
                for dep in &item.dependencies {
                    if !result.accepted.contains_key(dep)
                        && (!result.items.contains_key(dep) || problems.contains_key(dep))
                    {
                        let why = problems
                            .get(dep)
                            .map_or("missing", String::as_str)
                            .to_owned();
                        problems
                            .entry(id.clone())
                            .or_insert(format!("{id} → {dep}: {why}"));
                        break;
                    }
                }
            }
            if problems.len() == n {
                break;
            }
        }
        for (id, item) in &mut result.items {
            item.problem = problems.remove(id);
            for d in &item.dependencies {
                if let Some(text) = result.accepted.get(d) {
                    item.edition.archived.insert(d.clone(), text.clone());
                }
            }
        }
        result
    }

    pub fn assigned<'a>(
        &self,
        key: &str,
        specs: impl Iterator<Item = &'a Edition>,
    ) -> Result<Option<&'a Edition>, String> {
        if self.items.contains_key(key) {
            return Ok(None);
        }
        let mut matches = Vec::new();
        for spec in specs {
            if !self.accepted.contains_key(&spec.id) {
                continue;
            }
            if spec.id == key {
                return Ok(Some(spec));
            }
            let name = spec
                .path
                .rsplit_once('/')
                .unwrap()
                .1
                .split_once('-')
                .unwrap()
                .1
                .trim_end_matches(".md");
            if spec.id.starts_with(key)
                || key == name
                || key == spec.path
                || title(&spec.text, &spec.id) == Some(key)
            {
                matches.push(spec);
            }
        }
        if matches.is_empty() {
            return Ok(None);
        }
        if matches.len() == 1 && self.items.values().all(|s| !s.matches(key)) {
            return Ok(matches.pop());
        }
        Err(format!(
            "ambiguous {key}, use full ID {:?}",
            matches.iter().map(|s| &s.id).collect::<Vec<_>>()
        ))
    }

    pub fn find(&self, key: &str) -> Result<&Item, String> {
        if let Some(s) = self.items.get(key) {
            return Ok(s);
        }
        let choices: Vec<_> = self.items.values().filter(|s| s.matches(key)).collect();
        match choices.as_slice() {
            [s] => Ok(*s),
            [] => Err(format!("unknown spec {key}")),
            _ => Err(format!(
                "ambiguous {key}: {:?}",
                choices.iter().map(|s| &s.path).collect::<Vec<_>>()
            )),
        }
    }
}

fn dated(s: &str) -> bool {
    s.as_bytes().windows(10).any(|w| {
        w.iter().enumerate().all(|(i, b)| {
            if matches!(i, 4 | 7) {
                *b == b'-'
            } else {
                b.is_ascii_digit()
            }
        }) && (b"01"..=b"12").contains(&&w[5..7].try_into().unwrap())
            && (b"01"..=b"31").contains(&&w[8..].try_into().unwrap())
    })
}

fn compatible(
    before: &str,
    after: &str,
    dir: &str,
    files: &Map<String>,
    answers: &Map<String>,
) -> bool {
    let mut expected = before.to_owned();
    let archived = archive(dir);
    for path in files
        .keys()
        .filter(|p| p.starts_with(&format!("{archived}/")))
    {
        if files.get(&log(path)).and_then(|t| state(t)) == Some("выполнена") && after.contains(path)
        {
            let active = path.replacen(&archived, dir, 1);
            expected = expected.replace(&active, path);
        }
    }
    let mut original = expected.lines().peekable();
    let mut decisions = false;
    let mut remaining = answers
        .values()
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>();
    let mut inserted = false;
    for line in after.lines() {
        if original.peek() == Some(&line) {
            original.next();
            if line.starts_with("## ") {
                decisions = line.starts_with("## Решения");
            }
            continue;
        }
        if !remaining.is_empty()
            && line == "## Решения"
            && !expected.contains("## Решения")
            && !inserted
        {
            inserted = true;
            decisions = true;
            continue;
        }
        let Some((choice, rest)) = line
            .strip_prefix("- **")
            .and_then(|s| s.split_once("** (владелец, "))
        else {
            return false;
        };
        let Some((date, reason)) = rest.split_once(") — ") else {
            return false;
        };
        if !decisions || date.len() != 10 || !dated(date) || reason.is_empty() {
            return false;
        }
        let Some(i) = remaining.iter().position(|value| value == choice) else {
            return false;
        };
        remaining.remove(i);
        inserted = false;
    }
    original.next().is_none() && !inserted
}

pub(crate) fn validate(
    q: &super::Queue,
    job: &str,
    files: &Map<String>,
    dirty: &Names,
    submitted: bool,
    answers: &Map<String>,
    deliveries: &Map<Map<String>>,
) -> Result<(), String> {
    let Some(spec) = q
        .jobs
        .iter()
        .find(|j| j.job_id == job)
        .and_then(|j| j.spec.as_ref())
    else {
        return Ok(());
    };
    let dir = spec.path.rsplit_once('/').unwrap().0;
    let inventory = Inventory::read(dir, files, dirty);
    for dep in &spec.dependencies {
        let previous = deliveries
            .get(dep)
            .map(|documents| Inventory::read(dir, documents, &Names::new()));
        let required = spec
            .archived
            .get(dep)
            .or_else(|| previous.as_ref()?.accepted.get(dep))
            .ok_or_else(|| format!("missing delivery {dep}"))?;
        if !inventory.accepted.get(dep).is_some_and(|actual| {
            actual.log == required.log
                && compatible(&required.text, &actual.text, dir, files, &Map::new())
        }) {
            return Err(format!("dependency {dep} changed or not completed"));
        }
    }
    let path = if submitted {
        archived(&spec.path)
    } else {
        spec.path.clone()
    };
    let contents = files.get(&path).ok_or_else(|| format!("missing {path}"))?;
    let empty = Map::new();
    if !compatible(
        &spec.text,
        contents,
        dir,
        files,
        if submitted { answers } else { &empty },
    ) {
        let delta = spec
            .text
            .lines()
            .zip(contents.lines())
            .find(|(a, b)| a != b);
        return Err(format!(
            "{path}: edition changed: {delta:?} ({} → {} bytes)",
            spec.text.len(),
            contents.len()
        ));
    }
    if !submitted {
        let active = inventory.find(&spec.id)?;
        return active.problem.clone().map_or(Ok(()), Err);
    }

    if inventory.items.contains_key(&spec.id) || !inventory.accepted.contains_key(&spec.id) {
        return Err(format!(
            "{}: expected completed archive pair without active duplicate or open questions",
            spec.id
        ));
    }
    let proof = &files[&log(&path)];
    let review = section(proof, "Ревью")
        .collect::<Vec<_>>()
        .join("\n")
        .to_lowercase();
    if !(review.contains("независим") || review.contains("подагент"))
        || [
            "недоступ",
            "не провед",
            "не исправ",
            "не выполн",
            "без ревью",
            "не было",
            "не провер",
            "не заверш",
            "вопросы владельцу",
        ]
        .iter()
        .any(|word| review.contains(word))
        || !(review.contains("находок нет")
            || review.contains("исправлен")
            || review.contains("отклонен")
            || review.contains("отклонён")
            || review.contains("замечаний нет"))
    {
        return Err("expected independent review and disposition of findings".into());
    }
    let mut criteria = Names::new();
    let mut general = false;
    let mut approved = Names::new();
    for line in section(proof, "Готовность") {
        let mut row = line.trim_matches('|').split('|').map(str::trim);
        let (Some(key), Some(evidence)) = (row.next(), row.next()) else {
            continue;
        };
        let status = evidence.to_lowercase();
        if status.is_empty()
            || status.contains("ждёт")
            || status.contains("не пройд")
            || status.contains("не выполн")
            || [
                "failed",
                "не принят",
                "не пройден",
                "упал",
                "неуспеш",
                "ожидает",
                "не запуск",
                "не провер",
                "fail ",
                "пропущ",
            ]
            .iter()
            .any(|term| status.contains(term))
            || status == "-"
        {
            return Err(format!("missing or negative evidence for {key}"));
        }
        if key.contains("Общая проверка проекта") {
            general = [
                "код 0",
                "exit 0",
                "ok",
                "успеш",
                "прош",
                "пройд",
                "зелён",
                "passed",
                "exit=0",
                "код возврата 0",
            ]
            .iter()
            .any(|term| status.contains(term))
        }
        if let Some((n, _)) = key.split_once('.')
            && n.parse::<usize>().is_ok()
        {
            if dated(evidence)
                && status.contains("владел")
                && (status.contains("прин")
                    || status.contains("подтверд")
                    || status.contains("одобр"))
            {
                approved.insert(n.to_owned());
            }
            criteria.insert(n.to_owned());
        }
    }
    let missing = section(contents, "Критерии готовности")
        .filter_map(|l| l.split_once(". "))
        .any(|(n, line)| {
            n.parse::<usize>().is_ok()
                && (!criteria.contains(n) || line.contains("[владелец]") && !approved.contains(n))
        });
    if !general
        || criteria.is_empty()
        || missing
        || proof.lines().any(|l| l.trim() == "## Открытые вопросы")
        || section(proof, "Не сделано, риски, вопросы владельцу").any(|l| !l.is_empty())
    {
        return Err(
            "expected evidence for all criteria, general project check and no pending decisions"
                .into(),
        );
    }
    Ok(())
}

impl Item {
    fn matches(&self, key: &str) -> bool {
        self.id.starts_with(key)
            || self.slug == key
            || self.title == key
            || self.path == key.trim_start_matches("./")
    }
}
