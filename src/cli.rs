pub(crate) mod cleanup;
pub(crate) mod commands;
pub(crate) mod examples;
pub(crate) mod help;
pub(crate) use cleanup::confirm;

use crate::locale::{Locale, tr};
use crate::message::{Message, msg};
mod changes;
mod keys;
mod manual;
mod observation;
pub(crate) mod plan;
mod terminal;
pub(crate) mod watch;

pub(crate) fn active_queue() -> Message {
    Message::joined(
        "\n",
        [
            msg!("If dispatch is permitted, the driver may dispatch jobs right after the write."),
            msg!(
                "On a pause and after stop, resume or an explicit continuation in retry is needed."
            ),
        ],
    )
}

use clap::{CommandFactory, Parser, Subcommand};
use observation::{command_line, package_line, safe, single_line, size};
use serde_json::{Value, json};
use std::fmt::Write;

#[derive(Parser)]
#[command(
    version,
    disable_help_subcommand = true,
    before_help = "Agents, start with autopilot get",
    about = "Run TOML workflows with commands and AI agents locally. Public alpha.\nUse trusted programs and providers. They run with your permissions."
)]
pub(crate) struct Args {
    /// JSON on stdout, JSONL for events, watch and logs --follow
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Show the runs of all branches and direct workflows of this workspace
    #[command(after_help = "ap history --json")]
    History,

    /// Remove the materials of free closed runs in this directory for good
    #[command(after_help = "ap clean --dry-run")]
    Clean {
        /// One runId from ap history. Confirm possible losses in a terminal
        #[arg(long)]
        run: Option<String>,
        /// Only show the plan. Without this flag a common clean needs the answer yes in a terminal
        #[arg(long)]
        dry_run: bool,
    },

    /// Update the managed CLI installation over the network or choose a channel
    #[command(after_help = "ap update stable")]
    Update {
        /// Without an argument the current channel stays. nightly is experimental
        #[arg(value_parser = ["stable", "nightly"])]
        channel: Option<String>,
    },

    /// Synchronize declared Git packages into autopilot.vendor and autopilot.lock
    #[command(after_help = "ap sync")]
    Sync {
        /// Check for new versions over the network without changing the project
        #[arg(long)]
        dry_run: bool,
    },

    /// Open the live gallery or run one offline example by name
    #[command(after_help = "ap demo")]
    Demo {
        /// Exact name from ap get demo
        name: Option<String>,
    },

    /// Show the root help or the help of a command
    #[command(after_help = "ap help plan")]
    Help {
        /// A command name from ap get commands
        command: Option<String>,
    },

    /// Open the guide, command help or examples
    #[command(after_help = "ap get examples checks")]
    Get {
        /// commands, a command name, examples, agents, workflows or operations. Without a topic, the guide
        topic: Option<String>,
        /// Only for the card of an example, an agent, a workflow or an operation (name@version) from the list
        name: Option<String>,
    },

    /// Show the records of a source, differences and obstacles
    #[command(after_help = "ap available --json")]
    Available {
        #[arg(long)]
        source: Option<String>,
    },

    /// Show the queue jobs, their priority, links, barriers and state
    #[command(after_help = "ap queue")]
    Queue,

    /// Add jobs to the project queue without starting a driver
    #[command(after_help = "ap add 010 --workflow implement --dry-run")]
    Add {
        /// A source from autopilot.toml (required if there are several)
        #[arg(long, requires = "sources")]
        source: Option<String>,
        /// Keys from ap available. Otherwise --all or --workflow
        #[arg(group = "sources", required_unless_present_any = ["all", "workflow", "input"])]
        keys: Vec<String>,
        /// A workflow from ap get workflows. By default the workflow of the source
        #[arg(long)]
        workflow: Option<String>,
        /// name=value for --workflow without a source. Can be repeated
        #[arg(long, requires = "workflow", conflicts_with_all = ["keys", "with_deps", "replace"])]
        input: Vec<String>,
        /// All available unassigned records instead of a list. Excludes --replace and --input
        #[arg(long, group = "sources", conflicts_with_all = ["keys", "replace", "input"])]
        all: bool,
        /// Add the missing dependencies of the records or of --all
        #[arg(long, requires = "sources")]
        with_deps: bool,
        /// Replace the assignment of one record. After dispatch only for a failed files record in local
        #[arg(long, requires = "keys")]
        replace: bool,
        /// Wait for a jobId from ap queue. Can be repeated
        #[arg(long)]
        after: Vec<String>,
        /// Check the change and the plan without a write
        #[arg(long)]
        dry_run: bool,
    },

    /// Change the priority of a waiting job and keep its dependencies
    #[command(after_help = "ap move J2 --first")]
    Move {
        /// A jobId from ap queue
        id: String,
        /// To the front of the queue. Choose --first or --before
        #[arg(long, required_unless_present = "before", conflicts_with = "before")]
        first: bool,
        /// Before the given job
        #[arg(long)]
        before: Option<String>,
    },

    /// Remove a waiting job without consumers
    #[command(after_help = "ap remove J2")]
    Remove {
        /// A jobId from ap queue
        id: String,
        /// Allow the removal of a stopped and reconciled job without consumers
        #[arg(long)]
        abandon: bool,
    },

    /// Check and show the plan without starting programs
    #[command(after_help = "ap plan --workflow checks --graph")]
    Plan {
        /// A direct workflow from ap get workflows. Without it, the project queue
        #[arg(long)]
        workflow: Option<String>,
        /// name=value for --workflow. Can be repeated
        #[arg(long, requires = "workflow")]
        input: Vec<String>,
        /// An expandable Markdown diagram. Excludes --json with the full plan
        #[arg(long, conflicts_with = "json")]
        graph: bool,
    },

    /// Run a trusted project once the plan is checked and the owner has asked
    #[command(after_help = "ap run --workflow checks")]
    Run {
        /// A direct workflow from ap get workflows. Without it, the saved project queue
        #[arg(long)]
        workflow: Option<String>,
        /// name=value for --workflow. Can be repeated
        #[arg(long, requires = "workflow")]
        input: Vec<String>,
    },

    #[command(flatten)]
    Saved(Control),

    /// Simulate a graph without executing it, or check a built-in scenario
    #[command(after_help = "ap simulate --scenario blocked-and-resume --seed 42")]
    Simulate {
        /// A direct workflow instead of the project queue. Excludes --scenario
        #[arg(long, conflicts_with = "scenario")]
        workflow: Option<String>,
        /// name=value for --workflow. Can be repeated
        #[arg(long, requires = "workflow", conflicts_with_all = ["scenario", "seed"])]
        input: Vec<String>,
        /// JSON with the answers of the steps of a direct graph. Format and examples in ap get simulate
        #[arg(long, requires = "workflow", conflicts_with_all = ["scenario", "seed"], value_name = "FILE.json")]
        answers: Option<std::path::PathBuf>,
        /// A scenario from ap get simulate --json with set answers, without a project
        #[arg(long)]
        scenario: Option<String>,
        /// A number to repeat a run, only with --scenario, 0 by default
        #[arg(long, requires = "scenario", conflicts_with = "workflow")]
        seed: Option<u64>,
    },

    #[command(name = "internal-exec", hide = true, disable_help_flag = true)]
    InternalExec {
        #[arg(long, allow_hyphen_values = true)]
        server_socket: Option<std::path::PathBuf>,
        call: String,
        #[arg(last = true, allow_hyphen_values = true)]
        argv: Vec<String>,
    },

    #[command(name = "internal-guard", hide = true, disable_help_flag = true)]
    InternalGuard {
        #[arg(long, allow_hyphen_values = true)]
        server_socket: Option<std::path::PathBuf>,
        group: Option<i32>,
        #[arg(last = true, allow_hyphen_values = true)]
        server: Vec<std::ffi::OsString>,
    },

    #[command(name = "internal-install", hide = true, disable_help_flag = true)]
    InternalInstall { tag: String },

    #[command(name = "internal-transfer", hide = true, disable_help_flag = true)]
    InternalTransfer {
        #[arg(long)]
        handoff: Option<String>,
        destination: String,
        #[arg(last = true, allow_hyphen_values = true)]
        args: Vec<std::ffi::OsString>,
    },
}

#[derive(Subcommand)]
pub(crate) enum Control {
    /// Show the state of a run, its driver and the next actions
    #[command(after_help = "ap status --workflow checks --json")]
    Status {
        /// A direct workflow in the current directory. Excludes --run
        #[arg(long, conflicts_with = "run")]
        workflow: Option<String>,
        /// A runId from ap history to read from any directory
        #[arg(long)]
        run: Option<String>,
    },

    /// Watch from a second terminal and, in the workspace, control the run too
    #[command(after_help = "ap watch --workflow checks")]
    Watch {
        /// A direct workflow in the current directory. Excludes --run
        #[arg(long, conflicts_with = "run")]
        workflow: Option<String>,
        /// A runId from ap history to read from any directory
        #[arg(long)]
        run: Option<String>,
        /// With --json skip the summaries up to and including the given cursor
        #[arg(long, requires = "json")]
        since: Option<usize>,
    },

    /// Show a step, a job or an attempt and why it waits
    #[command(after_help = "ap inspect --run ID --attempt A --json")]
    Inspect {
        /// A jobId or a step path from the plan. Required without --attempt
        #[arg(required_unless_present = "attempt", conflicts_with = "attempt")]
        id: Option<String>,
        /// An attemptId from status or inspect instead of the ID. Requires --run
        #[arg(long, requires = "run")]
        attempt: Option<String>,
        /// A runId from ap history
        #[arg(long)]
        run: Option<String>,
    },

    /// Show the visible activity of a job, a step or one attempt
    #[command(after_help = "ap logs --run ID --attempt A --tail 0 --follow")]
    Logs {
        /// A jobId or a step path from the plan, earlier assignments included. Required without --attempt
        #[arg(required_unless_present_any = ["attempt", "follow"], conflicts_with_all = ["attempt", "follow"])]
        id: Option<String>,
        /// An attemptId from status or inspect instead of the ID. Requires --run
        #[arg(long, requires = "run")]
        attempt: Option<String>,
        /// Follow only --attempt and do not switch to a retry
        #[arg(long, requires = "attempt")]
        follow: bool,
        /// The common limit of activity records. 0 with --follow shows only what is new
        #[arg(long, default_value_t = 20)]
        tail: usize,
        /// A runId from ap history
        #[arg(long)]
        run: Option<String>,
    },

    /// Read the full engine events as JSONL, or a timeline with output
    #[command(after_help = "ap events --run ID --timeline --json")]
    Events {
        /// Only the records that concern an attemptId from inspect. Requires --run
        #[arg(long, requires = "run")]
        attempt: Option<String>,
        /// A timeline with the visible activity. Excludes --since
        #[arg(long, conflicts_with = "since")]
        timeline: bool,
        /// Events strictly after the cursor, 0 by default
        #[arg(long)]
        since: Option<usize>,
        /// A runId from ap history
        #[arg(long)]
        run: Option<String>,
    },

    /// Wait for attention or completion, without a limit by default. Before a queue starts it waits for the start
    #[command(after_help = "ap wait --run ID --for completed --timeout 10m")]
    Wait {
        /// Conditions separated by commas. Completion always ends the wait
        #[arg(long="for", default_value="attention,completed", value_delimiter=',', value_parser=["attention","completed"])]
        conditions: Vec<String>,
        /// A limit for this observer only. A whole duration, for example 30s, 10m or 1h
        #[arg(long, value_parser=crate::app::reading::Wait::duration)]
        timeout: Option<std::time::Duration>,
        /// A runId from ap history
        #[arg(long)]
        run: Option<String>,
    },

    /// Show all requests of a run that wait for the owner's decision
    #[command(after_help = "ap inbox --run ID")]
    Inbox {
        /// A runId from ap history
        #[arg(long)]
        run: Option<String>,
    },

    /// Check the question, the subject and the version before answering
    #[command(after_help = "ap show Q17 --run ID")]
    Show {
        /// The requestId of an open round from ap inbox
        request: String,
        /// A runId from ap history
        #[arg(long)]
        run: Option<String>,
    },

    /// Record nothing but the owner's answer to an open request from the workspace
    #[command(after_help = "ap answer Q17 --run ID --file - --json")]
    Answer {
        /// A requestId from ap inbox. Check ap show first
        request: String,
        /// A runId from ap history
        #[arg(long)]
        run: Option<String>,
        #[command(flatten)]
        decision: Decision,
    },

    /// Suspend the dispatch of new actions from the workspace
    #[command(after_help = "ap pause --run ID")]
    Pause {
        /// A runId from ap history
        #[arg(long)]
        run: Option<String>,
    },

    /// Stop the executors from the workspace and keep the history and effects
    #[command(after_help = "ap stop --run ID")]
    Stop {
        /// A runId from ap history
        #[arg(long)]
        run: Option<String>,
    },

    /// Permanently cancel the open run and keep its history by default
    #[command(after_help = "ap cancel --run ID --clean")]
    Cancel {
        /// Clean this run after cancellation, asking before any loss
        #[arg(long)]
        clean: bool,
        /// A runId from ap history
        #[arg(long)]
        run: Option<String>,
    },

    /// Change the agent or its settings for future calls in an open run
    #[command(after_help = "ap switch codex --from agy --dry-run")]
    Switch {
        /// A name in the current project's [agents]
        agent: Option<String>,
        /// Match the agent of the next call
        #[arg(long)]
        from: Option<String>,
        /// Match the full agent operation name
        #[arg(long, conflicts_with = "step")]
        operation: Option<String>,
        /// Select a step, job, workflow or foreach group
        #[arg(long)]
        step: Option<String>,
        /// Override the model. Model availability is not checked
        #[arg(long)]
        model: Option<String>,
        /// Override the effort
        #[arg(long)]
        effort: Option<String>,
        /// Restore the original plan settings
        #[arg(long, conflicts_with_all = ["agent", "model", "effort"])]
        reset: bool,
        /// Check and show the change without recording it
        #[arg(long)]
        dry_run: bool,
        /// A runId from ap history
        #[arg(long)]
        run: Option<String>,
    },

    /// Choose a session for one agent retry or confirm the selected option
    #[command(after_help = "ap retry J1/agy --run ID --json")]
    Retry {
        /// The full step path from status
        step: String,
        #[arg(long)]
        run: Option<String>,
        /// The owner's token for the selected session option and version
        #[arg(long, value_name = "TOKEN")]
        confirm: Option<String>,
    },

    /// From the workspace reconcile an open run, lift the pause and continue
    #[command(after_help = "ap resume --run ID")]
    Resume {
        /// A runId from ap history
        #[arg(long)]
        run: Option<String>,
    },
}

#[derive(clap::Args)]
#[group(multiple = false)]
pub(crate) struct Decision {
    /// The literal answer to a question. Choose at most one way to answer
    #[arg(long)]
    text: Option<String>,
    /// The answer from a file, or - for stdin up to EOF (stdin by default)
    #[arg(long)]
    file: Option<String>,
    /// Pass the owner's explicit consent to an approval
    #[arg(long)]
    approve: bool,
    /// Pass the owner's rejection of an approval
    #[arg(long)]
    reject: bool,
}

// The run is already chosen. By its ID the owner finds it again without
// autopilot.toml, which may have settings that are newer than the owner.
pub(crate) fn addressed(mut args: Vec<std::ffi::OsString>, run: &str) -> Vec<std::ffi::OsString> {
    let given = |name: &str| {
        args.iter().take_while(|a| *a != "--").any(|a| {
            let a = a.to_string_lossy();
            a == name || a.strip_prefix(name).is_some_and(|v| v.starts_with('='))
        })
    };
    let command = args
        .iter()
        .position(|a| !a.to_string_lossy().starts_with('-'));
    if let Some(at) = command
        && !given("--run")
        && !given("--workflow")
        && Args::command()
            .find_subcommand(&args[at])
            .is_some_and(|c| c.get_arguments().any(|a| a.get_long() == Some("run")))
    {
        args.splice(at + 1..at + 1, ["--run".into(), run.into()]);
    }
    args
}

impl Decision {
    pub fn read(self) -> Result<crate::app::Answer, crate::app::Error> {
        use crate::app::Answer;
        use std::io::Read;
        if self.approve {
            return Ok(Answer::Approve);
        }
        if self.reject {
            return Ok(Answer::Reject);
        }
        if let Some(text) = self.text {
            return Ok(Answer::Text(text));
        }
        let mut text = String::new();
        if let Some(file) = self.file
            && file != "-"
        {
            text = std::fs::read_to_string(file).map_err(crate::app::Error::io)?;
        } else {
            std::io::stdin()
                .read_to_string(&mut text)
                .map_err(crate::app::Error::io)?;
        }
        Ok(Answer::Text(text))
    }
}

impl Control {
    pub fn address(&self) -> (Option<&str>, Option<&str>) {
        let run = match self {
            Self::Status { run, workflow } | Self::Watch { run, workflow, .. } => {
                return (run.as_deref(), workflow.as_deref());
            }
            Self::Inspect { run, .. }
            | Self::Logs { run, .. }
            | Self::Events { run, .. }
            | Self::Wait { run, .. }
            | Self::Inbox { run }
            | Self::Show { run, .. }
            | Self::Answer { run, .. }
            | Self::Pause { run }
            | Self::Stop { run }
            | Self::Cancel { run, .. }
            | Self::Switch { run, .. }
            | Self::Retry { run, .. }
            | Self::Resume { run } => run,
        };
        (run.as_deref(), None)
    }
}

impl Command {
    fn change(self) -> Result<(Option<String>, crate::app::control::Change), Failure> {
        use crate::app::control::Change;
        use crate::app::queue::Add;

        let action = match self {
            Self::Add {
                source,
                keys,
                all,
                replace,
                with_deps,
                after,
                workflow,
                input,
                dry_run,
            } => {
                let count = after.len();
                let after: crate::app::Names = after.into_iter().collect();
                if after.len() != count {
                    return Err(Failure::request(msg!("A jobId is repeated in --after")));
                }
                Change::Add {
                    add: Add {
                        source,
                        keys,
                        all,
                        confirmation: None,
                        replace,
                        with_deps,
                        workflow,
                        input,
                        after,
                    },
                    preview: dry_run,
                }
            }
            Self::Move { id, before, .. } => Change::Move { key: id, before },
            Self::Remove { id, abandon } => Change::Remove { key: id, abandon },
            Self::Saved(control) => {
                let run = control.address().0.map(str::to_owned);
                let change = match control {
                    Control::Answer {
                        request, decision, ..
                    } => Change::Answer {
                        request,
                        read: Box::new(move || decision.read()),
                    },
                    Control::Pause { .. } => Change::Pause,
                    Control::Resume { .. } => Change::Resume,
                    Control::Switch {
                        agent,
                        from,
                        operation,
                        step,
                        model,
                        effort,
                        reset,
                        dry_run,
                        ..
                    } => {
                        use crate::app::{ModelSettings, SwitchScope, control::SwitchRequest};
                        Change::Switch {
                            request: Box::new(SwitchRequest {
                                scope: SwitchScope {
                                    from,
                                    operation,
                                    step,
                                },
                                agent,
                                settings: ModelSettings { model, effort },
                                reset,
                            }),
                            preview: dry_run,
                            confirmation: None,
                        }
                    }
                    Control::Retry { step, confirm, .. } => Change::Retry {
                        step,
                        confirmation: confirm,
                    },
                    Control::Cancel { clean, .. } => Change::Cancel { clean },
                    Control::Stop { .. } => Change::Stop,
                    _ => return Err(Failure::request("expected a control command")),
                };
                return Ok((run, change));
            }
            _ => return Err(Failure::request("expected a change")),
        };

        Ok((None, action))
    }
}

pub(crate) struct Failure {
    diagnostic: Option<Box<crate::app::ReferenceError>>,
    code: &'static str,
    message: Message,
    exit: u8,
}

impl Failure {
    pub(crate) fn after_cancel(mut self, id: &str) -> Self {
        self.message = self.message.within(msg!(
            "Run {id} is already cancelled. Check ap clean --run {id} --dry-run",
            id
        ));
        self
    }
    pub fn request(message: impl Into<Message>) -> Self {
        Self {
            diagnostic: None,
            code: "invalid_request",
            message: message.into(),
            exit: 2,
        }
    }

    pub fn syntax(command: &str, argv: &[std::ffi::OsString], e: clap::Error) -> Self {
        use clap::error::{ContextKind as Key, ErrorKind};

        let field = |key| e.get(key).map(|v| v.to_string()).unwrap_or_default();
        let arg = observation::escaped(&field(Key::InvalidArg));
        let mut root = Args::command();
        root.build();

        let Some(cmd) = root
            .find_subcommand_mut(command)
            .filter(|cmd| !cmd.is_hide_set())
        else {
            let invalid = if root.find_subcommand(command).is_some() || arg.is_empty() {
                command
            } else {
                &arg
            };
            return Self::request(msg!(
                "Unknown command or parameter {name}. See ap get commands",
                name = format!("{invalid:?}")
            ));
        };

        let reason = match e.kind() {
            ErrorKind::UnknownArgument if argv.iter().any(|a| a == "--input" || a == "--text") => {
                msg!(
                    "Check the parameters. Pass a value that starts with a hyphen after an equals sign"
                )
            }
            ErrorKind::UnknownArgument => msg!("Extra or unknown argument {arg}", arg),
            ErrorKind::ArgumentConflict => {
                msg!(
                    "Arguments {arg} and {other} exclude each other",
                    arg,
                    other = field(Key::PriorArg)
                )
            }
            ErrorKind::MissingRequiredArgument => msg!("Give {arg}", arg),
            ErrorKind::InvalidValue | ErrorKind::ValueValidation => {
                let choices = field(Key::ValidValue);
                if !choices.is_empty() {
                    return Self::request(msg!(
                        "Invalid value for {arg}. Valid are {choices}",
                        arg,
                        choices
                    ));
                }
                if arg.contains("--timeout") {
                    msg!(
                        "{arg} needs a positive whole duration, for example 30s, 10m or 1h",
                        arg
                    )
                } else {
                    msg!("Check the value for {arg}", arg)
                }
            }
            _ => msg!("Check the parameters of command {command}", command),
        };
        let usage = e
            .get(Key::Usage)
            .map_or_else(|| cmd.render_usage().to_string(), ToString::to_string);
        // The global presentation flag is irrelevant to the corrected syntax.
        let usage = if arg.contains("--json") {
            usage
        } else {
            usage.replace(" --json", "")
        };
        Self::request(Message::joined("\n", [reason, usage.into()]))
    }

    pub fn stale() -> Self {
        Self {
            diagnostic: None,
            code: "stale_request",
            message: msg!("The request is stale or decided differently."),
            exit: 2,
        }
    }

    pub fn execution(code: &'static str, message: impl Into<Message>) -> Self {
        Self {
            diagnostic: None,
            code,
            message: message.into(),
            exit: 1,
        }
    }
}

impl From<crate::app::Error> for Failure {
    fn from(error: crate::app::Error) -> Self {
        use crate::app::Error;
        let (code, message) = match error {
            Error::Request(message) => return Self::request(message),
            Error::Stale => return Self::stale(),
            Error::Project(error) => {
                let (message, diagnostic) = match error {
                    crate::app::ProjectError::Message(message) => (message, None),
                    crate::app::ProjectError::Reference(error) => (error.message(), Some(error)),
                };
                return Self {
                    diagnostic,
                    code: "invalid_project",
                    message,
                    exit: 2,
                };
            }
            Error::Conflict(message) => {
                return Self {
                    diagnostic: None,
                    code: "version_conflict",
                    message,
                    exit: 2,
                };
            }
            Error::Storage(message) => ("storage", message),
            Error::Io(message) => ("io", message),
            Error::Git(message) => ("git", message),
            Error::WaitTimeout(id) => (
                "wait_timeout",
                msg!(
                    "The wait has timed out. Check autopilot status --run {id}",
                    id
                ),
            ),
            Error::MissingTool(message) => ("missing_tool", message),
            Error::Build(message) => ("build", message),
            Error::Interrupted => ("runtime", msg!("The run was interrupted before it began")),
            Error::Runtime(message) => ("runtime", message),
        };
        Self::execution(code, message)
    }
}

pub(crate) fn print_result(
    locale: &Locale,
    command: &str,
    machine: bool,
    run_id: Option<String>,
    result: Result<(u8, Value), Failure>,
) -> u8 {
    let mut envelope = json!({"version":crate::app::JSON_VERSION,"command":command});

    if let Some(id) = &run_id {
        envelope["runId"] = json!(id);
    }

    let exit = match result {
        Ok((code, Value::Null)) => return code,
        Ok((code, mut data)) => {
            if machine {
                crate::app::schema::compact_plans(command, &mut data);
                envelope["data"] = data;
            } else if let Err(e) = print_text(&mut std::io::stdout().lock(), &data, 0)
                && e.kind() != std::io::ErrorKind::BrokenPipe
            {
                crate::app::diagnostic(format_args!("stdout · {e}"));
                return 1;
            }
            code
        }
        Err(e) => {
            let message = locale.text(&e.message);
            let message = message.trim_end();
            if !machine {
                crate::app::diagnostic(message);
            }
            envelope["error"] = json!({"code":e.code,"message":message});
            if let Some(diagnostic) = e.diagnostic {
                envelope["error"]["diagnostic"] = json!(diagnostic);
            }
            e.exit
        }
    };

    if machine
        && let Err(e) =
            std::io::Write::write_fmt(&mut std::io::stdout().lock(), format_args!("{envelope}\n"))
        && e.kind() != std::io::ErrorKind::BrokenPipe
    {
        crate::app::diagnostic(format_args!("stdout · {e}"));
        return 1;
    }
    exit
}

pub(crate) fn sync(locale: &Locale, data: &crate::app::packages::SyncResult) -> String {
    let mut text = if !data.changed {
        if data.packages.is_empty() {
            tr!(locale, "No packages are declared. Nothing changed.")
        } else {
            tr!(locale, "Packages are up to date. Nothing changed.")
        }
    } else if data.dry_run {
        tr!(
            locale,
            "ap sync would change the packages. Nothing was written."
        )
    } else if data.packages.is_empty() {
        tr!(locale, "Removed all managed packages.")
    } else {
        tr!(locale, "Packages synchronized.")
    };
    for (name, info) in &data.packages {
        let line = package_line(
            locale,
            name,
            &info.commit,
            &info.sha256,
            info.rev.as_deref(),
        );
        write!(text, "\n{line}").unwrap();
        if let Some(old) = data.previous.get(name)
            && old.commit != info.commit
        {
            let commit = &old.commit;
            write!(
                text,
                "  ·  {}",
                tr!(locale, "previous commit {commit}", commit)
            )
            .unwrap();
        }
    }
    if !data.removed.is_empty() {
        let names = data.removed.join(", ");
        let line = if data.dry_run {
            tr!(locale, "To be removed  {names}", names)
        } else {
            tr!(locale, "Removed packages  {names}", names)
        };
        write!(text, "\n{line}").unwrap();
    }
    text
}

pub(crate) fn history(locale: &Locale, data: &crate::app::history::History) -> String {
    if data.runs.is_empty() {
        return tr!(locale, "There are no saved runs.");
    }
    let mut text = String::new();
    for row in &data.runs {
        let what = row
            .workflow
            .as_deref()
            .or(row.branch.as_deref())
            .unwrap_or("local");
        let state = row
            .state
            .map_or_else(|| tr!(locale, "state unknown"), |s| s.label().into());
        let mut line = format!(
            "{}  {}  v{}  {}  {}",
            row.run_id,
            what,
            row.build.version,
            state,
            size(locale, row.size_bytes)
        );
        if let (Some(nodes), Some(attempts)) = (row.nodes, row.attempts) {
            let counts = tr!(
                locale,
                "steps {nodes}, attempts {attempts}",
                nodes,
                attempts
            );
            write!(line, " · {counts}").unwrap();
        }
        if let Some(reason) = &row.reason {
            write!(line, "  ·  {}", locale.text(reason)).unwrap();
        }
        writeln!(text, "{}", single_line(&line)).unwrap();
    }
    text
}

pub(crate) fn answer(
    locale: &Locale,
    request: &str,
    run: &str,
    result: crate::app::view::AnswerResult,
    watch: bool,
) -> String {
    use crate::app::view::AfterAnswer;

    let mut first = vec![msg!("Answer {request} is recorded.", request)];
    let mut rest = Vec::new();
    if !result.replacements.is_empty() {
        let jobs = result
            .replacements
            .into_iter()
            .collect::<Vec<_>>()
            .join(", ");
        first.push(msg!(
            "Withdrawals {jobs} are approved. Repeat add --replace for each file. Until the replacement resume drops the consent.",
            jobs
        ));
    }
    match result.next {
        AfterAnswer::Questions(count) => {
            first.push(msg!("Questions left: {count}.", count));
            if watch {
                first.push(msg!("Next question → ?"));
            } else {
                rest.push(msg!("Check first"));
                rest.push(format!("→ ap inbox --run {run}").into());
            }
        }
        AfterAnswer::Status => rest.push(msg!(
            "Check the obstacle first → ap status --run {run}",
            run
        )),
        AfterAnswer::Resume { rejected } => {
            if rejected {
                first.push(msg!("Reconsidering the rejection takes a resume."));
            }
            rest.push(msg!("Resuming may start other permitted actions."));
            rest.push(msg!("When the owner asks → ap resume --run {run}", run));
        }
        AfterAnswer::None => {}
    }

    let lines = std::iter::once(Message::sentences(first)).chain(rest);
    observation::safe(&locale.text(&Message::joined("\n", lines)))
}

fn append_outputs(
    locale: &Locale,
    text: &mut String,
    outputs: &crate::app::Map<crate::app::Material>,
    job: &str,
    run_id: &str,
) {
    let mut shortened = false;
    for (name, material) in outputs {
        let value = material.value.to_string();
        if let Some((end, _)) = value.char_indices().nth(80) {
            writeln!(text, "  {name} = {}…", &value[..end]).unwrap();
            shortened = true;
        } else {
            writeln!(text, "  {name} = {value}").unwrap();
        }
    }

    if shortened {
        let command = format!("autopilot inspect {job} --run {run_id} --json");
        let full = tr!(locale, "Full result → {command}", command);
        writeln!(text, "{full}").unwrap();
    }
}

fn print_text(out: &mut impl std::io::Write, data: &Value, depth: usize) -> std::io::Result<()> {
    let indent = "  ".repeat(depth);

    match data {
        Value::Object(fields) => {
            for (name, value) in fields {
                let name = single_line(name);
                if value.is_object() || value.is_array() {
                    writeln!(out, "{indent}{name}")?;
                    print_text(out, value, depth + 1)?;
                } else if let Some(text) = value.as_str() {
                    let separator = if text.contains('\n') { "\n" } else { "  " };
                    writeln!(out, "{indent}{name}{separator}{}", safe(text))?;
                } else {
                    writeln!(out, "{indent}{name}  {value}")?;
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                print_text(out, item, depth)?;
            }
        }
        Value::String(s) if depth == 0 => {
            let text = safe(s);
            if !text.is_empty() {
                write!(
                    out,
                    "{text}{}",
                    if text.ends_with('\n') { "" } else { "\n" }
                )?;
            }
        }
        Value::String(s) => writeln!(out, "{indent}{}", safe(s))?,
        _ => writeln!(out, "{indent}{data}")?,
    }
    Ok(())
}

fn connected(timeout_ms: u16) -> Result<bool, Failure> {
    use nix::poll::{PollFd, PollFlags, poll};
    use std::os::fd::AsFd;
    let out = std::io::stdout();
    let mut fds = [PollFd::new(
        out.as_fd(),
        PollFlags::POLLHUP | PollFlags::POLLERR,
    )];
    match poll(&mut fds, timeout_ms) {
        Ok(n) => Ok(n == 0),
        // A resized window ends the pause early and says nothing of the reader.
        Err(nix::errno::Errno::EINTR) => Ok(true),
        Err(e) => Err(Failure::execution("output", e.to_string())),
    }
}

pub(crate) fn stream<T: serde::Serialize>(
    command: &str,
    run: &str,
    machine: bool,
    render: impl Fn(&T) -> String,
    write: impl FnOnce(&mut dyn FnMut(T) -> bool) -> Result<(), Failure>,
) -> Result<(), Failure> {
    use std::io::{self, Write};

    let mut out = io::stdout().lock();
    let mut error = None;
    write(&mut |data| {
        let line = if machine {
            let mut entry = json!({"version":crate::app::JSON_VERSION,"command":command,"runId":run,"data":data});
            crate::app::schema::compact_plans(command, &mut entry["data"]);
            entry.to_string()
        } else {
            render(&data)
        };
        match writeln!(out, "{line}") {
            Ok(()) => true,
            Err(e) => {
                if e.kind() != io::ErrorKind::BrokenPipe {
                    error = Some(Failure::execution("output", e.to_string()));
                }
                false
            }
        }
    })?;
    error.map_or(Ok(()), Err)
}
