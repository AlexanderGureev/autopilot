use super::{
    Activity, Adapter, AgentSettings, CallId, Command, File, Invocation, Map, Path, Reply, Value,
    events, help, io, reply, schema, supports, visible_message,
};
use crate::app::protocol;

pub(crate) struct Codex;

const HTTPS_FALLBACK: &str = "Falling back from WebSockets to HTTPS transport.";

// exec --json omits willRetry. Only the two-field {type, message} progress
// packet is ambiguous. Keep free-form network details in raw stdout.
fn reconnect(event: &Value) -> Option<&str> {
    if event.as_object()?.len() != 2 {
        return None;
    }
    let text = event["message"].as_str()?;
    let label = match text.split_once(" (") {
        Some((label, detail)) if detail.ends_with(')') => label,
        Some(_) => return None,
        None => text,
    };
    let progress = label.strip_prefix("Reconnecting... ")?;
    if progress != "waiting for network" {
        let (attempt, limit) = progress.split_once('/')?;
        let attempt = attempt.parse::<u32>().ok()?;
        if attempt == 0 || attempt > limit.parse::<u32>().ok()? {
            return None;
        }
    }
    Some(label)
}

impl Adapter for Codex {
    fn program(&self) -> &'static str {
        "codex"
    }

    fn declaration(&self, settings: &AgentSettings) -> Result<(), String> {
        super::check_args(settings, |name| {
            matches!(
                name,
                "resume"
                    | "fork"
                    | "review"
                    | "help"
                    | "--last"
                    | "--all"
                    | "--ephemeral"
                    | "--json"
                    | "--experimental-json"
                    | "--output-schema"
                    | "--skip-git-repo-check"
                    | "--trust"
                    | "--model"
                    | "--config"
                    | "--cd"
                    | "--worktree"
            ) || super::reserved_short(name, &['m', 'c', 'C'])
        })
    }

    fn arguments(
        &self,
        cmd: &mut Command,
        folder: &Path,
        call: &Invocation,
        outputs: &Map<Value>,
    ) -> io::Result<()> {
        let path = folder.join("schema.json");
        serde_json::to_writer(File::create_new(&path)?, &schema(outputs))?;

        cmd.args(["exec", "--json", "--output-schema"]).arg(path);
        cmd.args(call.settings.args.iter().flatten());
        if call.session.is_some() {
            cmd.arg("resume");
        }
        if let Some(model) = &call.settings.model {
            cmd.arg("--model").arg(model);
        }
        if let Some(effort) = &call.settings.effort {
            // For a control-free string JSON quoting is also TOML basic-string quoting.
            let value = serde_json::to_string(effort)?;
            cmd.arg("-c").arg(format!("model_reasoning_effort={value}"));
        }
        if let Some(session) = &call.session {
            cmd.arg(session);
        }
        cmd.arg("-");
        Ok(())
    }

    fn probe(&self, program: &str, call: &Invocation, args: &mut Vec<String>) -> io::Result<()> {
        let mut exec = vec!["--json", "--output-schema", "resume"];
        let mut resume = Vec::new();
        let flags = if call.session.is_some() {
            &mut resume
        } else {
            &mut exec
        };
        if call.settings.model.is_some() {
            flags.push("--model");
        }
        if call.settings.effort.is_some() {
            flags.push("-c");
        }
        let text = help(program, &["exec"])?;
        let options = supports(&format!("{program} exec"), &text, &exec)?;
        if call.session.is_some() {
            let usage = help(program, &["exec", "resume"])?;
            supports(&format!("{program} exec resume"), &usage, &resume)?;
            let session = |word: &str| matches!(word, "[SESSION_ID]" | "<SESSION_ID>");
            if !usage.lines().any(|line| {
                let mut words = line.split_whitespace();
                match words.next() {
                    Some("Usage:") => words.any(session),
                    Some(first) => session(first),
                    None => false,
                }
            }) {
                return Err(io::Error::other(format!(
                    "{program} exec resume missing capability SESSION_ID"
                )));
            }
        }
        if options.contains_key("--skip-git-repo-check") {
            args.insert(1, "--skip-git-repo-check".into());
        }
        Ok(())
    }

    fn parse(
        &self,
        stdout: &File,
        expected: Option<&str>,
        exit_code: i32,
    ) -> Result<Reply, String> {
        enum Answer {
            Missing,
            Interrupted,
            Text(String),
        }

        #[derive(PartialEq)]
        enum Turn {
            Pending,
            Started,
            Complete,
            Failed,
            Lost,
        }

        let mut id = None;
        let mut answer = Answer::Missing;
        let mut turn = Turn::Pending;
        let mut active = false;
        let mut eligible = true;
        let mut error = false;
        let mut consistent = true;
        events(stdout, |mut event| {
            if matches!(turn, Turn::Failed | Turn::Lost) {
                consistent = false;
                return Ok(());
            }
            let kind = event["type"].as_str();
            if kind != Some("thread.started")
                && let Some(other) = event.get("thread_id")
            {
                let current = id
                    .as_ref()
                    .and_then(Value::as_str)
                    .or(expected)
                    .ok_or("different provider session")?;
                super::session_id(other, Some(current))?;
            }
            eligible &= kind.is_some() && !super::denied(&event) && !super::denied(&event["item"]);
            if matches!(
                kind,
                Some(
                    "turn.started"
                        | "turn.completed"
                        | "item.started"
                        | "item.updated"
                        | "item.completed"
                )
            ) {
                if turn == Turn::Complete {
                    return Err("unexpected activity after Codex turn.completed".into());
                }
                active = true;
            }

            match kind {
                Some("thread.started") if turn == Turn::Complete => {
                    return Err("thread after Codex turn.completed".into());
                }
                Some("thread.started") => {
                    if id.is_some() {
                        return Err("ambiguous thread id".into());
                    }
                    id = Some(event["thread_id"].take());
                }
                Some("turn.started") => {
                    if turn != Turn::Pending || id.is_none() {
                        return Err("ambiguous Codex turn".into());
                    }
                    turn = Turn::Started;
                }
                Some("item.completed") if event["item"]["type"] == "agent_message" => {
                    consistent &= turn == Turn::Started && event["item"]["text"].is_string();
                    let item = &mut event["item"];
                    if (item["phase"].is_null() || item["phase"] == "final_answer")
                        && let Value::String(text) = item["text"].take()
                    {
                        answer = Answer::Text(text);
                    } else if matches!(answer, Answer::Text(_)) {
                        answer = Answer::Missing;
                    }
                }
                Some("turn.completed") => turn = Turn::Complete,
                Some("turn.failed" | "error")
                    if matches!(
                        event["error"]["code"].as_str(),
                        Some("session_not_found" | "thread_not_found")
                    ) =>
                {
                    if expected.is_none() {
                        return Err("different provider session".into());
                    }
                    turn = Turn::Lost;
                }
                Some("error")
                    if turn != Turn::Complete && id.is_some() && reconnect(&event).is_some() =>
                {
                    // Only a later answer can settle a recovered success.
                    active = true;
                    answer = Answer::Interrupted;
                }
                Some("error") => {
                    // Intermediate errors cannot settle a turn. Keep reading
                    // for an explicit failure and any contradictory evidence.
                    error = true;
                    active = true;
                }
                Some("turn.failed") => {
                    consistent &= turn == Turn::Started;
                    turn = Turn::Failed;
                }
                Some("item.started" | "item.updated" | "item.completed") => {
                    consistent &= turn == Turn::Started && event["item"]["type"].is_string();
                }
                _ => consistent = false,
            }
            Ok(())
        })?;

        if turn == Turn::Lost {
            // Restoring a session repeats the request. A turn already in
            // progress is incompatible with a refusal before execution.
            if active || !consistent || id.as_ref().is_some_and(|v| v.as_str() != expected) {
                return Err("inconsistent provider session loss".into());
            }
            return Ok(Reply::Lost);
        }
        if turn == Turn::Failed {
            if exit_code == 0 {
                return Err("Codex failed: turn.failed".into());
            }
            let message = format!("Codex CLI exited with code {exit_code} · turn.failed");
            if consistent {
                let session = super::session_id(&id.unwrap_or_default(), expected)?.to_owned();
                return Ok(Reply::Response {
                    session: Some(session),
                    outcome: crate::app::Outcome::Failed { message },
                    fact: None,
                });
            }
            return Err(message);
        }
        if error {
            return Err("Codex failed: error".into());
        }
        if exit_code != 0 {
            return Err(format!("Codex CLI exited with code {exit_code}"));
        }
        if turn != Turn::Complete {
            return Err("missing Codex turn.completed".into());
        }

        let result = match answer {
            Answer::Interrupted => return Err("missing final Codex message after reconnect".into()),
            Answer::Missing => Err("missing final Codex message".into()),
            Answer::Text(text) => protocol::object(&text),
        };
        reply(&id.unwrap_or_default(), expected, result, eligible)
    }

    fn normalize(&self, event: &Value, session: &mut Option<String>, entries: &mut Vec<Activity>) {
        let item = &event["item"];
        let kind = event["type"].as_str();
        let call = || item["id"].as_str().map(|id| CallId::Opaque(id.into()));

        match (kind, item["type"].as_str()) {
            (Some("thread.started"), _) => {
                *session = event["thread_id"].as_str().map(str::to_owned);
            }
            (Some("error"), _) => {
                if let Some(label) = reconnect(event) {
                    entries.push(Activity::Stdout(label.into()));
                }
            }
            (Some("item.completed"), Some("error"))
                if item["severity"] == "warning"
                    && item["message"]
                        .as_str()
                        .is_some_and(|s| s.starts_with(HTTPS_FALLBACK)) =>
            {
                entries.push(Activity::Stdout(HTTPS_FALLBACK.into()));
            }
            (Some("item.completed"), Some("agent_message")) => {
                if let Some(text) = item["text"].as_str() {
                    visible_message(text, entries);
                }
            }
            (Some("item.started"), Some("command_execution")) => {
                if let Some(command) = item["command"].as_str() {
                    entries.push(Activity::Tool {
                        id: call(),
                        name: "$".into(),
                        target: command.into(),
                    });
                }
            }
            (Some("item.completed"), Some("command_execution" | "mcp_tool_call")) => {
                entries.push(Activity::Result {
                    id: call(),
                    success: item["exit_code"].as_i64().map(|code| code == 0).or_else(
                        || match item["status"].as_str() {
                            Some("completed") => Some(true),
                            Some("failed") => Some(false),
                            _ => None,
                        },
                    ),
                    output: item["aggregated_output"]
                        .as_str()
                        .unwrap_or_default()
                        .into(),
                });
            }
            (Some("item.completed"), Some("file_change")) => {
                for change in item["changes"].as_array().into_iter().flatten() {
                    if let Some(path) = change["path"].as_str() {
                        entries.push(Activity::Tool {
                            id: None,
                            name: change["kind"].as_str().unwrap_or("file").into(),
                            target: path.into(),
                        });
                    }
                }
            }
            (Some("item.started"), Some("mcp_tool_call")) => {
                if let Some(tool) = item["tool"].as_str() {
                    entries.push(Activity::Tool {
                        id: call(),
                        name: item["server"].as_str().unwrap_or("MCP").into(),
                        target: tool.into(),
                    });
                }
            }
            _ => {}
        }
    }
}
