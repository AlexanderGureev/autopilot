// The public envelope is independent of the executor's version-1 protocol.
use super::{
    Plan,
    activity::Line,
    control::{Report, Revision},
    events::Entry,
    history::History,
    inspection::Inspection,
    view::{AnswerView, InboxItem, QuestionView, Summary},
};
use schemars::SchemaGenerator;
use serde_json::{Value, json};

// Public views omit absent options and inapplicable streams. Storage and queue confirmations
// use the original serialization, including explicit nulls.
pub(crate) fn compact_plans(command: &str, data: &mut Value) {
    fn compact_step(step: &mut Value) {
        let fields = step.as_object_mut().unwrap();
        for key in ["parent", "when"] {
            if fields.get(key).is_some_and(Value::is_null) {
                fields.remove(key);
            }
        }
    }

    fn compact(plan: &mut Value) {
        if let Some(nodes) = plan.get_mut("nodes").and_then(Value::as_object_mut) {
            nodes.values_mut().for_each(compact_step);
        }
    }

    fn revision(record: &mut Value) {
        if let Some(diagnostics) = record
            .pointer_mut("/event/diagnostics")
            .and_then(Value::as_object_mut)
            && diagnostics
                .get("reuse")
                .is_some_and(|r| r["decision"] == "reused")
        {
            diagnostics.remove("stdout");
            diagnostics.remove("stderr");
        }
        if let Some(plan) = record.pointer_mut("/event/plan") {
            compact(plan);
        }
    }

    match command {
        "plan" => compact(data),
        "inspect" => {
            if let Some(nodes) = data.get_mut("nodes").and_then(Value::as_object_mut) {
                for node in nodes.values_mut() {
                    compact_step(&mut node["planned"]);
                }
            }
        }
        "events" => revision(data),
        "add" | "move" | "remove" | "run" | "resume" | "retry" | "simulate" => {
            if let Some(plan) = data.get_mut("plan") {
                compact(plan);
            }
            if let Some(history) = data.get_mut("history").and_then(Value::as_array_mut) {
                history.iter_mut().for_each(revision);
            }
        }
        _ => {}
    }
}

pub(crate) fn result(command: &str) -> Option<Value> {
    let mut generator = SchemaGenerator::default();
    let data = match command {
        "status" => {
            json!({"anyOf":[generator.subschema_for::<Summary>(),{"const":{"active":false,"state":"absent","attention":[],"cursor":0}}]})
        }
        "switch" => json!(generator.subschema_for::<super::control::Switched>()),
        "retry" => {
            json!({"anyOf":[generator.subschema_for::<super::control::RetryProposal>(),generator.subschema_for::<QuestionView>(),generator.subschema_for::<Summary>(),generator.subschema_for::<Report>()]})
        }
        "cancel" => json!({"type":"object","required":["status"],"properties":{
            "status":generator.subschema_for::<Summary>(),
            "cleanup":generator.subschema_for::<super::cleanup::Removal>()
        }}),
        "resume" => {
            json!({"anyOf":[generator.subschema_for::<Summary>(),generator.subschema_for::<Report>()]})
        }
        "logs" => {
            json!({"anyOf":[generator.subschema_for::<Line>(),generator.subschema_for::<Vec<Line>>()] })
        }
        "queue" => json!(generator.subschema_for::<super::view::QueueReading>()),
        "wait" | "watch" | "pause" | "stop" => json!(generator.subschema_for::<Summary>()),
        "run" => json!(generator.subschema_for::<Report>()),
        "available" => json!(generator.subschema_for::<super::sources::Available>()),
        "plan" => json!(generator.subschema_for::<Plan>()),
        "get" => json!({
            "type":["string","array","object"],
            "allOf":[{
                "if":{"type":"object","required":["kind"],"properties":{"kind":{"const":"agent"}}},
                "then":{"allOf":[generator.subschema_for::<super::AgentSettings>()],
                        "required":["agent","executor"],"properties":{"agent":{"type":"string"},"executor":{"type":"string"}}}
            }],
            "if":{"type":"object","required":["direct"]},
            "then":{
                "required":["name","version","inputs","outputs","uses","nodes","example"],
                "properties":{
                    "direct":{"type":"boolean"},
                    "uses":{"type":"array","items":{"type":"string"},"uniqueItems":true},
                    "nodes":generator.subschema_for::<super::Map<String>>(),
                    "package":generator.subschema_for::<super::PackageBinding>()
                }
            }
        }),
        "sync" => json!(generator.subschema_for::<super::packages::SyncResult>()),
        "simulate" => json!({
            "type":"object","required":["plan","history","state"],
            "oneOf":[{"required":["waitingFor"]},{"required":["scenario","seed"]}],
            "properties":{
                "plan":generator.subschema_for::<Plan>(),
                "history":generator.subschema_for::<Vec<super::Record>>(),
                "state":generator.subschema_for::<super::control::RunDetails>(),
                "waitingFor":{"type":["object","null"],"required":["action","expected","outputs"]},
                "scenario":{"type":"string"},"seed":{"type":"integer","minimum":0}
            }
        }),
        "add" => json!({
            "allOf":[generator.subschema_for::<Revision>()],
            "properties":{"change":{"required":["reused"],"properties":{"jobId":false}}},
            "oneOf":[{"required":["plan"],"properties":{"request":false}},{"required":["queue"]}],
            "dependentRequired":{"request":["requestCreated"],"requestCreated":["request"]},
            "unevaluatedProperties":false
        }),
        "move" | "remove" => json!({
            "allOf":[generator.subschema_for::<Revision>()],
            "required":["queue"],
            "properties":{"change":{"required":["jobId"],"properties":{"reused":false}},
                          "request":false,"plan":false,"requestCreated":false},
            "unevaluatedProperties":false
        }),
        "inspect" => json!(generator.subschema_for::<Inspection>()),
        "inbox" => json!(generator.subschema_for::<Vec<InboxItem>>()),
        "show" => json!(generator.subschema_for::<QuestionView>()),
        "answer" => json!(generator.subschema_for::<AnswerView>()),
        "clean" => json!(generator.subschema_for::<super::cleanup::Removal>()),
        "history" => json!(generator.subschema_for::<History>()),
        "events" => json!(generator.subschema_for::<Entry>()),
        _ => return None,
    };
    let diagnostic = generator.subschema_for::<super::ReferenceError>();
    let definitions = generator.take_definitions(true);
    Some(json!({
        "$schema":"https://json-schema.org/draft/2020-12/schema",
        "$defs":definitions,
        "type":"object",
        "additionalProperties":false,
        "required":["version","command"],
        "oneOf":[{"required":["data"]},{"required":["error"]}],
        "properties":{
            "version":{"const":super::JSON_VERSION},
            "command":{"const":command},
            "runId":{"type":"string"},
            "error":{
                "type":"object",
                "required":["code","message"],
                "properties":{"code":{"type":"string"},"message":{"type":"string"},"diagnostic":diagnostic},
                "if":{"required":["diagnostic"]},"then":{"properties":{"code":{"const":"invalid_project"}}}
            },
            "data":data
        }
    }))
}
