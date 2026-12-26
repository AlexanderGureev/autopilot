use std::path::{Path, PathBuf};

use super::{Build, Error, Plan, Session, Target};
use crate::message::msg;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Address {
    pub id: String,
    pub workspace: String,
    pub scope: Scope,
    pub build: Build,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Scope {
    Direct(String),
    Local,
    Git(Target),
}

impl Plan {
    pub(super) fn pin_programs(
        &mut self,
        packages_root: Option<&Path>,
        run_id: Option<&str>,
    ) -> Result<(), Error> {
        let default_vendor = Path::new(&self.workspace).join(super::packages::VENDOR_DIR);
        let pkg_root = packages_root.unwrap_or(&default_vendor);
        for (name, definition) in &mut self.definitions {
            if let super::Operation::External {
                reuse: true,
                argv,
                program_sha256: digest @ None,
            } = &mut definition.operation
            {
                let root = if let Some(pkg) = &definition.package {
                    let expected = &self.packages[pkg].sha256;
                    if let Some(id) = run_id {
                        super::packages::verify_pinned(id, pkg_root, pkg, expected)
                            .map_err(|e| Error::Storage(e.into()))?
                    } else {
                        let dir = pkg_root.join(pkg);
                        let tree = super::packages::walk_tree(&dir).map_err(|why| {
                            Error::project(format!("package {pkg}: {why}").into())
                        })?;
                        if tree.sha256 != *expected {
                            return Err(Error::Conflict(
                                format!("package {pkg}: changed during planning").into(),
                            ));
                        }
                        dir
                    }
                } else {
                    PathBuf::from(&self.workspace)
                };
                let version =
                    program_version(&root.to_string_lossy(), name, &argv[0]).map_err(|why| {
                        let id = self
                            .nodes
                            .iter()
                            .find(|(_, step)| step.uses == *name)
                            .unwrap()
                            .0;
                        Error::project(format!("{id}: {name} reuse: {why}").into())
                    })?;
                *digest = Some(version);
            }
        }
        Ok(())
    }

    // Preview and tool discovery must use the same assignment as Engine.
    pub(crate) fn assignment(&self, id: &str, phase: Option<super::Phase>) -> super::Assignment {
        (Session::PROCESS.assignment)(self, id, phase)
    }

    pub(crate) fn scope(&self) -> Scope {
        match &self.queue {
            None => Scope::Direct(self.workflow.clone()),
            Some(q) => q.target.clone().map_or(Scope::Local, Scope::Git),
        }
    }
}

impl Address {
    pub fn matches(&self, plan: &Plan) -> bool {
        self.workspace == plan.workspace && self.scope == plan.scope()
    }

    pub fn key(&self) -> (&str, &str, &str) {
        match &self.scope {
            Scope::Direct(name) => ("direct", &self.workspace, name),
            Scope::Local => ("local", &self.workspace, ""),
            Scope::Git(target) => ("git", &target.repository, &target.branch),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Entry {
    pub address: Address,
    pub version: usize,
    pub closed: bool,
    pub created: i64,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) enum Destination {
    Saved(Entry),
    Notify {
        entry: Entry,
        slots: usize,
    },
    New {
        previous: Option<String>,
        build: Build,
        request: Selection,
    },
}

#[derive(PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Selection {
    Id(String),
    Direct(String, String),
    Queue(String, Option<Target>),
    Project(String, Option<Target>),
}

// The index is in reverse creation order. Selection never opens a private plan.
fn locate(entries: &[Entry], request: &Selection) -> Result<Option<Entry>, String> {
    if let Selection::Id(id) = request {
        return entries
            .iter()
            .find(|e| e.address.id == *id)
            .cloned()
            .map(Some)
            .ok_or_else(|| format!("unknown run {id}"));
    }

    let mut matching = entries.iter().filter(|e| {
        let a = &e.address;
        match (request, &a.scope) {
            (Selection::Direct(root, name), Scope::Direct(w)) => &a.workspace == root && name == w,
            (Selection::Project(root, _), Scope::Direct(_)) => &a.workspace == root,
            (Selection::Project(root, None) | Selection::Queue(root, None), Scope::Local) => {
                &a.workspace == root
            }
            (Selection::Project(_, Some(t)) | Selection::Queue(_, Some(t)), Scope::Git(g)) => {
                g.repository == t.repository && g.branch == t.branch
            }
            _ => false,
        }
    });

    if !matches!(request, Selection::Project(..)) {
        return Ok(matching.next().cloned());
    }

    let open: Vec<_> = matching.clone().filter(|e| !e.closed).collect();
    match open.as_slice() {
        [] => Ok(matching.next().cloned()),
        [one] => Ok(Some((*one).clone())),
        _ => Err(format!(
            "select --run from {:?}",
            open.iter()
                .map(|e| (&e.address.id, e.address.key()))
                .collect::<Vec<_>>()
        )),
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Use {
    Read,
    Control,
    Cancel { clean: bool },
    Preview,
    RetryPreview,
    Edit,
    Create,
    Start,
}

pub(crate) enum Route {
    Saved(Entry),
    Vacant { previous: Option<String> },
}

impl Destination {
    // Check only the address chosen before exec. Never look up a new "latest"
    // when a branch, job list or queue changed during the transfer.
    pub fn confirm(self, request: &Selection, usage: Use) -> Result<Route, String> {
        match self {
            Self::Saved(entry) => locate(std::slice::from_ref(&entry), request)?
                .map(Route::Saved)
                .ok_or_else(|| "run scope changed during transfer".into()),
            Self::New {
                previous,
                request: selected,
                ..
            } if usage == Use::Create && &selected == request => Ok(Route::Vacant { previous }),
            Self::New { .. } => Err("creation scope changed during transfer".into()),
            Self::Notify { .. } => Err("unexpected notification transfer".into()),
        }
    }
}

pub(crate) fn select(entries: &[Entry], request: &Selection, usage: Use) -> Result<Route, String> {
    let entry = locate(entries, request)?;
    if let Some(entry) = entry {
        if !entry.closed
            || matches!(usage, Use::Read | Use::Control | Use::RetryPreview)
            || matches!((usage, request), (Use::Cancel { .. }, Selection::Id(_)))
        {
            return Ok(Route::Saved(entry));
        }
        return Ok(Route::Vacant {
            previous: Some(entry.address.id),
        });
    }

    Ok(Route::Vacant { previous: None })
}

impl Entry {
    pub fn validate(&self, usage: Use, session: &Session) -> Result<(), Error> {
        if !matches!(usage, Use::Create | Use::Edit | Use::Start) {
            return Ok(());
        }

        // Once begun, a repeated run only reports the selected queue's progress.
        let reporting = usage == Use::Start && session.state.begun();
        let changed = !matches!(self.address.scope, Scope::Direct(_))
            && self.version != session.history.len();

        if session.closed() || (changed && !reporting) {
            return Err(Error::Conflict(msg!(
                "The version of the selected run has changed"
            )));
        }

        Ok(())
    }
}

impl super::Catalog {
    fn agent<'a>(&'a self, uses: &'a str) -> Option<(&'a str, &'a str)> {
        let name = self
            .definitions
            .get(uses)?
            .role
            .and_then(|role| role.agent(self.config.integration.as_ref()))
            .unwrap_or(uses);
        let super::Operation::Agent { executor, .. } = &self.definitions[name].operation else {
            return None;
        };
        Some((name, executor))
    }

    pub(crate) fn check_declarations(
        &self,
        check: impl Fn(&str, &super::AgentSettings) -> Result<(), String>,
    ) -> Result<(), String> {
        if let Some(author) = &self.config.implementation {
            check(&author.executor, &author.settings)
                .map_err(|e| format!("autopilot.toml [implementation] {}: {e}", author.executor))?;
        }
        for (name, def) in &self.definitions {
            if let super::Operation::Agent {
                executor, settings, ..
            } = &def.operation
            {
                let file = def.package.as_deref().map_or_else(
                    || "autopilot.toml".to_owned(),
                    |pkg| format!("autopilot.vendor/{pkg}/autopilot.toml"),
                );
                check(executor, settings)
                    .map_err(|e| format!("{file} operations.{name} {executor}: {e}"))?;
            }
        }
        for graph in self.graphs.values() {
            for node in &graph.source.nodes {
                if let Some((_, executor)) = self.agent(&node.uses) {
                    check(executor, &node.settings)
                        .map_err(|e| format!("{} {} {executor}: {e}", graph.file, node.id))?;
                }
            }
        }
        Ok(())
    }

    // Only the chosen plan has to supply a complete combination. In
    // particular, an operation may leave the model to individual callers.
    pub(crate) fn check_calls(
        &self,
        plan: &Plan,
        check: impl Fn(&str, &super::AgentSettings) -> Result<(), String>,
    ) -> Result<(), String> {
        for (id, step) in &plan.nodes {
            if step.internal_to.is_some()
                || step.foreach.as_ref().is_some_and(|g| g.members.is_some())
            {
                continue;
            }
            let Some((uses, executor)) = self.agent(&step.uses) else {
                continue;
            };
            if let Err(e) = check(executor, &step.settings) {
                let declaration = step
                    .parent
                    .as_ref()
                    .map(|p| &plan.nodes[p])
                    .filter(|p| p.foreach.is_some())
                    .unwrap_or(step);
                let workflow = declaration
                    .parent
                    .as_ref()
                    .and_then(|parent| {
                        match &plan.definitions[&plan.nodes[parent].uses].operation {
                            super::Operation::Workflow { workflow } => Some(workflow),
                            _ => None,
                        }
                    })
                    .unwrap_or(&plan.workflow);
                let node = if declaration.foreach.is_some() && step.foreach.is_none() {
                    step.parent.as_deref().unwrap()
                } else {
                    id
                }
                .rsplit('/')
                .next()
                .unwrap();
                let inherited = self.graphs[workflow].source.nodes.iter().any(|n| {
                    n.id == node && n.settings.effort.is_none() && step.settings.effort.is_some()
                });
                let origin = if inherited {
                    format!(" (effort from {uses})")
                } else {
                    String::new()
                };
                return Err(format!(
                    "{} {id} {executor}: {e}{origin}",
                    self.graphs[workflow].file
                ));
            }
        }
        Ok(())
    }
}

pub(crate) fn executable(workspace: &str, uses: &str, program: &str) -> Result<String, String> {
    use std::path::Path;

    let path = std::env::var_os("PATH").unwrap_or_default();
    // The bits of the mode may permit somebody else.
    let executable =
        |p: &Path| p.is_file() && rustix::fs::access(p, rustix::fs::Access::EXEC_OK).is_ok();

    let root = Path::new(workspace);
    let found = if program.contains('/') {
        Some(root.join(program)).filter(|p| executable(p))
    } else {
        std::env::split_paths(&path)
            .map(|p| root.join(p).join(program))
            .find(|p| executable(p))
    };

    found
        .and_then(|p| p.into_os_string().into_string().ok())
        .ok_or_else(|| format!("{uses}: executable {program:?} unavailable. Check argv and PATH"))
}

pub(super) fn launch(
    workspace: &str,
    run_id: &str,
    packages_root: &Path,
    identity: String,
    action: &super::Action,
    provider: impl Fn(&str) -> Option<&'static str>,
) -> Result<super::Launch, String> {
    let a = &action.assignment;
    let program = program(a, &provider)?;
    let root = a.verify_and_root(workspace, run_id, packages_root)?;

    Ok(super::Launch::Program {
        program: executable(&root.to_string_lossy(), &a.uses, program)?,
        identity,
    })
}

fn program_version(root: &str, uses: &str, path: &str) -> Result<String, String> {
    let (hash, _) = super::materials::snapshot(Path::new(root), path, std::io::sink())
        .map_err(|e| format!("{path}: {e}"))?;
    executable(root, uses, path)?;
    Ok(hash)
}

impl super::Assignment {
    pub(super) fn verify_and_root(
        &self,
        workspace: &str,
        run_id: &str,
        packages_root: &Path,
    ) -> Result<PathBuf, String> {
        let pkg_dir = if let Some(pin) = PinnedPackage::new(run_id, packages_root, self) {
            Some(pin.verify()?)
        } else {
            None
        };
        let root = if let Some(dir) = pkg_dir
            && self.provider().is_none()
            && self.operation.argv().is_some_and(|argv| relative(&argv[0]))
        {
            dir
        } else {
            PathBuf::from(workspace)
        };
        if let Some(pin) = PinnedProgram::new(&root.to_string_lossy(), self) {
            pin.verify()?;
        }
        Ok(root)
    }

    pub(super) fn verify_program(
        &self,
        workspace: &str,
        run_id: &str,
        packages_root: &Path,
    ) -> Result<(), String> {
        self.verify_and_root(workspace, run_id, packages_root)?;
        Ok(())
    }
}

pub(crate) struct PinnedPackage {
    run_id: String,
    packages_root: PathBuf,
    package: String,
    hash: String,
}

impl PinnedPackage {
    pub fn new(run_id: &str, packages_root: &Path, a: &super::Assignment) -> Option<Self> {
        let package = a.package.as_ref()?.clone();
        let hash = a.package_sha256.clone().unwrap_or_default();
        Some(Self {
            run_id: run_id.into(),
            packages_root: packages_root.to_path_buf(),
            package,
            hash,
        })
    }

    pub fn verify(&self) -> Result<PathBuf, String> {
        super::packages::verify_pinned(&self.run_id, &self.packages_root, &self.package, &self.hash)
    }
}

pub(crate) struct PinnedProgram {
    root: String,
    path: String,
    uses: String,
    hash: String,
}

impl PinnedProgram {
    pub fn new(root: &str, a: &super::Assignment) -> Option<Self> {
        Some(Self {
            hash: a.operation.pin()?.into(),
            root: root.into(),
            uses: a.uses.clone(),
            path: a.operation.argv().unwrap()[0].clone(),
        })
    }

    pub fn verify(&self) -> Result<(), String> {
        let actual = program_version(&self.root, &self.uses, &self.path)?;
        if actual != self.hash {
            return Err(format!(
                "{}: program changed in this run (expected {}, found {actual})",
                self.uses, self.hash
            ));
        }
        Ok(())
    }
}

fn relative(program: &str) -> bool {
    program.contains('/') && Path::new(program).is_relative()
}

fn program<'a>(
    a: &'a super::Assignment,
    provider: &impl Fn(&str) -> Option<&'static str>,
) -> Result<&'a str, String> {
    match a.provider() {
        Some(key) => provider(key).ok_or_else(|| format!("unknown executor {key}")),
        None => Ok(&a.operation.argv().unwrap()[0]),
    }
}

pub(crate) fn preflight(
    plan: &Plan,
    packages_root: Option<&Path>,
    run_id: Option<&str>,
    provider: impl Fn(&str) -> Option<&'static str>,
) -> Result<(), Error> {
    let git = plan.queue.as_ref().is_some_and(|q| q.target.is_some());
    let default_vendor = Path::new(&plan.workspace).join(super::packages::VENDOR_DIR);
    let pkg_root = packages_root.unwrap_or(&default_vendor);
    let mut checked = super::Names::new();
    for id in plan.nodes.keys().filter(|id| {
        !plan.is_call(id)
            || plan.nodes[*id]
                .foreach
                .as_ref()
                .is_some_and(|g| g.members.is_none())
    }) {
        let route = plan.queue.as_ref().and_then(|q| q.routes.get(id));
        let phases = route
            .into_iter()
            .flatten()
            .copied()
            .map(Some)
            .chain(route.is_none().then_some(None));
        for phase in phases {
            let action = plan.assignment(id, phase);
            if !action.operation.is_program() || !checked.insert(action.uses.clone()) {
                continue;
            }

            let program = program(&action, &provider).map_err(|e| Error::MissingTool(e.into()))?;
            if let Some(pkg) = &action.package {
                let expected = action.package_sha256.as_deref().ok_or_else(|| {
                    Error::Storage(format!("{}: missing package digest", action.uses).into())
                })?;
                let dir = if let Some(id) = run_id {
                    super::packages::verify_pinned(id, pkg_root, pkg, expected)
                        .map_err(|e| Error::Storage(e.into()))?
                } else {
                    let dir = pkg_root.join(pkg);
                    let tree = super::packages::walk_tree(&dir).map_err(|why| {
                        Error::Conflict(
                            format!("package {pkg}: changed before run start ({why})").into(),
                        )
                    })?;
                    if tree.sha256 != expected {
                        return Err(Error::Conflict(
                            format!("package {pkg}: changed before run start").into(),
                        ));
                    }
                    dir
                };
                if action.operation.reusable() {
                    continue;
                }
                let root = if action.provider().is_none() && relative(program) {
                    dir.to_string_lossy().into_owned()
                } else {
                    plan.workspace.clone()
                };
                executable(&root, &action.uses, program)
                    .map_err(|e| Error::MissingTool(e.into()))?;
                continue;
            }
            if action.operation.reusable() || git && relative(program) {
                continue;
            }
            executable(&plan.workspace, &action.uses, program)
                .map_err(|e| Error::MissingTool(e.into()))?;
        }
    }
    Ok(())
}

pub(crate) enum PreparedTools {
    Git {
        workspace: String,
        programs: super::Map<String>,
    },
    Pinned {
        package: Option<PinnedPackage>,
        program: Option<PinnedProgram>,
    },
}

impl PreparedTools {
    pub(super) fn pinned(
        workspace: &str,
        run_id: &str,
        packages_root: &Path,
        a: &super::Assignment,
    ) -> Option<Self> {
        let package = PinnedPackage::new(run_id, packages_root, a);
        let root = if let Some(pkg) = &a.package
            && a.provider().is_none()
            && a.operation.argv().is_some_and(|argv| relative(&argv[0]))
        {
            packages_root.join(pkg).to_string_lossy().into_owned()
        } else {
            workspace.to_owned()
        };
        let program = PinnedProgram::new(&root, a);
        if package.is_some() || program.is_some() {
            Some(Self::Pinned { package, program })
        } else {
            None
        }
    }

    pub(super) fn for_action(
        plan: &Plan,
        run_id: &str,
        packages_root: &Path,
        action: &super::Action,
        workspace: String,
    ) -> Option<Self> {
        use super::Phase;
        if let Some(pinned) =
            Self::pinned(&plan.workspace, run_id, packages_root, &action.assignment)
        {
            return Some(pinned);
        }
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
                        && !plan.is_call(id)
                        && queue
                            .chains
                            .get(job)
                            .is_none_or(|chain| chain.writers.contains(id))
                        && plan.definitions[&node.uses].package.is_none()
                        && let Some(argv) = plan.definitions[&node.uses].operation.argv()
                    {
                        add(&node.uses, argv);
                    }
                }
            }
            Phase::PrepareGroup => {
                let group = plan.nodes[&action.node_id].parent.as_deref()?;
                let uses = &plan.nodes[group].uses;
                if let Some(argv) = plan.definitions[uses].operation.argv() {
                    add(uses, argv);
                }
            }
            Phase::Prepare => {
                let uses = &plan.nodes[&action.node_id].uses;
                if plan.definitions[uses].package.is_none()
                    && let Some(argv) = plan.definitions[uses].operation.argv()
                {
                    add(uses, argv);
                }
                let chain = queue.chains.get(job)?;
                if std::iter::once(&chain.verify)
                    .chain(&chain.candidate)
                    .any(|id| *id == action.node_id)
                {
                    add("git.verify", &queue.settings.as_ref()?.git.verify);
                }
            }
            _ => return None,
        }

        (!programs.is_empty()).then_some(Self::Git {
            workspace,
            programs,
        })
    }

    pub(crate) fn verify_before_start(&self) -> Result<(), String> {
        if let Self::Pinned { package, program } = self {
            if let Some(pkg) = package {
                pkg.verify()?;
            }
            if let Some(prog) = program {
                prog.verify()?;
            }
        }
        Ok(())
    }

    pub(crate) fn check(self, outcome: &mut super::Outcome, diagnostics: &mut super::Diagnostics) {
        if !matches!(outcome, super::Outcome::Completed { .. }) {
            return;
        }

        let (workspace, programs) = match self {
            Self::Pinned { package, program } => {
                if let Some(pkg) = package
                    && let Err(message) = pkg.verify()
                {
                    diagnostics.artifacts.clear();
                    *outcome = super::Outcome::Failed { message };
                    return;
                }
                if let Some(prog) = program
                    && let Err(message) = prog.verify()
                {
                    diagnostics.artifacts.clear();
                    *outcome = super::Outcome::Failed { message };
                }
                return;
            }
            Self::Git {
                workspace,
                programs,
            } => (workspace, programs),
        };
        for (uses, program) in programs {
            if let Err(message) = executable(&workspace, &uses, &program) {
                diagnostics.missing_tool = Some(program);
                *outcome = super::Outcome::Failed {
                    message: format!("missing_tool after prepare: {message}"),
                };
                return;
            }
        }
    }
}
