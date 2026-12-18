// Markdown belongs to the source. Inputs are immutable snapshots supplied
// by the project, so selection and acceptance can also run in Simulation.
use super::{Edition, Map, Names};
use serde::Serialize;

const OWNER: &str = "[владелец]";

impl super::Catalog {
    pub(crate) fn read(project: &str, files: &Map<String>) -> Result<Self, String> {
        Self::compile(project, files, INSTRUCTION)
    }
}

const INSTRUCTION: &str = r#"Выполни задание из request.inputs.spec на базе request.inputs.base в request.workspace. Следуй инструкциям проекта для этой задачи. Индекс, коммиты, очередь и доставку оставь Autopilot. Не создавай выход tree самостоятельно.

При необходимости ответа владельца или дополнительных прав сохрани прогресс в логе и верни blocked с вопросами в message. При окончательной ошибке верни failed с причиной.
Для каждого request.requestId запиши request.answer один раз в «## Решения». При необходимости добавь этот заголовок.
Формат — «- **дословный ответ целиком** (владелец, ГГГГ-ММ-ДД) — обоснование». Раздели слова одним пробелом, сохрани номера вопросов.

При продолжении сверь файлы, лог и историю recovery. Уже перенесённую пару дорабатывай в архиве.
Разбери все замечания request.repair, даже если request.previousOutputs пуст. Не приписывай их владельцу.
В выданной спеке допустимы лишь добавление решений и обновление путей к выполненным спекам. В соседних активных спеках заменяй только полный путь к этой спеке на архивный. Чужие логи и архивы не трогай.

Перед completed перенеси спеку и лог <имя-спеки>-log.md в archive рядом с каталогом исходной спеки. Сохрани имена. Заголовок лога «# ID. Название: лог», отдельная строка «Состояние — выполнена». Закрой вопросы, убери раздел «## Открытые вопросы» и нерешённые пункты из «## Не сделано, риски, вопросы владельцу».
В единственном разделе «## Готовность» заполни таблицу | Критерий | Итог | Доказательство |. По одной строке | 1. Текст | OK | результат | на каждый номер критерия. Нужен хотя бы один номер, дополнительные допустимы только с OK. Отдельно добавь одну строку | Общая проверка проекта | OK | команда и результат |. Доказательства не оставляй пустыми или с одним дефисом. В ячейках замени переносы строк пробелами, а символ | на &#124;.
Для критериев с маркером [владелец] укажи OWNER вместо OK и предмет приёмки. Согласие на конкретный коммит получит Autopilot."#;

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

fn heading(line: &str) -> Option<&str> {
    let title = line.trim().strip_prefix("##")?;
    if !title.starts_with(char::is_whitespace) {
        return None;
    }
    Some(title.trim().trim_end_matches('#').trim_end())
}

fn owner_marker(line: &str) -> bool {
    line.to_lowercase().contains(OWNER)
}

fn section<'a>(text: &'a str, name: &str) -> impl Iterator<Item = &'a str> {
    let mut active = false;
    text.lines().map(str::trim).filter(move |line| {
        if let Some(title) = heading(line) {
            active = title == name;
            return false;
        }
        active
    })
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

impl Edition {
    pub(crate) fn title(&self) -> Option<&str> {
        title(&self.text, &self.id)
    }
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
                    problem = Some(format!("{path}: Зависимости — expected - ID: reason"));
                }
            }

            let owner_criteria: Vec<_> = section(source, "Критерии готовности")
                .filter(|line| owner_marker(line))
                .map(str::to_owned)
                .collect();
            let caption = title(source, &id);
            if specs.len() != 1 || paths.iter().any(|p| p != path && p != &pair) {
                problem = Some(format!("duplicate or orphan pair {paths:?}"));
            } else if !paths.is_disjoint(dirty) {
                problem = Some(format!("uncommitted spec or manual log {paths:?}"));
            } else if caption.is_none() || state(source).is_some() {
                problem = Some(format!("inconsistent title or log {path}"));
            } else if source
                .lines()
                .filter(|s| heading(s) == Some("Критерии готовности"))
                .count()
                > 1
            {
                problem = Some(format!(
                    "{path}: expected a single Критерии готовности section"
                ));
            } else if source.lines().filter(|line| owner_marker(line)).count()
                != owner_criteria.len()
            {
                problem = Some(format!(
                    "{path}: {OWNER} permitted only in Критерии готовности"
                ));
            } else if source
                .lines()
                .any(|l| heading(l) == Some("Открытые вопросы"))
            {
                problem = Some(format!("{path}: remove Открытые вопросы after resolution"));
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
                problem = Some(format!("{pair}: expected one Состояние — выполнена"));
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
                owner_criteria,
                dependencies: dependencies.clone(),
                archived: Map::new(),
            };
            result.items.insert(
                id.clone(),
                Item {
                    id,
                    path: path.clone(),
                    title: caption.unwrap_or_default().into(),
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

// Permit individual whole-path edits, never a prefix of another filename.
fn same_except_links(mut before: &str, mut after: &str, links: &[(&str, &str)]) -> bool {
    if before == after {
        return true;
    }
    let mut boundary = true;
    while !before.is_empty() {
        if boundary && before.starts_with("./") && after.starts_with("./") {
            before = &before[2..];
            after = &after[2..];
            continue;
        }
        if boundary
            && let Some((old, new)) = links.iter().find(|(old, new)| {
                let Some(rest) = before.strip_prefix(old) else {
                    return false;
                };
                let end = rest
                    .chars()
                    .next()
                    .is_none_or(|c| c.is_whitespace() || ")]}>\"'`#?,;:".contains(c))
                    || rest
                        .strip_prefix('.')
                        .is_some_and(|s| s.is_empty() || s.starts_with(char::is_whitespace));
                end && after.starts_with(new)
            })
        {
            before = &before[old.len()..];
            after = &after[new.len()..];
            boundary = false;
            continue;
        }

        let Some(ch) = before.chars().next() else {
            return false;
        };
        let Some(rest) = after.strip_prefix(ch) else {
            return false;
        };
        before = &before[ch.len_utf8()..];
        after = rest;
        boundary = ch.is_whitespace() || "([{<\"'`".contains(ch);
    }
    after.is_empty()
}

fn compatible(
    before: &str,
    after: &str,
    dir: &str,
    files: &Map<String>,
    answers: &Map<String>,
) -> bool {
    let mut targets = Vec::new();
    let archived = archive(dir);
    for path in files
        .keys()
        .filter(|p| p.starts_with(&format!("{archived}/")))
    {
        if files.get(&log(path)).and_then(|t| state(t)) == Some("выполнена") && after.contains(path)
        {
            let active = path.replacen(&archived, dir, 1);
            targets.push((active, path));
        }
    }
    let links: Vec<_> = targets
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let mut original = before.lines().peekable();
    let mut decisions = false;
    let mut remaining = answers
        .values()
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>();
    let mut inserted = false;
    for line in after.lines() {
        if original
            .peek()
            .is_some_and(|old| same_except_links(old, line, &links))
        {
            original.next();
            if line.starts_with("## ") {
                decisions = line.starts_with("## Решения");
            }
            continue;
        }
        if !remaining.is_empty()
            && line == "## Решения"
            && !before
                .lines()
                .any(|s| heading(s).is_some_and(|h| h.starts_with("Решения")))
            && original
                .clone()
                .find(|l| !l.trim().is_empty())
                .is_none_or(|l| heading(l).is_some())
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

// Compare each submission to its own base (or the integration target).
// Only links to the accepted assignment may change in a sibling source.
pub(crate) fn validate_changes(
    spec: &Edition,
    before: &Map<String>,
    after: &Map<String>,
) -> Result<(), String> {
    let active = spec.path.rsplit_once('/').unwrap().0;
    let archive_path = archived(&spec.path);
    let proof = log(&archive_path);
    if before.contains_key(&archive_path) || before.contains_key(&proof) {
        return Err(format!("existing archive pair for {}", spec.id));
    }

    for (path, text) in before {
        if path == &spec.path || after.get(path) == Some(text) {
            continue;
        }

        if let Some((folder, name)) = path.rsplit_once('/')
            && folder == active
            && let Some((id, _)) = name.split_once('-')
            && valid(id)
            && title(text, id).is_some_and(|s| !s.ends_with(": лог"))
            && state(text).is_none()
            && after.get(path).is_some_and(|updated| {
                same_except_links(text, updated, &[(&spec.path, &archive_path)])
            })
        {
            continue;
        }

        return Err(format!("preserve unrelated specification or log {path}"));
    }

    if let Some(path) = after
        .keys()
        .find(|path| !before.contains_key(*path) && **path != archive_path && **path != proof)
    {
        return Err(format!("unexpected document {path}"));
    }
    Ok(())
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
        return Err(format!(
            "{path}: edition changed, preserve the assigned text except for confirmed decisions in Решения and links to completed specs"
        ));
    }
    if !submitted {
        let active = inventory.find(&spec.id)?;
        return active.problem.clone().map_or(Ok(()), Err);
    }

    let proof_path = log(&path);
    if let Some(item) = inventory.items.get(&spec.id) {
        return Err(format!(
            "{path}: expected completed archive pair with {proof_path}, {}",
            item.problem.as_deref().unwrap_or("remove active duplicate")
        ));
    }
    let proof = &inventory
        .accepted
        .get(&spec.id)
        .ok_or_else(|| format!("{path}: missing completed pair with {proof_path}"))?
        .log;

    if proof
        .lines()
        .any(|l| heading(l) == Some("Открытые вопросы"))
    {
        return Err(format!(
            "{proof_path}: remove Открытые вопросы after resolution"
        ));
    }
    let pending = "Не сделано, риски, вопросы владельцу";
    if section(proof, pending).any(|l| !l.is_empty()) {
        return Err(format!("{proof_path}: expected empty section «{pending}»"));
    }

    readiness(&spec.text, proof).map_err(|why| format!("{proof_path}: Готовность — {why}"))
}

fn readiness(contents: &str, proof: &str) -> Result<(), String> {
    if proof
        .lines()
        .filter(|l| heading(l) == Some("Готовность"))
        .count()
        != 1
    {
        return Err("expected exactly one ## Готовность section".into());
    }

    let number = |s: &str| {
        s.split_once(". ")
            .and_then(|(n, _)| n.parse::<usize>().ok())
    };
    let mut required = std::collections::BTreeMap::new();
    for line in section(contents, "Критерии готовности") {
        if let Some(n) = number(line) {
            let verdict = if owner_marker(line) { "OWNER" } else { "OK" };
            if required.insert(n, verdict).is_some() {
                return Err(format!("duplicate criterion {n} in Критерии готовности"));
            }
        }
    }

    let mut seen = std::collections::BTreeSet::new();
    let mut general = false;
    for line in section(proof, "Готовность") {
        let row: Vec<_> = line.trim_matches('|').split('|').map(str::trim).collect();
        let (key, expected) = if let Some(n) = number(row[0]) {
            if !seen.insert(n) {
                return Err(format!("duplicate criterion {n}"));
            }
            (
                format!("{n}. Критерий"),
                required.remove(&n).unwrap_or("OK"),
            )
        } else if row[0] == "Общая проверка проекта" {
            if general {
                return Err("duplicate Общая проверка проекта".into());
            }
            general = true;
            (row[0].into(), "OK")
        } else {
            continue;
        };

        if !matches!(row.as_slice(), [_, verdict, evidence] if *verdict == expected && !matches!(*evidence, "" | "-"))
        {
            return Err(format!(
                "expected | {key} | {expected} | непустое доказательство (не дефис) |"
            ));
        }
    }

    if let Some((n, verdict)) = required.first_key_value() {
        return Err(format!(
            "missing | {n}. Критерий | {verdict} | доказательство |"
        ));
    }
    if seen.is_empty() {
        return Err("expected at least one | 1. Критерий | OK | доказательство |".into());
    }
    if !general {
        return Err("missing | Общая проверка проекта | OK | доказательство |".into());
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
