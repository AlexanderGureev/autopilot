use serde_json::Value;

use super::Provider;
use crate::app::activity::{Activity, Batch, Entry};

impl Provider {
    pub(super) fn activity(self, line: &[u8], time: Option<u64>, batch: &mut Batch) {
        let Ok(event) = serde_json::from_slice::<Value>(line) else {
            batch.entries.push(Entry {
                time,
                activity: Activity::Damage("Повреждён пакет JSON".into()),
            });
            return;
        };
        let mut entries = Vec::new();
        match self {
            Self::Codex => codex(&event, &mut batch.session, &mut entries),
            Self::Claude => claude(&event, &mut batch.session, &mut entries),
        }
        batch
            .entries
            .extend(entries.into_iter().map(|activity| Entry { time, activity }));
    }
}

fn message(value: &Value) -> Option<&str> {
    value.get("response").unwrap_or(value)["message"].as_str()
}

fn codex(event: &Value, session: &mut Option<String>, entries: &mut Vec<Activity>) {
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
                success: item["exit_code"]
                    .as_i64()
                    .map(|code| code == 0)
                    .or_else(|| match item["status"].as_str() {
                        Some("completed") => Some(true),
                        Some("failed") => Some(false),
                        _ => None,
                    }),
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

fn claude(event: &Value, session: &mut Option<String>, entries: &mut Vec<Activity>) {
    if event["error"].is_string() || event["is_error"] == true {
        return;
    }
    if let Some(id) = event["session_id"].as_str() {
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
                    id: block["id"].as_str().map(str::to_owned),
                    name: name.into(),
                    target: target.into(),
                });
            }
            (Some("user"), Some("tool_result")) => {
                entries.push(Activity::Result {
                    id: block["tool_use_id"].as_str().map(str::to_owned),
                    success: block["is_error"].as_bool().map(|error| !error),
                    output: block["content"].as_str().unwrap_or_default().into(),
                });
            }
            _ => {}
        }
    }
}

// A structured reply can include the assignment or material values.
// Only a message is presentation text.
fn visible_message(text: &str, entries: &mut Vec<Activity>) {
    if text.trim_start().starts_with(['{', '['])
        && let Ok(reply) = serde_json::from_str::<Value>(text)
    {
        if let Some(text) = message(&reply) {
            entries.push(Activity::Message(text.into()));
        }
        return;
    }
    entries.push(Activity::Message(text.into()));
}
