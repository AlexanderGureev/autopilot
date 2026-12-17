use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde_json::Value;

use super::{Provider, files};
use crate::app::{Activity, AgentOutput};

// A view of the selected attempt's private stdout. Never read the child's
// pipe here or use these unconfirmed events to decide the outcome.
impl Provider {
    pub(crate) fn output(
        self,
        root: &Path,
        attempt: &str,
        seen: Option<u64>,
    ) -> io::Result<Option<AgentOutput>> {
        let path = root.join(files::key(attempt)).join("stdout");
        let mut file = File::options()
            .read(true)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
            .open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(io::Error::other("stdout не является обычным файлом"));
        }

        // The process adapter only appends to stdout within an attempt.
        if seen == Some(metadata.len()) {
            return Ok(None);
        }

        // Read one extra byte so a record exactly on the boundary survives.
        let start = metadata.len().saturating_sub(128 * 1024 + 1);
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::new();
        file.take(metadata.len() - start).read_to_end(&mut bytes)?;
        let mut output = AgentOutput {
            bytes: metadata.len(),
            truncated: start != 0,
            ..Default::default()
        };

        for line in bytes
            .split(|&b| b == b'\n')
            .skip(usize::from(output.truncated))
        {
            // A concurrent write can end mid-record, even mid-codepoint.
            // The strict parser runs once the process and both pipes close.
            let Ok(event) = serde_json::from_slice::<Value>(line) else {
                continue;
            };
            match self {
                Self::Codex => codex(&event, &mut output),
                Self::Claude => claude(&event, &mut output),
            }
        }
        Ok(Some(output))
    }
}

fn message(value: &Value) -> Option<&str> {
    value.get("response").unwrap_or(value)["message"].as_str()
}

fn codex(event: &Value, output: &mut AgentOutput) {
    let item = &event["item"];
    let kind = event["type"].as_str();
    let entries = &mut output.entries;

    match (kind, item["type"].as_str()) {
        (Some("thread.started"), _) => {
            output.session = event["thread_id"].as_str().map(str::to_owned);
        }
        (Some("item.completed"), Some("agent_message")) => {
            if let Some(text) = item["text"].as_str() {
                let reply = serde_json::from_str::<Value>(text).ok();
                let text = reply.as_ref().and_then(message).unwrap_or(text);
                entries.push(Activity::Message(text.into()));
            }
        }
        (Some("item.started"), Some("command_execution")) => {
            if let Some(command) = item["command"].as_str() {
                entries.push(Activity::Tool {
                    name: "$".into(),
                    target: command.into(),
                });
            }
        }
        (Some("item.completed"), Some("command_execution")) => {
            entries.push(Activity::Result {
                success: item["exit_code"]
                    .as_i64()
                    .map_or_else(|| item["status"] == "completed", |code| code == 0),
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
                        name: change["kind"].as_str().unwrap_or("file").into(),
                        target: path.into(),
                    });
                }
            }
        }
        (Some("item.started"), Some("mcp_tool_call")) => {
            if let Some(tool) = item["tool"].as_str() {
                entries.push(Activity::Tool {
                    name: item["server"].as_str().unwrap_or("MCP").into(),
                    target: tool.into(),
                });
            }
        }
        _ => {}
    }
}

fn claude(event: &Value, output: &mut AgentOutput) {
    if event["error"].is_string() || event["is_error"] == true {
        return;
    }
    if let Some(id) = event["session_id"].as_str() {
        output.session = Some(id.into());
    }

    let entries = &mut output.entries;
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
                    entries.push(Activity::Message(text.into()));
                }
            }
            (Some("assistant"), Some("tool_use")) => {
                let Some(name) = block["name"].as_str().filter(|&s| s != "StructuredOutput") else {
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
                    name: name.into(),
                    target: target.into(),
                });
            }
            (Some("user"), Some("tool_result")) => {
                entries.push(Activity::Result {
                    success: block["is_error"] != true,
                    output: block["content"].as_str().unwrap_or_default().into(),
                });
            }
            _ => {}
        }
    }
}
