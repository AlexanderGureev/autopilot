use unicode_width::UnicodeWidthStr;

use super::frame::*;
use super::paint::*;
use super::preview;
use crate::app::{
    RequestKind,
    inspection::{Undecided, Verdict},
};
use crate::cli::observation;

// Text pages are lists of items, so labels, values and sections share one
// rhythm and wrap with a hanging indent.
pub(super) enum Item {
    Head(String),
    Field(String, &'static str, String),
    Key(&'static str, &'static str),
    Text(&'static str, String),
    Gap,
}

pub(super) fn check_label(conditional: bool) -> Item {
    let label = if conditional {
        "◇ условная"
    } else {
        "◇ обязательная"
    };
    Item::Field("Проверка".into(), BLUE, label.into())
}

pub(super) fn field(label: &str, value: impl Into<String>) -> Item {
    Item::Field(label.into(), PLAIN, value.into())
}

pub(super) fn paint(items: &[Item], c: Canvas) -> Vec<String> {
    let width = c.width.saturating_sub(2).max(8);
    let mut rows: Vec<String> = Vec::new();
    let push = |rows: &mut Vec<String>, parts: &[(&str, &str)]| {
        let mut line = c.line();
        line.spaces(2);
        for (style, text) in parts {
            line.put(style, text);
        }
        rows.push(line.finish());
    };

    for item in items {
        match item {
            Item::Head(title) => {
                if rows.last().is_some_and(|r| !r.is_empty()) {
                    rows.push(String::new());
                }
                push(&mut rows, &[(BOLD, title)]);
            }
            Item::Field(label, style, value) => {
                let mut head = label.as_str();
                if head.width() + 2 > width / 2 {
                    push(&mut rows, &[(MUTED, head)]);
                    head = "";
                }
                let indent = 16.min(width / 3).max(head.width() + 2);
                for (i, text) in wrap(value, width - indent).iter().enumerate() {
                    let head = if i == 0 { head } else { "" };
                    let pad = " ".repeat(indent.saturating_sub(head.width()));
                    push(&mut rows, &[(MUTED, head), (PLAIN, &pad), (style, text)]);
                }
            }
            Item::Key(key, text) => {
                let indent = 20.min(width / 2).max(key.width() + 1).min(width - 1);
                for (i, line) in wrap(text, width - indent).iter().enumerate() {
                    let key = if i == 0 { *key } else { "" };
                    let pad = " ".repeat(indent.saturating_sub(key.width()));
                    push(&mut rows, &[(BOLD, key), (PLAIN, &pad), (PLAIN, line)]);
                }
            }
            Item::Text(style, value) => {
                for text in wrap(value, width) {
                    push(&mut rows, &[(style, &text)]);
                }
            }
            Item::Gap => rows.push(String::new()),
        }
    }
    rows
}

pub(super) fn next_command(frame: &Frame) -> Option<Item> {
    let advice = &frame.status.advice;
    let args = advice.next_read.as_ref().or(advice.next_step.as_ref())?;
    Some(Item::Field("Дальше".into(), BLUE, observation::hint(args)))
}

pub(super) fn attention(frame: &Frame) -> Vec<Item> {
    let st = &frame.status;
    let mut items = Vec::new();
    if !st.attention.is_empty() {
        items.push(Item::Head("Требует внимания".into()));
        for item in &st.attention {
            let issue = &item.progress;
            let (tone, mark, name) = progress(issue.kind);
            let place = issue.node_id.as_ref().or(issue.job_id.as_ref());
            let mut text = if let Some(request) = &issue.request_id {
                format!("Нужен ответ  ·  ? открыть вопрос {request}")
            } else if place.is_none() {
                st.advice.resolution.clone()
            } else {
                issue.reason.as_deref().unwrap_or(name).to_owned()
            };
            if let Some(path) = place
                && st.unknown.contains_key(path)
            {
                text.push_str(" · Исход неизвестен");
            }
            if let Some(outcome) = &item.outcome {
                text.push_str(&format!(" · {outcome}"));
            }
            if let Some(code) = item.exit_code {
                text.push_str(&format!(" · код {code}"));
            }
            items.push(Item::Field(
                place.cloned().unwrap_or_else(|| "Запуск".into()),
                tone,
                format!("{mark} {text}"),
            ));
        }
    }
    items
}

pub(super) fn overview(frame: &Frame) -> Vec<Item> {
    let s = frame.s;
    let run = frame.run();
    let st = &frame.status;
    let plan = &s.plan;
    let (tone, icon, text) = frame.headline();
    let mut items = vec![
        Item::Field(
            "Состояние".into(),
            tone,
            format!("{icon} {text}  ·  {}", frame.elapsed),
        ),
        field("Запуск", run),
        field("Каталог", &plan.workspace),
    ];
    if let Some(q) = &plan.queue {
        items.push(field("Среда", q.label().trim_start_matches("refs/heads/")));
    } else {
        items.push(field("Процесс", &plan.workflow));
        items.push(field(
            "Исполнители",
            format!("{} из {}", st.counts.active, plan.execution.max_parallel),
        ));
        items.push(field("Шагов в плане", st.counts.steps.total.to_string()));
    }
    items.push(field(
        "Действия",
        crate::cli::observation::issued(frame.status.counts.attempts),
    ));

    if st.attention.is_empty()
        && let Some(reason) = st.progress.reason.as_deref()
    {
        items.push(Item::Field("Причина".into(), tone, reason.into()));
    }
    for file in &st.artifacts {
        items.push(field(
            "Результат",
            format!(
                "{}.{} v{} · ap inspect {} --run {run}",
                file.job_id, file.name, file.version, file.job_id
            ),
        ));
    }
    if st.git_result.is_some() {
        items.extend(
            observation::series(st)
                .lines()
                .map(|l| Item::Text(PLAIN, l.into())),
        );
    }
    items.push(field("Решение", &st.advice.resolution));
    items.extend(next_command(frame));

    let executors = &st.executors;
    if frame.live && !executors.is_empty() {
        items.push(Item::Head("Сейчас выполняются".into()));
        for e in executors {
            let node = e.address.node_id.as_str();
            let who = e.executor.name();
            items.push(Item::Field(
                label(s, node, frame.heading),
                ORANGE,
                format!(
                    "{}  ·  {who}  ·  {}",
                    elapsed(e.duration_ms),
                    e.address.attempt_id
                ),
            ));
        }
    }

    items.extend(attention(frame));

    let notifications: Vec<_> = st
        .notifications
        .iter()
        .filter(|n| !matches!(n.delivery, crate::app::Delivery::Delivered))
        .collect();
    if !notifications.is_empty() {
        items.push(Item::Head("Уведомления".into()));
        for n in notifications {
            items.push(Item::Field(
                n.channel.clone(),
                GOLD,
                format!("#{}  {}", n.cursor, serde_json::json!(n.delivery)),
            ));
        }
    }
    items
}

pub(super) fn help(driver: bool, queue: bool, writable: bool) -> Vec<Item> {
    use crate::cli::keys::*;
    let mut items = vec![Item::Head("Просмотр".into())];
    let keys = |list: &[Key]| list.iter().map(|k| Item::Key(k.0, k.2)).collect::<Vec<_>>();
    items.extend(keys(VIEW));
    items.extend(keys(if driver { DRIVER } else { WATCH }));
    if writable {
        items.push(Item::Head("Управление".into()));
        items.extend(keys(CONTROL));
        if queue {
            items.push(Item::Head("Команды очереди".into()));
            items.extend(keys(QUEUE));
        }
    }
    items
}

fn material_text(material: &crate::app::Material) -> String {
    material
        .value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| material.value.to_string())
}

pub(super) fn question(frame: &Frame, key: &str) -> (String, String, Vec<Item>) {
    let Some(q) = frame.s.show(key) else {
        let Some((node, old)) = frame.s.question(key) else {
            return (
                "Вопрос".into(),
                key.into(),
                vec![Item::Text(MUTED, "Запрос закрыт".into())],
            );
        };
        let mut items = vec![Item::Text(
            GOLD,
            format!("{key} · {node} · {}", old.outcome(frame.s)),
        )];
        if let Some((_, reason)) = &old.invalidated {
            items.push(Item::Text(PLAIN, reason.clone()));
        }
        if let Some(next) = frame.s.replacement_question(key) {
            let version = match &next.kind {
                RequestKind::Approval { revision, .. } => format!(" · {revision}"),
                RequestKind::Question => String::new(),
            };
            items.push(Item::Text(
                BOLD,
                format!(
                    "Доступен {} · {node}{version}. Нажмите ? для перехода.",
                    next.request_id
                ),
            ));
        } else if old.invalidated.is_some() {
            let why = frame
                .status
                .waits
                .get(node)
                .and_then(|v| v.first())
                .map(|w| frame.wait_text(w))
                .or_else(|| reason(frame.s, node).map(str::to_owned));
            let mut text = String::from("Ответ сейчас не требуется.");
            if let Some(why) = why {
                text.push_str(&format!(" {why}"));
            }
            items.push(Item::Text(MUTED, text));
        }
        items.push(Item::Gap);
        items.push(Item::Text(BOLD, old.message.clone()));
        if let Some((subject, revision)) = &old.approval {
            items.push(field("Версия", revision));
            items.push(field("Предмет", subject));
        }
        if let Some(edition) = old.edition
            && let Some(material) = frame
                .s
                .editions(node)
                .into_iter()
                .find(|m| m.version == edition)
        {
            items.push(Item::Head(format!("subject  ·  {}", material.source)));
            items.push(Item::Text(PLAIN, material_text(material)));
        }
        return ("Закрытый вопрос".into(), key.into(), items);
    };

    let mut items = vec![Item::Text(BOLD, q.request.message.clone())];
    if let Some(v) = &q.delivery {
        items.extend(
            observation::candidate(v, frame.canvas.height.saturating_sub(12).max(1), true)
                .lines()
                .map(|l| Item::Text(PLAIN, l.into())),
        );
    }
    if q.remaining_requests > 0 {
        items.push(field("Ещё вопросов", q.remaining_requests.to_string()));
    }
    let q = &q.request;
    let node = &q.node_id;
    if let RequestKind::Approval {
        subject,
        revision,
        retry,
    } = &q.kind
    {
        if *retry {
            items.push(Item::Text(
                GOLD,
                "Одобрение разрешит повтор действия.".into(),
            ));
        }
        items.push(field("Версия", revision));
        items.push(field("Предмет", subject));
    }
    {
        for (port, material) in &q.inputs {
            let value = &material.value;
            if port == "question" && *value == q.message {
                continue;
            }
            let text = material_text(material);
            items.push(Item::Head(format!("{port}  ·  {}", material.source)));
            items.push(Item::Text(PLAIN, text));
        }
    }

    use crate::cli::keys::{APPROVE, REJECT, REPLY, SUBMIT};
    if !frame.writable {
        items.push(Item::Text(MUTED, "Только чтение".into()));
    } else if matches!(q.kind, RequestKind::Question) {
        items.push(Item::Gap);
        items.push(Item::Text(
            MUTED,
            format!(
                "{}  {}  ·  :answer {key} --file ПУТЬ  для ответа из файла",
                REPLY.0, REPLY.1
            ),
        ));
    } else {
        items.push(Item::Gap);
        items.push(Item::Text(
            MUTED,
            format!(
                "{}  {}  ·  {}  {}  ·  проверьте версию и нажмите {}",
                APPROVE.0, APPROVE.1, REJECT.0, REJECT.1, SUBMIT.0
            ),
        ));
    }

    items.push(Item::Head("Подробности".into()));
    for (title, value) in [
        ("Запрос", Some(&q.request_id)),
        ("Операция", Some(&q.operation)),
        ("Попытка", q.attempt_id.as_ref()),
        ("Каталог", Some(&q.workspace)),
        ("Сеанс", q.session.as_ref()),
        ("Журнал", q.log.as_ref()),
    ] {
        if let Some(value) = value {
            items.push(field(title, value));
        }
    }
    ("Вопрос".into(), label(frame.s, node, frame.heading), items)
}

pub(super) fn details(
    frame: &Frame,
    id: &str,
    open: crate::app::activity::Open,
) -> Result<Vec<Item>, String> {
    let s = frame.s;
    let data = s.inspect_at(id, frame.run(), frame.live, frame.now)?;
    let info = &data.nodes[id];
    let step = &s.plan.nodes[id];
    let (tone, mark, status) = state(s, id, frame.live, frame.tick);
    let who = actor(s, id, true);

    let mut items = vec![
        Item::Field(
            "Состояние".into(),
            tone,
            format!("{mark} {status}  ·  {}", frame.time(id)),
        ),
        Item::Field("Исполнитель".into(), who.style, who.name),
        field("Операция", &step.uses),
    ];
    if let Some(site) = &info.site {
        items.push(field("Каталог попытки", &site.workspace));
    }
    if let Some(g) = data.generation {
        items.push(field(
            "Назначение",
            format!("{} · поколение {g}", data.job_id),
        ));
    }
    if let Some(v) = &data.delivery {
        items.extend(
            observation::candidate(v, usize::MAX, true)
                .lines()
                .map(|l| Item::Text(PLAIN, l.into())),
        );
    }
    if step.check {
        items.push(check_label(step.when.is_some()));
    }
    if let Some(text) = &s.plan.definitions[&step.uses].description {
        items.push(field("Описание", text));
    }
    if let Some(text) = reason(s, id)
        .or_else(|| info.problem.as_ref().map(|p| p.line.as_str()))
        .or(info.message.as_deref())
    {
        items.push(Item::Field("Сообщение".into(), tone, text.into()));
    }
    if let Some(attempt) = info
        .problem
        .as_ref()
        .map(|p| &p.attempt_id)
        .or_else(|| info.attempt_ids.last())
    {
        items.push(field("Попытка", attempt));
    }
    if let Some(key) = info.request_id.as_deref() {
        items.push(Item::Field(
            "Вопрос".into(),
            GOLD,
            format!("{key}  ·  ? открыть"),
        ));
    }
    if !step.needs.is_empty() {
        items.push(field(
            "Зависимости",
            step.needs.iter().cloned().collect::<Vec<_>>().join(", "),
        ));
    }
    for wait in &info.waits {
        items.push(Item::Field(
            "Ожидание".into(),
            MUTED,
            crate::cli::observation::wait_line(wait),
        ));
    }

    let (inputs, outputs) = s.ports(id);
    for (title, ports) in [("Входы", inputs), ("Выходы", outputs)] {
        if !ports.is_empty() {
            items.push(Item::Head(title.into()));
            for (port, source) in ports {
                items.push(Item::Text(PLAIN, format!("{port} ← {source}")));
            }
        }
    }

    if let Some(review) = &info.review {
        let author = &review.author;
        items.push(Item::Head(format!("Проверки  ·  {author}")));
        if review.max_repairs != 0 {
            items.push(field(
                "Доработки",
                format!("осталось {} из {}", review.remaining, review.max_repairs),
            ));
        }
        if !review.current && review.repair.is_some() {
            items.push(Item::Text(MUTED, "Прошлая сдача".into()));
        }
        for (check, verdict) in &review.verdicts {
            let (tone, decision) = match verdict.accepted {
                Verdict::Decided(true) => (GREEN, "✓ принято"),
                Verdict::Decided(false) => (RED, "× отклонено"),
                Verdict::Undecided(Undecided::Pending) => (MUTED, "○ ожидается"),
                Verdict::Undecided(Undecided::Skipped) => (MUTED, "– пропущено"),
            };
            let version = verdict
                .version
                .map_or(String::new(), |v| format!("  ·  v{v}"));
            items.push(Item::Field(
                check.clone(),
                tone,
                format!("{decision}  ·  {}{version}", verdict.output),
            ));
        }
    }

    let timeline = crate::app::events::Timeline {
        run: frame.run(),
        live: frame.live,
        open,
    };
    let logs = s.logs(id, 10, timeline)?;
    if !logs.is_empty() {
        items.push(Item::Head(
            "Журнал · команды и сообщения могут содержать секреты".into(),
        ));
        for mut entry in logs {
            let tone = match entry.kind.as_str() {
                "tool" => {
                    entry.line = preview::tool(&entry.line);
                    BLUE
                }
                "result" => {
                    entry.line = preview::result(&entry.line);
                    if entry.success == Some(false) {
                        RED
                    } else {
                        MUTED
                    }
                }
                "message" => PLAIN,
                "stderr" | "gap" => GOLD,
                _ => MUTED,
            };
            observation::log(frame.run(), &mut entry);
            let time = entry
                .time
                .take()
                .map(|time| match frame.status.started_at.get() {
                    Some(&start) => stamp(start, time.get().copied()),
                    None => "??:??".into(),
                });
            items.push(Item::Field(
                time.unwrap_or_default(),
                tone,
                observation::line(&entry),
            ));
        }
    }
    Ok(items)
}
