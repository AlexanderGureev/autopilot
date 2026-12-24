mod history;

use super::{
    Activity, Adapter, CallId, Command, File, Invocation, Map, Path, Reply, Server, Value,
    event_lines, help, io, protocol, schema, session_id, strict_reply, supports,
};

use crate::app::AgentSettings;

pub(crate) struct OpenCode;

const PASSWORD: &str = "OPENCODE_PASSWORD";

impl Adapter for OpenCode {
    fn program(&self) -> &'static str {
        "opencode2"
    }

    fn declaration(&self, settings: &AgentSettings) -> Result<(), String> {
        if let Some((model, variant)) = settings.model.as_deref().and_then(|s| s.split_once('#')) {
            return Err(format!(
                "model cannot contain '#', specify model = {model:?} and effort = {variant:?} separately"
            ));
        }
        if settings.effort.as_ref().is_some_and(|s| s.contains('#')) {
            return Err("effort cannot contain '#'".into());
        }
        super::check_args(settings, |name| {
            matches!(
                name,
                "--server"
                    | "--standalone"
                    | "--format"
                    | "--session"
                    | "--continue"
                    | "--fork"
                    | "--model"
                    | "--worktree"
            ) || super::reserved_short(name, &['s', 'c', 'm', 'w'])
        })
    }

    fn assignment(&self, settings: &AgentSettings) -> Result<(), String> {
        if settings.effort.is_some() && settings.model.is_none() {
            return Err("effort requires model".into());
        }
        Ok(())
    }

    fn verify_previous_turn(&self) -> bool {
        true
    }

    fn server(&self) -> Option<Server> {
        Some(Server {
            args: &["serve", "--stdio", "--hostname", "127.0.0.1", "--port", "0"],
            password_env: PASSWORD,
            connect,
        })
    }

    fn arguments(
        &self,
        cmd: &mut Command,
        _: &Path,
        call: &Invocation,
        _: &Map<Value>,
    ) -> io::Result<()> {
        cmd.arg("run");
        if let Some(model) = &call.settings.model {
            cmd.arg("--model");
            match &call.settings.effort {
                Some(variant) => cmd.arg(format!("{model}#{variant}")),
                None => cmd.arg(model),
            };
        }
        cmd.args(call.settings.args.iter().flatten());
        Ok(())
    }

    fn probe(&self, program: &str, call: &Invocation, _: &mut Vec<String>) -> io::Result<()> {
        let serve = help(program, &["serve"])?;
        supports(
            "opencode2 serve",
            &serve,
            &["--stdio", "--hostname", "--port"],
        )?;
        let mut flags = vec!["--server", "--format"];
        if call.settings.model.is_some() {
            flags.push("--model");
        }
        if call.session.is_some() {
            flags.push("--session");
            let export = help(program, &["session", "export"])?;
            supports("opencode2 session export", &export, &["--server"])?;
        }
        let run = help(program, &["run"])?;
        let declared = supports("opencode2 run", &run, &flags)?;
        if !super::choice(&declared["--format"]["--format".len()..], "json") {
            return Err(io::Error::other(
                "opencode2 run missing capability --format json",
            ));
        }
        Ok(())
    }

    fn input(&self, mut task: Value, outputs: &Map<Value>) -> io::Result<Vec<u8>> {
        task["protocol"] = format!("{} Return only one JSON object matching responseSchema, without prose or Markdown fences.", task["protocol"].as_str().unwrap()).into();
        task["responseSchema"] = schema(outputs);
        Ok(serde_json::to_vec(&task)?)
    }

    fn parse(
        &self,
        stdout: &File,
        expected: Option<&str>,
        exit_code: i32,
    ) -> Result<Reply, String> {
        if exit_code != 0 {
            return Err(format!("opencode2 run exited with code {exit_code}"));
        }
        turn(stdout, expected).map_err(|e| format!("opencode2: {e}"))
    }

    fn message_from_result(&self) -> bool {
        true
    }

    fn normalize(&self, event: &Value, session: &mut Option<String>, entries: &mut Vec<Activity>) {
        if let Ok(id) = session_id(&event["sessionID"], None) {
            session.get_or_insert_with(|| id.into());
        }
        if event["type"] != "tool_use" {
            return;
        }
        let part = &event["part"];
        let (Some(id), Some(tool)) = (part["id"].as_str(), part["tool"].as_str()) else {
            return;
        };
        let id = Some(CallId::Step(id.into()));
        match part["state"]["status"].as_str() {
            Some("pending" | "running") => entries.push(Activity::Tool {
                id,
                name: tool.into(),
                target: String::new(),
            }),
            Some(status @ ("completed" | "error")) => entries.push(Activity::Result {
                id,
                success: Some(status == "completed"),
                output: tool.into(),
            }),
            _ => {}
        }
    }
}

fn connect(program: &str, call: &Invocation, line: &str, args: &mut Vec<String>) -> io::Result<()> {
    let invalid = || io::Error::other("invalid server address");
    let greeting = protocol::object(line).map_err(|_| invalid())?;
    let url = greeting["url"].as_str().ok_or_else(invalid)?;
    let port = url.strip_prefix("http://127.0.0.1:").ok_or_else(invalid)?;
    let port = port.strip_suffix('/').unwrap_or(port);
    if !port.bytes().all(|c| c.is_ascii_digit()) || port.parse::<u16>().ok().is_none_or(|p| p == 0)
    {
        return Err(invalid());
    }
    let mut own = vec![
        "--server".into(),
        url.into(),
        "--format".into(),
        "json".into(),
    ];
    if let Some(id) = &call.session {
        let previous = call
            .previous
            .as_ref()
            .ok_or_else(|| io::Error::other("unconfirmed session"))?;
        history::verify(program, url, id, previous)?;
        own.extend(["--session".into(), id.clone()]);
    }
    // The arguments of the project stay last. A flag that takes a value must
    // not swallow one of ours.
    args.splice(1..1, own);
    Ok(())
}

fn turn(mut stdout: &File, expected: Option<&str>) -> Result<Reply, String> {
    use std::io::Seek;

    // Select first, then check every part of that message, even before
    // its last start. The captured stream can be longer than memory.
    let mut eligible = true;
    let mut selected = None;
    let mut session = None;
    let decode = |line: &str| protocol::object(line).map_err(|_| "malformed event");
    event_lines(stdout, |line| {
        let event = decode(line)?;
        eligible &= !super::denied(&event)
            && !super::denied(&event["part"])
            && !super::denied(&event["part"]["state"]);
        let id = session_id(&event["sessionID"], session.as_deref().or(expected))?;
        session.get_or_insert_with(|| id.to_owned());
        let part = &event["part"];
        if let Some(nested) = part.get("sessionID") {
            session_id(nested, Some(id))?;
        }
        match event["type"].as_str() {
            Some("error") => return Err("CLI reported an error".into()),
            Some(kind @ ("step_start" | "text" | "tool_use" | "step_finish")) => {
                let message = part["messageID"]
                    .as_str()
                    .filter(|id| !id.trim().is_empty())
                    .ok_or("missing message ID")?;
                if kind == "step_start" {
                    selected = Some(message.to_owned());
                } else if selected.is_none() {
                    return Err("missing step start".into());
                }
            }
            Some("reasoning" | "retry") => {}
            _ => return Err("invalid event type".into()),
        }
        Ok(())
    })?;

    let selected = selected.ok_or("missing step start")?;
    stdout.rewind().map_err(|_| "cannot read response")?;
    enum Step {
        Pending,
        Started,
        Stopped,
    }
    let mut step = Step::Pending;
    let mut reply = String::new();
    event_lines(stdout, |line| {
        let event = decode(line)?;
        let part = &event["part"];
        if part["messageID"] != selected {
            return Ok(());
        }
        match event["type"].as_str() {
            Some("step_start") if matches!(step, Step::Pending) => step = Step::Started,
            Some("step_start") => return Err("ambiguous step start".into()),
            Some("tool_use") => return Err("tool in final step".into()),
            Some("step_finish") => {
                if !matches!(step, Step::Started) || part["reason"] != "stop" {
                    return Err("invalid final step finish".into());
                }
                step = Step::Stopped;
            }
            Some("text") => {
                // OpenCode can flush remaining text after step_finish.
                let text = part["text"].as_str().ok_or("invalid text part")?;
                if matches!(step, Step::Pending) || reply.len() + text.len() > protocol::RESPONSE {
                    return Err("unexpected or oversized response".into());
                }
                reply.push_str(text);
            }
            _ => {}
        }
        Ok(())
    })?;

    let response = protocol::object_with_envelope(&reply, 3)
        .map_err(|_| "expected one JSON response".to_string())
        .and_then(|v| strict_reply(v, &mut eligible));
    let session = session.ok_or("missing session")?;
    // A valid structured reply may itself close a text-only turn. Without
    // it, only an explicit stop proves that the provider finished.
    if !matches!(step, Step::Stopped) {
        return response.map(|outcome| super::confirmed(session, Ok(outcome), false));
    }
    Ok(super::confirmed(
        session,
        response.map_err(|e| format!("opencode2: {e}")),
        eligible,
    ))
}
