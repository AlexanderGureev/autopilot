use std::fmt::Write;

use serde_json::Value;

use super::{command_line, observation::single_line};
use crate::app::{AgentTask, Map, Names, Operation, Phase, Plan, Queue, Resolved};

pub(super) fn order(plan: &Plan) -> Result<(Vec<&String>, Map<Names>), String> {
    let mut ancestors = plan.predecessors()?;
    let mut depths = Map::new();

    for (id, step) in &plan.nodes {
        let mut depth = 0;
        let mut parent = step.parent.as_ref();
        while let Some(p) = parent {
            ancestors.get_mut(id).unwrap().insert(p.clone());
            parent = plan.nodes[p].parent.as_ref();
            depth += 1;
        }
        depths.insert(id.clone(), depth);
    }
    // Prefer the deepest ready group so its children stay together.
    let mut pending = plan.nodes.keys().collect::<Vec<_>>();
    let mut blocked = Map::<usize>::new();
    let mut dependents = Map::<Vec<&String>>::new();
    for &id in &pending {
        for a in &ancestors[id] {
            *blocked.entry(id.clone()).or_default() += 1;
            dependents.entry(a.clone()).or_default().push(id);
        }
    }

    // Candidate steps cross job boundaries. Present their enclosing groups
    // in delivery order without adding dependencies to the graph.
    if let Some(queue) = &plan.queue {
        for pair in queue.order.windows(2) {
            *blocked.entry(pair[1].clone()).or_default() += 1;
            dependents
                .entry(pair[0].clone())
                .or_default()
                .push(&pair[1]);
        }
    }

    let mut order = Vec::with_capacity(pending.len());
    while !pending.is_empty() {
        let next = pending
            .iter()
            .enumerate()
            .filter(|(_, id)| blocked.get(**id).is_none_or(|n| *n == 0))
            .min_by_key(|(_, id)| (std::cmp::Reverse(depths[**id]), ancestors[**id].len()))
            .expect("acyclic plan")
            .0;

        let id = pending.remove(next);
        for d in dependents.get(id).into_iter().flatten() {
            *blocked.get_mut(*d).unwrap() -= 1;
        }
        order.push(id);
    }
    Ok((order, ancestors))
}

// Skip predecessors already reached through another visible predecessor.
pub(super) fn nearest(id: &str, before: &[&String], ancestors: &Map<Names>) -> Vec<String> {
    let mut deps = Vec::new();
    for &prev in before.iter().rev() {
        if ancestors[id].contains(prev)
            && !deps.iter().any(|d: &String| ancestors[d].contains(prev))
        {
            deps.push(prev.clone());
        }
    }
    deps.reverse();
    deps
}

fn names(items: &Names) -> String {
    items
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

fn brief(text: &str) -> String {
    let mut result: String = text.chars().take(96).collect();
    if result.len() < text.len() {
        result.push('…');
    }
    single_line(&result)
}

fn literal(value: &Value) -> String {
    match value {
        Value::Array(items) => format!("список из {} элементов", items.len()),
        Value::Object(fields) => format!("объект из {} полей", fields.len()),
        Value::String(text) => format!("«{}»", brief(text)),
        _ => value.to_string(),
    }
}

fn task(queue: &Queue, index: usize) -> String {
    let job = &queue.jobs[index];
    let spec = job.spec.as_ref().map_or_else(
        || "без спеки".into(),
        |s| format!("{}  {}", s.id, brief(s.title().unwrap_or(&s.path))),
    );
    let deps = queue.dependencies(job).expect("compiled dependencies");
    let after = if deps.is_empty() {
        "нет".into()
    } else {
        names(&deps)
    };

    format!(
        "{}  ·  {spec}  ·  {}  ·  приоритет {}  ·  зависимости {after}",
        job.job_id,
        job.workflow,
        index + 1
    )
}

fn header(plan: &Plan) -> String {
    let mut text = match &plan.queue {
        Some(q) => format!(
            "План очереди  ·  {}  ·  задач {}  ·  редакция {}  ·  autoMerge = {}",
            q.target.branch,
            q.jobs.len(),
            q.revision,
            q.auto_merge
        ),
        None => format!(
            "План {}@{}  ·  задача {}",
            plan.workflow, plan.version, plan.job_id
        ),
    };
    writeln!(
        text,
        "  ·  maxParallel = {}  ·  maxRetries = {}",
        plan.execution.max_parallel, plan.execution.max_retries
    )
    .unwrap();
    writeln!(text, "Каталог  {}", single_line(&plan.workspace)).unwrap();
    for (resource, capacity) in &plan.resources {
        writeln!(text, "Ресурс {resource}  ·  лимит {capacity}").unwrap();
    }
    if let Some(q) = &plan.queue {
        for i in 0..q.jobs.len() {
            writeln!(text, "Задача {}", task(q, i)).unwrap();
        }
        if !q.order.is_empty() {
            let mode = if q.auto_merge {
                "автоматически"
            } else {
                "с согласия владельца на пару SHA"
            };
            writeln!(text, "Доставка {mode}  ·  {}", q.order.join(" → ")).unwrap();
        }
        for (id, audit) in &q.audits {
            writeln!(
                text,
                "Барьер аудита {id}  ·  {} после {}",
                audit.workflow,
                audit.group.join(", ")
            )
            .unwrap();
        }
        if let Some(config) = &q.implementation {
            if let Some(argv) = &config.prepare {
                writeln!(text, "Подготовка  {}", command_line(argv)).unwrap();
            }
            if !q.chains.is_empty() {
                writeln!(
                    text,
                    "Проверка  {}  ·  предел доработок проекта {}",
                    command_line(&config.verify),
                    config.max_repairs
                )
                .unwrap();
            }
        }
        if let Some(key) = &q.resolve
            && let Some(def) = plan.definitions.get(key)
        {
            writeln!(
                text,
                "Разрешение конфликтов  {key}  ·  {}",
                action(&def.operation)
            )
            .unwrap();
        }
    }
    for (key, value) in &plan.inputs {
        writeln!(text, "Вход {key} = {}", literal(value)).unwrap();
    }

    text
}

fn action(operation: &Operation) -> String {
    match operation {
        Operation::Command { argv } => command_line(argv),
        Operation::External { argv } => format!("external  {}", command_line(argv)),
        Operation::Approval => "согласование версии владельцем".into(),
        Operation::Workflow { workflow } => format!("процесс {workflow}"),
        Operation::Local => "локально".into(),
        Operation::Agent { executor, task } => match task {
            AgentTask::Skill(skill) => format!("{executor}  ·  навык {}", brief(skill)),
            AgentTask::Instruction(_) => executor.clone(),
        },
    }
}

fn details(plan: &Plan, id: &str) -> String {
    let step = &plan.nodes[id];
    let mut lines = String::new();
    let mut implicit = step.needs.clone();
    for (port, binding) in &step.inputs {
        let value = match binding {
            Resolved::From { from } => {
                if let Some((node, _)) = from.split_once('.') {
                    implicit.remove(node);
                }
                from.clone()
            }
            Resolved::Literal { value, .. } => literal(value),
        };
        writeln!(lines, "    {value} → {id}.{port}").unwrap();
    }
    for after in &step.after {
        implicit.remove(after);
        writeln!(lines, "    {after} → {id} (after)").unwrap();
    }
    if let Some(w) = &step.when {
        if let Some((node, _)) = w.from.split_once('.') {
            implicit.remove(node);
        }
        writeln!(lines, "    {} → {id} (when == {})", w.from, literal(&w.eq)).unwrap();
    }
    for need in implicit {
        writeln!(lines, "    {id} ждёт {need}").unwrap();
    }
    for (port, source) in &step.exports {
        writeln!(lines, "    {source} → {id}.{port}").unwrap();
    }

    if let Some(route) = plan.queue.as_ref().and_then(|q| q.routes.get(id)) {
        if route.contains(&Phase::CheckCriteria) {
            writeln!(lines, "    Согласование критериев владельцем до доставки").unwrap();
        }
        if route.iter().any(|p| {
            matches!(
                p,
                Phase::Prepare | Phase::PrepareBase | Phase::PrepareResolve
            )
        }) {
            writeln!(lines, "    С подготовкой рабочего дерева").unwrap();
        }
    }
    if let Some(r) = plan.reviews.get(id) {
        let checks = r
            .groups
            .iter()
            .map(|g| g.keys().cloned().collect::<Vec<_>>().join(" ∥ "))
            .collect::<Vec<_>>()
            .join(" → ");
        writeln!(lines, "    Проверки одной редакции  {checks}").unwrap();
        writeln!(
            lines,
            "    Замечания и предыдущий результат ↩ {id}  ·  maxRepairs = {}",
            r.max_repairs
        )
        .unwrap();
        writeln!(lines, "    После доработки заново  {}", names(&r.repeat)).unwrap();
    } else if step.max_repairs > 0 {
        writeln!(
            lines,
            "    Предел возвратов  maxRepairs = {}",
            step.max_repairs
        )
        .unwrap();
    }

    lines
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub(crate) fn render(plan: &Plan, graph: bool) -> String {
    let (ordered, ancestors) = order(plan).expect("checked plan");
    let mut text = header(plan);
    let mut levels = Map::<usize>::new();
    let mut branches = Vec::<Vec<&str>>::new();
    for &id in &ordered {
        let level = ancestors[id]
            .iter()
            .map(|p| levels[p] + 1)
            .max()
            .unwrap_or(0);
        levels.insert(id.clone(), level);
        if level == branches.len() {
            branches.push(Vec::new());
        }
        branches[level].push(id);
    }
    if branches.iter().any(|group| group.len() > 1) {
        writeln!(
            text,
            "∥ Независимые ветки могут идти параллельно в пределах лимитов и ресурсов."
        )
        .unwrap();
    }

    if graph {
        text = format!("<pre>{}</pre>\n", escape(&text));
    }
    let mut groups = Vec::<&str>::new();
    for (index, &id) in ordered.iter().enumerate() {
        let step = &plan.nodes[id];
        let def = &plan.definitions[&step.uses];
        let mut line = format!("{id}  {}  [{}]", action(&def.operation), step.uses);
        if let Some(desc) = &def.description {
            write!(line, "  ·  {}", brief(desc)).unwrap();
        }
        if step.check {
            line.push_str("  ·  обязательная проверка");
        }
        if !step.resources.is_empty() {
            write!(line, "  ·  ресурсы {}", names(&step.resources)).unwrap();
        }
        let peers = &branches[levels[id]];
        if peers.len() > 1 && peers[0] == id {
            write!(line, "  ·  ∥ {}", peers[1..].join(", ")).unwrap();
        }
        let incoming = nearest(id, &ordered[..index], &ancestors);
        if incoming.len() > 1 {
            line.push_str("  ·  объединение");
        }

        let edges = details(plan, id);
        if !graph {
            writeln!(text, "  {line}").unwrap();
            text.push_str(&edges);
            continue;
        }

        while let Some(&group) = groups.last() {
            if id.starts_with(&format!("{group}/")) {
                break;
            }
            groups.pop();
            text.push_str("\n</details>\n");
        }
        if !incoming.is_empty() {
            line = format!("{} → {line}", incoming.join(", "));
        }
        writeln!(text, "\n<details><summary>{}</summary>\n", escape(&line)).unwrap();
        if !edges.is_empty() {
            writeln!(text, "<pre>{}</pre>", escape(&edges)).unwrap();
        }
        if plan.is_call(id) {
            groups.push(id);
        } else {
            text.push_str("\n</details>\n");
        }
    }
    for _ in groups {
        text.push_str("\n</details>\n");
    }

    let mut tail = String::new();
    for (port, source) in &plan.outputs {
        writeln!(tail, "{source} → outputs.{port}").unwrap();
    }
    tail.push_str("Программы могут изменять файлы проекта и использовать ресурсы системы. Подробности — ap plan");
    if plan.queue.is_none() {
        write!(tail, " --workflow={}", plan.workflow).unwrap();
        if let Some(value) = plan.inputs.values().next().and_then(Value::as_str) {
            write!(
                tail,
                " --input={}",
                if value.len() <= 96 && !value.contains(char::is_control) {
                    shlex::try_quote(value).unwrap().to_string()
                } else {
                    "СТРОКА".into()
                }
            )
            .unwrap();
        }
    }
    tail.push_str(" --json");
    if graph {
        writeln!(text, "\n<pre>{}</pre>", escape(&tail)).unwrap();
    } else {
        writeln!(text, "{tail}").unwrap();
    }
    text
}

pub(crate) fn addition(before: &Queue, after: &Queue, preview: bool, started: bool) -> String {
    let mut text = format!(
        "Ветка {}  ·  задач {} → {}\n",
        after.target.branch,
        before.jobs.len(),
        after.jobs.len()
    );

    for (i, job) in after.jobs.iter().enumerate() {
        let change = match before.jobs.iter().find(|old| old.job_id == job.job_id) {
            None => "Добавление",
            Some(old) if old.generation != job.generation => "Замена",
            Some(_) => continue,
        };

        writeln!(text, "{change}  {}", task(after, i)).unwrap();
    }
    let sequence = |ids: &[String]| {
        if ids.is_empty() {
            "—".to_owned()
        } else {
            ids.join(" → ")
        }
    };
    if before.order != after.order {
        writeln!(text, "Доставка до     {}", sequence(&before.order)).unwrap();
        writeln!(text, "Доставка после  {}", sequence(&after.order)).unwrap();
    } else {
        text.push_str("Порядок доставки не меняется.\n");
    }

    if before.revision == after.revision {
        text.push_str("Без изменений. Ничего не записано.\n");
    } else if preview {
        text.push_str("Предпросмотр. Изменения не записаны.\n");
    } else {
        text.push_str("Изменения записаны.\n");
    }
    if started {
        writeln!(text, "{}", super::ACTIVE_QUEUE).unwrap();
    }
    if preview {
        text.push_str("Полный план — повторите этот же ap add --dry-run с --json.");
    } else {
        text.push_str("Полный план — ap plan.");
    }
    text
}
