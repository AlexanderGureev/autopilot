use unicode_width::UnicodeWidthStr;

use super::frame::*;
use super::graph::Graph;
use super::pages::{self, Item, field, paint};
use super::paint::*;
use crate::app::{Map, Plan, Session};
use crate::cli::{command_line, keys, plan};

// Cross-job edges and children of folded groups belong to the whole plan.
// Only a new queue revision can change them. Step states stay live.
#[derive(Default)]
pub(super) struct Layout {
    by_job: Map<Vec<String>>,
    after: Map<String>,
}

impl Layout {
    pub(super) fn new(s: &Session) -> Self {
        let p = &s.plan;
        let (order, ancestors) = p.display_order().expect("checked plan");
        let mut layout = Self::default();
        let mut steps = Vec::new();
        for id in order {
            let job = p.job(id);
            layout
                .by_job
                .entry(job.into())
                .or_default()
                .push(id.clone());
            if !p.is_call(id) {
                let heading = p.queue.as_ref().map(|_| job);
                let names = plan::nearest(id, &steps, &ancestors)
                    .iter()
                    .map(|dep| label(s, dep, heading))
                    .collect::<Vec<_>>();
                layout.after.insert(id.clone(), names.join(", "));
                steps.push(id);
            }
        }
        layout
    }
}

pub(super) fn page(
    frame: &Frame,
    layout: &Layout,
    graphs: &[Graph],
    selected: &str,
    expanded: bool,
) -> (String, String, Vec<String>) {
    let p = &frame.s.plan;
    let c = frame.canvas;
    let note = match &p.queue {
        Some(q) => format!("Очередь, версия {}", q.revision),
        None => p.workflow.clone(),
    };
    let mut items = if expanded {
        Vec::new()
    } else {
        focus(frame, selected)
    };
    if frame.status.order.len() > 1 {
        items.push(field("Приёмка", frame.status.order.join(" → ")));
    }
    if expanded {
        settings(p, &mut items);
    }
    let mut rows = paint(&items, c);

    for (i, graph) in graphs.iter().enumerate() {
        let job = frame.job(i);
        let mut context = Vec::new();
        if !rows.is_empty() {
            rows.push(String::new());
        }
        if let Some(q) = &p.queue {
            rows.push(frame.task_heading(graph, i));
            if !job.dependencies.is_empty() {
                context.push(field("После задач", plan::names(&job.dependencies)));
            }
            if let Some(group) = &job.group {
                context.push(field("Аудит после", group.join(", ")));
            }
            if expanded {
                if let Some(priority) = job.priority {
                    context.push(field("Приоритет", priority.to_string()));
                }
                if let Some(src) = &job.source {
                    context.push(field("Источник", format!("{} / {:?}", src.name, src.key)));
                    context.push(field("Версия", &src.provenance));
                    context.push(field("SHA-256", &src.revision));
                }
                if let Some(chain) = q.chains.get(&graph.id)
                    && chain.check_documents
                {
                    context.push(field(
                        "Документы",
                        format!("Проверить {} до {}", chain.output, chain.verify),
                    ));
                }
            }
        }
        if expanded {
            for id in layout.by_job.get(&graph.id).into_iter().flatten() {
                step(frame, id, &mut context);
            }
        }
        rows.extend(paint(&context, c));
        if !expanded {
            table(frame, graph, &layout.after, &mut rows);
        }
    }
    if expanded && p.queue.is_some() {
        rows.push(String::new());
        let mut info = vec![Item::Head("Сведения о запуске".into())];
        info.extend(pages::overview(frame));
        rows.extend(paint(&info, c));
    }
    let title = if expanded {
        "План подробно"
    } else {
        "Полный план"
    };
    (title.into(), note, rows)
}

fn focus(frame: &Frame, selected: &str) -> Vec<Item> {
    let st = &frame.status;
    let mut items = pages::attention(frame);
    if st.progress.kind == Kind::Failed && st.progress.node_id.as_deref() == Some(selected) {
        items.push(Item::Field(
            "Дальше".into(),
            BLUE,
            format!(
                "{}  Детали {}   ·   {}  Выбрать шаг на графе",
                keys::DETAILS.0,
                label(frame.s, selected, None),
                keys::GRAPH.0
            ),
        ));
    } else if !st.attention.is_empty() && st.progress.request_id.is_none() {
        items.extend(pages::next_command(frame));
    } else if frame.queued() || frame.s.plan.empty_queue() {
        items.push(field("Дальше", &st.advice.resolution));
    }
    if frame.live {
        for e in &st.executors {
            items.push(Item::Field(
                "Сейчас".into(),
                ORANGE,
                format!(
                    "{}  ·  {}  ·  {}",
                    label(frame.s, &e.address.node_id, None),
                    e.executor.name(),
                    elapsed(e.duration_ms)
                ),
            ));
        }
    }
    items
}

fn table(frame: &Frame, graph: &Graph, after: &Map<String>, rows: &mut Vec<String>) {
    let c = frame.canvas;
    let p = &frame.s.plan;
    let heading = p.queue.as_ref().map(|_| graph.id.as_str());
    let names = graph
        .steps
        .iter()
        .map(|id| label(frame.s, id, heading))
        .collect::<Vec<_>>();
    let width = c.width.saturating_sub(2);
    let name = names
        .iter()
        .map(|s| s.width())
        .max()
        .unwrap_or_default()
        .clamp(8, 18);
    let deps = graph
        .steps
        .iter()
        .map(|id| after[id].width())
        .max()
        .unwrap_or_default()
        .clamp(8, 18);
    // Leave 15 cells for the state and two between columns.
    let action = width.saturating_sub(name + deps + 15 + 3 * 2);
    let stacked = action < 22;
    if !stacked {
        let mut head = c.line();
        head.spaces(2);
        head.column(name + 2, FAINT, "ШАГ");
        head.column(action + 2, FAINT, "ДЕЙСТВИЕ");
        head.column(deps + 2, FAINT, "ПОСЛЕ");
        head.put(FAINT, "СОСТОЯНИЕ");
        rows.push(head.finish());
    }

    let mut checks = Vec::new();
    let mut conditional = Vec::new();
    for (id, title) in graph.steps.iter().zip(&names) {
        let (tone, mark, status) = state(frame.s, id, frame.live, frame.tick);
        let status = format!("{mark} {status}");
        let step = &p.nodes[id];
        if step.check {
            if step.when.is_some() {
                conditional.push(title.as_str());
            } else {
                checks.push(title.as_str());
            }
        }
        let definition = &p.definitions[&step.uses];
        let desc = definition
            .description
            .as_deref()
            .filter(|text| !text.trim().is_empty())
            .map(plan::brief)
            .unwrap_or_else(|| plan::brief(&plan::action(&definition.operation)));
        let previous = &after[id];
        let accent = if matches!(tone, RED | ORANGE | GOLD) {
            tone
        } else {
            BOLD
        };
        if stacked {
            let mut line = c.line();
            line.spaces(2);
            line.sides(&[(tone, &status)], |left| left.put(accent, title));
            rows.push(line.finish());
            let mut info = vec![field("Действие", desc)];
            if !previous.is_empty() {
                info.push(field("После", previous));
            }
            rows.extend(paint(&info, c));
            continue;
        }

        let titles = wrap(title, name);
        // Keep short terminals scannable. Enter always shows the description.
        let descriptions = if c.height <= 30 {
            vec![desc]
        } else {
            wrap(&desc, action)
        };
        let previous = wrap(if previous.is_empty() { "—" } else { previous }, deps);
        for i in 0..titles.len().max(descriptions.len()).max(previous.len()) {
            let mut line = c.line();
            line.spaces(2);
            line.column(name + 2, accent, titles.get(i).map_or("", String::as_str));
            line.column(
                action,
                PLAIN,
                descriptions.get(i).map_or("", String::as_str),
            );
            line.spaces(2);
            line.column(deps + 2, MUTED, previous.get(i).map_or("", String::as_str));
            if i == 0 {
                line.put(tone, &status);
            }
            rows.push(line.finish());
        }
    }
    for (label, group) in [
        ("Обязательные проверки", checks),
        ("Условные проверки", conditional),
    ] {
        if !group.is_empty() {
            rows.extend(paint(&[field(label, group.join(", "))], c));
        }
    }
}

fn settings(p: &Plan, items: &mut Vec<Item>) {
    items.push(Item::Head("Параметры запуска".into()));
    items.push(field(
        "Исполнители",
        format!("до {} одновременно", p.execution.max_parallel),
    ));
    if let Some(policy) = &p.execution.retry {
        items.push(field("Автоповторы", plan::retry(policy)));
    }
    if plan::jobs_with_args(p).next().is_some() {
        items.push(field("Внимание", plan::ARGS_WARNING));
    }
    if let Some(ms) = p.notifications.long_running_ms {
        items.push(field(
            "Уведомление",
            format!("после {} с работы", ms / 1000),
        ));
    }
    for (name, capacity) in &p.resources {
        items.push(field("Ресурс", format!("{name}  ·  лимит {capacity}")));
    }
    if let Some(q) = &p.queue {
        if let Some(target) = &q.target {
            items.push(field("Исходная база", &target.base));
        }
        if let Some(config) = q.settings.as_ref().map(|s| &s.git) {
            if let Some(argv) = &config.prepare {
                items.push(field("Подготовка", command_line(argv)));
            }
            if !q.chains.is_empty() {
                items.push(field("Проверка", command_line(&config.verify)));
                items.push(field(
                    "Доработки",
                    format!("лимит проекта — {}", config.max_repairs),
                ));
            }
        }
        if let Some(key) = q.resolver()
            && let Some(def) = p.definitions.get(key)
        {
            items.push(field(
                "Конфликты",
                format!("{key}  ·  {}", plan::action(&def.operation)),
            ));
        }
    } else {
        items.push(field("Каталог", &p.workspace));
    }
    for (key, value) in &p.inputs {
        items.push(field("Вход", format!("{key} = {}", plan::literal(value))));
    }
    for (port, source) in &p.outputs {
        items.push(field("Выход", format!("{port} ← {source}")));
    }
}

fn step(frame: &Frame, id: &str, items: &mut Vec<Item>) {
    let p = &frame.s.plan;
    let node = &p.nodes[id];
    let (_, mark, status) = state(frame.s, id, frame.live, frame.tick);
    items.push(Item::Head(format!("{mark} {id}  ·  {status}")));
    if let Some(desc) = &p.definitions[&node.uses].description {
        items.push(field("Описание", desc));
    }
    items.push(field("Операция", &node.uses));
    items.push(field("Исполнение", plan::planned_action(p, id)));
    if node.check {
        items.push(pages::check_label(node.when.is_some()));
    }
    if !node.resources.is_empty() {
        items.push(field("Ресурсы", plan::names(&node.resources)));
    }
    for (label, text) in plan::details(p, id) {
        items.push(field(label, text));
    }
}
