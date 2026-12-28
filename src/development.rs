// The compiler resolves calls and ports before the delivery rule sees a job.
use crate::contract::Phase::*;
use crate::core::{
    Action, Assignment, Catalog, Chain, Definition, Diagnostics, Fact, Map, Material, Names, Next,
    Operation, Outcome, Phase, Plan, Project, Queue, Resolved, Role, Status, Step, Submission,
    Task, Work, Workflow, group_prepare_node, parse, split_group_prepare, split_group_release,
};
use crate::message::msg;
use serde_json::json;

pub(crate) fn register(p: &Project, defs: &mut Map<Definition>) -> Result<Map<Workflow>, String> {
    if p.milestones.iter().any(|m| m.every == 0) {
        return Err("expected positive milestones.every".into());
    }
    let mut supplied = Map::new();
    let Some(settings) = &p.git else {
        if p.integration.is_some() || p.implementation.is_some() || !p.milestones.is_empty() {
            return Err("development settings require [git] with verify".into());
        }
        return Ok(supplied);
    };
    for argv in settings.prepare.iter().chain([&settings.verify]) {
        if argv.first().is_none_or(|s| s.trim().is_empty()) || argv.iter().any(|s| s.contains('\0'))
        {
            return Err("expected git.prepare and git.verify commands with non-empty argv".into());
        }
    }
    let mut add = |key: &str, def: Definition| {
        if let Some(existing) = defs.insert(key.into(), def) {
            let source = existing.package.as_deref().map_or_else(
                || "autopilot.toml".to_owned(),
                |pkg| format!("package {pkg} (autopilot.vendor/{pkg}/autopilot.toml)"),
            );
            Err(format!(
                "operation {key} already registered by built-in and {source}"
            ))
        } else {
            Ok(())
        }
    };
    for (name, role, inputs, outputs, description) in [
        (
            "git.snapshot@1",
            Role::Snapshot,
            &[][..],
            &["tree"][..],
            msg!("Snapshot of the prepared job worktree"),
        ),
        (
            "git.verify@1",
            Role::Verify,
            &["subject"],
            &["commit"],
            msg!("Commit the snapshot and verify a clean copy of the author commit"),
        ),
        (
            "git.candidate@1",
            Role::Candidate,
            &["source"],
            &["commit"],
            msg!(
                "Integrate with the last accepted result and verify the commit again if it is new"
            ),
        ),
        (
            "git.deliver@1",
            Role::Deliver,
            &["candidate"],
            &["base", "commit"],
            msg!(
                "Check the pair of SHAs and accept it into the run journal. The user branch stays as it was."
            ),
        ),
    ] {
        add(
            name,
            Definition::local(inputs, outputs, description, Some(role)),
        )?;
    }
    supplied.insert(
        "git-delivery".into(),
        parse(
            "git-delivery",
            include_str!("development/git-delivery.toml"),
        )?,
    );
    if let Some(implementation) = &p.implementation {
        for (name, body, key, port, task) in [
            (
                "implement",
                include_str!("development/implement.toml"),
                "spec.author@1",
                "spec",
                include_str!("development/implement.txt"),
            ),
            (
                "develop",
                include_str!("development/develop.toml"),
                "prompt.author@1",
                "prompt",
                "Carry out request.inputs.prompt in request.workspace. Do not change the index or HEAD. On a repair, address request.repair. Write for people in the language of the task.",
            ),
        ] {
            let mut def = Definition::local(
                &[port],
                &[],
                msg!("Do the task in a separate worktree"),
                None,
            );
            if implementation.settings != Default::default() {
                def.agent_overrides = Some(implementation.settings.clone());
            }
            def.operation = p.agent_operation(
                &implementation.agent,
                &implementation.settings,
                None,
                Task::Instruction(task.into()),
            );
            add(key, def)?;
            let mut graph: Workflow = parse(name, body)?;
            graph.nodes[0].max_repairs = Some(settings.max_repairs);
            supplied.insert(name.into(), graph);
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
    Ok(supplied)
}

fn unconditional(plan: &Plan, id: &str) -> Result<(), String> {
    let mut current = Some(id);
    while let Some(node) = current {
        if plan.nodes[node].when.is_some() {
            return Err(format!(
                "{id}: conditional {node}.when can skip required step"
            ));
        }
        current = plan.nodes[node].parent.as_deref();
    }
    Ok(())
}

pub(crate) fn configure(catalog: &Catalog, plan: &mut Plan, q: &mut Queue) -> Result<(), String> {
    q.settings = q
        .target
        .as_ref()
        .and(catalog.config.git.clone())
        .map(|git| crate::contract::Delivery {
            git,
            resolve: catalog
                .config
                .integration
                .as_ref()
                .map(|i| i.resolve.clone()),
        });
    let jobs: Vec<_> = q
        .owners()
        .filter(|(_, workflow, _)| catalog.requires_assignment(workflow))
        .map(|(id, _, _)| id.clone())
        .collect();
    let dynamic: Vec<_> = if q.target.is_some() {
        plan.nodes
            .iter()
            .filter(|(_, node)| node.foreach.as_ref().is_some_and(|g| g.members.is_none()))
            .map(|(id, _)| id.clone())
            .collect()
    } else {
        Vec::new()
    };
    if jobs.is_empty() && dynamic.is_empty() {
        return Ok(());
    }

    let before = plan.predecessors()?;
    for job in &jobs {
        let chain = delivery_chain(plan, q, job, &before).map_err(|e| match q.audits.get(job) {
            Some(audit) => format!("{}: {e}", audit.workflow),
            None => e,
        })?;
        if let Some(audit) = q.audits.get(job)
            && chain.candidate.is_none()
        {
            return Err(format!(
                "{}: an audit cannot deliver independently, use git.candidate@1 to join the series",
                audit.workflow
            ));
        }
        // Reopening a parent call does not evaluate its dependencies again.
        let mut inherited = Names::new();
        let mut parent = plan.nodes[&chain.snapshot].parent.as_ref();
        while let Some(p) = parent {
            inherited.extend(plan.nodes[p].needs.iter().cloned());
            parent = plan.nodes[p].parent.as_ref();
        }
        let snapshot = plan.nodes.get_mut(&chain.snapshot).unwrap();
        snapshot.needs.extend(inherited);
        snapshot.revoke_with.extend(chain.author.iter().cloned());

        // Conditional observers that only read the verdict can wait until
        // the last check which could withdraw it, unless explicitly earlier.
        let prefix = format!("{job}/");
        let conditional: Vec<_> = plan
            .nodes
            .range(prefix.clone()..)
            .take_while(|(id, _)| id.starts_with(&prefix))
            .filter(|(_, node)| node.when.is_some())
            .map(|(id, _)| id.clone())
            .collect();
        if !conditional.is_empty() {
            let affected = plan.affected(chain.owner());
            for id in conditional.iter().filter(|id| affected.contains(*id)) {
                for gate in chain.candidate.iter().chain([&chain.verify]) {
                    if !before[gate].contains(id)
                        && !before[id].contains(gate)
                        && !gate.starts_with(&format!("{id}/"))
                    {
                        plan.nodes.get_mut(id).unwrap().needs.insert(gate.clone());
                        break;
                    }
                }
            }
        }
        plan.nodes
            .get_mut(&format!("@cleanup/{job}"))
            .unwrap()
            .revoke_with
            .insert(chain.version().into());
        q.chains.insert(job.clone(), chain);
    }
    for id in &dynamic {
        let job = plan.job(id);
        if let Some(audit) = q.audits.get(job) {
            return Err(format!(
                "{id}: dynamic foreach is not allowed in milestone audit {}",
                audit.workflow
            ));
        }
        if let Some(chain) = q.chains.get(job)
            && !before[&chain.snapshot].contains(id)
        {
            return Err(format!(
                "{id}: dynamic foreach in a delivery job is only allowed before {}",
                chain.snapshot
            ));
        }
    }
    if q.chains.values().any(|chain| chain.candidate.is_some())
        && let Some(resolve) = q.resolver()
    {
        plan.definitions
            .insert(resolve.into(), catalog.definitions[resolve].clone());
    }
    Ok(())
}

fn delivery_chain(plan: &Plan, q: &Queue, job: &str, before: &Map<Names>) -> Result<Chain, String> {
    let budget = q
        .settings
        .as_ref()
        .ok_or("delivery requires [git]")?
        .git
        .max_repairs;
    let prefix = format!("{job}/");
    let members = || plan.nodes.iter().filter(|(id, _)| id.starts_with(&prefix));
    let role = |n: &Step| plan.definitions[&n.uses].role;
    let unique = |expected| -> Result<String, String> {
        let ids: Vec<_> = members()
            .filter(|(_, n)| role(n) == Some(expected))
            .map(|(id, _)| id.clone())
            .collect();
        if ids.len() != 1 {
            return Err(format!(
                "{job}: expected exactly one {expected:?}, got {ids:?}"
            ));
        }
        unconditional(plan, &ids[0])?;
        Ok(ids[0].clone())
    };
    let snapshot = unique(Role::Snapshot)?;
    let verify = unique(Role::Verify)?;
    let candidate = if members().any(|(_, n)| role(n) == Some(Role::Candidate)) {
        Some(unique(Role::Candidate)?)
    } else {
        None
    };
    let deliver = unique(Role::Deliver)?;
    let version = candidate.as_ref().unwrap_or(&verify);
    let integration = candidate
        .iter()
        .map(|id| (id, "source", format!("{verify}.commit")));
    for (id, port, expected) in [(&verify, "subject", format!("{snapshot}.tree"))]
        .into_iter()
        .chain(integration)
        .chain([(&deliver, "candidate", format!("{version}.commit"))])
    {
        if !matches!(&plan.nodes[id].inputs[port],Resolved::From{from} if *from==expected) {
            return Err(format!("{id}.{port}: expected from {expected}"));
        }
    }

    if let Some(export) = plan.nodes[job].exports.get("commit")
        && export != &format!("{deliver}.commit")
    {
        return Err(format!(
            "{job}: outputs.commit must come from {deliver}.commit"
        ));
    }
    let writers: Names = members()
        .filter(|(id, n)| {
            !n.check
                && !plan.is_call(id)
                && before[&snapshot].contains(*id)
                && plan.definitions[&n.uses].operation.is_program()
        })
        .map(|(id, _)| id.clone())
        .collect();
    for (id, n) in members() {
        let op = &plan.definitions[&n.uses].operation;
        if plan.is_call(id) || matches!(op, Operation::Local) {
            continue;
        }
        let approval = matches!(op, Operation::Approval);
        if writers.contains(id) && n.max_repairs.unwrap_or_default() > budget {
            return Err(format!("{id}: maxRepairs exceeds git.maxRepairs={budget}"));
        }
        let mut versions = Map::new();
        for (port, input) in &n.inputs {
            let Resolved::From { from } = input else {
                continue;
            };
            let source = plan.origin(from)?;
            let producer = source.split_once('.').unwrap().0;
            if n.check && port == "subject" && writers.contains(producer) {
                for other in writers.iter().chain([&snapshot]) {
                    if before[other].contains(producer) && !before[other].contains(id) {
                        return Err(format!(
                            "{id}: return to {producer} must finish before {other}"
                        ));
                    }
                }
            }
            if ![&snapshot, &verify, version, &deliver]
                .iter()
                .any(|x| x.as_str() == producer)
            {
                continue;
            }
            versions.insert(port.clone(), source);
            let required = if producer == snapshot && n.check && port == "subject" {
                Some(&verify)
            } else if producer == version || approval && producer != deliver {
                Some(&deliver)
            } else {
                None
            };
            if let Some(gate) = required {
                // Snapshot checks may skip an empty history. Consumers of the
                // commit to accept and approvals have to run on every delivery.
                if gate == &deliver {
                    unconditional(plan, id)?;
                }
                if !before[gate].contains(id) {
                    return Err(format!("{gate} must wait for {id} consuming {source}"));
                }
            }
        }
        if !n.check
            && versions
                .values()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                > 1
        {
            return Err(format!("{id}: ambiguous workspace versions {versions:?}"));
        }
    }
    for a in &writers {
        for b in writers.range(..a.clone()) {
            if !before[a].contains(b) && !before[b].contains(a) {
                return Err(format!("{a}, {b}: unordered writers before {snapshot}"));
            }
        }
    }
    let mut direct = plan.nodes[&snapshot].after.clone();
    if let Some(call) = &plan.nodes[&snapshot].parent
        && matches!(&plan.definitions[&plan.nodes[call].uses].operation,Operation::Workflow{workflow} if workflow=="git-delivery")
    {
        direct.extend(plan.nodes[call].after.iter().cloned());
    }
    let mut authors = direct
        .intersection(&writers)
        .filter(|id| plan.nodes[*id].max_repairs.is_some());
    let author = authors.next().cloned();
    if let Some(a) = &author {
        unconditional(plan, a)?;
        if let Some(b) = authors.next() {
            return Err(format!("{snapshot}: ambiguous repair authors {a}, {b}"));
        }
        if let Some(b) = writers.iter().find(|b| *b != a && !before[a].contains(*b)) {
            return Err(format!(
                "{snapshot}: author {a} must be last writer after {b}"
            ));
        }
    }
    // A command verdict can return the whole submission. Include indirect
    // consumers of the author's own ports, even when snapshot only has after.
    let mut affected = plan.affected(&snapshot);
    if let Some(a) = &author {
        affected.extend(plan.affected(a));
    }
    let mut gates: Vec<_> = std::iter::once(&verify).chain(&candidate).collect();
    if !q.protected.is_empty() {
        gates.push(&snapshot);
    }
    for gate in gates {
        for (id, node) in members() {
            if id == gate
                || !affected.contains(id)
                || before[id].contains(gate)
                || before[gate].contains(id)
                || gate.starts_with(&format!("{id}/"))
            {
                continue;
            }
            // A notification conditioned on a verdict is ordered below,
            // without requiring the delivery to wait for it.
            if node.when.is_some() && !node.inputs.values().any(|binding|matches!(binding,Resolved::From{from} if affected.contains(from.split_once('.').unwrap().0))){
                continue;
            }
            return Err(format!(
                "{id}: order material consumer before or after {gate}"
            ));
        }
    }
    if let Some(edition) = q.editions.get(job) {
        let origin = q
            .jobs
            .iter()
            .find(|j| j.job_id == job)
            .unwrap()
            .source
            .as_ref()
            .unwrap();
        let paths: Names = origin
            .fields
            .iter()
            .filter_map(|(port, key)| {
                let input = format!("{job}/{port}");
                (key == "path" && plan.inputs[&input] == edition.path)
                    .then(|| format!("input.{input}"))
            })
            .collect();
        let assigned = writers.iter().any(|id| {
            unconditional(plan, id).is_ok()
                && plan.nodes[id]
                    .inputs
                    .values()
                    .any(|input| matches!(input,Resolved::From{from} if paths.contains(from)))
        });
        if !assigned {
            return Err(format!(
                "{snapshot}: required writer must consume assigned spec path {} at revision {} for mandatory document checks and acceptance",
                edition.path, origin.revision
            ));
        }
    }
    Ok(Chain {
        check_documents: !q.protected.is_empty(),
        output: format!("{snapshot}.tree"),
        snapshot,
        verify,
        candidate,
        deliver,
        writers,
        author,
        budget,
    })
}

pub(crate) fn routes(plan: &mut Plan) {
    let q = plan.queue.as_ref().unwrap();
    let prepare = q.settings.as_ref().is_some_and(|s| s.git.prepare.is_some());
    for c in q.chains.values() {
        if let Some(candidate) = &c.candidate
            && let Some(review) = plan.reviews.get_mut(candidate)
        {
            review.max_repairs = if q.resolver().is_some() { c.budget } else { 0 };
        }
    }
    let mut routes = Map::new();
    for (id, n) in &plan.nodes {
        let def = &plan.definitions[&n.uses];
        if n.foreach.as_ref().is_some_and(|g| g.members.is_none()) {
            let mut route = vec![GroupCheckout, PrepareGroup, GroupExecute, GroupRelease];
            if !prepare {
                route.retain(|p| *p != PrepareGroup);
            }
            routes.insert(id.clone(), route);
            continue;
        }
        if plan.is_call(id) || matches!(def.operation, Operation::Approval) {
            continue;
        }
        let job = plan.job(id);
        let mut route = match def.role {
            Some(Role::Snapshot) => vec![Capture],
            Some(Role::Verify) => vec![Commit, Copy, Prepare, Inspect, Verify, AcceptCopy],
            Some(Role::Candidate) => vec![
                Integrate,
                PrepareResolve,
                Resolve,
                Seal,
                InspectCandidate,
                Prepare,
                Recheck,
                Confirm,
            ],
            Some(Role::Deliver) => vec![CheckCriteria, CheckTarget],
            None if id == &format!("{job}/@base") => vec![Checkout, PrepareBase],
            None if id == &format!("@cleanup/{job}") => vec![Cleanup],
            None if q.chains.get(job).is_some_and(|c| !c.writers.contains(id)) => {
                vec![Copy, Prepare, Execute, AcceptCopy]
            }
            None if q.chains.contains_key(job) => vec![Author],
            None => vec![Execute],
        };
        route.retain(|p| match p {
            CheckCriteria => q
                .editions
                .get(job)
                .is_some_and(|s| !s.owner_criteria.is_empty()),
            Prepare | PrepareBase | Inspect => prepare,
            PrepareResolve => prepare && q.resolver().is_some(),
            Resolve => q.resolver().is_some(),
            _ => true,
        });
        routes.insert(id.clone(), route);
    }
    plan.queue.as_mut().unwrap().routes = routes;
    for (id, phases) in &plan.queue.as_ref().unwrap().routes {
        if let Some(policy) = &plan.execution.retry {
            let services = phases
                .iter()
                .copied()
                .filter(|p| !p.producer() && !assignment(plan, id, Some(*p)).git())
                .collect::<Vec<_>>();
            if !services.is_empty() {
                plan.nodes.get_mut(id).unwrap().service_retry = Some(crate::core::ServiceRetry {
                    phases: services,
                    retry: policy.filtered(|c| *c == crate::core::RetryCause::Unstarted),
                });
            }
        }
        if plan.nodes[id].timeout_ms.is_some() {
            let timed = phases
                .iter()
                .copied()
                .filter(|p| !assignment(plan, id, Some(*p)).git() && *p != PrepareGroup)
                .collect();
            plan.nodes.get_mut(id).unwrap().timed_phases = timed;
        }
    }
}

pub(crate) fn initial<'a>(
    plan: &Plan,
    status: &dyn Fn(&str) -> &'a Status,
    workspace: &dyn Fn(&str) -> Option<&'a Work>,
    id: &str,
    inputs: &Map<Material>,
    attempt: usize,
) -> Option<Work> {
    let q = plan.queue.as_ref()?;
    let phase = q.routes.get(id)?[0];
    let job = plan.job(id);
    let mut w = Work {
        phase,
        generation: q.generation(job),
        pins: Map::new(),
        dependencies: Map::new(),
        saved_files: Map::new(),
        report: None,
        slot: "author".into(),
        base: String::new(),
        target: String::new(),
        source: String::new(),
        candidate: String::new(),
        tree: String::new(),
        detail: String::new(),
        conflicts: vec![],
    };
    let chain = q.chains.get(job);
    // The references that keep the commit of a finished step.
    let refs = |id: &str, sha: &str| -> Vec<_> {
        let pins = &workspace(id).unwrap().pins;
        let own = pins.iter().filter(|(_, oid)| *oid == sha);
        own.map(|(k, v)| (k.clone(), v.clone())).collect()
    };
    // Only journaled acceptance changes the frontier. Include its object
    // witnesses even for a program about to open a dependent workspace. An
    // independent delivery does not rely on the series.
    if chain.is_none_or(|c| c.candidate.is_some()) {
        for accepted in q.accepted(|id| Some(status(id))) {
            w.pins.extend(refs(accepted.deliver, accepted.sha()));
        }
    }
    if let Some(source) = q
        .jobs
        .iter()
        .find(|j| j.job_id == job)
        .and_then(|j| j.source.as_ref())
    {
        for key in source.requires.keys() {
            let producer = q.producer(&source.name, key).unwrap();
            if let Some(c) = q.chains.get(&producer.job_id) {
                w.dependencies.insert(
                    key.clone(),
                    workspace(&c.deliver).unwrap().candidate.clone(),
                );
            }
        }
    }
    if phase == Checkout {
        w.base = if let Some(bounds) = q.bounds(id, |id| Some(status(id))) {
            bounds["head"].value.as_str().unwrap().into()
        } else {
            q.base(job, |id| Some(status(id))).into()
        };
        return Some(w);
    }
    if phase == GroupCheckout {
        let (group, version) = split_group_prepare(id)?;
        if let Status::Succeeded { outputs } = status(&format!("{job}/@base")) {
            w.base = outputs["base"].value.as_str().unwrap().into();
        }
        w.slot = group_slot(group, version);
        if let Some(each) = &plan.nodes[group].foreach {
            w.detail = match each.from.split_once('.') {
                Some((producer, port)) => match status(producer) {
                    Status::Succeeded { outputs } => outputs.get(port).map_or_else(
                        || each.from.clone(),
                        |m| format!("{} v{}", each.from, m.version),
                    ),
                    _ => each.from.clone(),
                },
                None => each.from.clone(),
            };
        }
        return Some(w);
    }
    if phase == GroupExecute {
        let prep_id = plan.nodes[id]
            .needs
            .iter()
            .find(|n| split_group_prepare(n).is_some())?;
        let prep = workspace(prep_id)?;
        w.slot.clone_from(&prep.slot);
        w.base.clone_from(&prep.base);
        w.generation = prep.generation;
        w.detail.clone_from(&prep.detail);
        return Some(w);
    }
    if phase == GroupRelease {
        let (group, version) = split_group_release(id)?;
        w.slot = group_slot(group, version);
        let prep_id = group_prepare_node(group, version);
        if let Some(prep) = workspace(&prep_id) {
            w.base.clone_from(&prep.base);
            w.generation = prep.generation;
            w.detail.clone_from(&prep.detail);
        } else if let Status::Succeeded { outputs } = status(&format!("{job}/@base")) {
            w.base = outputs["base"].value.as_str().unwrap().into();
        }
        for member in &plan.nodes[id].needs {
            let Status::Succeeded { outputs } = status(member) else {
                continue;
            };
            for (port, material) in outputs {
                if material.source == format!("{member}.{port}")
                    && let Some(hash) = &material.artifact
                {
                    w.saved_files
                        .insert(format!("{member}.{port}"), hash.clone());
                }
            }
        }
        return Some(w);
    }
    // Cleanup checks even intermediate outputs, but only in the checkout
    // where the successful step produced them.
    if phase == Cleanup {
        let mut files = Map::new();
        for node in plan.nodes.keys().filter(|node| plan.job(node) == job) {
            let (Some(producer), Status::Succeeded { outputs }) = (workspace(node), status(node))
            else {
                continue;
            };
            if producer.group_member() {
                continue;
            }
            for (port, material) in outputs {
                if material.source == format!("{node}.{port}")
                    && let Some(hash) = &material.artifact
                    && let Some(path) = material.value.as_str()
                {
                    // The same path may have been written by several ordered
                    // steps. A superseded artifact cannot justify removal.
                    let name = path
                        .split('/')
                        .filter(|part| !matches!(*part, "" | "."))
                        .collect::<Vec<_>>()
                        .join("/");
                    let key = format!("{}/{name}", producer.slot);
                    let latest = files.entry(key).or_insert((material.version, hash));
                    if latest.0 < material.version {
                        *latest = (material.version, hash);
                    }
                }
            }
        }
        w.saved_files = files
            .into_iter()
            .map(|(path, (_, hash))| (path, hash.clone()))
            .collect();
    }

    if let Status::Succeeded { outputs } = status(&format!("{job}/@base")) {
        let checkout = if q.audits.contains_key(job) {
            "head"
        } else {
            "base"
        };
        w.base = outputs[checkout].value.as_str().unwrap().into();
    }
    if let Some(c) = chain {
        if let Status::Succeeded { outputs } = status(&c.snapshot) {
            let tree = &outputs["tree"];
            w.pins.insert(
                tree.attempt_id.clone().unwrap(),
                tree.value.as_str().unwrap().into(),
            );
        }
        // A later attempt than the one which made the commit confirms it.
        for step in std::iter::once(&c.verify).chain(&c.candidate) {
            if let Status::Succeeded { outputs } = status(step) {
                let sha = outputs["commit"].value.as_str().unwrap();
                w.pins.extend(refs(step, sha));
            }
        }
        if c.candidate.as_deref() == Some(id) {
            w.target = q.base(job, |id| Some(status(id))).into();
            w.source = inputs["source"].value.as_str().unwrap().into();
            w.slot = format!("integration-{attempt}");
        } else if id == c.deliver || phase == Cleanup {
            let version = workspace(c.version()).unwrap();
            w.target = version.target.clone();
            w.candidate = version.candidate.clone();
            w.source = version.source.clone();
        } else if id == c.verify {
            w.target = w.base.clone();
            w.tree = inputs["subject"].value.as_str().unwrap().into();
        } else if phase == Copy {
            w.slot = copy(id, &attempt.to_string());
            for (port, m) in inputs {
                if plan.nodes[id].check && port != "subject" {
                    continue;
                }
                if m.source == format!("{}.tree", c.snapshot) {
                    w.tree = m.value.as_str().unwrap().into();
                } else if [c.version(), &c.verify, &c.deliver]
                    .iter()
                    .any(|p| m.source == format!("{p}.commit"))
                    || m.source == format!("{}.base", c.deliver)
                {
                    w.base = m.value.as_str().unwrap().into();
                }
            }
        }
    }
    Some(w)
}

fn copy(id: &str, attempt: &str) -> String {
    format!("copy-{id}-{attempt}").replace('/', "+")
}

fn group_slot(group: &str, version: u64) -> String {
    format!("group-{group}-{version}").replace('/', "+")
}

fn resolve(q: &Queue, job: &str, mut w: Work, why: String) -> Next {
    w.detail = why.clone();
    if q.resolver().is_some() {
        w.phase = Resolve;
        Next::Resolve(w, q.chains[job].owner().into())
    } else {
        w.phase = Seal;
        Next::Approval {
            subject: "recheck-integration".into(),
            revision: format!("{},{},{}", w.target, w.source, w.candidate),
            message: msg!(
                "{slot}: {why}. Fix it without a commit and confirm the check.",
                slot = &w.slot,
                why
            ),
            approved: w,
        }
    }
}

pub(crate) fn reject(plan: &Plan, id: &str, work: &Work, message: String) -> Next {
    let q = plan.queue.as_ref().unwrap();
    let job = plan.job(id);
    if q.chains[job].candidate.as_deref() == Some(id) {
        return resolve(q, job, work.clone(), message);
    }
    Next::Approval {
        subject: "recheck-snapshot".into(),
        revision: format!("{id} {}", work.base),
        message: msg!(
            "{message}. Fix the files in the author's worktree ({slot}), not in a copy, without a commit and confirm a new snapshot.",
            message,
            slot = &work.slot
        ),
        approved: work.clone(),
    }
}

fn completed(key: &str, value: &str, message: &str) -> Next {
    Next::Finish(Outcome::Completed {
        message: message.into(),
        outputs: Map::from([(key.into(), json!(value))]),
    })
}

pub(crate) fn transition(plan: &Plan, action: &Action, outcome: &Outcome, d: &Diagnostics) -> Next {
    let Some(mut w) = action.work.clone() else {
        return Next::Finish(outcome.clone());
    };
    let q = plan.queue.as_ref().unwrap();
    let id = &action.node_id;
    let job = plan.job(id);
    let chain = || &q.chains[job];
    let next = |w: &Work, phase| Next::Continue(Work { phase, ..w.clone() });
    let resolve = |w: Work, why: String| resolve(q, job, w, why);
    let repair = |why: String| Next::Repair(chain().snapshot.clone(), why);
    let phase = w.phase;
    let (outputs, message) = match outcome {
        Outcome::Fact { fact } => {
            return match fact {
                Fact::Candidate { commit, .. } if phase == Commit && !commit.is_empty() => {
                    // From here on the step works on a clean copy of the commit.
                    // The author's worktree stays available for a repair.
                    let (_, attempt) = action.attempt_id.rsplit_once(':').unwrap();
                    w.pins.insert(action.attempt_id.clone(), commit.clone());
                    w.slot = copy(id, attempt);
                    w.base.clone_from(commit);
                    w.source.clone_from(commit);
                    w.candidate.clone_from(commit);
                    w.tree.clear();
                    next(&w, Copy)
                }
                Fact::Candidate { commit, .. }
                    if matches!(phase, Integrate | Seal) && !commit.is_empty() =>
                {
                    w.candidate.clone_from(commit);
                    if phase == Seal {
                        w.pins.insert(action.attempt_id.clone(), commit.clone());
                    }
                    next(&w, InspectCandidate)
                }
                Fact::Candidate { .. } => Next::Finish(Outcome::Failed {
                    message: format!("Invalid candidate during {phase:?}"),
                }),
                Fact::MergeConflict {
                    paths,
                    message,
                    dependency,
                } => {
                    w.conflicts.clone_from(paths);
                    if !dependency && q.routes[id].contains(&PrepareResolve) {
                        w.detail.clone_from(message);
                        next(&w, PrepareResolve)
                    } else {
                        resolve(w, message.clone())
                    }
                }
                Fact::ReadyToSeal if phase == Integrate => next(&w, Seal),
                Fact::ReadyToSeal => Next::Finish(Outcome::Failed {
                    message: format!("unexpected merge during {phase:?}"),
                }),
                Fact::Changed(message) => Next::Wait(msg!(
                    "{message}. Restore the assigned materials and resume the run, or close it and create a new queue from the corrected base.",
                    message
                )),
                Fact::Obstacle(reason) => Next::Wait(reason.as_str().into()),
                // The author repairs only what has not been integrated yet.
                Fact::Defect(reason)
                    if q.chains
                        .get(job)
                        .is_some_and(|c| [&c.snapshot, &c.verify].contains(&id)) =>
                {
                    repair(reason.clone())
                }
                Fact::Defect(reason) => Next::Finish(Outcome::Failed {
                    message: format!("unexpected defect during {phase:?}: {reason}"),
                }),
                Fact::Conflict(why)
                    if phase == Integrate && q.routes[id].contains(&PrepareResolve) =>
                {
                    w.detail = why.clone();
                    next(&w, PrepareResolve)
                }
                Fact::Conflict(why) => resolve(w, why.clone()),
            };
        }
        Outcome::Failed { message }
            if matches!(phase, Verify | Recheck) && d.exit_code.is_some_and(|n| n != 0) =>
        {
            // Verify leaves a copy that nobody reads again, Recheck a worktree
            // where the integration is fixed.
            let place = if phase == Verify {
                "checked copy"
            } else {
                "workspace"
            };
            let reason = format!(
                "{phase:?} {} {}: {message}, exit {}\nstdout: {}\nstderr: {}\n{place}: {}",
                action.attempt_id,
                w.candidate,
                d.exit_code.unwrap(),
                d.stdout,
                d.stderr,
                d.workspace.as_deref().unwrap_or("")
            );
            return if phase == Recheck {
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
        GroupCheckout if q.routes[id].contains(&PrepareGroup) => {
            w.base = outputs["base"].as_str().unwrap().into();
            next(&w, PrepareGroup)
        }
        PrepareGroup => completed("base", &w.base, "prepared group worktree"),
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
        AcceptCopy => match w.report {
            Some(Submission {
                message, outputs, ..
            }) => Next::Finish(Outcome::Completed { message, outputs }),
            None => completed("commit", &w.candidate, message),
        },
        // Without a merge the candidate is the commit checked by verify.
        InspectCandidate if w.source == w.candidate => next(&w, Confirm),
        Prepare | Copy | Inspect | InspectCandidate | Verify | Resolve | Recheck => {
            let route = &q.routes[id];
            next(
                &w,
                route[route.iter().position(|p| *p == phase).unwrap() + 1],
            )
        }
        // A commit without its evidence has not been checked by anyone.
        Commit | Integrate | Seal => Next::Finish(Outcome::Failed {
            message: "Missing candidate evidence".into(),
        }),
        Confirm => completed("commit", &w.candidate, message),
        CheckCriteria => {
            let assignment = q.jobs.iter().find(|j| j.job_id == job).unwrap();
            let spec = &q.editions[job];

            Next::Approval {
                subject: "accept-criteria".into(),
                revision: format!(
                    "{job}/{}/{},{},{}",
                    assignment.generation, spec.id, w.target, w.candidate
                ),
                message: msg!(
                    "Accept criteria {criteria} of job {job} for {target} → {candidate}?\nFull documents of the verified version\n{documents}",
                    criteria = format!("{:?}", spec.owner_criteria),
                    job = &spec.id,
                    target = &w.target,
                    candidate = &w.candidate,
                    documents = message,
                ),
                approved: Work {
                    phase: CheckTarget,
                    ..w
                },
            }
        }
        CheckTarget => Next::Accept {
            base: w.target,
            commit: w.candidate,
            message: message.clone(),
        },
        _ => Next::Finish(outcome.clone()),
    }
}

// Request only the ports produced by this action.
pub(crate) fn assignment(plan: &Plan, id: &str, phase: Option<Phase>) -> Assignment {
    let step = &plan.nodes[id];
    let declared = |uses: &str| {
        let def = &plan.definitions[uses];
        let operation = match &def.operation {
            Operation::Agent { task, .. } if step.agent_call.is_some() => {
                let agent = plan.agent(id).expect("compiled agent call");
                Operation::Agent {
                    agent: agent.name,
                    executor: agent.executor,
                    task: task.clone(),
                    settings: agent.settings,
                }
            }
            other => other.clone(),
        };
        let package = def.package.clone();
        let package_sha256 = package
            .as_ref()
            .map(|name| plan.packages[name].sha256.clone());
        Assignment {
            uses: uses.into(),
            package,
            package_sha256,
            operation,
            outputs: def.contract.outputs.clone(),
        }
    };
    let Some(phase) = phase else {
        return declared(&step.uses);
    };

    let queue = plan.queue.as_ref().unwrap();
    let settings = || &queue.settings.as_ref().unwrap().git;
    let command = |uses: &str, argv: &[String]| Assignment {
        uses: uses.into(),
        package: None,
        package_sha256: None,
        operation: Operation::Command {
            argv: argv.to_vec(),
        },
        outputs: Map::new(),
    };

    match phase {
        Prepare | PrepareBase | PrepareResolve | PrepareGroup => {
            command("git.prepare", settings().prepare.as_ref().unwrap())
        }
        Verify | Recheck => command("git.verify", &settings().verify),
        Resolve => declared(queue.resolver().unwrap()),
        Execute | Author | GroupExecute => declared(&step.uses),
        _ => Assignment {
            uses: step.uses.clone(),
            package: None,
            package_sha256: None,
            operation: Operation::Local,
            outputs: match phase {
                Capture | Commit => plan.definitions[&step.uses].contract.outputs.clone(),
                Checkout | GroupCheckout => {
                    Map::from([("base".into(), json!({"type":"string","minLength":1}))])
                }
                Integrate | Seal => {
                    Map::from([("commit".into(), json!({"type":"string","minLength":1}))])
                }
                _ => Map::new(),
            },
        },
    }
}
