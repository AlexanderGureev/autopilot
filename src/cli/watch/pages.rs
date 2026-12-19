use unicode_width::UnicodeWidthStr;

use super::frame::*;
use super::paint::*;
use crate::app::{RequestKind, inspection::Verdict};
use crate::cli::{observation, plan::render};

// Text pages are lists of items, so labels, values and sections share one
// rhythm and wrap with a hanging indent.
pub(super) enum Item {
    Head(String),
    Field(String, &'static str, String),
    Key(&'static str, &'static str),
    Text(&'static str, String),
    Gap,
}

fn field(label: &str, value: impl Into<String>) -> Item {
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
                let indent = 16.min(width / 3);
                for (i, text) in wrap(value, width - indent).iter().enumerate() {
                    let head = if i == 0 { label.as_str() } else { "" };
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

pub(super) fn overview(frame: &Frame, run: &str) -> Vec<Item> {
    let s = frame.s;
    let st = &frame.status;
    let plan = &s.plan;
    let (tone, icon, text) = progress(frame.kind());
    let mut items = vec![
        Item::Field(
            "Состояние".into(),
            tone,
            format!("{icon} {text}  ·  {}", frame.elapsed),
        ),
        field("Запуск", run),
        field("Каталог", &plan.workspace),
    ];
    match &plan.queue {
        Some(q) => {
            items.push(field("Среда", q.label().trim_start_matches("refs/heads/")));
            items.push(field("Версия очереди", q.revision.to_string()));
        }
        None => items.push(field("Процесс", &plan.workflow)),
    }
    items.push(field(
        "Исполнители",
        format!(
            "{} из {}",
            frame.status.counts.active, plan.execution.max_parallel
        ),
    ));
    items.push(field(
        "Шагов в плане",
        frame.status.counts.nodes.to_string(),
    ));
    items.push(field(
        "Действия",
        crate::cli::observation::issued(frame.status.counts.attempts),
    ));

    if let Some(reason) = st.reason.as_deref() {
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
    if !st.order.is_empty() {
        items.push(field("Интеграция", st.order.join(" → ")));
    }
    if st.git_result.is_some() {
        items.extend(
            observation::series(st)
                .lines()
                .map(|l| Item::Text(PLAIN, l.into())),
        );
    }
    items.push(field("Решение", &st.advice.resolution));
    if let Some(args) = st
        .advice
        .next_read
        .as_ref()
        .or(st.advice.next_step.as_ref())
    {
        items.push(Item::Field(
            "Дальше".into(),
            BLUE,
            crate::cli::observation::hint(args),
        ));
    }

    let executors = &st.executors;
    if !executors.is_empty() {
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

    let attention = &st.attention;
    if !attention.is_empty() {
        items.push(Item::Head("Требует внимания".into()));
        for item in attention {
            let (tone, ..) = progress(item.kind);
            let place = item
                .node_id
                .as_deref()
                .or(item.job_id.as_deref())
                .unwrap_or("Запуск");
            let mut text = item.reason.as_deref().unwrap_or_default().to_owned();
            if let Some(q) = item.request_id.as_deref() {
                text.push_str(&format!("  ·  вопрос {q}"));
            }
            items.push(Item::Field(place.into(), tone, text));
        }
    }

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

pub(super) fn plan_items(frame: &Frame, run: &str) -> Vec<Item> {
    let s = frame.s;
    let text = render(&s.plan, false);
    let mut items = Vec::new();
    if s.plan.queue.is_some() {
        items = overview(frame, run);
        items.push(Item::Head("Связи всех задач".into()));
    }

    items.extend(text.lines().enumerate().map(|(i, line)| {
        let token = line.trim_start().split("  ").next().unwrap_or_default();
        let style = if i == 0 {
            BOLD
        } else if !line.starts_with(' ') {
            MUTED
        } else if line.starts_with("  ")
            && !line.starts_with("   ")
            && s.plan.nodes.contains_key(token)
            && !line.contains(" → ")
            && !line.contains(" ждёт ")
        {
            PLAIN
        } else {
            MUTED
        };
        Item::Text(style, line.to_owned())
    }));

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

pub(super) fn question(frame: &Frame, key: &str) -> (String, String, Vec<Item>) {
    let Some(q) = frame.s.show(key) else {
        return (
            "Вопрос".into(),
            key.into(),
            vec![Item::Text(
                MUTED,
                "Запрос закрыт. Нажмите ? для перехода к следующему.".into(),
            )],
        );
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
            let text = value
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| value.to_string());
            items.push(Item::Head(format!("{port}  ·  {}", material.source)));
            items.push(Item::Text(PLAIN, text));
        }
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
    ("Вопрос".into(), label(frame.s, node, frame.heading), items)
}

pub(super) fn details(
    frame: &Frame,
    id: &str,
    open: crate::app::activity::Open,
) -> Result<Vec<Item>, String> {
    let s = frame.s;
    let data = s.inspect(id, frame.run(), frame.live)?;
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
        items.push(Item::Field(
            "Проверка".into(),
            BLUE,
            "◇ обязательная".into(),
        ));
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
        .or_else(|| info.last_attempt.as_ref().map(|a| &a.attempt_id))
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
                Verdict::Pending(_) => (MUTED, "○ ожидается"),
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
            crate::cli::observation::log(frame.run(), &mut entry);
            let line = crate::cli::observation::line(&entry);
            items.extend(line.lines().map(|line| Item::Text(MUTED, line.to_owned())));
        }
    }
    Ok(items)
}
