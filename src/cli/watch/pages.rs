use unicode_width::UnicodeWidthStr;

use super::frame::*;
use super::paint::*;
use crate::cli::plan::render;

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
            items.push(field(
                "Ветка",
                q.target.branch.trim_start_matches("refs/heads/"),
            ));
            items.push(field("Версия очереди", q.revision.to_string()));
        }
        None => items.push(field("Процесс", &plan.workflow)),
    }
    items.push(field(
        "Исполнители",
        format!(
            "{} из {}",
            frame.count("active"),
            plan.execution.max_parallel
        ),
    ));
    items.push(field("Шагов в плане", frame.count("nodes").to_string()));
    items.push(field(
        "Действия",
        crate::cli::observation::issued(frame.count("attempts")),
    ));

    if let Some(reason) = st["reason"].as_str() {
        items.push(Item::Field("Причина".into(), tone, reason.into()));
    }
    if let Some(text) = st["resolution"].as_str() {
        items.push(field("Решение", text));
    }
    if let Some(args) = st["nextRead"].as_array().or(st["nextStep"].as_array()) {
        items.push(Item::Field(
            "Дальше".into(),
            BLUE,
            crate::cli::observation::hint(args),
        ));
    }

    let executors = st["executors"].as_array().into_iter().flatten();
    if st["executors"].as_array().is_some_and(|e| !e.is_empty()) {
        items.push(Item::Head("Сейчас выполняются".into()));
        for e in executors {
            let node = e["nodeId"].as_str().unwrap_or_default();
            let who = if s.plan.nodes.contains_key(node) {
                actor(s, node, false).name
            } else {
                String::new()
            };
            items.push(Item::Field(
                label(s, node, frame.heading),
                ORANGE,
                format!(
                    "{}  ·  {who}  ·  {}",
                    elapsed(e["durationMs"].as_u64().unwrap_or_default()),
                    e["attemptId"].as_str().unwrap_or_default()
                ),
            ));
        }
    }

    let attention = st["attention"].as_array().into_iter().flatten();
    if st["attention"].as_array().is_some_and(|a| !a.is_empty()) {
        items.push(Item::Head("Требует внимания".into()));
        for item in attention {
            let (tone, ..) = progress(item["kind"].as_str().unwrap_or_default());
            let place = item["nodeId"]
                .as_str()
                .or(item["jobId"].as_str())
                .unwrap_or("Запуск");
            let mut text = item["reason"].as_str().unwrap_or_default().to_owned();
            if let Some(q) = item["requestId"].as_str() {
                text.push_str(&format!("  ·  вопрос {q}"));
            }
            items.push(Item::Field(place.into(), tone, text));
        }
    }

    let notifications: Vec<_> = st["notifications"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|n| n["delivery"]["status"] != "delivered")
        .collect();
    if !notifications.is_empty() {
        items.push(Item::Head("Уведомления".into()));
        for n in notifications {
            items.push(Item::Field(
                n["channel"].as_str().unwrap_or_default().into(),
                GOLD,
                format!("#{}  {}", n["cursor"], n["delivery"]),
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

pub(super) fn help(driver: bool, queue: bool) -> Vec<Item> {
    let mut items = vec![Item::Head("Просмотр".into())];
    if queue {
        items.extend([
            Item::Key("o", "Открыть очередь задач"),
            Item::Key("↑ ↓   Enter", "Выбрать задачу и открыть её граф"),
        ]);
    } else {
        items.push(Item::Key("o", "Сводка запуска"));
    }
    items.extend([
        Item::Key("← →", "Соседняя вкладка по кругу"),
        Item::Key("↑ ↓   j k", "Выбрать строку или прокрутить текст"),
        Item::Key("Enter", "Сессия шага или свернуть и раскрыть группу"),
        Item::Key("[  ]", "Предыдущая и следующая попытка"),
        Item::Key("G", "К концу ленты последнего процесса или операции"),
        Item::Text(MUTED,"Выбор попытки или прокрутка вверх останавливают слежение. Сессия доступна только для чтения.".into()),
        Item::Key("g", "Граф и слежение за активным шагом"),
        Item::Key("f  d", "Полный план, детали шага"),
        Item::Key("Esc", "Назад на один уровень или отмена ввода"),
        Item::Head("Управление".into()),
        Item::Key("p", "Пауза или продолжение выдачи новых шагов"),
        Item::Key("?", "Открыть следующий вопрос"),
        Item::Key("t", "Ввести текст ответа"),
        Item::Key("a  r", "Подготовить одобрение или отказ"),
        Item::Key(":", "Ввести команду, Esc для отмены"),
    ]);
    if driver {
        items.extend([
            Item::Key("q", "Скрыть экран до завершения"),
            Item::Key("Ctrl+C", "Остановить с возможностью resume"),
        ]);
    } else {
        items.push(Item::Key("q  Ctrl+C", "Закрыть просмотр"));
    }
    if queue {
        items.extend([
            Item::Head("Команды очереди".into()),
            Item::Key(
                ":add 010",
                "Добавить задачу. Возможна немедленная выдача без run",
            ),
            Item::Key(":move J2 --first", "Поднять задачу в очереди"),
            Item::Key(":remove J2", "Снять задачу"),
        ]);
    }
    items.extend([
        Item::Head("Ответ на вопрос".into()),
        Item::Key(":answer ID --approve", ""),
        Item::Key(":answer ID --reject", ""),
        Item::Key(":answer ID --file ПУТЬ", ""),
    ]);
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

    let node = q["nodeId"].as_str().unwrap();
    let mut items = vec![
        Item::Text(BOLD, q["message"].as_str().unwrap().to_owned()),
        Item::Gap,
    ];
    if q["retry"] == true {
        items.push(Item::Text(
            GOLD,
            "Одобрение разрешит повтор действия.".into(),
        ));
    }
    if let Some(revision) = q["revision"].as_str() {
        items.push(field("Версия", revision));
    }

    if let Some(inputs) = q["inputs"].as_object() {
        for (port, material) in inputs {
            let value = &material["value"];
            if port == "question" && *value == q["message"] {
                continue;
            }
            let text = value
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| value.to_string());
            items.push(Item::Head(format!(
                "{port}  ·  {}",
                material["source"].as_str().unwrap_or("")
            )));
            items.push(Item::Text(PLAIN, text));
        }
    }

    items.push(Item::Head("Подробности".into()));
    for (name, title) in [
        ("subject", "Предмет"),
        ("requestId", "Запрос"),
        ("operation", "Операция"),
        ("attemptId", "Попытка"),
        ("workspace", "Каталог"),
        ("session", "Сеанс"),
        ("log", "Журнал"),
    ] {
        if let Some(value) = q[name].as_str() {
            items.push(field(title, value));
        }
    }
    if q["kind"] == "question" {
        items.push(Item::Gap);
        items.push(Item::Text(
            MUTED,
            format!("t  ответить текстом  ·  :answer {key} --file ПУТЬ  для ответа из файла"),
        ));
    } else {
        items.push(Item::Gap);
        items.push(Item::Text(
            MUTED,
            "a  одобрить  ·  r  отклонить  ·  проверьте версию и нажмите Enter".into(),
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
    let data = s.inspect(id, frame.status["runId"].as_str().unwrap(), frame.live)?;
    let info = &data["nodes"][id];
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
        .or_else(|| info["problem"]["line"].as_str())
        .or_else(|| info["message"].as_str())
    {
        items.push(Item::Field("Сообщение".into(), tone, text.into()));
    }
    if let Some(attempt) = info["problem"]["attemptId"]
        .as_str()
        .or_else(|| info["lastAttempt"]["attemptId"].as_str())
    {
        items.push(field("Попытка", attempt));
    }
    if let Some(key) = info["requestId"].as_str() {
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
    for wait in info["waits"].as_array().into_iter().flatten() {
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

    let review = &info["review"];
    if let Some(author) = review["author"].as_str() {
        items.push(Item::Head(format!("Проверки  ·  {author}")));
        if review["maxRepairs"] != 0 {
            items.push(field(
                "Доработки",
                format!(
                    "осталось {} из {}",
                    review["remaining"], review["maxRepairs"]
                ),
            ));
        }
        if review["current"] != true && !review["repair"].is_null() {
            items.push(Item::Text(MUTED, "Прошлая сдача".into()));
        }
        for (check, verdict) in review["verdicts"].as_object().unwrap() {
            let (tone, decision) = match verdict["accepted"].as_bool() {
                Some(true) => (GREEN, "✓ принято"),
                Some(false) => (RED, "× отклонено"),
                None => (MUTED, "○ ожидается"),
            };
            let version = verdict["version"]
                .as_u64()
                .map_or(String::new(), |v| format!("  ·  v{v}"));
            items.push(Item::Field(
                check.clone(),
                tone,
                format!(
                    "{decision}  ·  {}{version}",
                    verdict["output"].as_str().unwrap()
                ),
            ));
        }
    }

    let timeline = crate::app::events::Timeline {
        run: frame.status["runId"].as_str().unwrap(),
        live: frame.live,
        open,
    };
    let logs = s.logs(id, 10, timeline)?;
    if !logs.is_empty() {
        items.push(Item::Head(
            "Журнал · команды и сообщения могут содержать секреты".into(),
        ));
        for mut entry in logs {
            crate::cli::observation::log(frame.status["runId"].as_str().unwrap(), &mut entry);
            let line = crate::cli::observation::line(&entry);
            items.extend(line.lines().map(|line| Item::Text(MUTED, line.to_owned())));
        }
    }
    Ok(items)
}
