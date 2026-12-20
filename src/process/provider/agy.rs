use super::{
    Activity, Adapter, CallId, Command, File, Invocation, Map, Path, Reply, Value, event_lines,
    help, io, json, protocol, schema, session_id, strict_reply, supports,
};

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

fn supports_stream(declaration: &str) -> bool {
    // The rest of the input description can also discuss stream-json output.
    let values = declaration.trim_start_matches([' ', '\t', '=']);
    let values = values
        .split("--")
        .next()
        .unwrap()
        .split('.')
        .next()
        .unwrap();
    let choices = values
        .split_once('(')
        .and_then(|(_, list)| list.split_once(')'))
        .map(|(list, _)| list)
        .or_else(|| values.split_whitespace().next());
    choices.is_some_and(|list| list.split([',', '|']).any(|v| v.trim() == "stream-json"))
}

impl Adapter for Agy {
    fn program(&self) -> &'static str {
        "agy"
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
        let text = help(self, program, &[])?;
        let declared = supports(program, &text, &flags)?;
        for flag in ["--input-format", "--output-format"] {
            if !supports_stream(&declared[flag][flag.len()..]) {
                return Err(io::Error::other(format!(
                    "{program} missing capability {flag} stream-json"
                )));
            }
        }
        Ok(())
    }

    fn input(&self, task: Value) -> io::Result<Vec<u8>> {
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
        if exit_code != 0 {
            return Err(format!("agy CLI exited with code {exit_code}"));
        }
        self.turn(stdout, expected).map_err(|e| format!("agy: {e}"))
    }

    fn message_from_result(&self) -> bool {
        true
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
                let id = Some(CallId::Step(index));
                match (step["state"].as_str(), name) {
                    (Some("ACTIVE"), Some(name)) => entries.push(Activity::Tool {
                        id,
                        name: name.into(),
                        target: String::new(),
                    }),
                    // A short call may only have a DONE event.
                    (Some("DONE"), name) => entries.push(Activity::Result {
                        id,
                        success: Some(info["error"].is_null()),
                        output: name.unwrap_or_default().into(),
                    }),
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

impl Agy {
    fn turn(&self, stdout: &File, expected: Option<&str>) -> Result<Reply, String> {
        let mut session = None;
        let mut result = None;
        event_lines(stdout, |line| {
            let mut event = self.event(line)?;
            if result.is_some() {
                return Err("unexpected event after result".into());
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
                    session_id(&value["conversation_id"], session.as_deref())?;
                    if value["status"] != "SUCCESS" || !value["error"].is_null() {
                        return Err("CLI reported an error".into());
                    }
                    result = Some(value["structured_output"].take());
                }
                _ => return Err("invalid event sequence".into()),
            }
            Ok(())
        })?;
        strict_reply(
            session.ok_or("missing init")?,
            result.ok_or("missing result")?,
        )
    }
}
