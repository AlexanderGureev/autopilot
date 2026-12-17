use super::{Event, Journal, Plan, Recovery, Runtime, Session, Storage, Target};

pub(crate) trait RunIndex: Storage {
    fn latest(
        &mut self,
        root: &str,
        workflow: Option<&str>,
    ) -> Result<Option<(String, Session)>, String>;
    fn workflows(&self, root: &str) -> Result<Vec<String>, String>;
}

pub(crate) fn locate(
    db: &mut impl RunIndex,
    root: &str,
    address: Option<&str>,
    workflow: Option<&str>,
    discover: impl FnOnce(&str) -> Result<Option<Target>, String>,
) -> Result<Option<(String, Session)>, String> {
    if let Some(id) = address {
        let session = db.read(id)?;
        if session.plan.workspace != root {
            return Err("run belongs to another project".into());
        }
        return Ok(Some((id.into(), session)));
    }
    if workflow.is_some() {
        return db.latest(root, workflow);
    }
    if let Some(target) = discover(root).map_err(|e| format!("{e}. Select --run ID"))? {
        return db.latest(&target.repository, Some(&target.branch));
    }

    let mut options = Vec::new();
    for name in db.workflows(root)? {
        if let Some((id, session)) = db.latest(root, Some(&name))?
            && !session.closed()
        {
            options.push((id, session));
        }
    }

    match options.len() {
        0 => db.latest(root, None),
        1 => Ok(options.pop()),
        _ => Err(format!(
            "select --run from {:?}",
            options
                .iter()
                .map(|(id, s)| (id, &s.plan.workflow))
                .collect::<Vec<_>>()
        )),
    }
}

pub(crate) enum StartError {
    EmptyQueue,
    MissingTool(String),
    Execution(String),
}

impl Session {
    pub(crate) fn start(
        &mut self,
        runtime: &mut (impl Runtime + Recovery),
        db: &mut Journal,
        id: &str,
        mut observe: impl FnMut(&Session) -> bool,
    ) -> Result<(), StartError> {
        if self.state.begun() {
            return Ok(());
        }
        if self.plan.queue.as_ref().is_some_and(|q| q.jobs.is_empty()) {
            return Err(StartError::EmptyQueue);
        }

        preflight(&self.plan).map_err(StartError::MissingTool)?;
        observe(self);

        self.execute_observed(runtime, db, id, Event::Begin { run_id: id.into() }, observe)
            .map_err(StartError::Execution)
    }
}

fn executable(workspace: &str, uses: &str, program: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    let path = std::env::var_os("PATH").unwrap_or_default();
    let executable = |p: &Path| {
        p.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };

    let found = if program.contains('/') {
        executable(&Path::new(workspace).join(program))
    } else {
        std::env::split_paths(&path).any(|p| executable(&p.join(program)))
    };
    if !found {
        return Err(format!(
            "{uses}: executable {program:?} unavailable. Check argv and PATH"
        ));
    }
    Ok(())
}

fn relative(program: &str) -> bool {
    program.contains('/') && std::path::Path::new(program).is_relative()
}

pub(crate) fn preflight(plan: &Plan) -> Result<(), String> {
    let check = |uses: &str, argv: &[String], prepared: bool| {
        if prepared && relative(&argv[0]) {
            return Ok(());
        }

        executable(&plan.workspace, uses, &argv[0])
    };

    let settings = plan.queue.as_ref().and_then(|q| q.implementation.as_ref());
    let prepare = settings.and_then(|cfg| cfg.prepare.as_deref());
    if let Some(argv) = prepare {
        check("implementation.prepare", argv, false)?;
    }
    if let Some(cfg) = settings
        && plan.queue.as_ref().is_some_and(|q| !q.chains.is_empty())
    {
        check("implementation.verify", &cfg.verify, prepare.is_some())?;
    }
    for (uses, def) in &plan.definitions {
        if let Some(argv) = def.operation.argv() {
            check(uses, argv, prepare.is_some())?;
        } else if let super::Operation::Agent { executor, .. } = &def.operation {
            executable(&plan.workspace, uses, executor)?;
        }
    }

    Ok(())
}

pub(super) struct PreparedTools {
    workspace: String,
    programs: super::Map<String>,
}

impl PreparedTools {
    pub(super) fn for_action(
        plan: &Plan,
        action: &super::Action,
        workspace: String,
    ) -> Option<Self> {
        use super::Phase;
        let work = action.work.as_ref()?;
        let queue = plan.queue.as_ref()?;
        let job = plan.job(&action.node_id);
        let mut programs = super::Map::new();
        let mut add = |name: &str, argv: &[String]| {
            if relative(&argv[0]) {
                programs.insert(name.into(), argv[0].clone());
            }
        };

        match work.phase {
            Phase::PrepareBase => {
                for (id, node) in &plan.nodes {
                    if plan.job(id) == job
                        && let Some(argv) = plan.definitions[&node.uses].operation.argv()
                    {
                        add(&node.uses, argv);
                    }
                }
            }
            Phase::Prepare => {
                let uses = &plan.nodes[&action.node_id].uses;
                if let Some(argv) = plan.definitions[uses].operation.argv() {
                    add(uses, argv);
                }
                let chain = queue.chains.get(job)?;
                if [&chain.author, &chain.verify, &chain.candidate].contains(&&action.node_id) {
                    add(
                        "implementation.verify",
                        &queue.implementation.as_ref()?.verify,
                    );
                }
            }
            _ => return None,
        }

        (!programs.is_empty()).then_some(Self {
            workspace,
            programs,
        })
    }

    pub(super) fn check(self, outcome: &mut super::Outcome) {
        if !matches!(outcome, super::Outcome::Completed { .. }) {
            return;
        }

        for (uses, program) in self.programs {
            if let Err(message) = executable(&self.workspace, &uses, &program) {
                *outcome = super::Outcome::Failed {
                    message: format!("missing_tool after prepare: {message}"),
                };
                return;
            }
        }
    }
}
