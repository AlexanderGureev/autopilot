use super::{
    observation::{detailed_table, display_control, escaped, table},
    plan::{ARGS_WARNING, jobs_with_args, names},
};
use crate::app::{
    Job, Origin, Target,
    control::{Revision, RevisionResult, Subject},
    sources::Available,
};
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

pub(super) fn available(list: &Available) -> String {
    let mut text = format!(
        "Источник {} · {} · записей {}",
        label(&list.source),
        scope(list.target.as_ref()),
        list.items.len()
    );
    let mut blocked = 0;
    let mut assigned = 0;
    let mut example = None;
    let mut rows = Vec::new();
    for item in &list.items {
        let mut state = if item.problem.is_some() || item.changed == Some(true) {
            blocked += 1;
            if item.changed == Some(true) {
                "Изменено"
            } else {
                "Препятствие"
            }
        } else if item.job_id.is_some() {
            assigned += 1;
            "Назначено"
        } else {
            example.get_or_insert(&item.key);
            "Доступно"
        }
        .to_owned();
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
            item.problem.as_deref(),
        ));
    }
    if rows.is_empty() {
        text.push_str(" · список пуст");
    } else {
        write!(
            text,
            "\nДоступно {} · назначено {assigned} · препятствия или изменения {blocked}",
            rows.len() - assigned - blocked
        )
        .unwrap();
        let title = if list.items.iter().any(|s| s.title.is_some()) {
            "Название"
        } else {
            ""
        };
        let deps = if list.items.iter().any(|s| !s.references.is_empty()) {
            "Требует"
        } else {
            ""
        };
        detailed_table(&mut text, ["Ключ", title, deps, "Состояние"], rows, true);
    }
    // A NUL cannot cross argv. Such a source could only have been selected implicitly.
    let source = if list.source.contains('\0') {
        String::new()
    } else {
        format!(" --source={}", argument(&list.source))
    };
    let key = example.map_or_else(|| "КЛЮЧ".into(), |key| argument(key));
    write!(text, "\n\nПроверить пакет  ap add --dry-run{source} -- {key}\nДля зависимостей может понадобиться --with-deps или совместимое назначение.\nПолные ревизии   ap available --json{source}").unwrap();
    text
}

fn source(job: &Job) -> String {
    job.source.as_ref().map_or_else(
        || "вручную".into(),
        |s| format!("{}/{}", label(&s.name), label(&s.key)),
    )
}

fn replacement(text: &mut String, old: &Job, new: &Job, executable_change: Option<bool>) {
    let prior = old.source.as_ref().unwrap();
    let next = new.source.as_ref().unwrap();
    if old.workflow != new.workflow {
        write!(
            text,
            "\n  Процесс  {} → {}",
            escaped(&old.workflow),
            escaped(&new.workflow)
        )
        .unwrap();
    }
    if old.after != new.after {
        let links = |job: &Job| {
            if job.after.is_empty() {
                "—".into()
            } else {
                names(&job.after)
            }
        };
        write!(text, "\n  --after  {} → {}", links(old), links(new)).unwrap();
    }
    if prior.revision != next.revision {
        write!(
            text,
            "\n  Ревизия входа  {:.12} → {:.12}",
            prior.revision, next.revision
        )
        .unwrap();
    }
    if let (Some(a), Some(b)) = (&prior.document, &next.document)
        && a.path != b.path
    {
        write!(text, "\n  Путь  {} → {}", label(&a.path), label(&b.path)).unwrap();
    }
    if let Some(executable) = executable_change {
        let mode = if executable {
            "обычный → исполняемый"
        } else {
            "исполняемый → обычный"
        };
        write!(text, "\n  Режим файла  {mode}").unwrap();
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
        write!(
            text,
            "\n  Зависимости источника  {} → {}",
            links(prior),
            links(next)
        )
        .unwrap();
    }
}

fn additions(text: &mut String, revision: &Revision, reused: &[String]) {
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
                ("Замена", format!("{} → {}", old.generation, job.generation))
            }
            None => ("Добавление", job.generation.to_string()),
        };
        changed.insert(job.job_id.as_str());
        let deps = after.dependencies(job).expect("compiled dependencies");
        let mut origin = source(job);
        if let Some(title) = after.editions.get(&job.job_id).and_then(|e| e.title()) {
            write!(origin, " · {title}").unwrap();
        }
        rows.push([
            action.into(),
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
            "Действие",
            "ID",
            "Источник / ключ",
            "Процесс",
            "Приоритет",
            "Пок.",
            "После",
        ],
        rows,
    );
    if let Some((old, new)) = replaced {
        replacement(text, old, new, change.executable_change);
    }
    if let RevisionResult::Preview { plan, .. } = &revision.result
        && jobs_with_args(plan).any(|id| {
            changed.contains(id)
                || after.audits.get(id).is_some_and(|audit| {
                    audit.group.iter().any(|job| changed.contains(job.as_str()))
                })
        })
    {
        write!(text, "\n{ARGS_WARNING}").unwrap();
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
                if let Some(policy) = &step.retry {
                    write!(text, "\n{id} · {}", super::plan::retry(policy)).unwrap();
                }
                if let Some(service) = &step.service_retry {
                    write!(
                        text,
                        "\n{id} · {:?} · {}",
                        service.phases,
                        super::plan::retry(&service.retry)
                    )
                    .unwrap();
                }
            }
        }
    }
    for id in reused {
        let job = after.jobs.iter().find(|j| &j.job_id == id).unwrap();
        write!(text, "\nУже назначено  {id} · {}", escaped(&source(job))).unwrap();
    }
    for (key, reason) in &change.excluded {
        write!(text, "\nИсключено  {} · {}", label(key), escaped(reason)).unwrap();
    }
}

pub(super) fn revision(edit: &Revision) -> String {
    let before = &edit.change.before;
    let after = edit.after();
    let changed = before.revision != after.revision;
    let preview = matches!(edit.result, RevisionResult::Preview { .. });
    let result = match &edit.result {
        RevisionResult::Preview { .. } if !changed => "Предпросмотр · без изменений и записи",
        RevisionResult::Preview { .. } => "Предпросмотр · изменения не записаны",
        RevisionResult::Applied {
            withdrawal: Some(w),
            ..
        } if w.request_created => "Запрос на отзыв записан",
        RevisionResult::Applied {
            withdrawal: Some(_),
            ..
        } => "Запрос на отзыв уже открыт · без записи",
        RevisionResult::Applied { .. } if changed => "Изменения записаны",
        RevisionResult::Applied { .. } => "Без изменений · без записи",
    };
    let mut text = format!(
        "{result} · {} · задач {} → {}\n{} {} → {}",
        scope(after.target.as_ref()),
        before.jobs.len(),
        after.jobs.len(),
        if preview {
            "Предлагаемая редакция"
        } else {
            "Редакция"
        },
        before.revision,
        after.revision
    );
    match &edit.change.selection {
        Subject::Add { reused } => additions(&mut text, edit, reused),
        Subject::Job { job_id } => {
            let i = before
                .jobs
                .iter()
                .position(|j| &j.job_id == job_id)
                .unwrap();
            let job = &before.jobs[i];
            if let Some(at) = after.jobs.iter().position(|j| &j.job_id == job_id) {
                write!(
                    text,
                    "\nПеремещение  {job_id} · приоритет {} → {}",
                    i + 1,
                    at + 1
                )
                .unwrap();
            } else {
                write!(
                    text,
                    "\nСнято  {job_id} · {} · {} · прежний приоритет {}",
                    escaped(&source(job)),
                    escaped(&job.workflow),
                    i + 1
                )
                .unwrap();
            }
        }
    }
    let sequence = |ids: &[String]| {
        if ids.is_empty() {
            "—".into()
        } else {
            ids.join(" → ")
        }
    };
    if !after.jobs.is_empty() {
        let priority = after
            .jobs
            .iter()
            .map(|j| j.job_id.as_str())
            .collect::<Vec<_>>();
        write!(text, "\n\nПриоритет  {}", priority.join(" → ")).unwrap();
    }
    if before.order != after.order {
        write!(
            text,
            "\nИнтеграция до     {}\nИнтеграция после  {}",
            sequence(&before.order),
            sequence(&after.order)
        )
        .unwrap();
    } else if !after.order.is_empty() {
        write!(
            text,
            "\nИнтеграция без изменений  {}",
            sequence(&after.order)
        )
        .unwrap();
    }
    if let Some(review) = &edit.change.replacement {
        write!(
            text,
            "\n\nНужно согласие владельца на отзыв {} поколения {}.",
            review.job_id, review.generation
        )
        .unwrap();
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
            write!(
                text,
                "\nНазначение сохранено  {} · {}\nПроверить последствия  ap show {} --run {}",
                source(job),
                escaped(&job.workflow),
                argument(&w.request.request_id),
                argument(&review.run_id)
            )
            .unwrap();
        }
        text.push_str(
            "\nПосле согласия повторите add --replace до resume. Новые входы проверятся заново.",
        );
    }
    text.push_str("\n\n");
    if after.jobs.is_empty() {
        text.push_str("Очередь пуста. Выберите или исправьте записи и добавьте их через ap add.\n");
    } else if !edit.started {
        text.push_str("До старта очереди для выполнения нужен ap run.\n");
        if preview && changed {
            text.push_str(
                "Если её запустят до записи, ведущий сможет сразу выдать новые задачи.\n",
            );
        }
    } else if changed {
        if edit.paused {
            text.push_str("Выдача приостановлена. Для продолжения нужен resume.\n");
        }
        if preview && edit.change.replacement.is_none() {
            text.push_str(
                "При применении ведущий может сразу выдать задачи, если выдача разрешена.\n",
            );
        } else if !edit.paused {
            writeln!(text, "{}", super::ACTIVE_QUEUE).unwrap();
        }
    }
    if preview {
        text.push_str("Полный план — тот же ap add --dry-run с --json.\nОтдельный add заново проверит очередь, состав и ревизии записей.\nТокена CLI нет. Первый сохраняющий add закрепляет определения очереди.");
    } else {
        text.push_str("Сверить состав — ap queue, план — ap plan. Версия могла измениться.");
    }
    text
}
