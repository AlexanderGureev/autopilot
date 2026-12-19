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

pub(crate) fn result(command: &str) -> Option<Value> {
    let mut generator = SchemaGenerator::default();
    let data = match command {
        "status" => {
            json!({"anyOf":[generator.subschema_for::<Summary>(),{"const":{"active":false,"state":"absent","attention":[],"cursor":0}}]})
        }
        "stop" | "resume" => {
            json!({"anyOf":[generator.subschema_for::<Summary>(),generator.subschema_for::<Report>()]})
        }
        "logs" => {
            json!({"anyOf":[generator.subschema_for::<Line>(),generator.subschema_for::<Vec<Line>>()] })
        }
        "queue" | "wait" | "watch" | "pause" => json!(generator.subschema_for::<Summary>()),
        "run" => json!(generator.subschema_for::<Report>()),
        "available" => json!(generator.subschema_for::<super::sources::Available>()),
        "plan" => json!(generator.subschema_for::<Plan>()),
        "add" | "move" | "remove" => json!(generator.subschema_for::<Revision>()),
        "inspect" => json!(generator.subschema_for::<Inspection>()),
        "inbox" => json!(generator.subschema_for::<Vec<InboxItem>>()),
        "show" => json!(generator.subschema_for::<QuestionView>()),
        "answer" => json!(generator.subschema_for::<AnswerView>()),
        "clean" => json!(generator.subschema_for::<super::cleanup::Removal>()),
        "history" => json!(generator.subschema_for::<History>()),
        "events" => json!(generator.subschema_for::<Entry>()),
        _ => return None,
    };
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
                "properties":{"code":{"type":"string"},"message":{"type":"string"}}
            },
            "data":data
        }
    }))
}
