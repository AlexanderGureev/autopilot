use super::{
    Action, Activity, Adapter, Command, File, Path, Reply, Value, events, io, reply, schema,
    supports, visible_message,
};
use crate::app::protocol;

pub(crate) struct Codex;

impl Adapter for Codex {
    fn program(&self) -> &'static str {
        "codex"
    }

    fn arguments(&self, cmd: &mut Command, folder: &Path, action: &Action) -> io::Result<()> {
        let path = folder.join("schema.json");
        serde_json::to_writer(
            File::create_new(&path)?,
            &schema(&action.assignment.outputs),
        )?;

        cmd.args(["exec", "--json", "--output-schema"]).arg(path);
        if let Some(session) = &action.session {
            cmd.arg("resume").arg(session);
        }
        cmd.arg("-");
        Ok(())
    }

    fn probe(&self, program: &str, args: &mut Vec<String>) -> io::Result<()> {
        let help = supports(
            self,
            program,
            &["exec"],
            &["--json", "--output-schema", "resume"],
        )?;
        if args.iter().any(|arg| arg == "resume") {
            supports(self, program, &["exec", "resume"], &["SESSION_ID"])?;
        }
        if help.contains("--skip-git-repo-check") {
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
        let mut id = None;
        let mut message = Value::Null;
        let mut complete = false;
        let mut lost = false;
        let mut active = false;
        events(stdout, |mut event| {
            let kind = event["type"].as_str();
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
                if complete {
                    return Err("unexpected activity after Codex turn.completed".into());
                }
                active = true;
            }

            match kind {
                Some("thread.started") => {
                    if id.is_some() {
                        return Err("ambiguous thread id".into());
                    }
                    id = Some(event["thread_id"].take());
                }
                Some("item.completed") if event["item"]["type"] == "agent_message" => {
                    message = event["item"]["text"].take();
                }
                Some("turn.completed") => complete = true,
                Some("turn.failed" | "error")
                    if expected.is_some()
                        && matches!(
                            event["error"]["code"].as_str(),
                            Some("session_not_found" | "thread_not_found")
                        ) =>
                {
                    if event
                        .get("thread_id")
                        .is_some_and(|id| id.as_str() != expected)
                    {
                        return Err("different provider session".into());
                    }
                    lost = true;
                }
                Some("turn.failed") if exit_code == 0 => {
                    return Err("Codex failed: turn.failed".into());
                }
                _ => {}
            }
            Ok(())
        })?;

        if lost {
            // Restoring a session repeats the request. A turn already in
            // progress is incompatible with a refusal before execution.
            if active || id.as_ref().is_some_and(|v| v.as_str() != expected) {
                return Err("inconsistent provider session loss".into());
            }
            return Ok(Reply::Lost);
        }
        if exit_code != 0 {
            return Err(format!("Codex CLI exited with code {exit_code}"));
        }
        if !complete {
            return Err("missing Codex turn.completed".into());
        }

        let result = protocol::object(message.as_str().ok_or("missing final Codex message")?)?;
        reply(&id.unwrap_or_default(), expected, result)
    }

    fn normalize(&self, event: &Value, session: &mut Option<String>, entries: &mut Vec<Activity>) {
        let item = &event["item"];
        let kind = event["type"].as_str();
        let call = || item["id"].as_str().map(str::to_owned);

        match (kind, item["type"].as_str()) {
            (Some("thread.started"), _) => {
                *session = event["thread_id"].as_str().map(str::to_owned);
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
