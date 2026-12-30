use super::{
    Activity, Adapter, AgentSettings, CallId, Command, File, Invocation, Map, Parts, Path, Reply,
    Value, event_lines, help, io, json, protocol, schema, session_id, strict_reply, supports,
};
use crate::app::activity::{RECORD, record_text};

pub(crate) struct Agy;

fn options(call: &Invocation) -> impl Iterator<Item = (&'static str, &str)> {
    [
        ("--model", &call.settings.model),
        ("--effort", &call.settings.effort),
        ("--conversation", &call.session),
    ]
    .into_iter()
    .filter_map(|(flag, value)| Some((flag, value.as_deref()?)))
}

fn finished(step: &Value) -> bool {
    matches!(step["state"].as_str(), Some("DONE" | "ERROR"))
}

// The structured reply also arrives as a message. Its text is shown with the
// outcome. A reply over the limit is incomplete here and cannot be parsed.
fn is_reply(text: &str) -> bool {
    text.starts_with('{') && (text.len() > RECORD || protocol::packet(text).is_ok())
}

impl Adapter for Agy {
    fn program(&self) -> &'static str {
        "agy"
    }

    fn declaration(&self, settings: &AgentSettings) -> Result<(), String> {
        super::check_args(settings, |name| {
            // Antigravity treats both prefixes as long options, including single letters.
            name.strip_prefix("--")
                .or_else(|| name.strip_prefix('-'))
                .is_some_and(|name| {
                    matches!(
                        name,
                        "help"
                            | "h"
                            | "version"
                            | "v"
                            | "V"
                            | "server"
                            | "no-server"
                            | "input-format"
                            | "output-format"
                            | "json-schema"
                            | "model"
                            | "effort"
                            | "conversation"
                            | "resume"
                            | "r"
                            | "continue"
                            | "c"
                            | "print"
                            | "p"
                            | "prompt"
                            | "prompt-interactive"
                            | "i"
                    )
                })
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
            "--no-server",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--json-schema",
        ])
        .arg(schema(outputs).to_string());
        for (flag, value) in options(call) {
            cmd.arg(flag).arg(value);
        }
        cmd.args(call.settings.args.iter().flatten());
        Ok(())
    }

    fn probe(&self, program: &str, call: &Invocation, _args: &mut Vec<String>) -> io::Result<()> {
        let mut flags = vec![
            "--no-server",
            "--input-format",
            "--output-format",
            "--json-schema",
        ];
        flags.extend(options(call).map(|(flag, _)| flag));
        let text = help(program, &[])?;
        let declared = supports(program, &text, &flags)?;
        for flag in ["--input-format", "--output-format"] {
            if !super::choice(&declared[flag][flag.len()..], "stream-json") {
                return Err(io::Error::other(format!(
                    "{program} missing capability {flag} stream-json"
                )));
            }
        }
        Ok(())
    }

    fn input(&self, task: Value, _: &Map<Value>) -> io::Result<Vec<u8>> {
        let mut line = serde_json::to_vec(&json!({
            "event": "user", "message": {"content": task.to_string()}
        }))?;
        line.push(b'\n');
        Ok(line)
    }

    fn event(&self, line: &str) -> Result<Value, String> {
        // event → result → structured_output → response → outputs → port
        protocol::object_with_envelope(line, 5)
    }

    fn parse(
        &self,
        stdout: &File,
        expected: Option<&str>,
        exit_code: i32,
    ) -> Result<Reply, String> {
        self.turn(stdout, expected, exit_code).map_err(|e| {
            if exit_code != 0 {
                format!("agy CLI exited with code {exit_code}")
            } else {
                format!("agy: {e}")
            }
        })
    }

    fn message_from_result(&self) -> bool {
        true
    }

    fn join(&self, event: &mut Value, parts: &mut Parts) {
        let Some(step) = event
            .get_mut("step_update")
            .filter(|step| step["step_type"] == "agent_response")
        else {
            return;
        };
        let Some(index) = step["step_index"].as_u64() else {
            return;
        };

        // A text over the limit is cut later. The rest of it is not needed.
        let text = parts.entry(index).or_default();
        if text.len() <= RECORD {
            text.push_str(step["text_delta"].as_str().unwrap_or_default());
        }
        if finished(step) {
            step["text_delta"] = parts.remove(&index).into();
        }
    }

    fn normalize(&self, event: &Value, session: &mut Option<String>, entries: &mut Vec<Activity>) {
        match event["event"].as_str() {
            Some("init") => {
                *session = session_id(&event["conversation_id"], None)
                    .ok()
                    .map(str::to_owned);
            }
            Some("step_update") => {
                let step = &event["step_update"];
                if step["step_type"] == "agent_response" {
                    if finished(step)
                        && let Some(text) = step["text_delta"].as_str().map(str::trim)
                        && !text.is_empty()
                        && !is_reply(text)
                    {
                        entries.push(Activity::Message(record_text(text).into()));
                    }
                    return;
                }
                let info = &step["tool_info"];
                let Some(index) = step["step_index"].as_u64() else {
                    return;
                };
                let name = step["tool_name"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or_else(|| info["name"].as_str());
                if name.is_none() && step["step_type"] != "tool" {
                    return;
                }
                let id = Some(CallId::Step(index.to_string()));
                match (step["state"].as_str(), name) {
                    (Some("ACTIVE"), Some(name)) => entries.push(Activity::Tool {
                        id,
                        name: name.into(),
                        target: ["CommandLine", "Path"]
                            .iter()
                            .find_map(|k| info["parameters"][*k].as_str())
                            .unwrap_or_default()
                            .into(),
                    }),
                    // A short call may only have a terminal event, so a failure
                    // keeps the name of its tool next to the reason.
                    (Some(state @ ("DONE" | "ERROR")), name) => entries.push(Activity::Result {
                        id,
                        success: Some(state == "DONE" && info["error"].is_null()),
                        output: [name, info["error"]["message"].as_str()]
                            .into_iter()
                            .flatten()
                            .collect::<Vec<_>>()
                            .join(": "),
                    }),
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

impl Agy {
    fn turn(&self, stdout: &File, expected: Option<&str>, exit_code: i32) -> Result<Reply, String> {
        let mut session = None;
        let mut eligible = true;
        let mut result = None;
        event_lines(stdout, |line| {
            let mut event = self.event(line)?;
            eligible &= !super::denied(&event)
                && !super::denied(&event["step_update"])
                && !super::denied(&event["step_update"]["tool_info"]);
            if result.is_some() {
                return Err("unexpected event after result".into());
            }
            if let Some(id) = event.get("conversation_id")
                && session.is_some()
            {
                session_id(id, session.as_deref())?;
            }
            match event["event"].as_str() {
                Some("init") if session.is_none() => {
                    session = Some(session_id(&event["conversation_id"], expected)?.to_owned());
                }
                Some("step_update") if session.is_some() => {
                    session_id(&event["step_update"]["conversation_id"], session.as_deref())?;
                }
                Some("result") if session.is_some() => {
                    let value = &mut event["result"];
                    eligible &= !super::denied(value);
                    session_id(&value["conversation_id"], session.as_deref())?;
                    if value["status"] == "ERROR" && value["structured_output"].is_null() {
                        let message = if exit_code == 0 {
                            "agy: CLI reported an error".into()
                        } else {
                            format!("agy CLI exited with code {exit_code}")
                        };
                        result = Some(Reply::Response {
                            session: session.clone(),
                            outcome: crate::app::Outcome::Failed { message },
                            fact: None,
                        });
                        return Ok(());
                    }
                    if exit_code != 0 || value["status"] != "SUCCESS" || !value["error"].is_null() {
                        return Err("CLI reported an error".into());
                    }
                    let response = if value["structured_output"].is_null() {
                        // A denied tool doesn't invalidate an otherwise valid verdict.
                        // Report only the category, never the path or provider text.
                        let detail = match value["denied_actions"].as_array() {
                            Some(actions) if actions.iter().any(|a| a["action"] == "read_file") => {
                                " · a file read was denied (read_file in denied_actions)"
                            }
                            Some(actions) if !actions.is_empty() => {
                                " · some actions were denied (denied_actions)"
                            }
                            _ => "",
                        };
                        Err(format!("result.structured_output is missing{detail}"))
                    } else {
                        strict_reply(value["structured_output"].take(), &mut eligible)
                    };
                    result = Some(super::confirmed(
                        session.clone().unwrap(),
                        response.map_err(|e| format!("agy: {e}")),
                        eligible,
                    ));
                }
                _ => return Err("invalid event sequence".into()),
            }
            Ok(())
        })?;
        session.ok_or("missing init")?;
        result.ok_or_else(|| "missing result".into())
    }
}
