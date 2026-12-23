use crate::app::{
    self, Operation, RequestKind, WaitReason,
    activity::{Line, Missing, Observation, Observed},
    delivery::{Candidate, Comparison, Resolution, Stage},
    events::{Entry, PublicEvent},
    inspection::{Executor, Inspection},
    view::{Advice, Kind, QuestionView, Summary},
};
use std::fmt::Write;
use unicode_width::UnicodeWidthStr;

pub(super) fn display_control(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

pub(super) fn escaped(value: &str) -> String {
    let mut text = String::new();
    for c in value.chars() {
        if display_control(c) {
            text.extend(c.escape_default());
        } else {
            text.push(c);
        }
    }
    text
}

// Keep long paths and decision subjects intact without widening every row.
pub(super) fn table<const N: usize>(text: &mut String, titles: [&str; N], rows: Vec<[String; N]>) {
    detailed_table(text, titles, rows.into_iter().map(|row| (row, None)), false);
}

pub(super) fn detailed_table<'a, const N: usize>(
    text: &mut String,
    titles: [&str; N],
    rows: impl IntoIterator<Item = ([String; N], Option<&'a str>)>,
    keep_key: bool,
) {
    let rows: Vec<_> = rows
        .into_iter()
        .map(|(row, detail)| (row.map(|s| escaped(&s)), detail))
        .collect();
    if rows.is_empty() {
        return;
    }
    let width = rustix::termios::tcgetwinsize(std::io::stdout())
        .map(|s| usize::from(s.ws_col))
        .ok()
        .filter(|n| *n > 0)
        .unwrap_or(80);
    let mut widths = titles.map(|s| s.width());
    for (row, _) in &rows {
        for (w, cell) in widths.iter_mut().zip(row) {
            *w = (*w).max(cell.width());
        }
    }
    while widths.iter().sum::<usize>() + 2 * (N - 1) > width {
        let Some(i) = (0..N)
            .filter(|&i| widths[i] > titles[i].width())
            .max_by_key(|&i| widths[i])
        else {
            break;
        };
        widths[i] = titles[i].width();
    }
    text.push('\n');
    for (row, note) in std::iter::once(&(titles.map(str::to_owned), None)).chain(&rows) {
        text.push('\n');
        let mut details = String::new();
        for (i, cell) in row.iter().enumerate() {
            if widths[i] == 0 {
                continue;
            }
            let value = if cell.width() > widths[i] && i == 0 && keep_key {
                writeln!(text, "{cell}").unwrap();
                ""
            } else if cell.width() > widths[i] {
                write!(details, "\n  {}  {cell}", titles[i]).unwrap();
                "↳"
            } else {
                cell.as_str()
            };
            text.push_str(value);
            if i + 1 < N {
                text.push_str(&" ".repeat(widths[i] - value.width() + 2));
            }
        }
        text.push_str(&details);
        if let Some(note) = note {
            write!(text, "\n  {}", escaped(note)).unwrap();
        }
    }
}

fn headline(state: app::view::RunState) -> &'static str {
    use app::view::RunState::*;
    match state {
        Queued => "○ Waiting",
        Running => "▶ Running",
        Paused => "Ⅱ Paused",
        Attention => "? Needs attention",
        Succeeded => "✓ Completed",
        Cancelled => "cancelled",
    }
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
    let mut options = args.first().is_none_or(|cmd| cmd != "retry");
    let words = args.iter().map(String::as_str).filter(|&arg| {
        options &= arg != "--";
        !options || arg != "--json"
    });
    let bin = if args
        .first()
        .is_some_and(|cmd| matches!(cmd.as_str(), "inbox" | "retry"))
    {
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

fn guidance(text: &mut String, data: &Advice, reads: &[Vec<String>]) {
    if !reads.is_empty() {
        text.push_str("\n\nСначала проверить");
        for args in reads {
            write!(text, "\n→ {}", hint(args)).unwrap();
        }
    }
    write!(text, "\n\n{}", data.resolution).unwrap();
    if let Some(args) = &data.next_step {
        write!(
            text,
            "\nПо поручению владельца · каталог {}",
            escaped(&data.workspace)
        )
        .unwrap();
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
        c.base_sha,
        escaped(&c.repository)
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
            write!(text, "\n{}", escaped(path)).unwrap();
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
fn scope(advice: &Advice, workflow: &str) -> String {
    match advice.queue_workspace {
        Some(app::QueueWorkspace::Local) => "очередь local".into(),
        Some(app::QueueWorkspace::Git) => "очередь Git".into(),
        None => escaped(workflow),
    }
}

fn activity(text: &mut String, data: &Summary) {
    table(
        text,
        ["Шаг", "Выдача", "Исполнитель", "Фаза", "Состояние"],
        data.executors
            .iter()
            .map(|a| {
                let id = &a.address;
                [
                    id.node_id.clone(),
                    id.attempt_id.clone(),
                    a.executor.name().into(),
                    id.phase.map_or_else(|| "—".into(), |p| format!("{p:?}")),
                    id.state.clone(),
                ]
            })
            .collect(),
    );

    for a in &data.executors {
        if let Some(obs) = &a.activity {
            let mark = match &obs.last_activity {
                Observed::Known(m) => format!("{} · {}", m.kind, observed(&m.time)),
                Observed::Missing(m) => missing(m),
            };
            write!(text, "\n  {} · активность {mark}", a.address.node_id).unwrap();
            if let Some(gap) = &obs.gap {
                write!(text, " · {}", escaped(gap)).unwrap();
            }
        }
    }

    let mut waits: Vec<[String; 2]> = Vec::new();
    for id in &data.wait_order {
        let mut reasons = data.waits[id]
            .iter()
            .filter_map(|w| match w.kind {
                app::WaitKind::Pause | app::WaitKind::NoDriver => None,
                app::WaitKind::Barrier => Some(format!("барьер {}", wait_line(w))),
                app::WaitKind::Dependency => w.node_id.as_ref().map(|id| format!("ждёт {id}")),
                _ => Some(wait_line(w)),
            })
            .collect::<Vec<_>>()
            .join(", ");
        if reasons.is_empty() {
            reasons.push_str("ожидает выдачи");
        }
        if let Some([paths, last]) = waits.last_mut()
            && *last == reasons
        {
            write!(paths, ", {id}").unwrap();
        } else {
            waits.push([id.clone(), reasons]);
        }
    }
    table(text, ["Ожидание", "Причина"], waits);
}

pub(super) fn queue(data: &app::view::QueueView) -> String {
    let mut text = format!(
        "{} · версия {} · {}",
        scope(&data.advice, ""),
        data.revision,
        data.state.label()
    );
    if let Some(run) = &data.run_id {
        write!(
            text,
            "\nЗапуск {run} · {}",
            if data.state == app::view::RunState::Queued {
                "ещё не начат"
            } else if data.active {
                "начат"
            } else {
                "закрыт"
            }
        )
        .unwrap();
    }
    if data.jobs.is_empty() && data.state == app::view::RunState::Cancelled {
        text.push_str("\nОчередь пуста");
    }
    let state = |job: &app::view::Job| {
        let p = &job.progress;
        let mut value = match p.kind {
            Kind::NeedsAttention if p.request_id.is_some() => "Вопрос",
            Kind::NeedsAttention => "Внимание",
            Kind::Waiting => "Ждёт",
            Kind::Failed => "Ошибка",
            Kind::Running => "В работе",
            Kind::Completed => "Готово",
            Kind::Paused => "Пауза",
            Kind::Cancelled => "Отменено",
        }
        .to_string();
        if let Some(id) = &p.node_id {
            write!(value, " · {id}").unwrap();
        }
        value
    };
    table(
        &mut text,
        [
            "ID",
            "Источник / ключ",
            "Процесс",
            "Приоритет",
            "Пок.",
            "После",
            "Состояние",
        ],
        data.jobs
            .iter()
            .map(|job| {
                [
                    job.job_id.clone(),
                    job.source
                        .as_ref()
                        .map_or_else(|| "вручную".into(), |s| format!("{}/{}", s.name, s.key)),
                    job.workflow.clone(),
                    job.priority.unwrap().to_string(),
                    job.generation.unwrap().to_string(),
                    if job.dependencies.is_empty() {
                        "—".into()
                    } else {
                        job.dependencies
                            .iter()
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(", ")
                    },
                    state(job),
                ]
            })
            .collect(),
    );
    table(
        &mut text,
        ["Аудит", "Процесс", "Группа", "Состояние"],
        data.audits
            .iter()
            .map(|a| {
                [
                    a.job_id.clone(),
                    a.workflow.clone(),
                    a.group.as_ref().unwrap().join(", "),
                    state(a),
                ]
            })
            .collect(),
    );
    if !data.order.is_empty() {
        write!(text, "\n\nПорядок интеграции  {}", data.order.join(" → ")).unwrap();
    }
    guidance(&mut text, &data.advice, data.advice.next_read.as_slice());
    safe(&text)
}

pub(super) fn summary(data: &Summary, full: bool) -> String {
    let c = &data.counts;
    let run = data.run_id.as_deref().unwrap_or("—");
    let mut text = format!(
        "Запуск {run} · {} · {}",
        scope(&data.advice, &data.workflow),
        headline(data.state)
    );
    let live = if data.live {
        "ведущий активен"
    } else {
        "ведущего нет"
    };
    write!(
        text,
        "\nРежим {} · {live} · вопросов {}",
        data.mode.label(),
        c.requests
    )
    .unwrap();
    let steps = &c.steps;
    if steps.total == 0 {
        text.push_str("\nНет шагов");
    } else if !full && steps.skipped == 0 {
        write!(
            text,
            "\nГотово {} из {} · пропущено 0",
            steps.ready(),
            steps.total
        )
        .unwrap();
    } else {
        write!(
            text,
            "\nГотово {} из {} · выполнено {} · пропущено {}",
            steps.ready(),
            steps.total,
            steps.succeeded,
            steps.skipped
        )
        .unwrap();
    }
    if c.active > 0 || full {
        write!(text, " · активных выдач {} · ждут {}", c.active, c.waiting).unwrap();
    }
    if data.state == app::view::RunState::Cancelled
        && let Some(reason) = &data.progress.reason
    {
        write!(text, "\n{reason}").unwrap();
    }

    let mut reads = Vec::new();
    if let Some(read) = &data.advice.next_read {
        reads.push(read.clone());
    }
    let mut issues = Vec::new();
    for item in &data.attention {
        let p = &item.progress;
        let Some(path) = p.node_id.as_ref().or(p.job_id.as_ref()) else {
            continue;
        };
        let mut why = if p.request_id.is_some() {
            "Решение владельца".into()
        } else {
            p.reason.clone().unwrap_or_default()
        };
        if let Some(id) = data.unknown.get(path)
            && Some(id) == p.attempt_id.as_ref()
        {
            why.push_str(" · эффект неизвестен");
        }
        if p.kind == Kind::Failed {
            why.insert_str(0, "✗ Failed · ");
        }
        if let Some(a) = item
            .repair_limit
            .as_ref()
            .and_then(|l| l.rejected_attempt_id.as_deref())
        {
            write!(why, " · отклонена редакция {a}").unwrap();
        }
        issues.push([
            path.clone(),
            why,
            p.request_id.clone().unwrap_or_else(|| "—".into()),
            p.attempt_id.clone().unwrap_or_else(|| "—".into()),
            item.outcome.clone().unwrap_or_else(|| "—".into()),
            item.exit_code.map_or_else(|| "—".into(), |n| n.to_string()),
        ]);
        if p.request_id.is_none()
            && let Some(run) = &data.run_id
        {
            let args = app::view::inspect_args(run, path);
            if !reads.contains(&args) {
                reads.push(args);
            }
        }
    }
    table(
        &mut text,
        [
            "Адрес",
            "Требует внимания",
            "Вопрос",
            "Попытка",
            "Исход",
            "Код",
        ],
        issues,
    );
    if full || c.active > 0 {
        activity(&mut text, data);
    }
    if full || data.state != app::view::RunState::Succeeded {
        guidance(&mut text, &data.advice, &reads);
    }
    for (path, id) in &data.unknown {
        if !data
            .attention
            .iter()
            .any(|p| p.progress.attempt_id.as_ref() == Some(id))
        {
            write!(text, "\nНеизвестный эффект · {path} · {id}").unwrap();
        }
    }
    for (q, r) in data.approved_replacements.iter().flatten() {
        write!(
            text,
            "\nОдобрен отзыв {q} · {} · поколение {}",
            r.job_id, r.generation
        )
        .unwrap();
    }
    for item in &data.notifications {
        if !matches!(item.delivery, app::Delivery::Delivered) {
            write!(
                text,
                "\n! notification {} #{} {}",
                item.channel,
                item.cursor,
                serde_json::json!(item.delivery)
            )
            .unwrap();
        }
    }
    for file in &data.artifacts {
        write!(
            text,
            "\n{}.{} v{} · SHA-256 {}",
            file.job_id, file.name, file.version, file.sha256
        )
        .unwrap();
        if let Some(path) = &file.path {
            write!(text, "\n  {}", escaped(path)).unwrap();
        }
    }
    if data.git_result.is_some() {
        write!(text, "\n\n{}", series(data)).unwrap();
    }
    if full {
        if data.advice.next_step.is_none() {
            write!(text, "\n\nКаталог {}", escaped(&data.advice.workspace)).unwrap();
            if let Some(t) = &data.advice.target {
                write!(text, "\nВетка {} · {}", t.branch, t.base).unwrap();
            }
        }
        if let Some(build) = &data.build {
            write!(text, "\nСборка v{}", build.version).unwrap();
        }
        write!(
            text,
            " · время {} · узлов плана {} · успешных {}",
            match &data.duration_ms {
                Observed::Known(t) => duration(*t),
                Observed::Missing(m) => missing(m),
            },
            c.nodes,
            c.succeeded
        )
        .unwrap();
    }
    let separator = if !full
        && data.state == app::view::RunState::Succeeded
        && data.artifacts.is_empty()
        && data.git_result.is_none()
        && data.notifications.is_empty()
    {
        " · "
    } else {
        "\n"
    };
    write!(text, "{separator}{}", issued(c.attempts)).unwrap();
    if full && data.run_id.is_some() {
        write!(text, "\nИстория → autopilot events --run {run} --timeline").unwrap();
    }
    multiline(&text)
}

pub(super) fn inbox(items: &[app::view::InboxItem], run: &str) -> String {
    if items.is_empty() {
        return format!("Запуск {run} · открытых запросов нет");
    }
    let mut text = format!("Запуск {run} · открытых запросов {}", items.len());
    for q in items {
        write!(text, "\n\n{}  {}  {}  ", q.request_id, q.job_id, q.node_id).unwrap();
        match &q.kind {
            RequestKind::Question => text.push_str("Вопрос"),
            RequestKind::Approval {
                subject,
                revision,
                retry,
            } => {
                let kind = if *retry {
                    "Повтор"
                } else {
                    "Согласование"
                };
                write!(
                    text,
                    "{kind}\n  Предмет  {}\n  Версия   {}",
                    escaped(subject),
                    escaped(revision)
                )
                .unwrap();
            }
        }
        write!(text, "\n→ ap show {} --run {run}", q.request_id).unwrap();
    }
    safe(&text)
}

pub(super) fn confirm_args(p: &app::control::RetryProposal, id: &str) -> Vec<String> {
    let mut args = vec![
        "retry".into(),
        "--run".into(),
        id.into(),
        "--confirm".into(),
        p.confirmation.clone(),
    ];
    if p.node_id.starts_with('-') {
        args.push("--".into());
    }
    args.push(p.node_id.clone());
    args
}

pub(super) fn proposal(p: &app::control::RetryProposal, id: &str) -> String {
    let mut text = format!(
        "Запуск {id} · {} · версия {}\nШаг {} · {} · попытка {}\n{}",
        p.mode.label(),
        p.cursor,
        p.node_id,
        p.executor,
        p.attempt_id,
        p.reason
    );
    for (name, version) in &p.versions {
        write!(text, "\nВход {name} · версия {version}").unwrap();
    }
    write!(text, "\n{}\nСверить → {}", p.resolution, hint(&p.next_read)).unwrap();
    safe(&text)
}

pub(super) fn question(view: &QuestionView) -> String {
    let q = &view.request;
    let mut text = format!(
        "Запрос {} · {} · {}\n\n{}",
        q.request_id,
        q.job_id,
        q.node_id,
        multiline(&q.message)
    );
    if let RequestKind::Approval {
        subject,
        revision,
        retry,
    } = &q.kind
    {
        write!(
            text,
            "\n\nПредмет  {}\nВерсия   {}",
            escaped(subject),
            escaped(revision)
        )
        .unwrap();
        let consequence = if *retry {
            "До решения проверьте внешние последствия. Согласие разрешит один повтор действия."
        } else if q.replacement.is_some() {
            "Согласие разрешит отзыв назначения. Повторите add --replace до resume."
        } else {
            "Согласие разрешит продолжить работу с этой версией. Отказ удержит зависимые шаги."
        };
        write!(text, "\n{consequence}").unwrap();
    }
    if let Some(a) = &q.attempt_id {
        write!(text, "\nПопытка  {a}").unwrap();
    }
    if let Some(d) = &view.delivery {
        write!(text, "\n\n{}", candidate(d, usize::MAX, true)).unwrap();
    }
    for (port, m) in &q.inputs {
        write!(text, "\n\n{port} · {} v{}", m.source, m.version).unwrap();
        if let Some(a) = &m.attempt_id {
            write!(text, " · {a}").unwrap();
        }
        if let Some(hash) = &m.artifact {
            write!(text, " · SHA-256 {hash}").unwrap();
        }
        if port == "question" && m.value == q.message {
            text.push_str(" · текст выше");
        } else if let Some(value) = m.value.as_str() {
            write!(text, "\n{}", multiline(value)).unwrap();
        } else {
            write!(text, "\n{}", m.value).unwrap();
        }
    }
    write!(
        text,
        "\n\nКаталог {} · ещё вопросов {}",
        escaped(&q.workspace),
        view.remaining_requests
    )
    .unwrap();
    safe(&text)
}

fn multiline(value: &str) -> String {
    value
        .split('\n')
        .map(escaped)
        .collect::<Vec<_>>()
        .join("\n")
}

fn reason<M>(status: &app::Status<M>) -> Option<&str> {
    match status {
        app::Status::Failed { reason }
        | app::Status::Blocked { reason }
        | app::Status::Held { reason }
        | app::Status::Skipped { reason } => Some(reason),
        _ => None,
    }
}

pub(super) fn inspect(data: &Inspection, run: &str) -> String {
    let mut text = String::new();
    let advice = match data {
        Inspection::Nodes(d) => {
            let address = d.node_id.as_ref().unwrap_or(&d.job_id);
            let title = if d.node_id.is_some() {
                "Шаг"
            } else if d.advice.queue_workspace.is_none() {
                "Запуск"
            } else {
                "Задание"
            };
            write!(
                text,
                "{title} {address}   {}",
                d.result.label().to_uppercase()
            )
            .unwrap();
            if let Some(reason) = reason(&d.result) {
                write!(text, "\n{reason}").unwrap();
            }
            if let Some(g) = d.generation {
                write!(text, "\n{} · поколение {g}", d.job_id).unwrap();
            }
            if let app::Status::Succeeded { outputs } = &d.result {
                for (port, m) in outputs {
                    write!(text, "\n{port} · {} v{} = {}", m.source, m.version, m.value).unwrap();
                }
            }
            if let Some(v) = &d.delivery {
                write!(text, "\n{}", candidate(v, usize::MAX, true)).unwrap();
            }
            for file in &d.artifacts {
                write!(
                    text,
                    "\nДо clean · {}  {}  {}  SHA-256 {}",
                    file.name,
                    escaped(file.path.as_deref().unwrap_or("—")),
                    size(file.size_bytes),
                    file.sha256
                )
                .unwrap();
            }
            if d.node_id.is_none() {
                table(
                    &mut text,
                    ["Шаг", "Состояние", "Операция", "Попытки"],
                    d.nodes
                        .iter()
                        .map(|(id, n)| {
                            [
                                id.clone(),
                                n.state.label().to_owned(),
                                n.operation.clone(),
                                n.attempt_ids.join(", "),
                            ]
                        })
                        .collect(),
                );
            }
            for (id, n) in &d.nodes {
                let collision = d.advice.queue_workspace.is_none() && id == &d.job_id;
                if d.node_id.is_none() && !collision {
                    continue;
                }
                if collision {
                    write!(text, "\n\nШаг {id}   {}", n.state.label().to_uppercase()).unwrap();
                    if let Some(reason) = reason(&n.state) {
                        write!(text, "\n{reason}").unwrap();
                    }
                    if let app::Status::Succeeded { outputs } = &n.state {
                        for (port, m) in outputs {
                            write!(
                                text,
                                "\n{port} · {} v{} = {}",
                                m.source,
                                m.version,
                                m.value.as_ref().unwrap()
                            )
                            .unwrap();
                        }
                    }
                }
                if let Some(review) = &n.review {
                    write!(
                        text,
                        "\nПроверки {} · доработок {} из {}",
                        review.author, review.used, review.max_repairs
                    )
                    .unwrap();
                    for (check, v) in &review.verdicts {
                        write!(text, "\n  {check} · {}", v.output).unwrap();
                        if let Some(version) = v.version {
                            write!(text, " v{version}").unwrap();
                        }
                        write!(text, " · вердикт {}", serde_json::json!(v.accepted)).unwrap();
                    }
                    if let Some(app::Turn::Repair { repair, .. }) = &review.repair {
                        for f in repair {
                            write!(text, "\n  {} → {} · {}", f.node_id, f.attempt_id, f.message)
                                .unwrap();
                        }
                    }
                }
                for wait in &n.waits {
                    write!(text, "\nОжидание  {}", wait_line(wait)).unwrap();
                }
                write!(text, "\n{} · {}", n.operation, issued(n.attempt_ids.len())).unwrap();
                if let Some(last) = n.attempt_ids.last() {
                    write!(
                        text,
                        "\nПопытки  {}\nИсполнитель последней выдачи {last}    {}",
                        n.attempt_ids.join(", "),
                        executor(&n.executor)
                    )
                    .unwrap();
                    let args = app::view::attempt_args(run, last);
                    if d.advice.next_read.as_ref() != Some(&args) {
                        write!(text, "\nИстория последней выдачи → {}", hint(&args)).unwrap();
                    }
                } else {
                    write!(text, "\nПо плану    {}", executor(&n.executor)).unwrap();
                }
                if let Some(site) = &n.site {
                    write!(text, "\nКаталог попытки  {}", escaped(&site.workspace)).unwrap();
                }
                if let Some(p) = &n.problem {
                    if reason(&n.state).is_none() {
                        write!(text, "\n  {}  {}", p.attempt_id, p.line).unwrap();
                    }
                } else if let Some(m) = &n.message
                    && reason(&n.state).is_none()
                {
                    write!(text, "\n  {m}").unwrap();
                }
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
            for (key, v) in [
                ("exitCode", observed(&d.exit_code)),
                ("outcome", observed(&d.outcome)),
                ("decision", observed(&d.decision)),
            ] {
                writeln!(text, "{key}  {v}").unwrap();
            }
            if let Some(v) = &d.delivery {
                writeln!(text, "{}", candidate(v, usize::MAX, true)).unwrap();
            }
            macro_rules! fields {($($key:literal=>$v:expr),*)=>{$(if let Some(v)=&$v{writeln!(text,"{}  {}",$key,serde_json::json!(v)).unwrap();})*};}
            fields!("workflow"=>Some(&d.workflow),"generation"=>a.generation,"operation"=>Some(&a.operation),"phase"=>a.phase,"site"=>a.site,"timeoutMs"=>a.timeout_ms,"stopReason"=>a.stop_reason,"programStart"=>a.program_start,"groupStopped"=>a.group_stopped,"resultKnown"=>a.result_known,"requestedSession"=>d.requested_session,"requestedOutputs"=>Some(&d.requested_outputs),"issuedAt"=>Some(a.issued_at),"reason"=>Some(&d.reason),"retry"=>d.retry,"retryCause"=>d.retry_cause,"retryBlock"=>d.retry_block,"previousAttemptId"=>d.previous_attempt_id,"previousOutcome"=>d.previous_outcome,"previousDecision"=>d.previous_decision,"response"=>d.response,"needs"=>Some(&d.needs),"resources"=>Some(&d.resources),"inputs"=>Some(&d.inputs),"turn"=>Some(&d.turn),"recovery"=>d.recovery,"problem"=>d.problem,"recordedAt"=>d.recorded_at,"nextAttemptId"=>d.next_attempt_id);
            if let Executor::Operation(Operation::Agent { task, .. }) = &d.executor {
                writeln!(text, "{}", serde_json::json!(task)).unwrap();
            }
            for (key, v) in [
                ("session", observed(&d.session)),
                ("finishedAt", observed(&a.finished_at)),
                ("durationMs", observed(&d.duration_ms)),
                ("when", observed(&d.when)),
            ] {
                writeln!(text, "{key}  {v}").unwrap();
            }
            if let Some(act) = &d.activity {
                observation(&mut text, act, a.observed_at);
            }
            &d.advice
        }
    };
    if matches!(data, Inspection::Attempt(_)) {
        write!(text, "\nТекущие рекомендации для запуска {run}").unwrap();
    }
    guidance(&mut text, advice, advice.next_read.as_slice());
    multiline(&text)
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
            if let Some(start) = diagnostics.facts.program_start {
                write!(text, "  programStart={}", serde_json::json!(start)).unwrap();
            }
            if let Some(stopped) = diagnostics.facts.group_stopped {
                write!(text, "  groupStopped={stopped}").unwrap();
            }
            if let Some(next) = &r.next_read {
                write!(text, "  → {}", hint(next)).unwrap();
            }
        }
        PublicEvent::Full(app::Event::Retry {
            node_id,
            attempt_id,
            cursor,
            resume,
        }) => {
            write!(
                text,
                "retry  {node_id}  {attempt_id}  cursor={cursor}  resume={resume}"
            )
            .unwrap();
        }
        PublicEvent::Full(app::Event::Answer { request_id, answer }) => {
            let outcome = match answer {
                app::Answer::Approve => "Одобрено",
                app::Answer::Reject => "Отклонено",
                app::Answer::Text(_) => "Ответ принят",
            };
            write!(text, "answer {request_id} · {outcome}").unwrap();
        }
        PublicEvent::Full(e) => text.push_str(e.label()),
    }
    for (action, id, limit, origin) in r.actions() {
        write!(text, "  {action} {id}").unwrap();
        if let Some(ms) = limit {
            write!(text, "  timeout={}", duration(ms)).unwrap();
        }
        if let Some(retry) = origin {
            write!(text, "  retry={}", serde_json::to_string(retry).unwrap()).unwrap();
        }
    }
    for edition in &r.editions {
        write!(text, "  Редакция {edition}").unwrap();
    }
    for q in r.questions.iter().flatten() {
        write!(text, "  {} {} {}", q.node_id, q.request_id, q.status).unwrap();
        if let Some(version) = &q.revision {
            write!(text, " · {version}").unwrap();
        }
        if let Some(message) = &q.message {
            write!(text, " · {message}").unwrap();
        }
    }
    if let Some(reason) = &r.reason {
        write!(text, "  {reason}").unwrap();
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
