use super::{
    observation::{agent_line, args_warning, detailed_table, display_control, escaped, table},
    plan::{acceptance, jobs_with_args, names},
};
use crate::app::{
    Job, Origin, Target,
    control::{Revision, RevisionResult, Subject},
    sources::Available,
};
use crate::locale::{Locale, tr};
use crate::message::{Message, msg};
use std::fmt::Write;

// Preserve whitespace at column boundaries and distinguish a literal escape from a control.
fn label(value: &str) -> String {
    if value.trim() != value || value.contains(['"', '\\']) || value.contains(display_control) {
        format!("{value:?}")
    } else {
        value.to_owned()
    }
}

fn scope(target: Option<&Target>) -> String {
    target.map_or_else(
        || "local".into(),
        |t| format!("Git · {}", escaped(&t.branch)),
    )
}

// A command stays on one line, even for a filename containing a newline.
fn argument(value: &str) -> String {
    if value.contains(display_control) {
        let mut word = String::from("$'");
        for c in value.chars() {
            if display_control(c) {
                for byte in c.encode_utf8(&mut [0; 4]).bytes() {
                    write!(word, "\\{byte:03o}").unwrap();
                }
            } else {
                if matches!(c, '\'' | '\\') {
                    word.push('\\');
                }
                word.push(c);
            }
        }
        word.push('\'');
        word
    } else {
        shlex::try_quote(value)
            .expect("argument without NUL")
            .into_owned()
    }
}

pub(super) fn available(locale: &Locale, list: &Available) -> String {
    let mut text = format!(
        "{} · {} · {}",
        tr!(locale, "Source {name}", name = label(&list.source)),
        scope(list.target.as_ref()),
        tr!(locale, "records {n}", n = list.items.len())
    );
    let mut blocked = 0;
    let mut assigned = 0;
    let mut example = None;
    let mut rows = Vec::new();
    for item in &list.items {
        let mut state = if item.problem.is_some() || item.changed == Some(true) {
            blocked += 1;
            if item.changed == Some(true) {
                tr!(locale, "Changed")
            } else {
                tr!(locale, "Obstacle")
            }
        } else if item.job_id.is_some() {
            assigned += 1;
            tr!(locale, "Assigned")
        } else {
            example.get_or_insert(&item.key);
            tr!(locale, "Available")
        };
        if let (Some(id), Some(workflow)) = (&item.job_id, &item.workflow) {
            write!(state, " · {id} · {workflow}").unwrap();
        }
        rows.push((
            [
                label(&item.key),
                item.title.clone().unwrap_or_default(),
                item.references
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", "),
                state,
            ],
            item.problem.as_ref().map(|problem| locale.text(problem)),
        ));
    }
    if rows.is_empty() {
        write!(
            text,
            " · {}\n\n{}",
            tr!(locale, "the list is empty"),
            tr!(
                locale,
                "There is nothing to add to the queue. The [sources] section of autopilot.toml says where tasks come from."
            )
        )
        .unwrap();
        return text;
    }

    let counts = tr!(
        locale,
        "Available {available} · assigned {assigned} · obstacles or changes {blocked}",
        available = rows.len() - assigned - blocked,
        assigned,
        blocked
    );
    write!(text, "\n{counts}").unwrap();
    let title = if list.items.iter().any(|s| s.title.is_some()) {
        tr!(locale, "Title")
    } else {
        String::new()
    };
    let deps = if list.items.iter().any(|s| !s.references.is_empty()) {
        tr!(locale, "Requires")
    } else {
        String::new()
    };
    let titles = [tr!(locale, "Key"), title, deps, tr!(locale, "State")];
    detailed_table(&mut text, titles, rows, true);

    // A NUL cannot cross argv. Such a source could only have been selected implicitly.
    let source = if list.source.contains('\0') {
        String::new()
    } else {
        format!(" --source={}", argument(&list.source))
    };
    let key = example.map_or_else(|| "KEY".into(), |key| argument(key));
    write!(
        text,
        "\n\n{}\n{}\n{}",
        tr!(
            locale,
            "Check a batch    {command}",
            command = format!("ap add --dry-run{source} -- {key}")
        ),
        tr!(
            locale,
            "Dependencies may need --with-deps or a compatible assignment."
        ),
        tr!(
            locale,
            "Full revisions   {command}",
            command = format!("ap available --json{source}")
        )
    )
    .unwrap();
    text
}

fn source(locale: &Locale, job: &Job) -> String {
    job.source.as_ref().map_or_else(
        || tr!(locale, "manual"),
        |s| format!("{}/{}", label(&s.name), label(&s.key)),
    )
}

fn replacement(
    locale: &Locale,
    text: &mut String,
    old: &Job,
    new: &Job,
    executable_change: Option<bool>,
) {
    let prior = old.source.as_ref().unwrap();
    let next = new.source.as_ref().unwrap();
    let mut change = |name: String, old: &str, new: &str| {
        write!(text, "\n  {name}  {old} → {new}").unwrap();
    };
    if old.workflow != new.workflow {
        change(
            tr!(locale, "Workflow"),
            &escaped(&old.workflow),
            &escaped(&new.workflow),
        );
    }
    if old.after != new.after {
        let links = |job: &Job| {
            if job.after.is_empty() {
                "—".into()
            } else {
                names(&job.after)
            }
        };
        change("--after".into(), &links(old), &links(new));
    }
    if prior.revision != next.revision {
        change(
            tr!(locale, "Input revision"),
            &format!("{:.12}", prior.revision),
            &format!("{:.12}", next.revision),
        );
    }
    if let (Some(a), Some(b)) = (&prior.document, &next.document)
        && a.path != b.path
    {
        change(tr!(locale, "Path"), &label(&a.path), &label(&b.path));
    }
    if let Some(executable) = executable_change {
        let modes = [tr!(locale, "regular"), tr!(locale, "executable")];
        change(
            tr!(locale, "File mode"),
            &modes[usize::from(!executable)],
            &modes[usize::from(executable)],
        );
    }
    if prior.requires != next.requires || prior.proofs != next.proofs {
        let links = |s: &Origin| {
            let keys = s.requires.keys().chain(s.proofs.keys()).cloned().collect();
            if s.requires.is_empty() && s.proofs.is_empty() {
                "—".into()
            } else {
                escaped(&names(&keys))
            }
        };
        change(
            tr!(locale, "Source dependencies"),
            &links(prior),
            &links(next),
        );
    }
}

fn additions(locale: &Locale, text: &mut String, revision: &Revision, reused: &[String]) {
    let change = &revision.change;
    let after = revision.after();
    let mut changed = std::collections::BTreeSet::new();
    let mut rows = Vec::new();
    let mut replaced = None;
    for (i, job) in after.jobs.iter().enumerate() {
        let old = change
            .before
            .jobs
            .iter()
            .find(|old| old.job_id == job.job_id);
        let (action, generation) = match old {
            Some(old) if old.generation == job.generation => continue,
            Some(old) => {
                replaced = Some((old, job));
                (
                    tr!(locale, "Replacement"),
                    format!("{} → {}", old.generation, job.generation),
                )
            }
            None => (tr!(locale, "Addition"), job.generation.to_string()),
        };
        changed.insert(job.job_id.as_str());
        let deps = after.dependencies(job).expect("compiled dependencies");
        let mut origin = source(locale, job);
        if let Some(title) = after.editions.get(&job.job_id).and_then(|e| e.title()) {
            write!(origin, " · {title}").unwrap();
        }
        rows.push([
            action,
            job.job_id.clone(),
            origin,
            job.workflow.clone(),
            (i + 1).to_string(),
            generation,
            if deps.is_empty() {
                "—".into()
            } else {
                names(&deps)
            },
        ]);
    }
    table(
        text,
        [
            tr!(locale, "Action"),
            "ID".into(),
            tr!(locale, "Source / key"),
            tr!(locale, "Workflow"),
            tr!(locale, "Priority"),
            tr!(locale, "Gen."),
            tr!(locale, "After"),
        ],
        rows,
    );
    if let Some((old, new)) = replaced {
        replacement(locale, text, old, new, change.executable_change);
    }
    if let RevisionResult::Preview { plan, .. } = &revision.result
        && jobs_with_args(plan).any(|id| {
            changed.contains(id)
                || after.audits.get(id).is_some_and(|audit| {
                    audit.group.iter().any(|job| changed.contains(job.as_str()))
                })
        })
    {
        write!(text, "\n{}", args_warning(locale)).unwrap();
    }
    if let RevisionResult::Preview { plan, .. } = &revision.result {
        for (id, step) in &plan.nodes {
            let job = plan.job(id);
            if changed.contains(job)
                || after
                    .audits
                    .get(job)
                    .is_some_and(|a| a.group.iter().any(|j| changed.contains(j.as_str())))
            {
                if let Some(agent) = plan.agent(id) {
                    write!(text, "\n{id} · {}", agent_line(&agent)).unwrap();
                }
                if let Some(policy) = step.next_retry.as_ref().or(step.retry.as_ref()) {
                    write!(
                        text,
                        "\n{id} · {}",
                        super::observation::retry(locale, policy)
                    )
                    .unwrap();
                }
                if let Some(service) = &step.service_retry {
                    write!(
                        text,
                        "\n{id} · {:?} · {}",
                        service.phases,
                        super::observation::retry(locale, &service.retry)
                    )
                    .unwrap();
                }
            }
        }
    }
    for id in reused {
        let job = after.jobs.iter().find(|j| &j.job_id == id).unwrap();
        let assigned = tr!(locale, "Already assigned  {id}", id);
        write!(text, "\n{assigned} · {}", escaped(&source(locale, job))).unwrap();
    }
    for (key, reason) in &change.excluded {
        let excluded = tr!(locale, "Excluded  {key}", key = label(key));
        write!(text, "\n{excluded} · {}", escaped(&locale.text(reason))).unwrap();
    }
}

pub(super) fn revision(locale: &Locale, edit: &Revision) -> String {
    let before = &edit.change.before;
    let after = edit.after();
    let changed = before.revision != after.revision;
    let preview = matches!(edit.result, RevisionResult::Preview { .. });
    let result = match &edit.result {
        RevisionResult::Preview { .. } if !changed => {
            tr!(locale, "Preview · no changes, nothing written")
        }
        RevisionResult::Preview { .. } => tr!(locale, "Preview · the changes are not written"),
        RevisionResult::Applied {
            withdrawal: Some(w),
            ..
        } if w.request_created => tr!(locale, "The withdrawal request is written"),
        RevisionResult::Applied {
            withdrawal: Some(_),
            ..
        } => tr!(
            locale,
            "The withdrawal request is already open · nothing written"
        ),
        RevisionResult::Applied { .. } if changed => tr!(locale, "The changes are written"),
        RevisionResult::Applied { .. } => tr!(locale, "No changes · nothing written"),
    };
    let jobs = tr!(
        locale,
        "jobs {before} → {after}",
        before = before.jobs.len(),
        after = after.jobs.len()
    );
    let version = if preview {
        tr!(locale, "Proposed version")
    } else {
        tr!(locale, "Version")
    };
    let mut text = format!(
        "{result} · {} · {jobs}\n{version} {} → {}",
        scope(after.target.as_ref()),
        before.revision,
        after.revision
    );
    match &edit.change.selection {
        Subject::Add { reused } => additions(locale, &mut text, edit, reused),
        Subject::Job { job_id } => {
            let i = before
                .jobs
                .iter()
                .position(|j| &j.job_id == job_id)
                .unwrap();
            let job = &before.jobs[i];
            if let Some(at) = after.jobs.iter().position(|j| &j.job_id == job_id) {
                let line = tr!(
                    locale,
                    "Move  {id} · priority {before} → {after}",
                    id = job_id,
                    before = i + 1,
                    after = at + 1
                );
                write!(text, "\n{line}").unwrap();
            } else {
                let line = tr!(
                    locale,
                    "Removed  {id} · {source} · {workflow} · earlier priority {n}",
                    id = job_id,
                    source = escaped(&source(locale, job)),
                    workflow = escaped(&job.workflow),
                    n = i + 1
                );
                write!(text, "\n{line}").unwrap();
            }
        }
    }
    if !after.jobs.is_empty() {
        let priority = after
            .jobs
            .iter()
            .map(|j| j.job_id.as_str())
            .collect::<Vec<_>>();
        write!(
            text,
            "\n\n{}  {}",
            tr!(locale, "Priority"),
            priority.join(" → ")
        )
        .unwrap();
    }
    for line in acceptance(locale, after) {
        write!(text, "\n{line}").unwrap();
    }
    if !before.order.is_empty() {
        let line = tr!(
            locale,
            "Accepted in order  {order}",
            order = before.order.join(" → ")
        );
        write!(text, "\n{line}").unwrap();
    }
    if let Some(review) = &edit.change.replacement {
        let consent = tr!(
            locale,
            "The owner has to approve the withdrawal of {job}, generation {n}.",
            job = &review.job_id,
            n = review.generation
        );
        write!(text, "\n\n{consent}").unwrap();
        if let RevisionResult::Applied {
            withdrawal: Some(w),
            ..
        } = &edit.result
        {
            let job = before
                .jobs
                .iter()
                .find(|j| j.job_id == review.job_id)
                .unwrap();
            let kept = tr!(
                locale,
                "The assignment is kept  {source} · {workflow}",
                source = source(locale, job),
                workflow = escaped(&job.workflow)
            );
            let check = tr!(
                locale,
                "Check the effects  {command}",
                command = format!(
                    "ap show {} --run {}",
                    argument(&w.request.request_id),
                    argument(&review.run_id)
                )
            );
            write!(text, "\n{kept}\n{check}").unwrap();
        }
        let next = tr!(
            locale,
            "After approval repeat add --replace before resume. The new inputs are checked again."
        );
        write!(text, "\n{next}").unwrap();
    }
    let mut notes = Vec::new();
    if after.jobs.is_empty() {
        notes.push(msg!(
            "The queue is empty. Choose or correct records and add them with ap add."
        ));
    } else if !edit.started {
        notes.push(msg!("The queue has not started, ap run starts it."));
        if preview && changed {
            notes.push(msg!(
                "If it starts before the write, the driver may dispatch the new jobs at once."
            ));
        }
    } else if changed {
        if edit.paused {
            notes.push(msg!("Dispatch is suspended. Resume is needed to continue."));
        }
        if preview && edit.change.replacement.is_none() {
            notes.push(msg!(
                "Once applied, the driver may dispatch jobs at once if dispatch is permitted."
            ));
        } else if !edit.paused {
            notes.push(super::active_queue());
        }
    }
    if preview {
        notes.extend([
            msg!("The full plan is the same ap add --dry-run with --json."),
            msg!("A separate add checks the queue, the contents and the record revisions again."),
            msg!("The CLI has no token. The first saving add pins the definitions of the queue."),
        ]);
    } else {
        notes.push(msg!(
            "ap queue shows the contents, ap plan shows the plan. The version may have changed."
        ));
    }
    write!(text, "\n\n{}", locale.text(&Message::joined("\n", notes))).unwrap();
    text
}

pub(super) fn switched(locale: &Locale, decision: &crate::app::control::Switched) -> String {
    use crate::app::SwitchChange;
    let rule = &decision.rule;
    let mut text = if decision.recorded {
        tr!(locale, "Agent switch recorded")
    } else {
        tr!(locale, "No new switch recorded")
    };
    text.push_str("\nap switch");
    let mut rights = false;
    let mut positional = None;
    let values = match &rule.change {
        SwitchChange::Replace { agent, overrides } => {
            if agent.name.starts_with('-') {
                positional = Some(&agent.name);
            } else {
                write!(text, " {}", agent.name).unwrap();
            }
            rights = agent.settings.args.as_ref().is_some_and(|a| !a.is_empty());
            overrides.as_ref()
        }
        SwitchChange::Tune { settings } => Some(&settings.values),
        SwitchChange::Reset { .. } => {
            text.push_str(" --reset");
            None
        }
    };
    for (key, value) in [
        ("from", rule.scope.from.as_ref()),
        ("operation", rule.scope.operation.as_ref()),
        ("step", rule.scope.step.as_ref()),
        ("model", values.and_then(|s| s.model.as_ref())),
        ("effort", values.and_then(|s| s.effort.as_ref())),
    ] {
        if let Some(v) = value {
            let separator = if v.starts_with('-') { "=" } else { " " };
            write!(text, " --{key}{separator}{}", argument(v)).unwrap();
        }
    }
    if let Some(name) = positional {
        write!(text, " -- {name}").unwrap();
    }
    if decision.steps.is_empty() {
        write!(
            text,
            "\n{}",
            tr!(
                locale,
                "No steps change now. The rule applies to future matching calls."
            )
        )
        .unwrap();
        if let SwitchChange::Replace { agent, .. } = &rule.change {
            write!(text, "\n{}", agent_line(agent)).unwrap();
        }
    }
    for change in &decision.steps {
        write!(
            text,
            "\n{} · {} → {}",
            change.node_id,
            agent_line(&change.before),
            agent_line(&change.after)
        )
        .unwrap();
        rights |= change
            .after
            .settings
            .args
            .as_ref()
            .is_some_and(|args| !args.is_empty());
        if let Some(policy) = &change.retry {
            write!(text, " · {}", super::observation::retry(locale, policy)).unwrap();
        }
        if let Some(attempt) = &change.active_attempt_id {
            write!(
                text,
                " · {}",
                tr!(
                    locale,
                    "The admitted call {attempt} continues unchanged",
                    attempt
                )
            )
            .unwrap();
        }
        if change.continuation_revoked {
            write!(text, "\n  {}", tr!(locale, "Switching providers withdraws consent to continue this session. Review the retry again.")).unwrap();
        }
        if let Some(next) = &change.next_step {
            write!(text, "\n  {}", super::observation::hint(next)).unwrap();
        }
    }
    if rights {
        write!(text, "\n{}", args_warning(locale)).unwrap();
    }
    if let Some(next) = &decision.next_step {
        write!(text, "\n{}", super::observation::hint(next)).unwrap();
    }
    super::observation::safe(&text)
}
