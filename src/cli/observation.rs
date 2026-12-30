use crate::app::{
    self, Operation, RequestKind, WaitReason,
    activity::{Line, Missing, Observation, Observed},
    delivery::{Candidate, Comparison, Resolution, Stage},
    events::{Entry, PublicEvent},
    inspection::{Executor, Inspection},
    view::{Advice, Kind, QuestionView, Summary, independent},
};
use crate::locale::{Locale, tr};
use crate::message::{Message, msg};
use std::fmt::Write;
use unicode_width::UnicodeWidthStr;

pub(super) fn display_control(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

// Marks that reorder a line can pass one text for another. They have no
// width, so they are left out. The rest is replaced where it is printed.
pub(super) fn visible(text: &str) -> impl Iterator<Item = char> {
    text.chars()
        .filter(|c| c.is_control() || !display_control(*c))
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
pub(super) fn table<const N: usize>(
    text: &mut String,
    titles: [String; N],
    rows: Vec<[String; N]>,
) {
    detailed_table(text, titles, rows.into_iter().map(|row| (row, None)), false);
}

pub(super) fn detailed_table<const N: usize>(
    text: &mut String,
    titles: [String; N],
    rows: impl IntoIterator<Item = ([String; N], Option<String>)>,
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
    let mut widths = titles.each_ref().map(|s| s.width());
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
    for (row, note) in std::iter::once(&(titles.clone(), None)).chain(&rows) {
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

pub(super) fn wait_line(locale: &Locale, wait: &WaitReason) -> String {
    let mut line = locale.text(&wait.reason);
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
    visible(text)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}
pub(super) fn safe(text: &str) -> String {
    visible(text)
        .filter(|c| *c == '\n' || !c.is_control())
        .collect()
}
pub(super) fn size(locale: &Locale, bytes: Option<u64>) -> String {
    bytes.map_or_else(|| tr!(locale, "size unknown"), |n| tr!(locale, "{n} B", n))
}

fn duration(locale: &Locale, ms: u64) -> String {
    if ms < 1000 {
        tr!(locale, "{n} ms", n = ms)
    } else if ms.is_multiple_of(1000) {
        tr!(locale, "{n} s", n = ms / 1000)
    } else {
        let seconds = format!("{}.{:03}", ms / 1000, ms % 1000);
        tr!(locale, "{n} s", n = seconds)
    }
}
fn missing(locale: &Locale, value: &Missing) -> String {
    match value {
        Missing::Pending => tr!(locale, "expected"),
        Missing::Empty => tr!(locale, "none"),
        Missing::NotApplicable => tr!(locale, "not applicable"),
        Missing::Unknown { reason } => tr!(locale, "unknown · {reason}", reason),
    }
}
fn observed<T: serde::Serialize>(locale: &Locale, v: &Observed<T>) -> String {
    match v {
        Observed::Missing(m) => missing(locale, m),
        Observed::Known(value) => serde_json::json!(value).to_string(),
    }
}

pub(super) fn args_warning(locale: &Locale) -> String {
    tr!(
        locale,
        "The args parameters may widen the agent's permissions."
    )
}

// Keep the list readable as JSON, including in the Markdown graph.
pub(super) fn agent_args(args: &[String]) -> String {
    let mut text = String::new();
    for c in serde_json::to_string(args).unwrap().chars() {
        // Escape markup, line separators and bidirectional controls in the displayed argv.
        if display_control(c) || matches!(c, '<' | '>' | '&') {
            write!(text, "\\u{:04x}", c as u32).unwrap();
        } else {
            text.push(c);
        }
    }
    text
}

pub(super) fn retry(locale: &Locale, policy: &crate::app::RetryPolicy) -> String {
    if policy.limit == 0 {
        return tr!(locale, "retry is off");
    }
    let causes = serde_json::to_string(&policy.on).unwrap();
    let risk = if policy
        .on
        .iter()
        .any(|c| *c != crate::app::RetryCause::Unstarted)
    {
        tr!(
            locale,
            "After the start external effects and costs may repeat"
        )
    } else {
        tr!(locale, "only before the start")
    };
    let limit = tr!(
        locale,
        "retry up to {n} time" | "retry up to {n} times",
        n = policy.limit
    );
    let delay = tr!(locale, "{n} s", n = policy.delay_ms.unwrap() / 1000);
    format!("{limit} · {delay} · {causes} · {risk}")
}

pub(super) fn agent_details(
    name: &str,
    executor: &str,
    settings: &crate::app::AgentSettings,
) -> String {
    let mut text = agent_name(name, executor);
    append_settings(&mut text, settings);
    text
}

pub(super) fn append_settings(text: &mut String, settings: &crate::app::AgentSettings) {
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

pub(super) fn agent_line(agent: &crate::app::AgentAssignment) -> String {
    agent_details(&agent.name, &agent.executor, &agent.settings)
}

pub(super) fn next_agent(
    locale: &Locale,
    agent: &app::AgentAssignment,
    policy: Option<&app::RetryPolicy>,
) -> String {
    let mut text = tr!(locale, "Next agent  {agent}", agent = agent_line(agent));
    if let Some(policy) = policy {
        write!(text, " · {}", retry(locale, policy)).unwrap();
    }
    if agent
        .settings
        .args
        .as_ref()
        .is_some_and(|args| !args.is_empty())
    {
        write!(text, "\n{}", args_warning(locale)).unwrap();
    }
    text
}

pub(super) fn agent_name(agent: &str, executor: &str) -> String {
    if agent == executor {
        agent.into()
    } else {
        format!("{agent} ({executor})")
    }
}

fn executor(locale: &Locale, v: &Executor) -> String {
    match v {
        Executor::Git { .. } | Executor::Operation(Operation::Local) => "git".into(),
        Executor::Operation(Operation::Command { argv } | Operation::External { argv, .. }) => {
            command_line(argv)
        }
        Executor::Operation(Operation::Agent {
            agent, executor, ..
        }) => agent_name(agent, executor),
        Executor::Operation(Operation::Workflow { workflow }) => workflow.clone(),
        Executor::Operation(Operation::Approval) => tr!(locale, "Owner"),
    }
}
fn observation(locale: &Locale, text: &mut String, a: &Observation, now: Option<u64>) {
    let age = |time: &Observed<u64>| {
        now.zip(time.get()).map_or_else(
            || observed(locale, time),
            |(now, t)| {
                tr!(
                    locale,
                    "{time} ago",
                    time = duration(locale, now.saturating_sub(*t))
                )
            },
        )
    };
    match &a.last_activity {
        Observed::Known(last) => write!(
            text,
            "\n    {}  {}  {}",
            last.kind,
            last.time.as_ref().map(&age).unwrap_or_default(),
            locale.text(&last.line)
        )
        .unwrap(),
        Observed::Missing(m) => {
            let state = missing(locale, m);
            write!(text, "\n    {}", tr!(locale, "Messages  {state}", state)).unwrap();
        }
    }
    if a.last_activity.get().and_then(|l| l.time.as_ref()) != Some(&a.last_output_at) {
        let time = age(&a.last_output_at);
        write!(text, "\n    {}", tr!(locale, "Last output  {time}", time)).unwrap();
    }
    let current = match &a.current {
        Observed::Known(l) => Some(locale.text(&l.line)),
        Observed::Missing(Missing::NotApplicable) => None,
        Observed::Missing(m) => Some(missing(locale, m)),
    };
    if let Some(operation) = current {
        let line = tr!(locale, "Current operation  {operation}", operation);
        write!(text, "\n    {line}").unwrap();
    }
    for s in [&a.notice, &a.gap].into_iter().flatten() {
        write!(text, "\n    {}", locale.text(s)).unwrap();
    }
}

fn guidance(locale: &Locale, text: &mut String, data: &Advice, reads: &[Vec<String>]) {
    if !reads.is_empty() {
        write!(text, "\n\n{}", tr!(locale, "Check first")).unwrap();
        for args in reads {
            write!(text, "\n→ {}", hint(args)).unwrap();
        }
    }
    write!(text, "\n\n{}", locale.text(&data.resolution)).unwrap();
    if let Some(args) = &data.next_step {
        let dir = escaped(&data.workspace);
        write!(
            text,
            "\n{}",
            tr!(locale, "When the owner asks · directory {dir}", dir)
        )
        .unwrap();
        if let Some(t) = &data.target {
            let branch = tr!(locale, "source branch {branch}", branch = &t.branch);
            write!(text, " · {branch}").unwrap();
        }
        write!(text, "\n→ {}", hint(args)).unwrap();
    }
}

pub(super) fn issued(locale: &Locale, count: usize) -> String {
    tr!(
        locale,
        "Actions dispatched {count}, service phases included",
        count
    )
}

pub(super) fn stats(locale: &Locale, c: &Comparison) -> String {
    match (c.files_changed, c.additions, c.deletions, c.binary_files) {
        (Some(files), Some(added), Some(removed), Some(0)) => tr!(
            locale,
            "Files {files} · +{added} −{removed}",
            files,
            added,
            removed
        ),
        (Some(files), Some(added), Some(removed), Some(binary)) => tr!(
            locale,
            "Files {files} · +{added} −{removed} · binary {binary}",
            files,
            added,
            removed,
            binary
        ),
        _ => c.unavailable.as_ref().map_or_else(
            || tr!(locale, "Statistics are pending"),
            |r| {
                tr!(
                    locale,
                    "Statistics are unavailable · {reason}",
                    reason = single_line(r)
                )
            },
        ),
    }
}

pub(super) fn comparison(locale: &Locale, c: &Comparison, sha: &str) -> String {
    let command = c.diff.clone().unwrap_or_else(|| {
        tr!(
            locale,
            "An external diff needs Git with --attr-source support."
        )
    });
    format!(
        "{} → {sha}\n{}\n{command}\n{}",
        c.base_sha,
        tr!(locale, "In directory {dir}", dir = escaped(&c.repository)),
        tr!(
            locale,
            "Local attributes and tool settings can affect an external diff."
        ),
    )
}

pub(super) fn candidate(locale: &Locale, v: &Candidate, limit: usize, details: bool) -> String {
    let state = match v.stage {
        Stage::Preparing => tr!(locale, "In preparation"),
        Stage::Prepared if v.independent => tr!(locale, "The commit is checked"),
        Stage::Prepared => tr!(locale, "Candidate is ready"),
        Stage::Waiting => tr!(locale, "Waiting for a decision"),
        Stage::Rejected => tr!(locale, "Refused"),
        Stage::Included if v.independent => tr!(locale, "Accepted as an independent commit"),
        Stage::Included => tr!(locale, "Included in the run result"),
        Stage::Historical => tr!(locale, "Historical version"),
    };
    let c = &v.comparison;
    let base = format!("{:.8}", c.base_sha);
    let from = if v.independent {
        tr!(locale, "Queue base {base}", base)
    } else {
        tr!(locale, "Accepted base {base}", base)
    };
    let mut text = format!("{state} · {}\n{from}", c.source_branch);
    if let Some(sha) = &v.candidate_sha {
        let sha = format!("{sha:.8}");
        let version = if v.independent {
            tr!(locale, "commit {sha}", sha)
        } else {
            tr!(locale, "candidate {sha}", sha)
        };
        write!(text, " → {version}\n{}", stats(locale, c)).unwrap();
    }
    for (name, state) in &v.checks {
        write!(text, "\n{name} · {state}").unwrap();
    }
    conflict(locale, v, limit, &mut text);
    if details && let Some(sha) = &v.candidate_sha {
        write!(text, "\n{}", comparison(locale, c, sha)).unwrap();
        if v.independent && v.stage == Stage::Included {
            write!(
                text,
                "\n{}",
                save(locale, &format!("git branch NAME {sha}"))
            )
            .unwrap();
        }
    }
    text
}

pub(super) fn conflict(locale: &Locale, v: &Candidate, limit: usize, text: &mut String) {
    if v.resolution != Resolution::None {
        let how = match v.resolution {
            Resolution::None => unreachable!(),
            Resolution::Pending => tr!(locale, "Merge conflict waits for a check"),
            Resolution::Manual => tr!(locale, "Merge conflict resolved by hand"),
            Resolution::Agent => tr!(locale, "Merge conflict resolved by an agent"),
        };
        let files = tr!(locale, "files {n}", n = v.conflicted_files);
        write!(text, "\n{how} · {files}").unwrap();
        for path in v.conflict_paths.iter().take(limit) {
            write!(text, "\n{}", escaped(path)).unwrap();
        }
        if v.conflicted_files > limit {
            let more = tr!(locale, "… {n} more", n = v.conflicted_files - limit);
            write!(text, "\n{more}").unwrap();
        }
    }
}

pub(super) fn save(locale: &Locale, command: &str) -> String {
    tr!(
        locale,
        "Save it before clean, or the result may be lost · {command}",
        command
    )
}

// Each independent job has a result of its own. The series says nothing of it.
fn separate(locale: &Locale, data: &Summary) -> String {
    let rows = independent(&data.jobs).filter_map(|(job, v)| {
        let sha = v.candidate_sha.as_ref()?;
        Some(format!(
            "{job} · {} · {:.8} → {sha:.8}\n{}\n{}",
            tr!(locale, "Independent commit"),
            v.comparison.base_sha,
            stats(locale, &v.comparison),
            save(locale, &format!("git branch NAME {sha}"))
        ))
    });
    rows.collect::<Vec<_>>().join("\n\n")
}
pub(super) fn series(locale: &Locale, data: &Summary) -> String {
    let Some(result) = &data.git_result else {
        return String::new();
    };
    let c = &result.comparison;
    let Some(sha) = &result.result_sha else {
        return tr!(
            locale,
            "Series · {branch} · base {base} · nothing accepted yet",
            branch = &c.source_branch,
            base = &c.base_sha
        );
    };
    let kind = if result.complete {
        tr!(locale, "Series · complete")
    } else if result.partial {
        tr!(locale, "Series · partial result")
    } else {
        tr!(locale, "Series · intermediate result")
    };
    let mut text = format!(
        "{kind} · {} · {:.8} → {sha:.8}\n{}\n{}",
        c.source_branch,
        c.base_sha,
        stats(locale, c),
        comparison(locale, c, sha)
    );
    if let Some(warning) = &result.branch_warning {
        write!(text, "\n{}", locale.text(warning)).unwrap();
    }
    if let (Some(save), Some(apply)) = (&result.save, &result.apply) {
        for line in [
            self::save(locale, save),
            tr!(
                locale,
                "Check again · {command}",
                command = "git branch --show-current · git rev-parse HEAD · git status --short"
            ),
            tr!(
                locale,
                "On the chosen clean branch · {command}",
                command = apply
            ),
            tr!(
                locale,
                "If they have diverged, save the result branch and check the merge with the new base separately."
            ),
        ] {
            write!(text, "\n{line}").unwrap();
        }
    }
    text
}
fn scope(locale: &Locale, advice: &Advice, workflow: &str) -> String {
    match advice.queue_workspace {
        Some(app::QueueWorkspace::Local) => tr!(locale, "local queue"),
        Some(app::QueueWorkspace::Git) => tr!(locale, "Git queue"),
        None => escaped(workflow),
    }
}

fn activity(locale: &Locale, text: &mut String, data: &Summary) {
    table(
        text,
        [
            tr!(locale, "Step"),
            tr!(locale, "Dispatch"),
            tr!(locale, "Executor"),
            tr!(locale, "Phase"),
            tr!(locale, "State"),
        ],
        data.executors
            .iter()
            .map(|a| {
                let id = &a.address;
                [
                    id.node_id.clone(),
                    id.attempt_id.clone(),
                    match &a.executor {
                        app::view::Executor::Git => "git".into(),
                        app::view::Executor::Command { program }
                        | app::view::Executor::External { program } => program.clone(),
                        app::view::Executor::Agent { agent, executor } => {
                            agent_name(agent, executor)
                        }
                    },
                    id.phase.map_or_else(|| "—".into(), |p| format!("{p:?}")),
                    id.state.clone(),
                ]
            })
            .collect(),
    );

    for a in &data.executors {
        if let Some(obs) = &a.activity {
            let mark = match &obs.last_activity {
                Observed::Known(m) => format!("{} · {}", m.kind, observed(locale, &m.time)),
                Observed::Missing(m) => missing(locale, m),
            };
            let line = tr!(
                locale,
                "{step} · activity {mark}",
                step = &a.address.node_id,
                mark
            );
            write!(text, "\n  {line}").unwrap();
            if let Some(gap) = &obs.gap {
                write!(text, " · {}", escaped(&locale.text(gap))).unwrap();
            }
        }
    }

    let mut waits: Vec<[String; 2]> = Vec::new();
    for id in &data.wait_order {
        let mut reasons = data.waits[id]
            .iter()
            .filter_map(|w| match w.kind {
                app::WaitKind::Pause | app::WaitKind::NoDriver => None,
                app::WaitKind::Barrier => Some(locale.text(&w.reason)),
                app::WaitKind::Dependency => w
                    .node_id
                    .as_ref()
                    .map(|id| tr!(locale, "waits for {id}", id)),
                _ => Some(wait_line(locale, w)),
            })
            .collect::<Vec<_>>()
            .join(", ");
        if reasons.is_empty() {
            reasons = tr!(locale, "waits for dispatch");
        }
        if let Some([paths, last]) = waits.last_mut()
            && *last == reasons
        {
            write!(paths, ", {id}").unwrap();
        } else {
            waits.push([id.clone(), reasons]);
        }
    }
    table(text, [tr!(locale, "Waiting"), tr!(locale, "Reason")], waits);
}

pub(super) fn queue(locale: &Locale, data: &app::view::QueueView) -> String {
    let mut text = format!(
        "{} · {} · {}",
        scope(locale, &data.advice, ""),
        tr!(locale, "version {n}", n = data.revision),
        data.state.label()
    );
    if let Some(run) = &data.run_id {
        let line = if data.state == app::view::RunState::Queued {
            tr!(locale, "Run {run} · not started yet", run)
        } else if data.active {
            tr!(locale, "Run {run} · started", run)
        } else {
            tr!(locale, "Run {run} · closed", run)
        };
        write!(text, "\n{line}").unwrap();
    }
    if data.jobs.is_empty() && data.state == app::view::RunState::Cancelled {
        write!(text, "\n{}", tr!(locale, "The queue is empty")).unwrap();
    }
    let state = |job: &app::view::Job| {
        let p = &job.progress;
        let mut value = match p.kind {
            Kind::NeedsAttention if p.request_id.is_some() => tr!(locale, "Question"),
            Kind::NeedsAttention => tr!(locale, "Attention"),
            Kind::Waiting => tr!(locale, "Waits"),
            Kind::Failed => tr!(locale, "Error"),
            Kind::Running => tr!(locale, "In progress"),
            Kind::Completed => tr!(locale, "Done"),
            Kind::Paused => tr!(locale, "Pause"),
            Kind::Cancelled => tr!(locale, "Cancelled"),
        };
        if let Some(id) = &p.node_id {
            write!(value, " · {id}").unwrap();
        }
        value
    };
    table(
        &mut text,
        [
            "ID".into(),
            tr!(locale, "Source / key"),
            tr!(locale, "Workflow"),
            tr!(locale, "Priority"),
            tr!(locale, "Gen."),
            tr!(locale, "After"),
            tr!(locale, "State"),
        ],
        data.jobs
            .iter()
            .map(|job| {
                [
                    job.job_id.clone(),
                    job.source.as_ref().map_or_else(
                        || tr!(locale, "manual"),
                        |s| format!("{}/{}", s.name, s.key),
                    ),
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
        [
            tr!(locale, "Audit"),
            tr!(locale, "Workflow"),
            tr!(locale, "Group"),
            tr!(locale, "State"),
        ],
        data.audits
            .iter()
            .map(|a| {
                [
                    a.job_id.clone(),
                    a.workflow.clone(),
                    a.group
                        .iter()
                        .flatten()
                        .map(String::as_str)
                        .collect::<Vec<_>>()
                        .join(", "),
                    state(a),
                ]
            })
            .collect(),
    );
    if !data.order.is_empty() {
        let order = data.order.join(" → ");
        write!(
            text,
            "\n\n{}",
            tr!(locale, "Accepted in order  {order}", order)
        )
        .unwrap();
    }
    let jobs: Vec<_> = independent(&data.jobs).map(|(job, _)| job).collect();
    if !jobs.is_empty() {
        let jobs = tr!(
            locale,
            "Accepted independently  {jobs}",
            jobs = jobs.join(", ")
        );
        write!(text, "\n\n{jobs}").unwrap();
    }
    guidance(
        locale,
        &mut text,
        &data.advice,
        data.advice.next_read.as_slice(),
    );
    safe(&text)
}

pub(super) fn summary(locale: &Locale, data: &Summary, full: bool) -> String {
    let c = &data.counts;
    let run = data.run_id.as_deref().unwrap_or("—");
    let mut text = format!(
        "{} · {} · {}",
        tr!(locale, "Run {run}", run),
        scope(locale, &data.advice, &data.workflow),
        headline(data.state)
    );
    write!(
        text,
        "\n{} · {} · {}",
        tr!(locale, "Mode {mode}", mode = data.mode.label()),
        if data.live {
            tr!(locale, "driver active")
        } else {
            tr!(locale, "no driver")
        },
        tr!(locale, "questions {n}", n = c.requests)
    )
    .unwrap();
    if let Some(status) = data.control_status() {
        write!(text, "\n{}", locale.text(&status)).unwrap();
        for path in data.admitted() {
            write!(text, "  {}", escaped(path)).unwrap();
        }
    }
    if data.state == app::view::RunState::Cancelled {
        write!(text, "\nap clean --run {run}").unwrap();
    }
    let steps = &c.steps;
    if steps.total == 0 {
        write!(text, "\n{}", tr!(locale, "No steps")).unwrap();
    } else {
        let ready = tr!(
            locale,
            "Done {ready} of {total}",
            ready = steps.ready(),
            total = steps.total
        );
        write!(text, "\n{ready}").unwrap();
        if full || steps.skipped != 0 {
            let succeeded = tr!(locale, "succeeded {n}", n = steps.succeeded);
            write!(text, " · {succeeded}").unwrap();
        }
        let skipped = tr!(locale, "skipped {n}", n = steps.skipped);
        write!(text, " · {skipped}").unwrap();
    }
    if c.active > 0 || full {
        write!(
            text,
            " · {} · {}",
            tr!(locale, "active dispatches {n}", n = c.active),
            tr!(locale, "waiting {n}", n = c.waiting)
        )
        .unwrap();
    }
    if data.state == app::view::RunState::Cancelled
        && let Some(reason) = &data.progress.reason
    {
        write!(text, "\n{}", locale.text(reason)).unwrap();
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
            tr!(locale, "Owner decision")
        } else {
            p.reason
                .as_ref()
                .map(|r| locale.text(r))
                .unwrap_or_default()
        };
        if let Some(id) = data.unknown.get(path)
            && Some(id) == p.attempt_id.as_ref()
        {
            write!(why, " · {}", tr!(locale, "effect unknown")).unwrap();
        }
        if p.kind == Kind::Failed {
            why.insert_str(0, "✗ Failed · ");
        }
        if let Some(a) = item
            .repair_limit
            .as_ref()
            .and_then(|l| l.rejected_attempt_id.as_deref())
        {
            let rejected = tr!(locale, "rejected version {attempt}", attempt = a);
            write!(why, " · {rejected}").unwrap();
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
            tr!(locale, "Address"),
            tr!(locale, "Needs attention"),
            tr!(locale, "Question"),
            tr!(locale, "Attempt"),
            tr!(locale, "Outcome"),
            tr!(locale, "Code"),
        ],
        issues,
    );
    if full || c.active > 0 {
        activity(locale, &mut text, data);
    }
    if full || data.state != app::view::RunState::Succeeded {
        guidance(locale, &mut text, &data.advice, &reads);
    }
    for (path, id) in &data.unknown {
        if !data
            .attention
            .iter()
            .any(|p| p.progress.attempt_id.as_ref() == Some(id))
        {
            let line = tr!(
                locale,
                "Unknown effect · {path} · {attempt}",
                path,
                attempt = id
            );
            write!(text, "\n{line}").unwrap();
        }
    }
    for (q, r) in data.approved_replacements.iter().flatten() {
        let line = tr!(
            locale,
            "Withdrawal {request} approved · {job} · generation {generation}",
            request = q,
            job = &r.job_id,
            generation = r.generation
        );
        write!(text, "\n{line}").unwrap();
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
            file.job_id,
            file.label(),
            file.version,
            file.sha256
        )
        .unwrap();
        if let Some(path) = &file.path {
            write!(text, "\n  {}", escaped(path)).unwrap();
        }
    }
    if data.git_result.is_some() {
        write!(text, "\n\n{}", series(locale, data)).unwrap();
    }
    let separate = separate(locale, data);
    if !separate.is_empty() {
        write!(text, "\n\n{separate}").unwrap();
    }
    if full {
        if data.advice.next_step.is_none() {
            let dir = escaped(&data.advice.workspace);
            write!(text, "\n\n{}", tr!(locale, "Directory {dir}", dir)).unwrap();
            if let Some(t) = &data.advice.target {
                let branch = tr!(locale, "Branch {branch}", branch = &t.branch);
                write!(text, "\n{branch} · {}", t.base).unwrap();
            }
        }
        if let Some(build) = &data.build {
            let build = tr!(locale, "Build v{version}", version = &build.version);
            write!(text, "\n{build}").unwrap();
        }
        let time = match &data.duration_ms {
            Observed::Known(t) => duration(locale, *t),
            Observed::Missing(m) => missing(locale, m),
        };
        write!(
            text,
            " · {}",
            tr!(
                locale,
                "time {time} · plan nodes {nodes} · succeeded {succeeded}",
                time,
                nodes = c.nodes,
                succeeded = c.succeeded
            )
        )
        .unwrap();
    }
    let separator = if !full
        && data.state == app::view::RunState::Succeeded
        && data.artifacts.is_empty()
        && data.git_result.is_none()
        && separate.is_empty()
        && data.notifications.is_empty()
    {
        " · "
    } else {
        "\n"
    };
    write!(text, "{separator}{}", issued(locale, c.attempts)).unwrap();
    if full && data.run_id.is_some() {
        let history = tr!(
            locale,
            "History → {command}",
            command = format!("autopilot events --run {run} --timeline")
        );
        write!(text, "\n{history}").unwrap();
    }
    multiline(&text)
}

pub(super) fn inbox(locale: &Locale, items: &[app::view::InboxItem], run: &str) -> String {
    if items.is_empty() {
        return tr!(locale, "Run {run} · no open requests", run);
    }
    let mut text = tr!(
        locale,
        "Run {run} · open requests {n}",
        run,
        n = items.len()
    );
    for q in items {
        write!(text, "\n\n{}  {}  {}  ", q.request_id, q.job_id, q.node_id).unwrap();
        match &q.kind {
            RequestKind::Question => text.push_str(&tr!(locale, "Question")),
            RequestKind::Approval {
                subject,
                revision,
                retry,
            } => {
                text.push_str(&if *retry {
                    tr!(locale, "Retry approval")
                } else {
                    tr!(locale, "Approval")
                });
                for line in matter(locale, subject, revision) {
                    write!(text, "\n  {line}").unwrap();
                }
            }
        }
        write!(text, "\n→ ap show {} --run {run}", q.request_id).unwrap();
    }
    safe(&text)
}

fn matter(locale: &Locale, subject: &str, revision: &str) -> [String; 2] {
    [
        tr!(locale, "Subject  {subject}", subject = escaped(subject)),
        tr!(locale, "Version  {version}", version = escaped(revision)),
    ]
}

pub(super) fn confirm_args(
    p: &app::control::RetryProposal,
    id: &str,
    selected: usize,
) -> Vec<String> {
    let mut args = vec![
        "retry".into(),
        "--run".into(),
        id.into(),
        "--confirm".into(),
        p.session_choices[selected].confirmation.clone(),
    ];
    if p.node_id.starts_with('-') {
        args.push("--".into());
    }
    args.push(p.node_id.clone());
    args
}

fn session_label(locale: &Locale, mode: app::SessionMode) -> String {
    match mode {
        app::SessionMode::Continue => tr!(locale, "Continue session"),
        app::SessionMode::New => tr!(locale, "New session"),
    }
}

pub(super) fn choices(locale: &Locale, p: &app::control::RetryProposal, selected: usize) -> String {
    p.session_choices
        .iter()
        .enumerate()
        .map(|(i, choice)| {
            let marker = if i == selected { "▶" } else { " " };
            format!("{marker} {}  {}", i + 1, session_label(locale, choice.mode))
        })
        .collect::<Vec<_>>()
        .join("    ")
}

pub(super) fn retry_commands(locale: &Locale, p: &app::control::RetryProposal, id: &str) -> String {
    let mut text = proposal(locale, p, id);
    for (i, choice) in p.session_choices.iter().enumerate() {
        let label = session_label(locale, choice.mode);
        let command = hint(&confirm_args(p, id, i));
        write!(text, "\n{label} → {command}").unwrap();
    }
    text
}

pub(super) fn proposal(locale: &Locale, p: &app::control::RetryProposal, id: &str) -> String {
    let mut text = tr!(
        locale,
        "Run {run} · {mode} · version {version}",
        run = id,
        mode = p.mode.label(),
        version = p.cursor
    );
    let step = tr!(
        locale,
        "Step {step} · {executor} · attempt {attempt}",
        step = &p.node_id,
        executor = agent_name(&p.agent, &p.executor),
        attempt = &p.attempt_id
    );
    write!(text, "\n{step}\n{}", locale.text(&p.reason)).unwrap();
    write!(
        text,
        "\n{}",
        next_agent(
            locale,
            &p.next_agent,
            p.next_retry.as_ref().or(p.retry.as_ref())
        )
    )
    .unwrap();
    for (name, version) in &p.versions {
        let input = tr!(locale, "Input {name} · version {version}", name, version);
        write!(text, "\n{input}").unwrap();
    }
    let check = tr!(locale, "Check → {command}", command = hint(&p.next_read));
    write!(text, "\n{}\n{check}", locale.text(&p.resolution)).unwrap();
    safe(&text)
}

pub(super) fn question(locale: &Locale, view: &QuestionView) -> String {
    let q = &view.request;
    let mut text = format!(
        "{} · {} · {}\n\n{}",
        tr!(locale, "Request {id}", id = &q.request_id),
        q.job_id,
        q.node_id,
        multiline(&locale.text(&q.message))
    );
    if let RequestKind::Approval {
        subject,
        revision,
        retry,
    } = &q.kind
    {
        text.push('\n');
        for line in matter(locale, subject, revision) {
            write!(text, "\n{line}").unwrap();
        }
        let consequence = if *retry {
            tr!(
                locale,
                "Check the external effects before deciding. Approval allows one retry of the action."
            )
        } else if q.replacement.is_some() {
            tr!(
                locale,
                "Approval allows the assignment to be withdrawn. Repeat add --replace before resume."
            )
        } else {
            tr!(
                locale,
                "Approval lets the work go on with this version. A rejection holds the dependent steps."
            )
        };
        write!(text, "\n{consequence}").unwrap();
    }
    if let Some(a) = &q.attempt_id {
        write!(text, "\n{}", tr!(locale, "Attempt  {id}", id = a)).unwrap();
    }
    if let Some(d) = &view.delivery {
        write!(text, "\n\n{}", candidate(locale, d, usize::MAX, true)).unwrap();
    }
    for (port, m) in &q.inputs {
        write!(text, "\n\n{port} · {} v{}", m.source, m.version).unwrap();
        if let Some(a) = &m.attempt_id {
            write!(text, " · {a}").unwrap();
        }
        if let Some(hash) = &m.artifact {
            write!(text, " · SHA-256 {hash}").unwrap();
        }
        if port == "question" && m.value == q.message.english() {
            write!(text, " · {}", tr!(locale, "text above")).unwrap();
        } else if let Some(value) = m.value.as_str() {
            write!(text, "\n{}", multiline(value)).unwrap();
        } else {
            write!(text, "\n{}", m.value).unwrap();
        }
    }
    write!(
        text,
        "\n\n{} · {}",
        tr!(locale, "Directory {dir}", dir = escaped(&q.workspace)),
        tr!(locale, "other questions {n}", n = view.remaining_requests)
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

fn reason<M>(status: &app::Status<M>) -> Option<&Message> {
    match status {
        app::Status::Failed { reason }
        | app::Status::Blocked { reason }
        | app::Status::Held { reason }
        | app::Status::Skipped { reason } => Some(reason),
        _ => None,
    }
}

pub(super) fn inspect(locale: &Locale, data: &Inspection, run: &str) -> String {
    let mut text = String::new();
    let advice = match data {
        Inspection::Nodes(d) => {
            let address = d.node_id.as_ref().unwrap_or(&d.job_id);
            let title = if d.node_id.is_some() {
                tr!(locale, "Step {id}", id = address)
            } else if d.advice.queue_workspace.is_none() {
                tr!(locale, "Run {run}", run = address)
            } else {
                tr!(locale, "Job {id}", id = address)
            };
            write!(text, "{title}   {}", d.result.label().to_uppercase()).unwrap();
            if let Some(reason) = reason(&d.result) {
                write!(text, "\n{}", locale.text(reason)).unwrap();
            }
            if let Some(n) = d.generation {
                let generation = tr!(locale, "generation {n}", n);
                write!(text, "\n{} · {generation}", d.job_id).unwrap();
            }
            if let app::Status::Succeeded { outputs } = &d.result {
                for (port, m) in outputs {
                    write!(text, "\n{port} · {} v{} = {}", m.source, m.version, m.value).unwrap();
                }
            }
            if let Some(v) = &d.delivery {
                write!(text, "\n{}", candidate(locale, v, usize::MAX, true)).unwrap();
            }
            for file in &d.artifacts {
                write!(
                    text,
                    "\n{} · {}  {}  {}  SHA-256 {}",
                    tr!(locale, "Until clean"),
                    file.label(),
                    escaped(file.path.as_deref().unwrap_or("—")),
                    size(locale, file.size_bytes),
                    file.sha256
                )
                .unwrap();
            }
            if d.node_id.is_none() {
                table(
                    &mut text,
                    [
                        tr!(locale, "Step"),
                        tr!(locale, "State"),
                        tr!(locale, "Operation"),
                        tr!(locale, "Attempts"),
                    ],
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
                    if let Some(agent) = &n.next_agent {
                        let line = next_agent(
                            locale,
                            agent,
                            n.next_retry.as_ref().or(n.planned.planned_agent_retry()),
                        );
                        write!(text, "\n{id} · ").unwrap();
                        if !n.attempt_ids.is_empty() {
                            write!(text, "{} → ", executor(locale, &n.executor)).unwrap();
                        }
                        text.push_str(&line);
                    }
                    continue;
                }
                if collision {
                    write!(
                        text,
                        "\n\n{}   {}",
                        tr!(locale, "Step {id}", id),
                        n.state.label().to_uppercase()
                    )
                    .unwrap();
                    if let Some(reason) = reason(&n.state) {
                        write!(text, "\n{}", locale.text(reason)).unwrap();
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
                    let line = tr!(
                        locale,
                        "Checks of {author} · repairs {used} of {limit}",
                        author = &review.author,
                        used = review.used,
                        limit = review.max_repairs
                    );
                    write!(text, "\n{line}").unwrap();
                    for (check, v) in &review.verdicts {
                        write!(text, "\n  {check} · {}", v.output).unwrap();
                        if let Some(version) = v.version {
                            write!(text, " v{version}").unwrap();
                        }
                        let verdict = serde_json::json!(v.accepted);
                        write!(text, " · {}", tr!(locale, "verdict {verdict}", verdict)).unwrap();
                    }
                    if let Some(app::Turn::Repair { repair, .. }) = &review.repair {
                        for f in repair {
                            write!(text, "\n  {} → {} · {}", f.node_id, f.attempt_id, f.message)
                                .unwrap();
                        }
                    }
                }
                for wait in &n.waits {
                    let reason = wait_line(locale, wait);
                    write!(text, "\n{}", tr!(locale, "Waiting  {reason}", reason)).unwrap();
                }
                if let Some(group) = &n.planned.foreach {
                    match &group.members {
                        Some(members) => write!(
                            text,
                            "\nforeach {} as {} [{}]",
                            group.from,
                            group.item,
                            members.join(", ")
                        )
                        .unwrap(),
                        None => write!(text, "\nforeach {} as {} · × N", group.from, group.item)
                            .unwrap(),
                    }
                }
                write!(
                    text,
                    "\n{} · {}",
                    n.operation,
                    issued(locale, n.attempt_ids.len())
                )
                .unwrap();
                if let Some(pkg) = &n.package {
                    write!(
                        text,
                        "\n{}",
                        package_line(
                            locale,
                            &pkg.name,
                            &pkg.commit,
                            &pkg.sha256,
                            pkg.rev.as_deref()
                        )
                    )
                    .unwrap();
                }
                if let Some(last) = n.attempt_ids.last() {
                    let attempts = n.attempt_ids.join(", ");
                    write!(
                        text,
                        "\n{}\n{}",
                        tr!(locale, "Attempts  {attempts}", attempts),
                        tr!(
                            locale,
                            "Executor of the last dispatch {attempt}    {executor}",
                            attempt = last,
                            executor = executor(locale, &n.executor)
                        )
                    )
                    .unwrap();
                    let args = app::view::attempt_args(run, last);
                    if d.advice.next_read.as_ref() != Some(&args) {
                        let history = tr!(
                            locale,
                            "History of the last dispatch → {command}",
                            command = hint(&args)
                        );
                        write!(text, "\n{history}").unwrap();
                    }
                } else {
                    let executor = executor(locale, &n.executor);
                    write!(text, "\n{}", tr!(locale, "Planned    {executor}", executor)).unwrap();
                }
                if let Some(agent) = &n.next_agent {
                    write!(
                        text,
                        "\n{}",
                        next_agent(
                            locale,
                            agent,
                            n.next_retry.as_ref().or(n.planned.planned_agent_retry())
                        )
                    )
                    .unwrap();
                }
                if let Some(site) = &n.site {
                    let dir = escaped(&site.workspace);
                    write!(text, "\n{}", tr!(locale, "Attempt directory  {dir}", dir)).unwrap();
                }
                if let Some(p) = &n.problem {
                    if reason(&n.state).is_none() {
                        write!(text, "\n  {}  {}", p.attempt_id, locale.text(&p.line)).unwrap();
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
                executor(locale, &d.executor)
            )
            .unwrap();
            for (key, v) in [
                ("exitCode", observed(locale, &d.exit_code)),
                ("outcome", observed(locale, &d.outcome)),
                ("decision", observed(locale, &d.decision)),
            ] {
                writeln!(text, "{key}  {v}").unwrap();
            }
            if let Some(v) = &d.delivery {
                writeln!(text, "{}", candidate(locale, v, usize::MAX, true)).unwrap();
            }
            macro_rules! fields {($($key:literal=>$v:expr),*)=>{$(if let Some(v)=&$v{writeln!(text,"{}  {}",$key,serde_json::json!(v)).unwrap();})*};}
            fields!("package"=>d.package,"reuse"=>d.diagnostics.as_ref().and_then(|v| v.facts.reuse.as_ref()));
            fields!("workflow"=>Some(&d.workflow),"generation"=>a.generation,"operation"=>Some(&a.operation),"phase"=>a.phase,"site"=>a.site,"timeoutMs"=>a.timeout_ms,"stopReason"=>a.stop_reason,"programStart"=>a.program_start,"groupStopped"=>a.group_stopped,"resultKnown"=>a.result_known,"requestedSession"=>d.requested_session,"requestedOutputs"=>Some(&d.requested_outputs),"issuedAt"=>Some(a.issued_at),"reason"=>Some(&d.reason),"retry"=>d.retry,"retryCause"=>d.retry_cause,"retryBlock"=>d.retry_block,"previousAttemptId"=>d.previous_attempt_id,"previousOutcome"=>d.previous_outcome,"previousDecision"=>d.previous_decision,"response"=>d.response,"needs"=>Some(&d.needs),"resources"=>Some(&d.resources),"inputs"=>Some(&d.inputs),"turn"=>Some(&d.turn),"recovery"=>d.recovery,"problem"=>d.problem,"recordedAt"=>d.recorded_at,"nextAttemptId"=>d.next_attempt_id);
            if let Executor::Operation(Operation::Agent { task, .. }) = &d.executor {
                writeln!(text, "{}", serde_json::json!(task)).unwrap();
            }
            for (key, v) in [
                ("session", observed(locale, &d.session)),
                ("finishedAt", observed(locale, &a.finished_at)),
                ("durationMs", observed(locale, &d.duration_ms)),
                ("when", observed(locale, &d.when)),
            ] {
                writeln!(text, "{key}  {v}").unwrap();
            }
            if let Some(act) = &d.activity {
                observation(locale, &mut text, act, a.observed_at);
            }
            &d.advice
        }
    };
    if matches!(data, Inspection::Attempt(_)) {
        let advice = tr!(locale, "Current advice for run {run}", run);
        write!(text, "\n{advice}").unwrap();
    }
    guidance(locale, &mut text, advice, advice.next_read.as_slice());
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
    let inspect = format!("ap inspect --run {run} --attempt {id} --json");
    let events = format!("ap events --run {run} --attempt {id} --json");
    row.line = Message::joined(
        "\n",
        [
            std::mem::take(&mut row.line),
            msg!("The reason in JSON — {command}", command = inspect),
            msg!("Full events may contain sensitive data and neighbouring actions."),
            events.into(),
        ],
    );
}
pub(super) fn line(locale: &Locale, v: &Line) -> String {
    let mut text = String::new();
    if v.historical == Some(true) {
        text.push_str(&tr!(locale, "Attempt history"));
        text.push_str("  ");
    }
    if let Some(t) = &v.time {
        write!(text, "{}  ", observed(locale, t)).unwrap();
    }
    write!(text, "{}  {}", v.attempt_id, v.kind).unwrap();
    if let Some(call) = &v.call_id {
        write!(text, "  {call}").unwrap();
    }
    if let Some(ok) = v.success {
        write!(text, "  success={ok}").unwrap();
    }
    if v.clock_skew == Some(true) {
        write!(text, "  {}", tr!(locale, "clock skew")).unwrap();
    }
    if v.order.as_deref() == Some("unknown") {
        write!(text, "  {}", tr!(locale, "overall order unknown")).unwrap();
    }
    if v.source.as_deref() == Some("diagnostics") {
        write!(text, "  {}", tr!(locale, "from diagnostics")).unwrap();
    }
    write!(text, "  {}", locale.text(&v.line)).unwrap();
    if let Some(ids) = &v.attempt_ids {
        write!(text, "  ·  {}", ids[1..].join(", ")).unwrap();
    }
    safe(&text)
}

pub(super) fn event(locale: &Locale, entry: &Entry) -> String {
    let r = match entry {
        Entry::Activity(l) => return line(locale, l),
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
            if let Some(policy) = &diagnostics.facts.reuse {
                write!(text, "  reuse={}", serde_json::json!(policy)).unwrap();
            }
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
        PublicEvent::Full(app::Event::Switch { rule }) => {
            write!(
                text,
                "switch  scope={}  change={}",
                serde_json::json!(rule.scope),
                serde_json::json!(rule.change)
            )
            .unwrap();
            if let Some(member) = &rule.member {
                write!(text, "  member={}", serde_json::json!(member)).unwrap();
            }
        }
        PublicEvent::Full(app::Event::Retry {
            node_id,
            attempt_id,
            cursor,
            session_mode,
            resume,
        }) => {
            write!(
                text,
                "retry  {node_id}  {attempt_id}  cursor={cursor}  resume={resume}  sessionMode={}",
                serde_json::json!(session_mode).as_str().unwrap()
            )
            .unwrap();
        }
        PublicEvent::Full(app::Event::Answer { request_id, answer }) => {
            let outcome = match answer {
                app::Answer::Approve => tr!(locale, "Approved"),
                app::Answer::Reject => tr!(locale, "Rejected"),
                app::Answer::Text(_) => tr!(locale, "Answer accepted"),
            };
            write!(text, "answer {request_id} · {outcome}").unwrap();
        }
        PublicEvent::Full(e) => text.push_str(e.label()),
    }
    for action in r.actions() {
        write!(text, "  {} {}", action.kind, action.attempt_id).unwrap();
        if let Some(Operation::Agent {
            agent, executor, ..
        }) = action.operation
        {
            write!(text, "  {}", agent_name(agent, executor)).unwrap();
        }
        if let Some(policy) = action.reuse {
            write!(text, "  reuse={}", serde_json::json!(policy)).unwrap();
        }
        if let Some(ms) = action.timeout_ms {
            write!(text, "  timeout={}", duration(locale, ms)).unwrap();
        }
        if let Some(retry) = action.retry {
            write!(text, "  retry={}", serde_json::to_string(retry).unwrap()).unwrap();
        }
    }
    for edition in &r.editions {
        write!(text, "  {}", tr!(locale, "Version {edition}", edition)).unwrap();
    }
    for q in r.questions.iter().flatten() {
        write!(text, "  {} {} {}", q.node_id, q.request_id, q.status).unwrap();
        if let Some(version) = &q.revision {
            write!(text, " · {version}").unwrap();
        }
        if let Some(message) = &q.message {
            write!(text, " · {}", locale.text(message)).unwrap();
        }
    }
    if let Some(reason) = &r.reason {
        write!(text, "  {}", locale.text(reason)).unwrap();
    }
    if let Some(notice) = &r.notice {
        write!(text, "  {}", locale.text(notice)).unwrap();
    }
    safe(&text)
}

pub(super) fn package_line(
    locale: &Locale,
    name: &str,
    commit: &str,
    sha256: &str,
    rev: Option<&str>,
) -> String {
    let mut line = tr!(
        locale,
        "Package {name}  ·  commit {commit}  ·  SHA-256 {sha256}",
        name,
        commit,
        sha256
    );
    if let Some(rev) = rev {
        write!(line, "  ·  rev {rev}").unwrap();
    }
    line
}

pub(super) fn command_line(argv: &[String]) -> String {
    if argv.iter().any(|arg| arg.contains(char::is_control)) {
        return format!("{argv:?}");
    }

    shlex::try_join(argv.iter().map(String::as_str)).unwrap()
}
