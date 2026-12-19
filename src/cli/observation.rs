use serde_json::Value;
use std::fmt::Write;

pub(super) fn label(progress: &Value) -> String {
    let mut line = match progress["kind"].as_str().unwrap() {
        "running" => "▶ Running",
        "waiting" => "○ Waiting",
        "paused" => "Ⅱ Paused",
        "needsAttention" => "? Needs attention",
        "failed" => "✗ Failed",
        "completed" => "✓ Completed",
        "cancelled" => "cancelled",
        _ => unreachable!(),
    }
    .to_string();

    for key in ["nodeId", "requestId", "reason"] {
        if let Some(s) = progress[key].as_str() {
            write!(line, "  {}", s.lines().next().unwrap_or("")).unwrap();
        }
    }
    if let Some(ms) = progress["durationMs"].as_u64() {
        write!(line, "  {}s", ms / 1000).unwrap();
    }
    line
}

pub(super) fn wait_line(wait: &Value) -> String {
    let mut line = wait["reason"].as_str().unwrap().to_owned();
    if let Some(state) = wait["state"].as_str() {
        write!(line, "  {}", state.to_uppercase()).unwrap();
    }
    if let Some(id) = wait["attemptId"].as_str() {
        write!(line, "  {id}").unwrap();
    }
    if let Some(ids) = wait["attemptIds"].as_array() {
        write!(
            line,
            "  {}",
            ids.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        )
        .unwrap();
    }
    line
}

pub(super) fn hint(args: &[Value]) -> String {
    let mut options = true;
    let words = args.iter().filter_map(Value::as_str).filter(|&arg| {
        options &= arg != "--";
        !options || arg != "--json"
    });
    let bin = if args.first().is_some_and(|cmd| cmd == "inbox") {
        "ap"
    } else {
        "autopilot"
    };
    format!("{bin} {}", shlex::try_join(words).unwrap())
}

pub(super) fn single_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

pub(super) fn size(row: &Value) -> String {
    row["sizeBytes"]
        .as_u64()
        .map_or_else(|| "размер неизвестен".into(), |n| format!("{n} Б"))
}

pub(super) fn safe(text: &str) -> String {
    text.chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect()
}

fn value(v: &Value) -> String {
    match v["status"].as_str() {
        Some("pending") => "ожидается".into(),
        Some("unknown") if v.get("message").is_none() => {
            format!("неизвестно · {}", v["reason"].as_str().unwrap_or_default())
        }
        Some("notApplicable") => "неприменимо".into(),
        Some("empty") => "нет".into(),
        _ => v.as_str().map_or_else(|| v.to_string(), str::to_owned),
    }
}

fn duration(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms} мс")
    } else {
        format!("{} с", ms / 1000)
    }
}

fn executor(v: &Value) -> String {
    if let Some(argv) = v["argv"].as_array() {
        return shlex::try_join(argv.iter().filter_map(Value::as_str))
            .unwrap_or_else(|_| v.to_string());
    }
    v["executor"]
        .as_str()
        .or_else(|| v["workflow"].as_str())
        .or_else(|| v["kind"].as_str())
        .unwrap_or_default()
        .into()
}

fn observation(text: &mut String, a: &Value) {
    let age = |time: &Value| {
        a["observedAt"].as_u64().zip(time.as_u64()).map_or_else(
            || value(time),
            |(now, t)| format!("{} назад", duration(now.saturating_sub(t))),
        )
    };
    let last = &a["lastActivity"];
    if let Some(line) = last["line"].as_str() {
        write!(
            text,
            "\n    {}  {}  {}",
            value(&last["kind"]),
            age(&last["time"]),
            line
        )
        .unwrap();
    } else if last.is_object() {
        write!(text, "\n    Сообщения  {}", value(last)).unwrap();
    }

    let output = &a["lastOutputAt"];
    if output["status"] == "pending" {
        write!(
            text,
            "\n    Вывода ещё нет · с выдачи {}",
            duration(
                a["attemptDurationMs"]
                    .as_u64()
                    .or(a["durationMs"].as_u64())
                    .unwrap_or(0)
            )
        )
        .unwrap();
    } else if !output.is_null() && (*output != last["time"] || !output.is_number()) {
        write!(text, "\n    Последний вывод  {}", age(output)).unwrap();
    }
    if a["current"].is_object() && a["current"]["status"] != "notApplicable" {
        let current = &a["current"];
        let label = current["line"]
            .as_str()
            .map_or_else(|| value(current), str::to_owned);
        write!(text, "\n    Текущая операция  {label}").unwrap();
    }
    for key in ["notice", "gap"] {
        if let Some(s) = a[key].as_str() {
            write!(text, "\n    {s}").unwrap();
        }
    }
}

pub(super) fn next(text: &mut String, data: &Value) {
    if let Some(message) = data["resolution"].as_str() {
        write!(text, "\n{message}").unwrap();
    }
    for key in ["nextRead", "nextStep"] {
        if let Some(args) = data[key].as_array() {
            if key == "nextStep" {
                write!(text, "\nВ каталоге {}", value(&data["workspace"])).unwrap();
                if let Some(branch) = data["target"]["branch"].as_str() {
                    write!(text, " · ветка {branch}").unwrap();
                }
            }
            write!(text, "\n→ {}", hint(args)).unwrap();
        }
    }
}

pub(super) fn issued(count: impl std::fmt::Display) -> String {
    format!("Выдано действий {count}, включая служебные фазы")
}

pub(super) fn header(data: &Value) -> String {
    let elapsed = data["durationMs"]
        .as_u64()
        .map_or_else(|| value(&data["durationMs"]), duration);
    let live = if data["live"] == true {
        "активен"
    } else {
        "отсутствует"
    };
    let mut text = format!(
        "RUN {}  {}  {elapsed}  ведущий процесс {live}  {}",
        data["runId"].as_str().unwrap_or("—"),
        value(&data["state"]),
        value(&data["workspace"])
    );
    if let Some(branch) = data["target"]["branch"]
        .as_str()
        .or(data["queueWorkspace"].as_str())
    {
        write!(text, "  {branch}").unwrap();
    }
    let result = &data["gitResult"];
    if let Some(sha) = result["resultSha"].as_str() {
        let diff = result["diff"].as_str().unwrap_or("Статистика недоступна");
        let kind = if data["gitResult"]["complete"] == true {
            "полная"
        } else {
            "неполная"
        };
        writeln!(
            text,
            "\nСерия {kind} · {} → {sha}",
            value(&result["baseSha"])
        )
        .unwrap();
        if let Some(n) = result["filesChanged"].as_u64() {
            writeln!(
                text,
                "Файлов {n} · +{} −{}",
                result["additions"], result["deletions"]
            )
            .unwrap();
        }
        writeln!(text, "{diff}").unwrap();
        for job in data["jobs"].as_array().unwrap() {
            if let Some(pair) = job["accepted"]["diff"].as_str() {
                writeln!(text, "  {}  {pair}", value(&job["jobId"])).unwrap();
            }
        }
        write!(text,"Сохранить до clean · {}\nПосмотреть отдельно · {}\nНа своей чистой ветке после проверки · {}",value(&data["gitResult"]["save"]),value(&data["gitResult"]["view"]),value(&data["gitResult"]["apply"])).unwrap();
    } else if result.is_object() {
        write!(
            text,
            "\nБаза {} · принятых коммитов пока нет",
            value(&result["baseSha"])
        )
        .unwrap();
    }
    let counts = &data["counts"];
    write!(
        text,
        "\nЗадач {}  ·  Шагов в работе {}  Ожидают {}  Вопросов {}\n",
        counts["jobs"], counts["active"], counts["waiting"], counts["requests"]
    )
    .unwrap();
    text
}

pub(super) fn activity(text: &mut String, data: &Value) {
    for a in data["executors"].as_array().unwrap() {
        write!(
            text,
            "\n  {}  {}  {}  {}  {}",
            value(&a["jobId"]),
            value(&a["nodeId"]),
            value(&a["attemptId"]),
            executor(&a["executor"]),
            value(&a["state"])
        )
        .unwrap();
        if let Some(phase) = a["phase"].as_str() {
            write!(text, " · {phase}").unwrap();
        }
        observation(text, a);
    }
    let mut shared = std::collections::BTreeSet::new();
    for id in data["waitOrder"].as_array().unwrap() {
        let id = id.as_str().unwrap();
        let reasons = &data["waits"][id];
        write!(text, "\n  {id}  waiting").unwrap();
        for reason in reasons.as_array().unwrap() {
            if let Some(kind @ ("queued" | "pause" | "noDriver")) = reason["kind"].as_str()
                && !shared.insert(kind)
            {
                continue;
            }
            write!(text, "\n    {}", wait_line(reason)).unwrap();
        }
    }
    for item in data["attention"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| *v != &data["progress"])
    {
        write!(text, "\n  ! {}", label(item)).unwrap();
    }
    if let Some(run) = data["runId"].as_str() {
        if let Some(id) = data["executors"][0]["attemptId"].as_str() {
            write!(
                text,
                "\nДетали → autopilot inspect --run {run} --attempt {id}"
            )
            .unwrap();
        }
        write!(text, "\nИстория → autopilot events --run {run} --timeline").unwrap();
    }
}

pub(super) fn inspect(data: &Value, run: &str) -> String {
    let mut text = String::new();
    if let Some(files) = data["artifacts"].as_array().filter(|v| !v.is_empty()) {
        writeln!(text, "Результаты хранятся до явной очистки запуска (clean)").unwrap();
        for file in files {
            writeln!(
                text,
                "{}  {}  {} байт  SHA-256 {}",
                value(&file["name"]),
                value(&file["path"]),
                file["sizeBytes"],
                value(&file["sha256"])
            )
            .unwrap();
        }
    }
    if let Some(nodes) = data["nodes"].as_object() {
        for (id, node) in nodes {
            let state = &node["state"];
            let ids = node["attemptIds"].as_array().unwrap();
            write!(
                text,
                "{id}   {}\nOperation   {}\n{}",
                value(&state["status"]).to_uppercase(),
                value(&node["operation"]),
                issued(ids.len())
            )
            .unwrap();

            let who = executor(&node["executor"]);
            if let Some(last) = ids.last() {
                write!(
                    text,
                    "\nИсполнитель последней выдачи {}    {who}",
                    value(last)
                )
                .unwrap();
                for key in ids {
                    write!(text, "\n  ap inspect --run {run} --attempt {}", value(key)).unwrap();
                }
            } else {
                write!(text, "\nПо плану    {who}").unwrap();
            }

            if let Some(m) = state["reason"]
                .as_str()
                .or_else(|| node["problem"]["line"].as_str())
                .or_else(|| node["message"].as_str())
            {
                if let Some(attempt) = node["problem"]["attemptId"].as_str() {
                    write!(text, "\n  {attempt}  {m}").unwrap();
                } else {
                    write!(text, "\n  {m}").unwrap();
                }
            }
            if let Some(waits) = node["waits"].as_array().filter(|w| !w.is_empty()) {
                text.push_str("\n\nWaiting for");
                for wait in waits {
                    write!(text, "\n  {}", wait_line(wait)).unwrap();
                }
            }
            text.push('\n');
        }
    } else {
        writeln!(
            text,
            "{}  {}  {}   {}",
            value(&data["jobId"]),
            value(&data["nodeId"]),
            value(&data["attemptId"]),
            value(&data["state"]).to_uppercase()
        )
        .unwrap();
        writeln!(text, "Executor    {}", executor(&data["executor"])).unwrap();
        for key in ["instruction", "skill"] {
            if let Some(v) = data["executor"][key].as_str() {
                writeln!(text, "{key}  {v}").unwrap();
            }
        }
        for key in [
            "workflow",
            "generation",
            "operation",
            "phase",
            "site",
            "timeoutMs",
            "stopReason",
            "programStart",
            "groupStopped",
            "resultKnown",
            "requestedSession",
            "requestedOutputs",
            "session",
            "issuedAt",
            "finishedAt",
            "durationMs",
            "reason",
            "previousAttemptId",
            "previousOutcome",
            "previousDecision",
            "response",
            "needs",
            "when",
            "resources",
            "inputs",
            "turn",
            "work",
            "recovery",
            "outcome",
            "problem",
            "exitCode",
            "decision",
            "recordedAt",
            "nextAttemptId",
        ] {
            let v = &data[key];
            if v.is_null()
                || v.as_array().is_some_and(Vec::is_empty)
                || v.as_object().is_some_and(serde_json::Map::is_empty)
                || v["status"] == "notApplicable"
            {
                continue;
            }
            writeln!(text, "{key}  {}", value(v)).unwrap();
        }
        observation(&mut text, data);
    }
    text.push_str("\nNext");
    next(&mut text, data);
    safe(&text)
}

pub(super) fn log(run: &str, row: &mut Value) {
    if row["kind"] != "notice"
        || !matches!(
            row["status"].as_str(),
            Some("unknown" | "lost" | "failed" | "unstarted" | "rejected")
        )
    {
        return;
    }
    let id = row["attemptId"].as_str().unwrap();
    let line = row["line"].as_str().unwrap();
    row["line"] = Value::String(format!(
        "{line}\nПричина в JSON — ap inspect --run {run} --attempt {id} --json\nПолные события могут содержать чувствительные данные и соседние действия.\nap events --run {run} --attempt {id} --json"
    ));
}

pub(super) fn line(v: &Value) -> String {
    let mut text = String::new();
    if let Some(cursor) = v["cursor"].as_u64() {
        write!(
            text,
            "#{cursor}  {}  {}",
            v["time"],
            value(&v["event"]["type"])
        )
        .unwrap();
        if let Some(id) = v["event"]["attemptId"].as_str() {
            write!(text, "  {id}").unwrap();
            if let Some(status) = v["event"]["outcome"]["status"].as_str() {
                write!(text, "  {status}").unwrap();
            }
            for field in ["programStart", "groupStopped"] {
                if let Some(fact) = v["event"]["diagnostics"].get(field) {
                    write!(text, "  {field}={}", value(fact)).unwrap();
                }
            }
            if let Some(next) = v["nextRead"].as_array() {
                write!(text, "  → {}", hint(next)).unwrap();
            }
        }
        for action in v["actions"].as_array().unwrap() {
            write!(
                text,
                "  {} {}",
                value(&action["type"]),
                value(&action["attemptId"])
            )
            .unwrap();
            if let Some(limit) = action["timeoutMs"].as_u64() {
                write!(text, "  timeout={}", duration(limit)).unwrap();
            }
        }
        for q in v["questions"].as_array().into_iter().flatten() {
            write!(
                text,
                "  {} {} {}",
                value(&q["requestId"]),
                value(&q["status"]),
                q["message"].as_str().unwrap_or_default()
            )
            .unwrap();
        }
        if let Some(msg) = v["notice"].as_str() {
            write!(text, "  {msg}").unwrap();
        }
    } else {
        if v["historical"] == true {
            text.push_str("История попытки  ");
        }
        if let Some(t) = v.get("time") {
            write!(text, "{}  ", value(t)).unwrap();
        }
        write!(text, "{}  {}", value(&v["attemptId"]), value(&v["kind"])).unwrap();
        if let Some(call) = v["callId"].as_str() {
            write!(text, "  {call}").unwrap();
        }
        if let Some(ok) = v["success"].as_bool() {
            write!(text, "  success={ok}").unwrap();
        }
        if v["clockSkew"] == true {
            text.push_str("  расхождение часов");
        }
        if v["order"] == "unknown" {
            text.push_str("  общий порядок неизвестен");
        }
        if v["source"] == "diagnostics" {
            text.push_str("  из диагностики");
        }
        write!(text, "  {}", value(&v["line"])).unwrap();
        if let Some(ids) = v["attemptIds"].as_array() {
            write!(
                text,
                "  ·  {}",
                ids.iter()
                    .skip(1)
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            )
            .unwrap();
        }
    }
    safe(&text)
}
