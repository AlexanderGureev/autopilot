use std::fmt::Write;

use serde_json::Value;
use unicode_width::UnicodeWidthStr;

use super::{
    command_line,
    observation::{agent_name, package_line, single_line},
};
use crate::app::{AgentTask, Condition, Map, Names, Operation, Phase, Plan, Queue, Resolved};
use crate::locale::{Locale, tr};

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

pub(super) fn literal(locale: &Locale, value: &Value) -> String {
    match value {
        Value::Array(items) => tr!(
            locale,
            "a list of {n} item" | "a list of {n} items",
            n = items.len()
        ),
        Value::Object(fields) => tr!(
            locale,
            "an object of {n} field" | "an object of {n} fields",
            n = fields.len()
        ),
        Value::String(text) => tr!(locale, "“{text}”", text = brief(text)),
        _ => value.to_string(),
    }
}

fn task(locale: &Locale, queue: &Queue, index: usize) -> String {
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
        None => tr!(locale, "manual job"),
    };
    let deps = queue.dependencies(job).expect("compiled dependencies");
    let after = if deps.is_empty() {
        tr!(locale, "none")
    } else {
        names(&deps)
    };

    format!(
        "{}  ·  {origin}  ·  {}  ·  {}  ·  {}",
        job.job_id,
        job.workflow,
        tr!(locale, "priority {n}", n = index + 1),
        tr!(locale, "dependencies {after}", after)
    )
}

pub(super) fn args_warning(locale: &Locale) -> String {
    tr!(
        locale,
        "The args parameters may widen the agent's permissions."
    )
}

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
        if super::observation::display_control(c) || matches!(c, '<' | '>' | '&') {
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

// How deliveries are accepted and where audits stop the next ones.
pub(super) fn acceptance(locale: &Locale, q: &Queue) -> Vec<String> {
    let mut lines = Vec::new();
    for (integrated, accepted, rule) in [
        (
            true,
            tr!(locale, "Acceptance into the run result"),
            tr!(locale, "one commit at a time, ready jobs by priority"),
        ),
        (
            false,
            tr!(locale, "Independent acceptance"),
            tr!(
                locale,
                "a commit of its own from the queue base, without waiting for the series"
            ),
        ),
    ] {
        let jobs = q.owners().map(|(id, _, _)| id.as_str());
        let jobs: Vec<_> = jobs
            .filter(|id| {
                q.chains
                    .get(*id)
                    .is_some_and(|c| c.candidate.is_some() == integrated)
            })
            .collect();
        if !jobs.is_empty() {
            lines.push(format!("{accepted}  ·  {rule}  ·  {}", jobs.join(", ")));
        }
    }
    for (id, audit) in &q.audits {
        lines.push(tr!(
            locale,
            "Audit barrier {id}  ·  {workflow} after {group}",
            id,
            workflow = &audit.workflow,
            group = names(&audit.group)
        ));
    }
    lines
}

fn header(locale: &Locale, plan: &Plan) -> String {
    let mut text = match &plan.queue {
        Some(q) => tr!(
            locale,
            "Queue plan  ·  {place}  ·  jobs {jobs}  ·  version {version}",
            place = q.label(),
            jobs = q.jobs.len(),
            version = q.revision
        ),
        None => tr!(
            locale,
            "Plan {workflow}  ·  job {job}",
            workflow = format!("{}@{}", plan.workflow, plan.version),
            job = &plan.job_id
        ),
    };
    writeln!(text, "  ·  maxParallel = {}", plan.execution.max_parallel).unwrap();
    if let Some(policy) = &plan.execution.retry {
        let rule = retry(locale, policy);
        writeln!(text, "{}", tr!(locale, "By default  {rule}", rule)).unwrap();
    }
    if !plan.execution.env.is_empty() {
        let names = plan.execution.env.join(", ");
        writeln!(text, "{}", tr!(locale, "Passed variables  {names}", names)).unwrap();
    }
    let dir = single_line(&plan.workspace);
    writeln!(text, "{}", tr!(locale, "Directory  {dir}", dir)).unwrap();
    if jobs_with_args(plan).next().is_some() {
        writeln!(text, "{}", args_warning(locale)).unwrap();
    }
    if plan.nodes.values().any(|node| node.timeout_ms.is_some()) {
        writeln!(
            text,
            "{}",
            tr!(
                locale,
                "timeout limits a program, wait --timeout limits an observer."
            )
        )
        .unwrap();
    }
    if let Some(ms) = plan.notifications.long_running_ms {
        let effect = tr!(locale, "only a notification");
        writeln!(text, "longRunningAfter = {}s  ·  {effect}", ms / 1000).unwrap();
    }
    for (resource, capacity) in &plan.resources {
        let line = tr!(
            locale,
            "Resource {resource}  ·  limit {capacity}",
            resource,
            capacity
        );
        writeln!(text, "{line}").unwrap();
    }
    for (name, info) in &plan.packages {
        writeln!(
            text,
            "{}",
            package_line(
                locale,
                name,
                &info.commit,
                &info.sha256,
                info.rev.as_deref()
            )
        )
        .unwrap();
    }
    if let Some(q) = &plan.queue {
        if let Some(target) = &q.target {
            let base = tr!(locale, "Source base  {base}", base = &target.base);
            writeln!(text, "{base}").unwrap();
        }
        for i in 0..q.jobs.len() {
            let job = tr!(locale, "Job {job}", job = task(locale, q, i));
            writeln!(text, "{job}").unwrap();
        }
        for chain in q.chains.values().filter(|c| c.check_documents) {
            let check = tr!(
                locale,
                "required check of {output} before {gate}",
                output = &chain.output,
                gate = &chain.verify
            );
            writeln!(text, "    specs  ·  {check}").unwrap();
        }
        for line in acceptance(locale, q) {
            writeln!(text, "{line}").unwrap();
        }
        if let Some(config) = q.settings.as_ref().map(|s| &s.git) {
            if let Some(argv) = &config.prepare {
                writeln!(text, "{}  {}", tr!(locale, "Prepare"), command_line(argv)).unwrap();
            }
            if !q.chains.is_empty() {
                let verify = tr!(
                    locale,
                    "Verify  {command}  ·  project repair limit {n}",
                    command = command_line(&config.verify),
                    n = config.max_repairs
                );
                writeln!(text, "{verify}").unwrap();
            }
        }
        if let Some(key) = q.resolver()
            && let Some(def) = plan.definitions.get(key)
        {
            let resolver = tr!(locale, "Conflict resolution  {operation}", operation = key);
            writeln!(text, "{resolver}  ·  {}", action(locale, &def.operation)).unwrap();
        }
    }
    for (key, value) in &plan.inputs {
        let input = tr!(locale, "Input {name}", name = key);
        writeln!(text, "{input} = {}", literal(locale, value)).unwrap();
    }

    text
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

fn append_settings(text: &mut String, settings: &crate::app::AgentSettings) {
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

pub(super) fn action(locale: &Locale, operation: &Operation) -> String {
    match operation {
        Operation::Command { argv } => command_line(argv),
        Operation::External {
            argv,
            program_sha256: Some(hash),
            ..
        } => format!(
            "external  {}  ·  reuse = true  ·  programSha256 = {hash}",
            command_line(argv)
        ),
        Operation::External { argv, .. } => format!("external  {}", command_line(argv)),
        Operation::Approval => tr!(locale, "the owner approves a version"),
        Operation::Workflow { workflow } => tr!(locale, "workflow {name}", name = workflow),
        Operation::Local => tr!(locale, "local"),
        Operation::Agent {
            agent,
            executor,
            task,
            ..
        } => {
            let mut name = agent_name(agent, executor);
            if let AgentTask::Skill(skill) = task {
                let skill = tr!(locale, "skill {name}", name = brief(skill));
                write!(name, "  ·  {skill}").unwrap();
            }
            name
        }
    }
}

pub(super) fn planned_action(locale: &Locale, plan: &Plan, id: &str) -> String {
    if let Some(group) = &plan.nodes[id].foreach
        && let Some(members) = &group.members
    {
        return format!(
            "foreach {} as {} [{}]",
            group.from,
            group.item,
            members.join(", ")
        );
    }
    let resolve = plan
        .queue
        .as_ref()
        .and_then(|q| q.routes.get(id))
        .is_some_and(|route| route.contains(&Phase::Resolve));
    let assignment = plan.assignment(id, resolve.then_some(Phase::Resolve));
    let mut text = action(locale, &assignment.operation);
    if let Operation::Agent { settings, .. } = &assignment.operation {
        append_settings(&mut text, settings);
    }
    if let Some(group) = &plan.nodes[id].foreach {
        return format!("foreach {} as {}  ·  {text}", group.from, group.item);
    }
    if resolve {
        format!(
            "{}  ·  {}  ·  {}  ·  {text}",
            tr!(locale, "local"),
            tr!(locale, "a possible integration fix (Resolve)"),
            assignment.uses
        )
    } else {
        text
    }
}

// A zero automatic budget can still leave a manual Git repair.
pub(super) fn integration_repair(locale: &Locale, plan: &Plan, id: &str) -> Option<String> {
    let queue = plan.queue.as_ref()?;
    let chain = queue.chains.get(plan.job(id))?;
    if chain.candidate.as_deref() == Some(id) {
        return Some(match queue.resolver() {
            Some(resolver) => tr!(
                locale,
                "Integration fix ↩ {resolver}  ·  shared maxRepairs = {n}",
                resolver,
                n = plan.reviews[id].max_repairs
            ),
            None => tr!(locale, "A manual integration fix"),
        });
    }
    (chain.snapshot == id && chain.author.is_none())
        .then(|| tr!(locale, "A new snapshot after a manual fix"))
}

// Keep the facts and their order common to the terminal, text and Markdown plans.
// The terminal can group and wrap them without parsing the printed CLI output.
pub(super) fn details(locale: &Locale, plan: &Plan, id: &str) -> Vec<(String, String)> {
    let step = &plan.nodes[id];
    let mut lines = Vec::new();
    if let Some(pkg) = &plan.definitions[&step.uses].package
        && let Some(info) = plan.packages.get(pkg)
    {
        lines.push((
            tr!(locale, "Package"),
            package_line(locale, pkg, &info.commit, &info.sha256, info.rev.as_deref()),
        ));
    }
    if step.foreach.is_some() {
        lines.push((
            tr!(locale, "Dependency"),
            tr!(
                locale,
                "Collect outputs in list order after every member succeeds."
            ),
        ));
    }
    if let Some(policy) = &step.retry {
        lines.push((tr!(locale, "Automatic retries"), retry(locale, policy)));
    }
    if let Some(service) = &step.service_retry {
        lines.push((
            tr!(locale, "Git phases"),
            format!("{:?} · {}", service.phases, retry(locale, &service.retry)),
        ));
    }
    if let Some(limit) = step.timeout_ms {
        let scope = tr!(locale, "for each start of a program");
        let mut text = format!("timeout = {}s {scope}", limit / 1000);
        for phase in &step.timed_phases {
            let assignment = plan.assignment(id, Some(*phase));
            write!(
                text,
                " · {phase:?} ({})",
                action(locale, &assignment.operation)
            )
            .unwrap();
        }
        lines.push((tr!(locale, "Limit"), text));
    }
    if let Some(parent) = &step.parent {
        lines.push((
            tr!(locale, "Workflow"),
            format!(
                "{} · {}",
                tr!(locale, "Call {id}", id = parent),
                plan.nodes[parent].uses
            ),
        ));
    }
    let mut implicit = step.needs.clone();
    if let Some(group) = &step.foreach
        && group.members.is_none()
        && let Some((node, _)) = group.from.split_once('.')
    {
        implicit.remove(node);
    }
    for (port, binding) in &step.inputs {
        let value = match binding {
            Resolved::Shared { node, port } => format!("{node}.inputs.{port}"),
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
            Resolved::Literal { value, .. } => literal(locale, value),
        };
        lines.push((tr!(locale, "Input"), format!("{value} → {id}.{port}")));
    }
    for after in &step.after {
        implicit.remove(after);
        lines.push((tr!(locale, "Order"), format!("{after} → {id} (after)")));
    }
    match &step.when {
        Some(Condition::Equal { from, eq }) => {
            if let Some((node, _)) = from.split_once('.') {
                implicit.remove(node);
            }
            lines.push((
                tr!(locale, "Condition"),
                format!("{from} → {id} (when == {})", literal(locale, eq)),
            ));
        }
        Some(Condition::NonEmpty { non_empty }) => lines.push((
            tr!(locale, "Condition"),
            format!(
                "{id} (when.nonEmpty = {non_empty})  ·  {}",
                tr!(locale, "an empty list → a skip without outputs")
            ),
        )),
        None => {}
    }
    if !implicit.is_empty() {
        lines.push((
            tr!(locale, "Dependency"),
            tr!(
                locale,
                "{id} waits for {others}",
                id,
                others = names(&implicit)
            ),
        ));
    }
    for (port, source) in &step.exports {
        lines.push((tr!(locale, "Output"), format!("{source} → {id}.{port}")));
    }

    if let Some(route) = plan.queue.as_ref().and_then(|q| q.routes.get(id)) {
        if route.contains(&Phase::Verify) {
            lines.push((
                tr!(locale, "Verification"),
                tr!(
                    locale,
                    "Verify a clean copy of the author commit and compare the files"
                ),
            ));
        }
        if route.contains(&Phase::Recheck) {
            lines.push((
                tr!(locale, "Verification"),
                tr!(
                    locale,
                    "Verify again only if a merge or a fix made a new commit"
                ),
            ));
        }
        if route.contains(&Phase::CheckTarget) {
            let q = plan.queue.as_ref().unwrap();
            let integrated = q.chains[plan.job(id)].candidate.is_some();
            lines.push((
                tr!(locale, "Acceptance"),
                if integrated {
                    tr!(
                        locale,
                        "Check the object and accept the pair of SHAs into the run journal"
                    )
                } else {
                    tr!(
                        locale,
                        "Check the object and accept the commit of this job alone, outside the series"
                    )
                },
            ));
        }
        if route.contains(&Phase::Cleanup) {
            lines.push((
                tr!(locale, "Clean up"),
                tr!(
                    locale,
                    "Cleanup deletes ignored files and keeps Git refs until clean."
                ),
            ));
        }
        if route.contains(&Phase::GroupCheckout) {
            let q = plan.queue.as_ref().unwrap();
            let job = plan.job(id);
            let base = &q.git().base;
            let series = q.chains.get(job).is_some_and(|c| c.candidate.is_some());
            let fixed = !series
                || q.chains.values().filter(|c| c.candidate.is_some()).count() == 1
                    && q.audits.is_empty();
            let area = if fixed {
                tr!(
                    locale,
                    "Shared temporary worktree from pinned base {base}, separate from the job worktree. Opened only for a nonempty group; files are temporary, undeclared changes will be deleted and may be visible to sibling members until removal. Each member gets its own artifactDir for file outputs; only declared outputs leave the group.",
                    base
                )
            } else {
                tr!(
                    locale,
                    "Shared temporary worktree from the job's pinned base commit (queue base {base} or latest accepted commit), separate from the author worktree. Opened only for a nonempty group; files are temporary, undeclared changes will be deleted and may be visible to sibling members until removal. Each member gets its own artifactDir for file outputs; only declared outputs leave the group.",
                    base
                )
            };
            lines.push((tr!(locale, "Workspace"), area));
            if route.contains(&Phase::PrepareGroup) {
                lines.push((
                    tr!(locale, "Prepare"),
                    tr!(
                        locale,
                        "Prepare the shared group worktree once before the first member when the list is nonempty; skipped for an empty or skipped group. Author worktree, commit verification and integration keep their own preparation."
                    ),
                ));
            }
        }
        if route.contains(&Phase::CheckCriteria) {
            lines.push((
                tr!(locale, "Approval"),
                tr!(locale, "The owner approves the criteria before delivery"),
            ));
        }
        if route.iter().any(|p| {
            matches!(
                p,
                Phase::Prepare | Phase::PrepareBase | Phase::PrepareResolve
            )
        }) {
            lines.push((
                tr!(locale, "Prepare"),
                tr!(locale, "With preparation of the worktree"),
            ));
        }
    }
    if let Some(r) = plan.reviews.get(id) {
        let checks = r
            .groups
            .iter()
            .map(|g| g.keys().cloned().collect::<Vec<_>>().join(" ∥ "))
            .collect::<Vec<_>>()
            .join(" → ");
        lines.push((
            tr!(locale, "Checks"),
            tr!(locale, "Checks of one version  {checks}", checks),
        ));
        if let Some(action) = integration_repair(locale, plan, id) {
            lines.push((tr!(locale, "Repair"), action));
        } else if r.max_repairs == 0 {
            lines.push((
                tr!(locale, "Repair"),
                tr!(
                    locale,
                    "Rejection stops this version. No automatic repair (maxRepairs = 0)."
                ),
            ));
            return lines;
        } else {
            lines.push((
                tr!(locale, "Repair"),
                tr!(
                    locale,
                    "Feedback and the previous result ↩ {author}  ·  maxRepairs = {n}",
                    author = &r.owner,
                    n = r.max_repairs
                ),
            ));
        }
        lines.push((
            tr!(locale, "Repeat"),
            tr!(
                locale,
                "Again after a repair  {steps}",
                steps = names(&r.repeat)
            ),
        ));
    } else if let Some(max) = step.max_repairs {
        lines.push((
            tr!(locale, "Repairs"),
            tr!(locale, "Return limit  maxRepairs = {n}", n = max),
        ));
    }

    lines
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub(crate) fn render(locale: &Locale, plan: &Plan, graph: bool) -> String {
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
    let mut text = header(locale, plan);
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
            "∥ {}\n{}",
            tr!(
                locale,
                "Branches may run in parallel within the limits and resources."
            ),
            tr!(
                locale,
                "The order of neighbouring branches does not mean a dependency."
            )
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
        if step.foreach.as_ref().is_some_and(|g| g.members.is_none()) {
            write!(line, "{id} × N  {}", planned_action(locale, plan, id)).unwrap();
        } else {
            write!(line, "{id}  {}", planned_action(locale, plan, id)).unwrap();
        }
        if matches!(def.operation, Operation::Approval) {
            line.push_str("  ◇");
        }
        if step.check {
            let check = if step.when.is_some() {
                tr!(locale, "conditional check")
            } else {
                tr!(locale, "required check")
            };
            write!(line, "  ·  {check}").unwrap();
        }
        if incoming.len() > 1 {
            write!(line, "  ·  {}", tr!(locale, "join")).unwrap();
        }

        let peers = &branches[levels[id]];
        if peers.len() > 1 && peers[0] == id {
            write!(line, "  ·  ∥ {}", peers[1..].join(", ")).unwrap();
        }

        let mut operation = format!("[{}]", step.uses);
        if let Some(desc) = &def.description {
            write!(operation, "  ·  {}", brief(locale.phrase(desc))).unwrap();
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
            let resources = names(&step.resources);
            let line = tr!(locale, "resources {names}", names = resources);
            writeln!(edges, "{indent}  {line}").unwrap();
        }
        for (_, edge) in details(locale, plan, id) {
            writeln!(edges, "{indent}  {edge}").unwrap();
        }
        for internal in internals.get(id).into_iter().flatten() {
            let service = tr!(locale, "Service action {id}", id = internal);
            writeln!(edges, "{indent}  {service}").unwrap();
            for (_, edge) in details(locale, plan, internal) {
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
        if plan.is_call(id) && plan.nodes.values().any(|n| n.parent.as_deref() == Some(id)) {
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
    let note = tr!(
        locale,
        "Programs may change project files and use system resources."
    );
    writeln!(tail, "{note}").unwrap();
    let mut command = String::from("ap plan");
    if plan.queue.is_none() {
        write!(command, " --workflow={}", plan.workflow).unwrap();
        for (name, value) in &plan.inputs {
            let value = match value {
                Value::String(s) => s.clone(),
                _ => value.to_string(),
            };
            write!(
                command,
                " --input={name}={}",
                if value.len() <= 96 && !value.contains(char::is_control) {
                    shlex::try_quote(&value).unwrap().to_string()
                } else {
                    "VALUE".into()
                }
            )
            .unwrap();
        }
    }
    command.push_str(" --json");
    tail.push_str(&tr!(locale, "Details — {command}", command));
    if graph {
        writeln!(text, "\n<pre>{}</pre>", escape(&tail)).unwrap();
    } else {
        writeln!(text, "{tail}").unwrap();
    }
    text
}
