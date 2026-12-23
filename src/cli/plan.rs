use std::fmt::Write;

use serde_json::Value;
use unicode_width::UnicodeWidthStr;

use super::{command_line, observation::single_line};
use crate::app::{AgentTask, Condition, Map, Names, Operation, Phase, Plan, Queue, Resolved};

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

pub(super) fn names(items: &Names) -> String {
    items
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn brief(text: &str) -> String {
    let mut result: String = text.chars().take(96).collect();
    if result.len() < text.len() {
        result.push('…');
    }
    single_line(&result)
}

pub(super) fn literal(value: &Value) -> String {
    match value {
        Value::Array(items) => format!("список из {} элементов", items.len()),
        Value::Object(fields) => format!("объект из {} полей", fields.len()),
        Value::String(text) => format!("«{}»", brief(text)),
        _ => value.to_string(),
    }
}

fn task(queue: &Queue, index: usize) -> String {
    let job = &queue.jobs[index];
    let origin = match &job.source {
        Some(source) => {
            let title = queue
                .editions
                .get(&job.job_id)
                .and_then(|s| s.title())
                .map(brief)
                .unwrap_or_default();
            format!(
                "{} / {:?}  {}  ·  {}  ·  SHA-256 {}",
                single_line(&source.name),
                source.key,
                title,
                single_line(&source.provenance),
                source.revision
            )
        }
        None => "ручная задача".into(),
    };
    let deps = queue.dependencies(job).expect("compiled dependencies");
    let after = if deps.is_empty() {
        "нет".into()
    } else {
        names(&deps)
    };

    format!(
        "{}  ·  {origin}  ·  {}  ·  приоритет {}  ·  зависимости {after}",
        job.job_id,
        job.workflow,
        index + 1
    )
}

pub(super) const ARGS_WARNING: &str = "Параметры args могут расширять полномочия агента.";

pub(super) fn jobs_with_args(plan: &Plan) -> impl Iterator<Item = &str> {
    plan.nodes.iter().filter_map(|(id, step)| {
        step.settings
            .args
            .as_ref()
            .filter(|args| !args.is_empty())
            .map(|_| plan.job(id))
    })
}

// Keep the list readable as JSON, including in the Markdown graph.
pub(super) fn agent_args(args: &[String]) -> String {
    let mut text = String::new();
    for c in serde_json::to_string(args).unwrap().chars() {
        // Escape markup, line separators and bidirectional controls in the displayed argv.
        if c.is_control()
            || matches!(c, '<' | '>' | '&' | '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            write!(text, "\\u{:04x}", c as u32).unwrap();
        } else {
            text.push(c);
        }
    }
    text
}

fn header(plan: &Plan) -> String {
    let mut text = match &plan.queue {
        Some(q) if q.target.is_none() => format!(
            "План очереди  ·  local  ·  задач {}  ·  редакция {}",
            q.jobs.len(),
            q.revision
        ),
        Some(q) => format!(
            "План очереди  ·  {}  ·  задач {}  ·  редакция {}",
            q.label(),
            q.jobs.len(),
            q.revision,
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
    if jobs_with_args(plan).next().is_some() {
        writeln!(text, "{ARGS_WARNING}").unwrap();
    }
    if plan.nodes.values().any(|node| node.timeout_ms.is_some()) {
        writeln!(
            text,
            "timeout ограничивает программу, wait --timeout — ожидание наблюдателя."
        )
        .unwrap();
    }
    if let Some(ms) = plan.notifications.long_running_ms {
        writeln!(
            text,
            "longRunningAfter = {}s  ·  только уведомление",
            ms / 1000
        )
        .unwrap();
    }
    for (resource, capacity) in &plan.resources {
        writeln!(text, "Ресурс {resource}  ·  лимит {capacity}").unwrap();
    }
    if let Some(q) = &plan.queue {
        if let Some(target) = &q.target {
            writeln!(text, "Исходная база  {}", target.base).unwrap();
        }
        for i in 0..q.jobs.len() {
            writeln!(text, "Задача {}", task(q, i)).unwrap();
            if let Some(chain) = q.chains.get(&q.jobs[i].job_id)
                && chain.check_documents
            {
                writeln!(
                    text,
                    "    specs  ·  обязательная проверка {} до {}",
                    chain.output, chain.verify
                )
                .unwrap();
            }
        }
        if !q.order.is_empty() {
            writeln!(
                text,
                "Приёмка в результат запуска  ·  {}",
                q.order.join(" → ")
            )
            .unwrap();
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
        if let Some(config) = q.settings.as_ref().map(|s| &s.git) {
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
        if let Some(key) = q.resolver()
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

pub(super) fn action(operation: &Operation) -> String {
    match operation {
        Operation::Command { argv } => command_line(argv),
        Operation::External { argv } => format!("external  {}", command_line(argv)),
        Operation::Approval => "согласование версии владельцем".into(),
        Operation::Workflow { workflow } => format!("процесс {workflow}"),
        Operation::Local => "локально".into(),
        Operation::Agent { executor, task, .. } => match task {
            AgentTask::Skill(skill) => format!("{executor}  ·  навык {}", brief(skill)),
            AgentTask::Instruction(_) => executor.clone(),
        },
    }
}

pub(super) fn planned_action(plan: &Plan, id: &str) -> String {
    let resolve = plan
        .queue
        .as_ref()
        .and_then(|q| q.routes.get(id))
        .is_some_and(|route| route.contains(&Phase::Resolve));
    let assignment = plan.assignment(id, resolve.then_some(Phase::Resolve));
    let mut text = action(&assignment.operation);
    if let Operation::Agent { settings, .. } = &assignment.operation {
        if let Some(model) = &settings.model {
            write!(text, "  ·  model = {model}").unwrap();
        }
        if let Some(effort) = &settings.effort {
            write!(text, "  ·  effort = {effort}").unwrap();
        }
        if let Some(args) = &settings.args {
            write!(text, "  ·  args = {}", agent_args(args)).unwrap();
        }
    }
    if resolve {
        format!(
            "локально  ·  возможное исправление интеграции (Resolve)  ·  {}  ·  {text}",
            assignment.uses
        )
    } else {
        text
    }
}

// Keep the facts and their order common to the terminal, text and Markdown plans.
// The terminal can group and wrap them without parsing the printed CLI output.
pub(super) fn details(plan: &Plan, id: &str) -> Vec<(&'static str, String)> {
    let step = &plan.nodes[id];
    let mut lines = Vec::new();
    if let Some(limit) = step.timeout_ms {
        let mut text = format!("timeout = {}s на каждый запуск программы", limit / 1000);
        for phase in &step.timed_phases {
            let assignment = plan.assignment(id, Some(*phase));
            write!(text, " · {phase:?} ({})", action(&assignment.operation)).unwrap();
        }
        lines.push(("Лимит", text));
    }
    if let Some(parent) = &step.parent {
        lines.push((
            "Процесс",
            format!("Вызов {parent} · {}", plan.nodes[parent].uses),
        ));
    }
    let mut implicit = step.needs.clone();
    for (port, binding) in &step.inputs {
        let value = match binding {
            Resolved::From { from } => {
                if let Some((node, _)) = from.split_once('.') {
                    implicit.remove(node);
                }
                from.clone()
            }
            Resolved::Rejections { rejections } => {
                implicit.retain(|id| !rejections.contains(id));
                format!("rejections [{}]", names(rejections))
            }
            Resolved::Literal { value, .. } => literal(value),
        };
        lines.push(("Вход", format!("{value} → {id}.{port}")));
    }
    for after in &step.after {
        implicit.remove(after);
        lines.push(("Порядок", format!("{after} → {id} (after)")));
    }
    match &step.when {
        Some(Condition::Equal { from, eq }) => {
            if let Some((node, _)) = from.split_once('.') {
                implicit.remove(node);
            }
            lines.push((
                "Условие",
                format!("{from} → {id} (when == {})", literal(eq)),
            ));
        }
        Some(Condition::NonEmpty { non_empty }) => lines.push((
            "Условие",
            format!("{id} (when.nonEmpty = {non_empty})  ·  пустой список → пропуск без выходов"),
        )),
        None => {}
    }
    if !implicit.is_empty() {
        lines.push(("Зависимость", format!("{id} ждёт {}", names(&implicit))));
    }
    for (port, source) in &step.exports {
        lines.push(("Выход", format!("{source} → {id}.{port}")));
    }

    if let Some(route) = plan.queue.as_ref().and_then(|q| q.routes.get(id)) {
        if route.contains(&Phase::Recheck) {
            lines.push((
                "Проверка",
                "Повтор verify на коммите кандидата и сверка файлов".into(),
            ));
        }
        if route.contains(&Phase::CheckTarget) {
            lines.push((
                "Приёмка",
                "Сверка объекта и приёмка пары SHA в журнал запуска".into(),
            ));
        }
        if route.contains(&Phase::Cleanup) {
            lines.push((
                "Очистка",
                "Уборка собственных деревьев с сохранением ссылок".into(),
            ));
        }
        if route.contains(&Phase::CheckCriteria) {
            lines.push((
                "Согласование",
                "Согласование критериев владельцем до доставки".into(),
            ));
        }
        if route.iter().any(|p| {
            matches!(
                p,
                Phase::Prepare | Phase::PrepareBase | Phase::PrepareResolve
            )
        }) {
            lines.push(("Подготовка", "С подготовкой рабочего дерева".into()));
        }
    }
    if let Some(r) = plan.reviews.get(id) {
        let checks = r
            .groups
            .iter()
            .map(|g| g.keys().cloned().collect::<Vec<_>>().join(" ∥ "))
            .collect::<Vec<_>>()
            .join(" → ");
        lines.push(("Проверки", format!("Проверки одной редакции  {checks}")));
        let q = plan.queue.as_ref();
        if let Some(chain) = q.and_then(|q| q.chains.get(plan.job(id)))
            && chain.candidate == id
        {
            if let Some(resolver) = q.unwrap().resolver() {
                lines.push((
                    "Доработка",
                    format!(
                        "Исправление интеграции ↩ {resolver}  ·  общий maxRepairs = {}",
                        r.max_repairs
                    ),
                ));
            } else {
                lines.push(("Доработка", "Ручное исправление интеграции".into()));
            }
        } else if q
            .and_then(|q| q.chains.get(plan.job(id)))
            .is_some_and(|c| c.snapshot == id && c.author.is_none())
        {
            lines.push((
                "Доработка",
                "Повторный снимок после ручного исправления".into(),
            ));
        } else {
            lines.push((
                "Доработка",
                format!(
                    "Замечания и предыдущий результат ↩ {}  ·  maxRepairs = {}",
                    r.owner, r.max_repairs
                ),
            ));
        }
        lines.push((
            "Повтор",
            format!("После доработки заново  {}", names(&r.repeat)),
        ));
    } else if let Some(max) = step.max_repairs {
        lines.push((
            "Доработки",
            format!("Предел возвратов  maxRepairs = {}", max),
        ));
    }

    lines
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub(crate) fn render(plan: &Plan, graph: bool) -> String {
    let (mut ordered, ancestors) = plan.display_order().expect("checked plan");
    let mut internals = Map::<Vec<&String>>::new();
    if graph {
        ordered.retain(|id| {
            if let Some(owner) = &plan.nodes[*id].internal_to {
                internals.entry(owner.clone()).or_default().push(*id);
                false
            } else {
                true
            }
        });
    }
    let mut text = header(plan);
    let mut levels = Map::<usize>::new();
    let mut branches = Vec::<Vec<&str>>::new();
    for &id in &ordered {
        let level = ancestors[id]
            .iter()
            .filter_map(|p| levels.get(p).map(|n| n + 1))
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
            "∥ Ветви могут идти параллельно в пределах лимитов и ресурсов.\nПорядок соседних ветвей не задаёт зависимость."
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
        let incoming = nearest(id, &ordered[..index], &ancestors);
        let mut line = String::new();
        if !incoming.is_empty() {
            write!(line, "{} → ", incoming.join(" ∥ ")).unwrap();
        }
        write!(line, "{id}  {}", planned_action(plan, id)).unwrap();
        if matches!(def.operation, Operation::Approval) {
            line.push_str("  ◇");
        }
        if step.check {
            line.push_str(if step.when.is_some() {
                "  ·  условная проверка"
            } else {
                "  ·  обязательная проверка"
            });
        }
        if incoming.len() > 1 {
            line.push_str("  ·  объединение");
        }

        let peers = &branches[levels[id]];
        if peers.len() > 1 && peers[0] == id {
            write!(line, "  ·  ∥ {}", peers[1..].join(", ")).unwrap();
        }

        let mut operation = format!("[{}]", step.uses);
        if let Some(desc) = &def.description {
            write!(operation, "  ·  {}", brief(desc)).unwrap();
        }
        let indent = "  ".repeat(if graph {
            1
        } else {
            id.matches('/').count() + 1
        });
        let mut edges = String::new();
        if graph || indent.len() + line.width() + 2 + operation.width() <= 80 {
            write!(line, "  {operation}").unwrap();
        } else {
            writeln!(edges, "{indent}  {operation}").unwrap();
        }
        if !step.resources.is_empty() {
            writeln!(edges, "{indent}  ресурсы {}", names(&step.resources)).unwrap();
        }
        for (_, edge) in details(plan, id) {
            writeln!(edges, "{indent}  {edge}").unwrap();
        }
        for internal in internals.get(id).into_iter().flatten() {
            writeln!(edges, "{indent}  Служебное действие {internal}").unwrap();
            for (_, edge) in details(plan, internal) {
                writeln!(edges, "{indent}  {edge}").unwrap();
            }
        }
        if !graph {
            writeln!(text, "{indent}{line}").unwrap();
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
    tail.push_str("Программы могут изменять файлы проекта и использовать ресурсы системы.\nПодробности — ap plan");
    if plan.queue.is_none() {
        write!(tail, " --workflow={}", plan.workflow).unwrap();
        for (name, value) in &plan.inputs {
            let value = match value {
                Value::String(s) => s.clone(),
                _ => value.to_string(),
            };
            write!(
                tail,
                " --input={name}={}",
                if value.len() <= 96 && !value.contains(char::is_control) {
                    shlex::try_quote(&value).unwrap().to_string()
                } else {
                    "ЗНАЧЕНИЕ".into()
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

pub(crate) fn addition(change: &crate::app::control::Revision) -> String {
    if let crate::app::control::RevisionResult::Applied {
        request: Some(request),
        ..
    } = &change.result
        && let Some(replacement) = &request.replacement
    {
        return format!(
            "Назначение сохранено. Для отзыва сверьте последствия  →  ap show {} --run {}",
            request.request_id, replacement.run_id
        );
    }
    let before = &change.change.before;
    let after = change.after();
    let preview = change.confirmation().is_some();
    let started = change.started;
    let mut text = format!(
        "Среда {}  ·  задач {} → {}\n",
        after.label(),
        before.jobs.len(),
        after.jobs.len()
    );

    let mut changed = std::collections::BTreeSet::new();
    for (i, job) in after.jobs.iter().enumerate() {
        let change = match before.jobs.iter().find(|old| old.job_id == job.job_id) {
            None => "Добавление",
            Some(old) if old.generation != job.generation => "Замена",
            Some(_) => continue,
        };

        changed.insert(job.job_id.as_str());
        writeln!(text, "{change}  {}", task(after, i)).unwrap();
    }
    if let crate::app::control::RevisionResult::Preview { plan, .. } = &change.result
        && jobs_with_args(plan).any(|id| {
            changed.contains(id)
                || after.audits.get(id).is_some_and(|audit| {
                    audit.group.iter().any(|job| changed.contains(job.as_str()))
                })
        })
    {
        writeln!(text, "{ARGS_WARNING}").unwrap();
    }
    {
        let excluded = &change.change.excluded;
        for (key, reason) in excluded {
            writeln!(text, "Исключено {key:?}  ·  {}", single_line(reason)).unwrap();
        }
    }
    let sequence = |ids: &[String]| {
        if ids.is_empty() {
            "—".to_owned()
        } else {
            ids.join(" → ")
        }
    };
    let priorities: Vec<_> = after.jobs.iter().map(|j| j.job_id.clone()).collect();
    writeln!(text, "Приоритет       {}", sequence(&priorities)).unwrap();
    writeln!(text, "Интеграция      {}", sequence(&after.order)).unwrap();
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
    if change.change.replacement.is_some() {
        text.push_str("Потребуется согласие владельца на отзыв (replace-assignment).\n");
    } else if started
        && before.jobs.iter().any(|j| {
            after
                .jobs
                .iter()
                .any(|a| a.job_id == j.job_id && a.generation != j.generation)
        })
    {
        text.push_str("После замены остановленной задачи потребуется resume.\n");
    } else if started {
        writeln!(text, "{}", super::ACTIVE_QUEUE).unwrap();
    }
    if preview {
        text.push_str("Полный план — повторите этот же ap add --dry-run с --json.");
    } else {
        text.push_str("Полный план — ap plan.");
    }
    text
}
