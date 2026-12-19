// Rules of the development process. Only expanded, traced bindings can confer
// rights. No operation name, SHA or Markdown knowledge in the scheduler.
use serde_json::json;

use super::model::*;
use super::source::{Binding, Implementation, Project, Workflow, parse};

const IMPLEMENT: &str = r#"version = 1
description = "Реализация на назначенной базе с проверкой и локальной доставкой"
inputs = ["spec","base"]
[[nodes]]
id = "impl"
uses = "implementation@1"
inputs.spec = { from = "input.spec" }
inputs.base = { from = "input.base" }
[[nodes]]
id = "verify"
uses = "verification@1"
inputs.subject = { from = "impl.tree" }
[[nodes]]
id = "candidate"
uses = "git.candidate@1"
inputs.source = { from = "verify.commit" }
[[nodes]]
id = "deliver"
uses = "git.deliver@1"
inputs.candidate = { from = "candidate.commit" }
[outputs]
commit = { from = "deliver.commit" }
"#;

pub(crate) const AUTHOR: &str = "implementation@1";
pub(crate) const VERIFY: &str = "verification@1";
pub(crate) const CANDIDATE: &str = "git.candidate@1";
pub(crate) const DELIVER: &str = "git.deliver@1";

pub(super) fn builtin(inputs: &[&str], outputs: &[&str], description: &str) -> Definition {
    let string = json!({"type":"string","minLength":1});
    Definition {
        description: Some(description.into()),
        operation: Operation::Local,
        contract: Contract {
            inputs: inputs
                .iter()
                .map(|s| (s.to_string(), InputSchema::Single(string.clone())))
                .collect(),
            outputs: outputs
                .iter()
                .map(|s| (s.to_string(), string.clone()))
                .collect(),
        },
    }
}

pub(super) fn register(
    p: &Project,
    defs: &mut Map<Definition>,
    instruction: &str,
) -> Result<(), String> {
    if let Some(source) = &p.source
        && (source.adapter != "specs"
            || source
                .directory
                .split('/')
                .any(|s| matches!(s, "" | "." | ".." | ".git")))
    {
        return Err("expected source.adapter = specs and relative source.directory".into());
    }
    if p.git.as_ref().is_some_and(|g| g.target != "current")
        || p.milestones.iter().any(|m| m.every == 0)
    {
        return Err("expected git.target = current and positive milestones.every".into());
    }
    if let Some(Implementation {
        prepare, verify, ..
    }) = &p.implementation
    {
        for argv in prepare.iter().chain([verify]) {
            if argv.first().is_none_or(String::is_empty) || argv.iter().any(|s| s.contains('\0')) {
                return Err(
                    "expected implementation.prepare and verify commands with non-empty argv"
                        .into(),
                );
            }
        }
    }
    let mut author = builtin(
        &["spec", "base"],
        &["tree"],
        "Только назначение spec и base. Работа в отдельном дереве, проверка сдачи и снимок до коммита.",
    );
    if let Some(settings) = &p.implementation {
        author.operation = Operation::Agent {
            executor: settings.executor.clone(),
            task: Task::Instruction(instruction.into()),
        };
    }

    for (key, def) in [
        (AUTHOR, author),
        (
            VERIFY,
            builtin(
                &["subject"],
                &["commit"],
                "Только назначение. После всех вердиктов проверить subject из выхода tree автора, затем создать локальный коммит. Без check и maxRepairs.",
            ),
        ),
        (
            CANDIDATE,
            builtin(
                &["source"],
                &["commit"],
                "Только назначение. Сверить цель и исходный коммит, собрать и проверить кандидата. При несовместимости возможен объявленный resolve. Цель не меняется.",
            ),
        ),
        (
            DELIVER,
            builtin(
                &["candidate"],
                &["commit", "base"],
                "Только назначение. Последняя операция после всех подтверждений. Согласие на пару SHA при отсутствии autoMerge, безопасное локальное fast-forward.",
            ),
        ),
    ] {
        if defs.insert(key.into(), def).is_some() {
            return Err(format!("reserved operation {key}"));
        }
    }
    if let Some(i) = &p.integration
        && !defs.get(&i.resolve).is_some_and(|d| {
            matches!(d.operation, Operation::Agent { .. })
                && d.contract.inputs.is_empty()
                && d.contract.outputs.is_empty()
        })
    {
        return Err("integration.resolve requires registered agent without ports".into());
    }
    Ok(())
}

pub(super) fn standalone(plan: &Plan, scope: Option<&str>) -> Result<(), String> {
    if let Some((id, _)) = plan
        .nodes
        .iter()
        .filter(|(id, _)| scope.is_none_or(|s| id.starts_with(&format!("{s}/"))))
        .find(|(_, n)| matches!(n.uses.as_str(), AUTHOR | VERIFY | CANDIDATE | DELIVER))
    {
        return Err(format!(
            "{id}: requires assigned spec and base, use add <spec>"
        ));
    }
    Ok(())
}

pub(super) fn assignment(
    config: &Project,
    plan: &Plan,
    job: &str,
    before: &Map<Names>,
) -> Result<Chain, String> {
    let settings = config
        .implementation
        .as_ref()
        .ok_or("implementation.executor and verify required")?;

    let prefix = format!("{job}/");
    let members = || plan.nodes.iter().filter(|(id, _)| id.starts_with(&prefix));
    let unique = |op: &str| -> Result<String, String> {
        let ids: Vec<_> = members()
            .filter(|(_, n)| n.uses == op)
            .map(|(id, _)| id.clone())
            .collect();
        if ids.len() != 1 {
            return Err(format!("{job}: expected exactly one {op}, got {ids:?}"));
        }
        Ok(ids[0].clone())
    };
    let chain = Chain {
        author: unique(AUTHOR)?,
        verify: unique(VERIFY)?,
        candidate: unique(CANDIDATE)?,
        deliver: unique(DELIVER)?,
    };
    let Chain {
        author,
        verify,
        candidate,
        deliver,
    } = &chain;
    if plan.nodes[author].max_repairs > settings.max_repairs {
        return Err(format!(
            "{author}: maxRepairs exceeds {}",
            settings.max_repairs
        ));
    }

    let require = |id: &str, port: &str, expected: String| -> Result<(), String> {
        if !matches!(&plan.nodes[id].inputs[port],Resolved::From{from} if *from==expected) {
            return Err(format!("{id}.{port}: expected from {expected}"));
        }
        Ok(())
    };
    require(author, "spec", format!("input.{job}/spec"))?;
    require(author, "base", format!("{job}/@base.base"))?;
    require(verify, "subject", format!("{author}.tree"))?;
    require(candidate, "source", format!("{verify}.commit"))?;
    require(deliver, "candidate", format!("{candidate}.commit"))?;

    if plan.nodes[job].exports.get("commit") != Some(&format!("{deliver}.commit")) {
        return Err(format!(
            "{job}: expected outputs.commit from {deliver}.commit"
        ));
    }
    // A negative check can withdraw the edition. Every consumer of that
    // edition must have settled before the check or wait for its success.
    let affected = plan.affected(author, true);
    for gate in [verify, candidate] {
        for (id, _) in members() {
            if affected.contains(id)
                && id != gate
                && !before[gate].contains(id)
                && !before[id].contains(gate)
                && !gate.starts_with(&format!("{id}/"))
            {
                return Err(format!(
                    "{id}: order material consumer before or after {gate}"
                ));
            }
        }
    }

    for (id, n) in members() {
        if id.ends_with("/@base") {
            continue;
        }
        if n.when.is_some() {
            return Err(format!(
                "{id}: conditional step cannot guarantee delivery prerequisites and outputs"
            ));
        }
        if id != deliver && !deliver.starts_with(&format!("{id}/")) && !before[deliver].contains(id)
        {
            return Err(format!("{deliver} must wait for {id}"));
        }
        if n.check {
            require(id, "subject", format!("{author}.tree"))?;
            if !before[verify].contains(id) {
                return Err(format!("{verify} bypasses {id}"));
            }
        }
    }
    Ok(chain)
}

use super::model::Phase::*;

pub(super) fn routes(plan: &Plan, q: &mut Queue) {
    let prepare = q
        .implementation
        .as_ref()
        .is_some_and(|i| i.prepare.is_some());
    for (id, step) in &plan.nodes {
        if matches!(
            plan.definitions[&step.uses].operation,
            Operation::Workflow { .. } | Operation::Approval
        ) {
            continue;
        }
        let mut route = match step.uses.as_str() {
            "@base" if prepare && !q.chains.contains_key(plan.job(id)) => {
                vec![Checkout, PrepareBase]
            }
            "@base" => vec![Checkout],
            "@cleanup" => vec![Cleanup],
            AUTHOR => vec![Prepare, Author, Capture],
            VERIFY => vec![Prepare, Inspect, Verify, Commit],
            CANDIDATE => vec![
                Compare,
                Integrate,
                PrepareResolve,
                Resolve,
                Seal,
                Prepare,
                Recheck,
                Confirm,
            ],
            DELIVER => vec![CheckCriteria, CheckTarget, FastForward, FinishUpdate],
            _ if q.chains.contains_key(plan.job(id)) => {
                vec![Copy, Prepare, CheckCopy, Execute, AcceptCopy]
            }
            _ => vec![Execute],
        };
        route.retain(|p| match p {
            CheckCriteria => q
                .jobs
                .iter()
                .find(|j| j.job_id == plan.job(id))
                .and_then(|j| j.spec.as_ref())
                .is_some_and(|s| !s.owner_criteria.is_empty()),
            Prepare => prepare,
            PrepareResolve => prepare && q.resolve.is_some(),
            Resolve => q.resolve.is_some(),
            _ => true,
        });
        q.routes.insert(id.clone(), route);
    }
}

pub(super) fn initial(
    plan: &Plan,
    nodes: &Map<Status>,
    workspaces: &Map<Work>,
    id: &str,
    inputs: &Map<Material>,
    attempt: u64,
) -> Option<Work> {
    let q = plan.queue.as_ref()?;
    let phase = q.routes[id][0];
    let job = plan.job(id);
    let mut work = Work {
        phase,
        answers: Map::new(),
        dependencies: Map::new(),
        report: None,
        slot: "author".into(),
        base: String::new(),
        target: String::new(),
        source: String::new(),
        candidate: String::new(),
        tree: String::new(),
        detail: String::new(),
    };
    if let Some(spec) = q
        .jobs
        .iter()
        .find(|j| j.job_id == job)
        .and_then(|j| j.spec.as_ref())
    {
        for dep in &spec.dependencies {
            if let Some(prior) = q.jobs.iter().find(|j| j.spec_id() == Some(dep.as_str()))
                && !spec.archived.contains_key(dep)
            {
                let delivered = &q.chains[&prior.job_id].deliver;
                work.dependencies
                    .insert(dep.clone(), workspaces[delivered].candidate.clone());
            }
        }
    }
    if phase == Checkout {
        if let Some(audit) = q.audits.get(job) {
            let last = &q.chains[audit.group.last().unwrap()].deliver;
            work.base = workspaces[last].candidate.clone();
        }
        return Some(work);
    }
    if let Status::Succeeded { outputs } = &nodes[&format!("{job}/@base")] {
        work.base = outputs["base"].value.as_str().unwrap().into();
    }
    if let Some(chain) = q.chains.get(job) {
        if id == chain.candidate {
            work.source = inputs["source"].value.as_str().unwrap().into();
            work.slot = format!("integration-{attempt}");
        } else if id == chain.deliver || phase == Cleanup {
            let candidate = &workspaces[&chain.candidate];
            work.target = candidate.target.clone();
            work.candidate = candidate.candidate.clone();
            work.source = candidate.source.clone();
            work.tree = workspaces[&chain.verify].tree.clone();
        } else if id == chain.verify {
            work.tree = inputs["subject"].value.as_str().unwrap().into();
        } else if phase == Copy {
            work.slot = format!("copy-{id}-{attempt}").replace('/', "_");
            for input in inputs.values() {
                if input.source == format!("{}.tree", chain.author) {
                    work.tree = input.value.as_str().unwrap().into();
                } else if [
                    format!("{}.commit", chain.candidate),
                    format!("{}.commit", chain.verify),
                ]
                .contains(&input.source)
                {
                    work.base = input.value.as_str().unwrap().into();
                }
            }
        }
    }
    Some(work)
}

pub(super) enum Next {
    Finish(Outcome),
    Continue(Work),
    Repair(String, String),
    Invalidate(String),
    Wait(String),
    Approval {
        subject: String,
        revision: String,
        message: String,
        approved: Option<Work>,
    },
    Resolve(Work, String),
}

fn completed(key: &str, value: &str, message: &str) -> Next {
    Next::Finish(Outcome::Completed {
        message: message.into(),
        outputs: Map::from([(key.into(), json!(value))]),
    })
}

pub(super) fn transition(plan: &Plan, action: &Action, outcome: &Outcome, d: &Diagnostics) -> Next {
    let Some(mut w) = action.work.clone() else {
        return Next::Finish(outcome.clone());
    };
    let q = plan.queue.as_ref().unwrap();
    let id = &action.node_id;
    let job = plan.job(id);
    let chain = || &q.chains[job];
    let next = |w: &Work, phase| Next::Continue(Work { phase, ..w.clone() });
    let prepare = |w: &Work| {
        next(
            w,
            if q.routes[id].contains(&Prepare) {
                Prepare
            } else {
                Recheck
            },
        )
    };
    let resolve = |mut w: Work, why: String| {
        w.detail = why.clone();
        if q.resolve.is_some() {
            w.phase = Resolve;
            Next::Resolve(w, chain().author.clone())
        } else {
            w.phase = Seal;
            Next::Approval {
                subject: "recheck-integration".into(),
                revision: format!("{},{}", w.target, w.source),
                message: format!(
                    "{}: {why}. Исправьте без коммита и подтвердите сверку.",
                    w.slot
                ),
                approved: Some(w),
            }
        }
    };
    let repair = |why: String| Next::Repair(chain().author.clone(), why);
    let phase = w.phase;
    let (outputs, message) = match outcome {
        Outcome::Fact { fact } => {
            return match fact {
                Fact::ReadyToSeal if phase == Integrate => next(&w, Seal),
                Fact::ReadyToSeal => Next::Finish(Outcome::Failed {
                    message: format!("unexpected merge during {phase:?}"),
                }),
                Fact::Partial if !matches!(phase, FastForward | FinishUpdate) => {
                    Next::Finish(Outcome::Failed {
                        message: format!("unexpected partial delivery during {phase:?}"),
                    })
                }
                Fact::Partial => Next::Approval {
                    subject: "finish-delivery".into(),
                    revision: format!("{},{}", w.target, w.candidate),
                    message: format!(
                        "После обрыва затронутые файлы и индекс совпадают с {}. Подтвердить завершение обновления ссылки {} с {} без записи в файлы?",
                        w.candidate, q.target.branch, w.target
                    ),
                    approved: Some(Work {
                        phase: FinishUpdate,
                        ..w
                    }),
                },
                Fact::Changed(message) => Next::Approval {
                    subject: "replace-assignment".into(),
                    revision: action.attempt_id.clone(),
                    message: format!("{message}. Завершить прежнее назначение без приёмки?"),
                    approved: None,
                },
                Fact::Obstacle(reason) => Next::Wait(reason.clone()),
                Fact::Defect(reason) => repair(reason.clone()),
                Fact::Moved(_) => Next::Invalidate(chain().candidate.clone()),
                Fact::Conflict(why)
                    if phase == Integrate && q.routes[id].contains(&PrepareResolve) =>
                {
                    w.detail = why.clone();
                    next(&w, PrepareResolve)
                }
                Fact::Conflict(why) | Fact::DependencyConflict(why) => resolve(w, why.clone()),
                Fact::Comparison {
                    target,
                    integrated,
                    reusable,
                } => {
                    w.target = target.clone();
                    if *integrated || *reusable {
                        w.candidate = if *integrated {
                            target.clone()
                        } else {
                            w.source.clone()
                        };
                        Next::Continue(Work {
                            phase: Confirm,
                            ..w
                        })
                    } else {
                        next(&w, Integrate)
                    }
                }
            };
        }
        Outcome::Failed { message }
            if matches!(phase, Verify | Recheck) && d.exit_code.is_some_and(|n| n != 0) =>
        {
            let reason = format!(
                "{phase:?} {} {}{}: {message}, exit {}\nstdout: {}\nstderr: {}\nworkspace: {}",
                action.attempt_id,
                w.tree,
                w.candidate,
                d.exit_code.unwrap(),
                d.stdout,
                d.stderr,
                d.workspace.as_deref().unwrap_or("")
            );
            return if phase == Recheck && w.source != w.candidate {
                resolve(w, reason)
            } else {
                repair(reason)
            };
        }
        Outcome::Completed { outputs, message } => (outputs, message),
        _ => return Next::Finish(outcome.clone()),
    };
    match phase {
        Checkout if q.routes[id].contains(&PrepareBase) => {
            w.base = outputs["base"].as_str().unwrap().into();
            next(&w, PrepareBase)
        }
        PrepareBase => completed("base", &w.base, "prepared checkout"),
        PrepareResolve => {
            let detail = w.detail.clone();
            resolve(w, detail)
        }
        Execute if q.routes[id].contains(&AcceptCopy) => {
            w.report = Some(Submission {
                message: message.clone(),
                outputs: outputs.clone(),
                artifacts: d.artifacts.clone(),
            });
            next(&w, AcceptCopy)
        }
        AcceptCopy => {
            let Submission {
                message, outputs, ..
            } = w.report.unwrap();
            Next::Finish(Outcome::Completed { message, outputs })
        }
        Prepare | Copy | CheckCopy | Inspect | Verify | Author | Resolve | Recheck => {
            let route = &q.routes[id];
            next(
                &w,
                route[route.iter().position(|p| *p == phase).unwrap() + 1],
            )
        }
        Integrate | Seal => {
            w.candidate = outputs["commit"].as_str().unwrap().into();
            prepare(&w)
        }
        Confirm => completed("commit", &w.candidate, message),
        CheckCriteria => {
            let assignment = q.jobs.iter().find(|j| j.job_id == job).unwrap();
            let spec = assignment.spec.as_ref().unwrap();

            Next::Approval {
                subject: "accept-criteria".into(),
                revision: format!(
                    "{job}/{}/{},{},{}",
                    assignment.generation, spec.id, w.target, w.candidate
                ),
                message: format!(
                    "Принять критерии {} для кандидата {} на базе {}?\n{}",
                    spec.path,
                    w.candidate,
                    w.target,
                    spec.owner_criteria.join("\n")
                ),
                approved: Some(Work {
                    phase: CheckTarget,
                    ..w
                }),
            }
        }
        CheckTarget if !q.auto_merge && w.target != w.candidate => Next::Approval {
            subject: "deliver".into(),
            revision: format!("{},{}", w.target, w.candidate),
            message: format!(
                "Обновить {} с {} до {}?",
                q.target.branch, w.target, w.candidate
            ),
            approved: Some(Work {
                phase: FastForward,
                ..w
            }),
        },
        CheckTarget => next(&w, FastForward),
        FastForward | FinishUpdate => Next::Finish(Outcome::Completed {
            message: message.clone(),
            outputs: Map::from([
                ("commit".into(), json!(w.candidate)),
                ("base".into(), json!(w.target)),
            ]),
        }),
        _ => Next::Finish(outcome.clone()),
    }
}

pub(super) fn protected(action: &Action) -> bool {
    action
        .work
        .as_ref()
        .is_some_and(|w| matches!(w.phase, FastForward | FinishUpdate | Commit | Seal))
}

pub(super) fn budget<'a>(plan: &'a Plan, id: &'a str, work: &Work) -> Option<&'a str> {
    let q = plan.queue.as_ref()?;
    let chain = q.chains.get(plan.job(id))?;
    (work.phase == Resolve).then_some(chain.author.as_str())
}

pub(super) fn producer(work: Option<&Work>) -> bool {
    work.is_none_or(|w| matches!(w.phase, Author | Execute))
}

pub(super) fn manual(work: &Work) -> bool {
    work.phase == Seal
}

pub(super) fn author<'a>(plan: &'a Plan, id: &str) -> Option<&'a String> {
    Some(&plan.queue.as_ref()?.chains.get(plan.job(id))?.author)
}

impl Plan {
    // A logical output such as the submitted tree may be produced by a
    // later Git action. Only ask the program for its own ports.
    pub fn assignment(&self, id: &str, phase: Option<Phase>) -> Assignment {
        let step = &self.nodes[id];
        let declared = |uses: &str| {
            let def = &self.definitions[uses];
            Assignment {
                uses: uses.into(),
                operation: def.operation.clone(),
                outputs: def.contract.outputs.clone(),
            }
        };
        let Some(phase) = phase else {
            return declared(&step.uses);
        };

        let queue = self.queue.as_ref().unwrap();
        let implementation = || queue.implementation.as_ref().unwrap();
        let command = |uses: &str, argv: &[String]| Assignment {
            uses: uses.into(),
            operation: Operation::Command {
                argv: argv.to_vec(),
            },
            outputs: Map::new(),
        };

        match phase {
            Prepare | PrepareBase | PrepareResolve => command(
                "implementation.prepare",
                implementation().prepare.as_ref().unwrap(),
            ),
            Verify | Recheck => command("implementation.verify", &implementation().verify),
            Resolve => declared(queue.resolve.as_ref().unwrap()),
            Execute => declared(&step.uses),
            Author => Assignment {
                uses: step.uses.clone(),
                operation: self.definitions[&step.uses].operation.clone(),
                outputs: Map::new(),
            },
            _ => Assignment {
                uses: step.uses.clone(),
                operation: Operation::Local,
                outputs: match phase {
                    Checkout | Capture | Commit => {
                        self.definitions[&step.uses].contract.outputs.clone()
                    }
                    Integrate | Seal => {
                        Map::from([("commit".into(), json!({"type":"string","minLength":1}))])
                    }
                    _ => Map::new(),
                },
            },
        }
    }
}

pub(super) fn supplied(project: &Project) -> Result<Map<Workflow>, String> {
    let mut graph: Workflow = parse("builtin implement", IMPLEMENT)?;
    for n in graph.nodes.iter_mut().filter(|n| n.uses == AUTHOR) {
        n.max_repairs = project.implementation.as_ref().map(|i| i.max_repairs);
    }
    Ok(Map::from([("implement".into(), graph)]))
}

pub(crate) fn example(uses: &str) -> Option<(String, Map<String>)> {
    let graph: Workflow = parse("builtin implement", IMPLEMENT).expect("checked builtin");
    let n = graph.nodes.into_iter().find(|n| n.uses == uses)?;
    Some((
        n.id,
        n.inputs
            .into_iter()
            .filter_map(|(key, b)| match b {
                Binding::From { from } => Some((key, from)),
                _ => None,
            })
            .collect(),
    ))
}
