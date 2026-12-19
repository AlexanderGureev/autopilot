use serde_json::{Value, json};

use super::{Command, Control, Failure, watch};
use crate::app::{
    self, Error,
    control::{Change, Host, Operator, Reply, Request},
};

fn observed(host: &impl Host, id: &str, change: Change, revision: usize) -> Result<Reply, Failure> {
    Operator {
        host,
        run_id: &mut None,
        observed: Some((id, revision)),
    }
    .execute(
        Request::Change {
            run: Some(id.into()),
            change,
        },
        |_, _| false,
        || {},
    )
    .map_err(Into::into)
}

pub(crate) fn execute(
    command: Command,
    machine: bool,
    run_id: &mut Option<String>,
    host: &impl Host,
    preview: impl FnOnce(app::Plan, String) -> Result<(u8, Value), Error>,
) -> Result<(u8, Value), Failure> {
    let mut operator = Operator {
        host,
        run_id,
        observed: None,
    };
    let launch = watch::launch(
        machine,
        |id, cmd, revision| observed(host, id, cmd, revision),
        host.output(),
    );
    let graph = matches!(command, Command::Plan { graph: true, .. });
    let simulate = matches!(command, Command::Simulate { .. });

    let request = match command {
        Command::Run { workflow, input } => Request::Run { workflow, input },
        Command::Plan {
            workflow, input, ..
        }
        | Command::Simulate {
            workflow, input, ..
        } => Request::Plan { workflow, input },
        Command::Available => Request::Available,
        Command::Queue => Request::Queue,
        change @ (Command::Saved(
            Control::Answer { .. }
            | Control::Pause { .. }
            | Control::Stop { .. }
            | Control::Resume { .. },
        )
        | Command::Move { .. }
        | Command::Remove { .. }
        | Command::Add { .. }) => {
            let (run, change) = change.change()?;
            Request::Change { run, change }
        }
        Command::Saved(control) => return read(control, machine, operator),
        _ => unreachable!(),
    };
    let reply = operator.execute(request, launch, || {
        if machine {
            eprintln!("{}", super::ACTIVE_QUEUE);
        }
    })?;

    let data = match reply {
        Reply::Plan(plan) if simulate => {
            if run_id.is_none() {
                *run_id = Some("preview".into());
            }
            return preview(*plan, "preview".into()).map_err(|e| match e {
                Error::Runtime(message) => Failure::execution("simulation", message),
                other => other.into(),
            });
        }
        Reply::Plan(plan) if machine => json!(plan),
        Reply::Plan(plan) => Value::String(super::plan::render(&plan, graph)),
        Reply::Answer(request, result) => {
            let id = run_id.as_deref().unwrap();
            if machine {
                result.data(&request, id)
            } else {
                Value::String(super::answer(&request, id, result, false))
            }
        }
        Reply::Edited(r) if r.adding && !machine => Value::String(super::plan::addition(
            &r.before, &r.after, r.preview, r.started,
        )),
        Reply::Edited(r) => r.data,
        Reply::Report(code, data) => return Ok((code, data)),
        Reply::Snapshot(data) => data,
    };
    Ok((0, data))
}

fn read<H: Host>(
    command: Control,
    machine: bool,
    mut operator: Operator<'_, H>,
) -> Result<(u8, Value), Failure> {
    let (run, workflow) = command.address();
    let Some(mut reader) = operator.read(run.map(str::to_owned), workflow.map(str::to_owned))?
    else {
        if matches!(command, Control::Status { .. }) {
            return Ok((
                0,
                json!({"active":false,"state":"absent","attention":[],"cursor":0}),
            ));
        }
        return Err(Failure::request("no saved run in project"));
    };

    let open = operator.host.output();
    let id = reader.id.clone();
    let data = match command {
        Control::Watch { since, .. } => {
            watch::watch(
                &id,
                &mut reader,
                machine,
                since,
                |cmd, revision| observed(operator.host, &id, cmd, revision),
                open,
            )?;
            Value::Null
        }
        Control::Status { .. } => reader.status(open)?,
        Control::Inspect { id, attempt, .. } => {
            reader.inspect(id.as_deref(), attempt.as_deref(), open)?
        }
        Control::Logs {
            attempt: Some(key),
            tail,
            follow: true,
            ..
        } => {
            super::stream("logs", &id, machine, |emit| {
                reader.follow(&key, tail, open, super::connected, emit)
            })?;
            Value::Null
        }
        Control::Logs {
            id, attempt, tail, ..
        } => reader.logs(id.as_deref(), attempt.as_deref(), tail, open)?,
        Control::Events {
            since,
            attempt,
            timeline,
            ..
        } => {
            super::stream("events", &id, machine || !timeline, |emit| {
                reader.events(
                    attempt.as_deref(),
                    since.unwrap_or_default(),
                    timeline.then_some(open),
                    emit,
                )?;
                Ok(())
            })?;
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
            return reader.wait(wait, open).map_err(Into::into);
        }
        Control::Inbox { .. } => reader.inbox(),
        Control::Show { request, .. } => reader.session.show(&request).ok_or(Error::Stale)?,
        _ => unreachable!(),
    };
    Ok((0, data))
}
