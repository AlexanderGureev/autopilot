use serde_json::{Value, json};

use super::{
    Command, Control, Failure,
    observation::{self, summary},
    watch,
};
use crate::app::{
    self, Error,
    control::{Change, Host, Operator, Reply, Request},
};
use crate::locale::{Locale, tr};

fn driver(command: &Command) -> bool {
    matches!(
        command,
        Command::Run { .. } | Command::Saved(Control::Resume { .. } | Control::Retry { .. })
    )
}

pub(crate) fn interactive_driver(args: &super::Args) -> bool {
    driver(&args.command) && super::terminal::interactive(args.json)
}

pub(crate) fn detached(locale: &Locale, id: &str) {
    let note = tr!(
        locale,
        "The run is in the background. To look at it open ap watch --run {id}",
        id
    );
    super::terminal::report(&format!("{note}\n"));
}

pub(crate) struct Foreground<'a> {
    pub detach: &'a dyn Fn(&str) -> std::io::Result<()>,
    pub takeover: &'a dyn Fn(Vec<String>, Option<usize>) -> std::io::Result<Option<u8>>,
    pub resume_after: Option<usize>,
    pub cleanup: bool,
}

pub(crate) fn execute(
    locale: &Locale,
    args: super::Args,
    run_id: &mut Option<String>,
    host: &impl Host,
    preview: impl FnOnce(&Locale, app::Plan, String, bool, Option<&str>) -> Result<(u8, Value), Error>,
    terminal: &mut Foreground<'_>,
) -> Result<(u8, Value), Failure> {
    let (command, machine) = (args.command, args.json);
    let driver = driver(&command);
    let outbox = driver.then(app::Outbox::default);
    let mut operator = Operator {
        host,
        run_id,
        observed: None,
        outbox: outbox.as_ref(),
    };
    let mut launch = watch::launch(
        locale,
        machine,
        |id, cmd, revision| {
            let clean = matches!(cmd, Change::Cancel { clean: true });
            let reply = watch::observed(host, id, cmd, revision, outbox.as_ref())?;
            terminal.cleanup |= clean;
            Ok(reply)
        },
        host.output(),
        terminal.detach,
        match &command {
            Command::Saved(Control::Retry { step, .. }) => Some(step.clone()),
            _ => None,
        },
    );
    let cancel = matches!(command, Command::Saved(Control::Cancel { .. }));
    let graph = matches!(command, Command::Plan { graph: true, .. });
    let mut simulation = None;

    let request = match command {
        Command::Run { workflow, input } => Request::Run { workflow, input },
        Command::Plan {
            workflow, input, ..
        } => Request::Plan { workflow, input },
        Command::Simulate {
            workflow,
            input,
            answers,
            ..
        } => {
            simulation = Some((preview, answers));
            Request::Plan { workflow, input }
        }
        Command::Available { source } => Request::Available(source),
        Command::Queue => Request::Queue,
        change @ (Command::Saved(
            Control::Answer { .. }
            | Control::Pause { .. }
            | Control::Stop { .. }
            | Control::Cancel { .. }
            | Control::Switch { .. }
            | Control::Retry { .. }
            | Control::Resume { .. },
        )
        | Command::Move { .. }
        | Command::Remove { .. }
        | Command::Add { .. }) => {
            let (run, change) = change.change()?;
            let change = terminal.resume_after.map_or(change, Change::ResumeAfter);
            Request::Change { run, change }
        }
        Command::Saved(control) => {
            drop(launch);
            return read(locale, control, machine, operator, terminal);
        }
        _ => unreachable!(),
    };
    let queue_input = matches!(
        request,
        Request::Available(_)
            | Request::Change {
                change: Change::Add { .. } | Change::Move { .. } | Change::Remove { .. },
                ..
            }
    );
    let mut reply = operator
        .execute(request, &mut launch, || {
            if machine {
                crate::app::diagnostic(locale.text(&super::active_queue()));
            }
        })
        .map_err(|e| match e {
            Error::Request(reason) if queue_input && !machine => {
                Failure::request(observation::escaped(&locale.text(&reason)))
            }
            other => other.into(),
        })?;

    if let Reply::Retry(proposal) = &reply
        && super::terminal::interactive(machine)
    {
        let id = operator.run_id.clone().unwrap();
        if !watch::confirm(locale, &observation::proposal(locale, proposal, &id))? {
            return Ok((4, Value::String(tr!(locale, "The retry was cancelled"))));
        }
        reply = operator.execute(
            Request::Change {
                run: Some(id),
                change: proposal.confirm(),
            },
            &mut launch,
            || {},
        )?;
    }
    // An open run leaves its screen up. Whatever is printed over it is lost.
    drop(launch);

    let data = match reply {
        Reply::Retry(p) => {
            let id = run_id.as_deref().unwrap();
            let data = if machine {
                json!(p)
            } else {
                let command = observation::hint(&observation::confirm_args(&p, id));
                Value::String(format!(
                    "{}\n{}",
                    observation::proposal(locale, &p, id),
                    tr!(locale, "If the owner decides so → {command}", command)
                ))
            };
            return Ok((3, data));
        }
        Reply::Question(q) => {
            let id = run_id.as_deref().unwrap();
            let data = if machine {
                json!(q)
            } else {
                Value::String(format!(
                    "{}\nap show {} --run {id}\n{}",
                    observation::question(locale, &q),
                    q.request.request_id,
                    tr!(locale, "Pass the decision with ap answer.")
                ))
            };
            return Ok((3, data));
        }
        Reply::Plan(plan) => {
            let Some((preview, answers)) = simulation else {
                let data = if machine {
                    json!(plan)
                } else {
                    Value::String(super::plan::render(locale, &plan, graph))
                };
                return Ok((0, data));
            };
            if run_id.is_none() {
                *run_id = Some("preview".into());
            }
            let source = answers
                .map(std::fs::read_to_string)
                .transpose()
                .map_err(|e| Failure::request(format!("--answers: {e}")))?;
            return preview(locale, *plan, "preview".into(), machine, source.as_deref()).map_err(
                |e| match e {
                    Error::Runtime(message) => Failure::execution("simulation", message),
                    other => other.into(),
                },
            );
        }
        Reply::Answer(request, result) => {
            let id = run_id.as_deref().unwrap();
            if machine {
                json!(result.data(&request, id))
            } else {
                Value::String(super::answer(locale, &request, id, result, false))
            }
        }
        Reply::Switched(result) if !machine => {
            Value::String(super::changes::switched(locale, &result))
        }
        Reply::Switched(result) => json!(result),
        Reply::Edited(r) if !machine => Value::String(super::changes::revision(locale, &r)),
        Reply::Edited(r) => json!(r),
        Reply::Report(code, data) => {
            terminal.cleanup &= data.state.result == app::Status::Cancelled;
            if machine {
                return Ok((code, json!(data)));
            }
            let id = run_id.as_deref();
            let values = values(locale, &data.state.result, &data.plan.job_id, id);
            if driver && super::terminal::interactive(false) {
                return Ok((code, card(locale, &data.status, &values)));
            }
            let text = format!("{}\n{values}", summary(locale, &data.status, false));
            return Ok((code, Value::String(text)));
        }
        Reply::Queue(data) if !machine => Value::String(observation::queue(locale, &data.queue)),
        Reply::Queue(data) => json!(data),
        Reply::Snapshot(data) if cancel && machine => json!({"status": data}),
        Reply::Snapshot(data) => state(locale, machine, &data, ""),
        Reply::Available(data) if !machine => {
            Value::String(super::changes::available(locale, &data))
        }
        Reply::Available(data) => json!(data),
        // A command of its own waits for the source itself.
        Reply::Reading(_) | Reply::Continue { .. } => unreachable!(),
    };
    Ok((0, data))
}

fn values(locale: &Locale, result: &app::Status, job: &str, run: Option<&str>) -> String {
    let mut text = String::new();
    if let (Some(run), app::Status::Succeeded { outputs }) = (run, result) {
        super::append_outputs(locale, &mut text, outputs, job, run);
    }
    text
}

// A person at a terminal gets the outcome and the next command. Pipes and agents
// get every fact of the same summary.
fn state(locale: &Locale, machine: bool, data: &app::view::Summary, values: &str) -> Value {
    if machine {
        json!(data)
    } else if super::terminal::interactive(false) {
        card(locale, data, values)
    } else {
        Value::String(summary(locale, data, true))
    }
}

// Colours do not survive the plain text of a result, so the card is written here.
fn card(locale: &Locale, data: &app::view::Summary, values: &str) -> Value {
    super::terminal::report(&watch::card(locale, data, &observation::safe(values)));
    Value::String(String::new())
}

fn read<H: Host>(
    locale: &Locale,
    command: Control,
    machine: bool,
    mut operator: Operator<'_, H>,
    terminal: &mut Foreground<'_>,
) -> Result<(u8, Value), Failure> {
    let (run, workflow) = command.address();
    let Some(mut reader) = operator.read(run.map(str::to_owned), workflow.map(str::to_owned))?
    else {
        if matches!(command, Control::Status { .. }) {
            return Ok((
                0,
                if machine {
                    json!({"active":false,"state":"absent","attention":[],"cursor":0})
                } else {
                    Value::String(tr!(locale, "There are no saved runs."))
                },
            ));
        }
        return Err(Failure::request("no saved run in project"));
    };

    let open = operator.host.output();
    let id = reader.id.clone();
    if !machine && matches!(command, Control::Logs { .. }) {
        crate::app::diagnostic(tr!(locale, "Commands and messages may contain secrets."));
    }
    let show = |s: &app::Session, data: &app::view::Summary| {
        let values = values(locale, s.state.result(), &s.plan.job_id, Some(&id));
        state(locale, machine, data, &values)
    };
    let data = match command {
        Control::Watch { since, .. } if !super::terminal::interactive(machine) => {
            super::stream(
                "watch",
                &id,
                machine,
                |data| summary(locale, data, true),
                |emit| reader.watch(since, open, || super::connected(200), emit),
            )?;
            Value::Null
        }
        Control::Watch { .. } => {
            let writable = operator.writable(&reader.session);
            terminal.cleanup = watch::watch(
                locale,
                reader,
                writable,
                operator.host,
                terminal.takeover,
                open,
            )?;
            Value::Null
        }
        Control::Status { .. } => {
            let data = reader.status(open)?;
            show(&reader.session, &data)
        }
        Control::Inspect { id, attempt, .. } => {
            let data = reader.inspect(id.as_deref(), attempt.as_deref(), open)?;
            if machine {
                json!(data)
            } else {
                Value::String(observation::inspect(locale, &data, &reader.id))
            }
        }
        Control::Logs {
            attempt: Some(key),
            tail,
            follow: true,
            ..
        } => {
            super::stream(
                "logs",
                &id,
                machine,
                |row| observation::line(locale, row),
                |emit| {
                    reader.follow(&key, tail, open, || super::connected(50), &mut |mut row| {
                        observation::log(&id, &mut row);
                        emit(row)
                    })
                },
            )?;
            Value::Null
        }
        Control::Logs {
            id, attempt, tail, ..
        } => {
            let mut rows = reader.logs(id.as_deref(), attempt.as_deref(), tail, open)?;
            for row in &mut rows {
                observation::log(&reader.id, row);
            }
            if machine {
                json!(rows)
            } else {
                Value::String(
                    rows.iter()
                        .map(|row| observation::line(locale, row))
                        .collect::<Vec<_>>()
                        .join("\n"),
                )
            }
        }
        Control::Events {
            since,
            attempt,
            timeline,
            ..
        } => {
            super::stream(
                "events",
                &id,
                machine || !timeline,
                |entry| observation::event(locale, entry),
                |emit| {
                    reader.events(
                        attempt.as_deref(),
                        since.unwrap_or_default(),
                        timeline.then_some(open),
                        emit,
                    )?;
                    Ok(())
                },
            )?;
            Value::Null
        }
        Control::Wait {
            conditions,
            timeout,
            ..
        } => {
            let wait = app::reading::Wait {
                attention: conditions.iter().any(|c| c == "attention"),
                timeout,
            };
            let (code, data) = reader.wait(wait, open)?;
            return Ok((code, show(&reader.session, &data)));
        }
        Control::Inbox { .. } => {
            let data = reader.inbox();
            if machine {
                json!(data)
            } else {
                Value::String(observation::inbox(locale, &data, &id))
            }
        }
        Control::Show { request, .. } => {
            let data = reader.session.show(&request).ok_or(Error::Stale)?;
            if machine {
                json!(data)
            } else {
                Value::String(observation::question(locale, &data))
            }
        }
        _ => unreachable!(),
    };
    Ok((0, data))
}
