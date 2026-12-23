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

fn driver(command: &Command) -> bool {
    matches!(
        command,
        Command::Run { .. } | Command::Saved(Control::Resume { .. } | Control::Retry { .. })
    )
}

pub(crate) fn interactive_driver(args: &super::Args) -> bool {
    driver(&args.command) && super::terminal::interactive(args.json)
}

pub(crate) fn detached(id: &str) {
    super::terminal::report(&format!(
        "Запуск в фоне. Для просмотра откройте ap watch --run {id}\n"
    ));
}

pub(crate) fn execute(
    command: Command,
    machine: bool,
    run_id: &mut Option<String>,
    host: &impl Host,
    preview: impl FnOnce(app::Plan, String, bool, Option<&str>) -> Result<(u8, Value), Error>,
    detach: impl Fn(&str) -> std::io::Result<()>,
    retry: impl Fn(Vec<String>) -> std::io::Result<Option<u8>>,
) -> Result<(u8, Value), Failure> {
    let driver = driver(&command);
    let outbox = driver.then(app::Outbox::default);
    let mut operator = Operator {
        host,
        run_id,
        observed: None,
        outbox: outbox.as_ref(),
    };
    let mut launch = watch::launch(
        machine,
        |id, cmd, revision| watch::observed(host, id, cmd, revision, outbox.as_ref()),
        host.output(),
        detach,
        match &command {
            Command::Saved(Control::Retry { step, .. }) => Some(step.clone()),
            _ => None,
        },
    );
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
            | Control::Retry { .. }
            | Control::Resume { .. },
        )
        | Command::Move { .. }
        | Command::Remove { .. }
        | Command::Add { .. }) => {
            let (run, change) = change.change()?;
            Request::Change { run, change }
        }
        Command::Saved(control) => return read(control, machine, operator, retry),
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
                crate::app::diagnostic(super::ACTIVE_QUEUE);
            }
        })
        .map_err(|e| match e {
            Error::Request(reason) if queue_input && !machine => {
                Failure::request(observation::escaped(&reason))
            }
            other => other.into(),
        })?;

    if let Reply::Retry(proposal) = &reply
        && super::terminal::interactive(machine)
    {
        let id = operator.run_id.clone().unwrap();
        if !watch::confirm(&observation::proposal(proposal, &id))? {
            return Ok((4, Value::String("Повтор отменён".into())));
        }
        reply = operator.execute(
            Request::Change {
                run: Some(id),
                change: proposal.confirm(),
            },
            launch,
            || {},
        )?;
    }

    let data = match reply {
        Reply::Retry(p) => {
            let id = run_id.as_deref().unwrap();
            let data = if machine {
                json!(p)
            } else {
                Value::String(format!(
                    "{}\nПо решению владельца → {}",
                    observation::proposal(&p, id),
                    observation::hint(&observation::confirm_args(&p, id))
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
                    "{}\nap show {} --run {id}\nПередайте решение через ap answer.",
                    observation::question(&q),
                    q.request.request_id
                ))
            };
            return Ok((3, data));
        }
        Reply::Plan(plan) => {
            let Some((preview, answers)) = simulation else {
                let data = if machine {
                    json!(plan)
                } else {
                    Value::String(super::plan::render(&plan, graph))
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
            return preview(*plan, "preview".into(), machine, source.as_deref()).map_err(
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
                Value::String(super::answer(&request, id, result, false))
            }
        }
        Reply::Edited(r) if !machine => Value::String(super::changes::revision(&r)),
        Reply::Edited(r) => json!(r),
        Reply::Report(code, data) => {
            if machine {
                return Ok((code, json!(data)));
            }
            let mut text = summary(&data.status, false);
            text.push('\n');
            if let Some(id) = run_id
                && let app::Status::Succeeded { outputs } = &data.state.result
            {
                super::append_outputs(&mut text, outputs, &data.plan.job_id, id);
            }
            if driver && super::terminal::interactive(false) {
                super::terminal::report(&observation::safe(&text));
                return Ok((code, Value::String(String::new())));
            }
            return Ok((code, Value::String(text)));
        }
        Reply::Queue(data) if !machine => Value::String(observation::queue(&data)),
        Reply::Queue(data) => json!(data),
        Reply::Snapshot(data) => {
            if machine {
                json!(data)
            } else {
                Value::String(summary(&data, true))
            }
        }
        Reply::Available(data) if !machine => Value::String(super::changes::available(&data)),
        Reply::Available(data) => json!(data),
    };
    Ok((0, data))
}

fn read<H: Host>(
    command: Control,
    machine: bool,
    mut operator: Operator<'_, H>,
    retry: impl Fn(Vec<String>) -> std::io::Result<Option<u8>>,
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
                    Value::String("Сохранённых запусков нет.".into())
                },
            ));
        }
        return Err(Failure::request("no saved run in project"));
    };

    let open = operator.host.output();
    let id = reader.id.clone();
    if !machine && matches!(command, Control::Logs { .. }) {
        crate::app::diagnostic(format_args!("Команды и сообщения могут содержать секреты."));
    }
    let status = |data: app::view::Summary| {
        if machine {
            json!(data)
        } else {
            Value::String(summary(&data, true))
        }
    };
    let data = match command {
        Control::Watch { since, .. } if !super::terminal::interactive(machine) => {
            super::stream(
                "watch",
                &id,
                machine,
                |data| summary(data, true),
                |emit| reader.watch(since, open, || super::connected(200), emit),
            )?;
            Value::Null
        }
        Control::Watch { .. } => {
            let writable = operator.writable(&reader.session);
            watch::watch(&mut reader, writable, operator.host, retry, open)?;
            Value::Null
        }
        Control::Status { .. } => status(reader.status(open)?),
        Control::Inspect { id, attempt, .. } => {
            let data = reader.inspect(id.as_deref(), attempt.as_deref(), open)?;
            if machine {
                json!(data)
            } else {
                Value::String(observation::inspect(&data, &reader.id))
            }
        }
        Control::Logs {
            attempt: Some(key),
            tail,
            follow: true,
            ..
        } => {
            super::stream("logs", &id, machine, observation::line, |emit| {
                reader.follow(&key, tail, open, || super::connected(50), &mut |mut row| {
                    observation::log(&id, &mut row);
                    emit(row)
                })
            })?;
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
                        .map(observation::line)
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
                observation::event,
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
            return Ok((code, status(data)));
        }
        Control::Inbox { .. } => {
            let data = reader.inbox();
            if machine {
                json!(data)
            } else {
                Value::String(observation::inbox(&data, &id))
            }
        }
        Control::Show { request, .. } => {
            let data = reader.session.show(&request).ok_or(Error::Stale)?;
            if machine {
                json!(data)
            } else {
                Value::String(observation::question(&data))
            }
        }
        _ => unreachable!(),
    };
    Ok((0, data))
}
