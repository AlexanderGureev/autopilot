use crate::app::{
    self, Operation, RequestKind, WaitReason,
    activity::{Line, Missing, Observation, Observed},
    delivery::{Candidate, Comparison, Resolution, Stage},
    events::{Entry, PublicEvent},
    inspection::{Executor, Inspection},
    view::{Advice, Kind, Progress, QuestionView, Summary},
};
use std::fmt::Write;

pub(super) fn label(p: &Progress) -> String {
    let mut line = match p.kind {
        Kind::Running => "▶ Running",
        Kind::Waiting => "○ Waiting",
        Kind::Paused => "Ⅱ Paused",
        Kind::NeedsAttention => "? Needs attention",
        Kind::Failed => "✗ Failed",
        Kind::Completed => "✓ Completed",
        Kind::Cancelled => "cancelled",
    }
    .to_owned();
    for field in [&p.node_id, &p.request_id, &p.reason].into_iter().flatten() {
        write!(line, "  {}", field.lines().next().unwrap_or_default()).unwrap();
    }
    if let Some(ms) = p.duration_ms {
        write!(line, "  {}", duration(ms)).unwrap();
    }
    line
}

pub(super) fn wait_line(wait: &WaitReason) -> String {
    let mut line = wait.reason.clone();
    if let Some(state) = &wait.state {
        write!(line, "  {}", state.to_uppercase()).unwrap();
    }
    if let Some(id) = &wait.attempt_id {
        write!(line, "  {id}").unwrap();
    }
    if let Some(ids) = &wait.attempt_ids {
        write!(line, "  {}", ids.join(", ")).unwrap();
    }
    line
}

pub(super) fn hint(args: &[String]) -> String {
    let mut options = true;
    let words = args.iter().map(String::as_str).filter(|&arg| {
        options &= arg != "--";
        !options || arg != "--json"
    });
    let bin = if args.first().is_some_and(|cmd| cmd == "inbox") {
        "ap"
    } else {
        "autopilot"
    };
    format!(
        "{bin} {}",
        shlex::try_join(words).unwrap_or_else(|_| "get".into())
    )
}

pub(super) fn single_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}
pub(super) fn safe(text: &str) -> String {
    text.chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect()
}
pub(super) fn size(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| "размер неизвестен".into(), |n| format!("{n} Б"))
}

fn duration(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms} мс")
    } else if ms.is_multiple_of(1000) {
        format!("{} с", ms / 1000)
    } else {
        format!("{}.{:03} с", ms / 1000, ms % 1000)
    }
}
fn missing(value: &Missing) -> String {
    match value {
        Missing::Pending => "ожидается".into(),
        Missing::Empty => "нет".into(),
        Missing::NotApplicable => "неприменимо".into(),
        Missing::Unknown { reason } => format!("неизвестно · {reason}"),
    }
}
fn observed<T: serde::Serialize>(v: &Observed<T>) -> String {
    match v {
        Observed::Missing(m) => missing(m),
        Observed::Known(value) => serde_json::json!(value).to_string(),
    }
}

fn executor(v: &Executor) -> String {
    match v {
        Executor::Git { .. } | Executor::Operation(Operation::Local) => "git".into(),
        Executor::Operation(Operation::Command { argv } | Operation::External { argv }) => {
            command_line(argv)
        }
        Executor::Operation(Operation::Agent { executor, .. }) => executor.clone(),
        Executor::Operation(Operation::Workflow { workflow }) => workflow.clone(),
        Executor::Operation(Operation::Approval) => "Владелец".into(),
    }
}
fn observation(text: &mut String, a: &Observation, now: Option<u64>) {
    let age = |time: &Observed<u64>| {
        now.zip(time.get()).map_or_else(
            || observed(time),
            |(now, t)| format!("{} назад", duration(now.saturating_sub(*t))),
        )
    };
    match &a.last_activity {
        Observed::Known(last) => write!(
            text,
            "\n    {}  {}  {}",
            last.kind,
            last.time.as_ref().map(&age).unwrap_or_default(),
            last.line
        )
        .unwrap(),
        Observed::Missing(m) => write!(text, "\n    Сообщения  {}", missing(m)).unwrap(),
    }
    if a.last_activity.get().and_then(|l| l.time.as_ref()) != Some(&a.last_output_at) {
        write!(text, "\n    Последний вывод  {}", age(&a.last_output_at)).unwrap();
    }
    match &a.current {
        Observed::Known(l) => write!(text, "\n    Текущая операция  {}", l.line).unwrap(),
        Observed::Missing(Missing::NotApplicable) => {}
        Observed::Missing(m) => write!(text, "\n    Текущая операция  {}", missing(m)).unwrap(),
    }
    for s in [&a.notice, &a.gap].into_iter().flatten() {
        write!(text, "\n    {s}").unwrap();
    }
}

pub(super) fn next(text: &mut String, data: &Advice) {
    write!(text, "\n{}", data.resolution).unwrap();
    if let Some(args) = &data.next_read {
        write!(text, "\n→ {}", hint(args)).unwrap();
    }
    if let Some(args) = &data.next_step {
        write!(text, "\nВ каталоге {}", data.workspace).unwrap();
        if let Some(t) = &data.target {
            write!(text, " · исходная ветка {}", t.branch).unwrap();
        }
        write!(text, "\n→ {}", hint(args)).unwrap();
    }
}

pub(super) fn issued(count: impl std::fmt::Display) -> String {
    format!("Выдано действий {count}, включая служебные фазы")
}

pub(super) fn stats(c: &Comparison) -> String {
    match (c.files_changed, c.additions, c.deletions, c.binary_files) {
        (Some(n), Some(a), Some(d), Some(b)) => format!("Файлов {n} · +{a} −{d} · двоичных {b}"),
        _ => c.unavailable.as_ref().map_or_else(
            || "Статистика ожидается".into(),
            |r| format!("Статистика недоступна · {}", single_line(r)),
        ),
    }
}

fn comparison(c: &Comparison, sha: &str) -> String {
    let command = c
        .diff
        .as_deref()
        .unwrap_or("Внешнее сравнение требует Git с поддержкой --attr-source.");
    format!(
        "{} → {sha}\nВ каталоге {}\n{command}\nЛокальные атрибуты и настройки инструментов могут влиять на внешнее сравнение.",
        c.base_sha, c.repository
    )
}

pub(super) fn candidate(v: &Candidate, limit: usize, details: bool) -> String {
    let state = match v.stage {
        Stage::Preparing => "Подготовка",
        Stage::Prepared => "Кандидат подготовлен",
        Stage::Waiting => "Ожидает решения",
        Stage::Rejected => "Отказ",
        Stage::Included => "Включён в результат запуска",
        Stage::Historical => "Историческая версия",
    };
    let c = &v.comparison;
    let mut text = format!(
        "{state} · {}\nПринятая база {:.8}",
        c.source_branch, c.base_sha
    );
    if let Some(sha) = &v.candidate_sha {
        write!(text, " → кандидат {sha:.8}\n{}", stats(c)).unwrap();
    }
    for (name, state) in &v.checks {
        write!(text, "\n{name} · {state}").unwrap();
    }
    if v.resolution != Resolution::None {
        let how = match v.resolution {
            Resolution::None => "",
            Resolution::Pending => "ожидает проверки",
            Resolution::Manual => "разрешён вручную",
            Resolution::Agent => "разрешён агентом",
        };
        write!(
            text,
            "\nКонфликт слияния {how} · файлов {}",
            v.conflicted_files
        )
        .unwrap();
        for path in v.conflict_paths.iter().take(limit) {
            write!(text, "\n{}", single_line(path)).unwrap();
        }
        if v.conflicted_files > limit {
            write!(text, "\n… ещё {}", v.conflicted_files - limit).unwrap();
        }
    }
    if details && let Some(sha) = &v.candidate_sha {
        write!(text, "\n{}", comparison(c, sha)).unwrap();
    }
    text
}
pub(super) fn series(data: &Summary) -> String {
    let Some(result) = &data.git_result else {
        return String::new();
    };
    let c = &result.comparison;
    let Some(sha) = &result.result_sha else {
        return format!(
            "{} · база {} · принятых коммитов пока нет",
            c.source_branch, c.base_sha
        );
    };
    let kind = if result.complete {
        "завершена"
    } else if result.partial {
        "частичный результат"
    } else {
        "промежуточный результат"
    };
    let mut text = format!(
        "Серия · {kind} · {} · {:.8} → {sha:.8}\n{}\n{}",
        c.source_branch,
        c.base_sha,
        stats(c),
        comparison(c, sha)
    );
    if let Some(warning) = &result.branch_warning {
        write!(text, "\n{warning}").unwrap();
    }
    if let (Some(save), Some(apply)) = (&result.save, &result.apply) {
        write!(text,"\nСохраните до clean, иначе результат можно потерять · {save}\nСверьте заново · git branch --show-current · git rev-parse HEAD · git status --short\nНа выбранной чистой ветке · {apply}\nПри расхождении сохраните ветку результата и отдельно проверьте совмещение с новой базой.").unwrap();
    }
    text
}
pub(super) fn header(data: &Summary) -> String {
    let elapsed = match &data.duration_ms {
        Observed::Known(t) => duration(*t),
        Observed::Missing(m) => missing(m),
    };
    let live = if data.live {
        "активен"
    } else {
        "отсутствует"
    };
    let mut text = format!(
        "RUN {}  {}  {elapsed}  ведущий процесс {live}  {}",
        data.run_id.as_deref().unwrap_or("—"),
        data.state.label(),
        data.advice.workspace
    );
    if data.git_result.is_some() {
        write!(text, "\n{}", series(data)).unwrap();
    } else if let Some(target) = &data.advice.target {
        write!(text, "  {}  {}", target.branch, target.base).unwrap();
    } else if data.advice.queue_workspace.is_some() {
        text.push_str("  local");
    }
    let c = &data.counts;
    writeln!(
        text,
        "\nЗадач {}  ·  Шагов в работе {}  Ожидают {}  Вопросов {}",
        c.jobs, c.active, c.waiting, c.requests
    )
    .unwrap();
    text
}

pub(super) fn activity(text: &mut String, data: &Summary) {
    for a in &data.executors {
        let id = &a.address;
        let who = a.executor.name();
        write!(
            text,
            "\n  {}  {}  {}  {}  {}",
            id.job_id, id.node_id, id.attempt_id, who, id.state
        )
        .unwrap();
        if let Some(phase) = id.phase {
            write!(text, " · {phase:?}").unwrap();
        }
        if let Some(site) = &id.site {
            write!(text, " · {}", site.workspace).unwrap();
        }
        if let Some(act) = &a.activity {
            match &act.last_activity {
                Observed::Known(m) => {
                    write!(text, "\n    {}  {}", m.kind, observed(&m.time)).unwrap()
                }
                Observed::Missing(m) => write!(text, "\n    Сообщения  {}", missing(m)).unwrap(),
            }
            if let Some(gap) = &act.gap {
                write!(text, "\n    {gap}").unwrap();
            }
        }
    }
    let mut shared = std::collections::BTreeSet::new();
    for id in &data.wait_order {
        write!(text, "\n  {id}  waiting").unwrap();
        for reason in &data.waits[id] {
            if matches!(
                reason.kind,
                app::WaitKind::Queued | app::WaitKind::Pause | app::WaitKind::NoDriver
            ) && !shared.insert(&reason.kind)
            {
                continue;
            }
            write!(text, "\n    {}", wait_line(reason)).unwrap();
        }
    }
    for p in data.attention.iter().filter(|p| *p != &data.progress) {
        write!(text, "\n  ! {}", label(p)).unwrap();
    }
    if let Some(run) = &data.run_id {
        if let Some(a) = data.executors.first() {
            write!(
                text,
                "\nДетали → autopilot inspect --run {run} --attempt {}",
                a.address.attempt_id
            )
            .unwrap();
        }
        write!(text, "\nИстория → autopilot events --run {run} --timeline").unwrap();
    }
}
pub(super) fn question(view: &QuestionView) -> String {
    let q = &view.request;
    let mut text = format!(
        "{} · {} · {}\n{}",
        q.job_id, q.node_id, q.request_id, q.message
    );
    if let RequestKind::Approval {
        subject,
        revision,
        retry,
    } = &q.kind
    {
        write!(text, "\n{subject} · версия {revision}").unwrap();
        if *retry {
            text.push_str("\nОдобрение разрешит повтор действия.");
        }
    }
    if let Some(d) = &view.delivery {
        write!(text, "\n{}", candidate(d, usize::MAX, true)).unwrap();
    }
    for (port, m) in &q.inputs {
        writeln!(text, "\n{port} · {} v{} · {}", m.source, m.version, m.value).unwrap();
    }
    write!(
        text,
        "\nКаталог {} · ещё вопросов {}",
        q.workspace, view.remaining_requests
    )
    .unwrap();
    safe(&text)
}

pub(super) fn inspect(data: &Inspection, run: &str) -> String {
    let mut text = String::new();
    let advice = match data {
        Inspection::Nodes(d) => {
            for file in &d.artifacts {
                writeln!(
                    text,
                    "До clean · {}  {}  {} байт  SHA-256 {}",
                    file.name,
                    file.path.as_deref().unwrap_or("—"),
                    file.size_bytes.unwrap_or_default(),
                    file.sha256
                )
                .unwrap();
            }
            if let Some(v) = &d.delivery {
                writeln!(text, "{}", candidate(v, usize::MAX, true)).unwrap();
            }
            for (id, n) in &d.nodes {
                write!(
                    text,
                    "{id}   {}\nOperation   {}\n{}",
                    n.state.label().to_uppercase(),
                    n.operation,
                    issued(n.attempt_ids.len())
                )
                .unwrap();
                let who = executor(&n.executor);
                if let Some(last) = n.attempt_ids.last() {
                    write!(text, "\nИсполнитель последней выдачи {last}    {who}").unwrap();
                    for key in &n.attempt_ids {
                        write!(text, "\n  ap inspect --run {run} --attempt {key}").unwrap();
                    }
                } else {
                    write!(text, "\nПо плану    {who}").unwrap();
                }
                if let Some(site) = &n.site {
                    write!(text, "\nКаталог попытки  {}", site.workspace).unwrap();
                }
                if let Some(p) = &n.problem {
                    write!(text, "\n  {}  {}", p.attempt_id, p.line).unwrap();
                }
                match &n.state {
                    app::Status::Failed { reason }
                    | app::Status::Blocked { reason }
                    | app::Status::Held { reason }
                    | app::Status::Skipped { reason } => write!(text, "\n  {reason}").unwrap(),
                    _ => {
                        if let Some(m) = &n.message {
                            write!(text, "\n  {m}").unwrap();
                        }
                    }
                }
                if !n.waits.is_empty() {
                    text.push_str("\n\nWaiting for");
                    for wait in &n.waits {
                        write!(text, "\n  {}", wait_line(wait)).unwrap();
                    }
                }
                text.push('\n');
            }
            if let Some(g) = d.generation {
                writeln!(text, "{} · поколение {g}", d.job_id).unwrap();
            }
            &d.advice
        }
        Inspection::Attempt(d) => {
            let a = &d.address;
            writeln!(
                text,
                "{}  {}  {}   {}\nExecutor    {}",
                a.job_id,
                a.node_id,
                a.attempt_id,
                a.state.to_uppercase(),
                executor(&d.executor)
            )
            .unwrap();
            if let Some(v) = &d.delivery {
                writeln!(text, "{}", candidate(v, usize::MAX, true)).unwrap();
            }
            macro_rules! fields {($($key:literal=>$v:expr),*)=>{$(if let Some(v)=&$v{writeln!(text,"{}  {}",$key,serde_json::json!(v)).unwrap();})*};}
            fields!("workflow"=>Some(&d.workflow),"generation"=>a.generation,"operation"=>Some(&a.operation),"phase"=>a.phase,"site"=>a.site,"timeoutMs"=>a.timeout_ms,"stopReason"=>a.stop_reason,"programStart"=>a.program_start,"groupStopped"=>a.group_stopped,"resultKnown"=>a.result_known,"requestedSession"=>d.requested_session,"requestedOutputs"=>Some(&d.requested_outputs),"issuedAt"=>Some(a.issued_at),"reason"=>Some(&d.reason),"previousAttemptId"=>d.previous_attempt_id,"previousOutcome"=>d.previous_outcome,"previousDecision"=>d.previous_decision,"response"=>d.response,"needs"=>Some(&d.needs),"resources"=>Some(&d.resources),"inputs"=>Some(&d.inputs),"turn"=>Some(&d.turn),"recovery"=>d.recovery,"problem"=>d.problem,"recordedAt"=>d.recorded_at,"nextAttemptId"=>d.next_attempt_id);
            if let Executor::Operation(Operation::Agent { task, .. }) = &d.executor {
                writeln!(text, "{}", serde_json::json!(task)).unwrap();
            }
            for (key, v) in [
                ("session", observed(&d.session)),
                ("finishedAt", observed(&a.finished_at)),
                ("durationMs", observed(&d.duration_ms)),
                ("when", observed(&d.when)),
                ("outcome", observed(&d.outcome)),
                ("exitCode", observed(&d.exit_code)),
                ("decision", observed(&d.decision)),
            ] {
                writeln!(text, "{key}  {v}").unwrap();
            }
            if let Some(act) = &d.activity {
                observation(&mut text, act, a.observed_at);
            }
            &d.advice
        }
    };
    text.push_str("\nNext");
    next(&mut text, advice);
    safe(&text)
}

pub(super) fn log(run: &str, row: &mut Line) {
    if row.kind != "notice"
        || !matches!(
            row.status.as_deref(),
            Some("unknown" | "lost" | "failed" | "unstarted" | "rejected")
        )
    {
        return;
    }
    let id = &row.attempt_id;
    row.line.push_str(&format!("\nПричина в JSON — ap inspect --run {run} --attempt {id} --json\nПолные события могут содержать чувствительные данные и соседние действия.\nap events --run {run} --attempt {id} --json"));
}
pub(super) fn line(v: &Line) -> String {
    let mut text = String::new();
    if v.historical == Some(true) {
        text.push_str("История попытки  ");
    }
    if let Some(t) = &v.time {
        write!(text, "{}  ", observed(t)).unwrap();
    }
    write!(text, "{}  {}", v.attempt_id, v.kind).unwrap();
    if let Some(call) = &v.call_id {
        write!(text, "  {call}").unwrap();
    }
    if let Some(ok) = v.success {
        write!(text, "  success={ok}").unwrap();
    }
    if v.clock_skew == Some(true) {
        text.push_str("  расхождение часов");
    }
    if v.order.as_deref() == Some("unknown") {
        text.push_str("  общий порядок неизвестен");
    }
    if v.source.as_deref() == Some("diagnostics") {
        text.push_str("  из диагностики");
    }
    write!(text, "  {}", v.line).unwrap();
    if let Some(ids) = &v.attempt_ids {
        write!(text, "  ·  {}", ids[1..].join(", ")).unwrap();
    }
    safe(&text)
}

pub(super) fn event(entry: &Entry) -> String {
    let r = match entry {
        Entry::Activity(l) => return line(l),
        Entry::Record(r) => r,
    };
    let mut text = format!("#{}  {}  ", r.cursor, r.time);
    match &r.event {
        PublicEvent::Result {
            kind,
            attempt_id,
            outcome,
            diagnostics,
            ..
        } => {
            write!(text, "{kind}  {attempt_id}  {}", outcome.label()).unwrap();
            if let Some(start) = diagnostics.program_start {
                write!(text, "  programStart={}", serde_json::json!(start)).unwrap();
            }
            if let Some(stopped) = diagnostics.group_stopped {
                write!(text, "  groupStopped={stopped}").unwrap();
            }
            if let Some(next) = &r.next_read {
                write!(text, "  → {}", hint(next)).unwrap();
            }
        }
        PublicEvent::Full(e) => text.push_str(e.label()),
    }
    for (action, id, limit) in r.actions() {
        write!(text, "  {action} {id}").unwrap();
        if let Some(ms) = limit {
            write!(text, "  timeout={}", duration(ms)).unwrap();
        }
    }
    for q in r.questions.iter().flatten() {
        write!(
            text,
            "  {} {} {}",
            q.request_id,
            q.status,
            q.message.as_deref().unwrap_or_default()
        )
        .unwrap();
    }
    if let Some(msg) = &r.notice {
        write!(text, "  {msg}").unwrap();
    }
    safe(&text)
}

pub(super) fn command_line(argv: &[String]) -> String {
    if argv.iter().any(|arg| arg.contains(char::is_control)) {
        return format!("{argv:?}");
    }

    shlex::try_join(argv.iter().map(String::as_str)).unwrap()
}
