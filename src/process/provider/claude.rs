use super::message;
use super::{
    Activity, Adapter, AgentSettings, CallId, Command, File, Invocation, Map, Path, Reply, Value,
    events, help, io, reply, schema, supports, visible_message,
};

pub(crate) struct Claude;

// The raw result may contain account details. Only expose a known reason
// and a numeric status. The complete response stays in the attempt directory.
fn claude_error(value: &Value, exit_code: i32) -> String {
    let status = value["api_error_status"].as_u64();
    let missing = value["api_error"] == "no_credential"
        || value["result"]
            .as_str()
            .is_some_and(|s| s.starts_with("Not logged in"));

    let reason = match status {
        _ if missing => "Not logged in. Run claude auth login.",
        Some(401) => "HTTP 401. Check claude auth status and run claude auth login.",
        Some(403) => "HTTP 403. Check the access rights to the model.",
        Some(429) => "HTTP 429. The request limit is exceeded.",
        Some(code @ 400..=599) => {
            return format!(
                "Claude Code (exit {exit_code}). HTTP {code}. See the attempt directory for details."
            );
        }
        _ if value["api_error"] == "authentication_error" => {
            "Authorization error. Check claude auth status and run claude auth login."
        }
        _ => "CLI error. See stdout and stderr in the attempt directory.",
    };

    format!("Claude Code (exit {exit_code}). {reason}")
}

// A result is a string or a list of blocks. Only text can be shown.
fn tool_output(content: &Value) -> String {
    if let Some(text) = content.as_str() {
        return text.into();
    }
    let texts = content.as_array().into_iter().flatten();
    texts
        .filter_map(|block| block["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

impl Adapter for Claude {
    fn program(&self) -> &'static str {
        "claude"
    }

    fn retry_causes(&self) -> &'static [crate::app::RetryCause] {
        use crate::app::RetryCause::*;
        &[Transient, InvalidResponse]
    }

    fn declaration(&self, settings: &AgentSettings) -> Result<(), String> {
        super::check_args(settings, |name| {
            matches!(
                name,
                "--print"
                    | "--input-format"
                    | "--output-format"
                    | "--verbose"
                    | "--json-schema"
                    | "--model"
                    | "--effort"
                    | "--resume"
                    | "--continue"
                    | "--session-id"
                    | "--fork-session"
                    | "--no-session-persistence"
                    | "--worktree"
            ) || super::reserved_short(name, &['p', 'r', 'c', 'w'])
        })
    }

    fn arguments(
        &self,
        cmd: &mut Command,
        _folder: &Path,
        call: &Invocation,
        outputs: &Map<Value>,
    ) -> io::Result<()> {
        cmd.args([
            "-p",
            "--output-format",
            "stream-json",
            "--verbose",
            "--json-schema",
        ])
        .arg(schema(outputs).to_string());
        if let Some(model) = &call.settings.model {
            cmd.arg("--model").arg(model);
        }
        if let Some(effort) = &call.settings.effort {
            cmd.arg("--effort").arg(effort);
        }
        if let Some(session) = &call.session {
            cmd.arg("--resume").arg(session);
        }
        cmd.args(call.settings.args.iter().flatten());
        Ok(())
    }

    fn probe(&self, program: &str, call: &Invocation, _args: &mut Vec<String>) -> io::Result<()> {
        let mut flags = vec![
            "--print",
            "--output-format",
            "stream-json",
            "--verbose",
            "--json-schema",
            "--resume",
        ];
        if call.settings.model.is_some() {
            flags.push("--model");
        }
        if call.settings.effort.is_some() {
            flags.push("--effort");
        }
        supports(program, &help(program, &[])?, &flags)?;
        Ok(())
    }

    fn parse(
        &self,
        stdout: &File,
        expected: Option<&str>,
        exit_code: i32,
    ) -> Result<Reply, String> {
        let mut eligible = true;
        let mut result = Value::Null;
        let mut lost = false;
        let mut active = false;
        let mut consistent = true;
        let mut session = expected.map(str::to_owned);
        events(stdout, |event| {
            let kind = event["type"].as_str();
            consistent &= kind.is_some() && result.is_null() && !lost;
            eligible &= !super::denied(&event) && kind.is_some() && result.is_null();
            // Nested tool activity can have its own session. Its result
            // never supplies the response for this assignment.
            if !event["parent_tool_use_id"].is_null() {
                active = true;
                return Ok(());
            }
            if let Some(id) = event.get("session_id") {
                let id = super::session_id(id, session.as_deref())?;
                session.get_or_insert_with(|| id.to_owned());
            }

            active |= matches!(kind, Some("assistant" | "user" | "stream_event"))
                || !event["structured_output"].is_null();
            if expected.is_some()
                && matches!(kind, Some("result" | "error"))
                && event["error"]["code"] == "session_not_found"
            {
                active |= event["is_error"] == false || event["subtype"] == "success";
                lost = true;
            } else if kind == Some("error") || event["error"]["code"] == "session_not_found" {
                return Err("Claude failed: error".into());
            } else if kind == Some("result") {
                if !result.is_null() {
                    return Err("ambiguous Claude result".into());
                }
                result = event;
            }
            Ok(())
        })?;

        if lost {
            if active || !consistent || !result.is_null() {
                return Err("inconsistent provider session loss".into());
            }
            return Ok(Reply::Lost);
        }
        if exit_code != 0 || result["is_error"] == true {
            let message = claude_error(&result, exit_code);
            if consistent
                && result["is_error"] == true
                && result["structured_output"].is_null()
                && result["subtype"] != "success"
            {
                // Neither the requested address nor an earlier init proves
                // that this final refusal belongs to that conversation.
                let session = result["session_id"].as_str().map(str::to_owned);
                let fact = match result["api_error_status"].as_u64() {
                    Some(status @ (429 | 502 | 503 | 504)) if eligible => {
                        Some(super::AgentFact::Transient {
                            status: status as u16,
                        })
                    }
                    _ => None,
                };
                return Ok(Reply::Response {
                    outcome: crate::app::Outcome::Failed { message },
                    session,
                    fact,
                });
            }
            return Err(message);
        }
        if result.is_null() {
            return Err("missing Claude result".into());
        }

        let payload = result["structured_output"].take();
        eligible &= result.get("is_error").is_none_or(|v| v == false)
            && result["api_error"].is_null()
            && result["api_error_status"].is_null()
            && result["error"].is_null()
            && result.get("subtype").is_none_or(|s| s == "success");
        reply(&result["session_id"], expected, Ok(payload), eligible)
    }

    fn normalize(&self, event: &Value, session: &mut Option<String>, entries: &mut Vec<Activity>) {
        if event["error"].is_string() || event["is_error"] == true {
            return;
        }
        if event["parent_tool_use_id"].is_null()
            && let Some(id) = event["session_id"].as_str()
        {
            *session = Some(id.into());
        }

        let kind = event["type"].as_str();
        if kind == Some("result")
            && let Some(text) = message(&event["structured_output"])
        {
            entries.push(Activity::Message(text.into()));
        }

        for block in event["message"]["content"].as_array().into_iter().flatten() {
            match (kind, block["type"].as_str()) {
                (Some("assistant"), Some("text")) => {
                    if let Some(text) = block["text"].as_str() {
                        visible_message(text, entries);
                    }
                }
                (Some("assistant"), Some("tool_use")) => {
                    let Some(name) = block["name"].as_str().filter(|&s| s != "StructuredOutput")
                    else {
                        continue;
                    };
                    let target = [
                        "command",
                        "file_path",
                        "pattern",
                        "query",
                        "description",
                        "path",
                    ]
                    .iter()
                    .find_map(|k| block["input"][*k].as_str())
                    .unwrap_or_default();

                    entries.push(Activity::Tool {
                        id: block["id"].as_str().map(|id| CallId::Opaque(id.into())),
                        name: name.into(),
                        target: target.into(),
                    });
                }
                (Some("user"), Some("tool_result")) => {
                    entries.push(Activity::Result {
                        id: block["tool_use_id"]
                            .as_str()
                            .map(|id| CallId::Opaque(id.into())),
                        success: block["is_error"].as_bool().map(|error| !error),
                        output: tool_output(&block["content"]),
                    });
                }
                _ => {}
            }
        }
    }
}
