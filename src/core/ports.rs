use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor},
};
use serde_json::Value;

use super::model::{InputSchema, Values};

pub(super) fn segment(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
}

// The validator's Display includes the rejected value. Only expose the
// keyword and numeric bounds, never literals from enum, pattern or const.
fn constraint(path: &str, schema: &Value) -> String {
    let keyword = path.rsplit('/').next().unwrap_or_default();
    if keyword.is_empty() {
        return "JSON Schema".into();
    }

    if let Some(limit) = schema.pointer(path).and_then(Value::as_u64) {
        return format!("{keyword} = {limit}");
    }
    keyword.into()
}

pub(super) fn validate_schema(name: &str, schema: &Value) -> Result<(), String> {
    let Some(kind @ ("string" | "integer" | "number" | "boolean" | "array" | "object" | "null")) =
        schema["type"].as_str()
    else {
        return Err(format!("{name}: expected port with one JSON type"));
    };
    if !segment(name) {
        return Err("expected port name".into());
    }
    if schema["format"] == "artifact" && kind != "string" {
        return Err(format!("{name}: artifact requires type string"));
    }

    if artifact_list(schema) && schema["items"]["type"] != "string" {
        return Err(format!("{name}: artifact items require type string"));
    }
    jsonschema::validator_for(schema).map_err(|e| {
        let rule = constraint(e.instance_path().as_str(), schema);
        format!("{name}: invalid JSON Schema for {kind}, {rule}")
    })?;
    Ok(())
}

pub(super) fn validate_value(schema: &Value, value: &Value) -> Result<(), String> {
    let validator = jsonschema::validator_for(schema).map_err(|_| "invalid JSON Schema")?;
    validator.validate(value).map_err(|e| {
        let kind = schema["type"].as_str().unwrap_or("JSON");
        let rule = constraint(e.schema_path().as_str(), schema);
        format!("expected {kind}, constraint {rule}")
    })
}

pub(super) enum OutputError {
    Response(String),
    Material(String),
}

impl OutputError {
    pub fn reason(self) -> String {
        match self {
            Self::Response(reason) | Self::Material(reason) => reason,
        }
    }
}

pub(super) fn validate_outputs(
    schemas: &Values,
    values: &Values,
    artifacts: &super::model::Map<String>,
) -> Result<(), OutputError> {
    if schemas.keys().ne(values.keys()) {
        return Err(OutputError::Response(format!(
            "expected outputs {:?}, got {:?}",
            schemas.keys(),
            values.keys()
        )));
    }

    for (port, schema) in schemas {
        validate_value(schema, &values[port])
            .map_err(|e| OutputError::Response(format!("outputs.{port}: {e}")))?;
        if schema["format"] == "artifact" && !artifacts.contains_key(port) {
            return Err(OutputError::Material(format!(
                "outputs.{port}: missing artifact revision"
            )));
        }
    }

    Ok(())
}

pub(super) fn artifact_list(schema: &Value) -> bool {
    schema["type"] == "array" && schema["items"]["format"] == "artifact"
}

// Compare declared types here. Constraints such as minItems are checked on delivery.
fn compatible(expected: &Value, actual: &Value) -> Result<(), String> {
    if artifact_list(expected) != artifact_list(actual) {
        return Err("artifact arrays require matching artifact items".into());
    }
    fn types(schema: &Value) -> impl Iterator<Item = &str> {
        let kind = &schema["type"];
        kind.as_array()
            .map_or_else(|| std::slice::from_ref(kind), Vec::as_slice)
            .iter()
            .filter_map(Value::as_str)
    }

    for got in types(actual) {
        if !expected["type"].is_null()
            && !types(expected).any(|want| want == got || want == "number" && got == "integer")
        {
            return Err(format!(
                "constraint type: expected {}, got {got}",
                expected["type"]
            ));
        }
        if got == "array" {
            compatible(&expected["items"], &actual["items"]).map_err(|e| format!("items: {e}"))?;
        }
    }
    Ok(())
}

impl InputSchema {
    pub fn artifact_list(&self) -> bool {
        self.schemas().iter().any(artifact_list)
    }

    pub(super) fn accepts_dynamic_list(&self, actual: &Value) -> Result<(), String> {
        if actual["type"] != "array" {
            let got = actual["type"].as_str().unwrap_or("unknown");
            return Err(format!("constraint type: expected array, got {got}"));
        }
        let items = &actual["items"];
        let kind = &items["type"];
        let slice = kind
            .as_array()
            .map_or_else(|| std::slice::from_ref(kind), Vec::as_slice);
        let kinds: Vec<_> = slice.iter().filter_map(Value::as_str).collect();
        let known = items.is_object()
            && !kinds.is_empty()
            && kinds.len() == slice.len()
            && kinds.iter().all(|k| {
                matches!(
                    *k,
                    "string" | "integer" | "number" | "boolean" | "array" | "object" | "null"
                )
            });
        if !known {
            return Err("foreach requires an array with a known items type".into());
        }
        self.list().accepts_output(actual, true)
    }

    pub(super) fn accepts_output(&self, actual: &Value, collected: bool) -> Result<(), String> {
        if self.kind().is_none() {
            return Ok(());
        }
        if let Some(kind) = actual["type"].as_str() {
            self.accepts(if actual["format"] == "artifact" {
                "artifact"
            } else {
                kind
            })?;
            if kind == "array" && (collected || self.artifact_list() || artifact_list(actual)) {
                for schema in self.schemas() {
                    compatible(schema, actual)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn forwarded(&self) -> Value {
        match self {
            Self::Single(schema) => schema.clone(),
            Self::Intersection { kind, .. } if !self.artifact() && !self.artifact_list() => {
                serde_json::json!({"type":kind})
            }
            Self::Intersection { schemas, .. } => schemas[0].clone(),
        }
    }

    pub(super) fn list(&self) -> Self {
        // Keep the original schemas separate for validation (including local $refs).
        fn shape(schema: &Value) -> Value {
            let mut result = serde_json::json!({});
            for key in ["type", "format"] {
                if schema[key].is_string() {
                    result[key] = schema[key].clone();
                }
            }
            if schema["items"].is_object() {
                result["items"] = shape(&schema["items"]);
            }
            result
        }
        let schemas = self
            .schemas()
            .iter()
            .map(|s| serde_json::json!({"type":"array","items":shape(s)}))
            .collect::<Vec<_>>();
        if schemas.len() == 1 {
            Self::Single(schemas.into_iter().next().unwrap())
        } else {
            Self::Intersection {
                kind: "array".into(),
                schemas,
            }
        }
    }

    // Local references and $id are relative to each original JSON Schema.
    // Combining schemas into one document would change their resolution.
    pub fn schemas(&self) -> &[Value] {
        match self {
            Self::Single(schema) => std::slice::from_ref(schema),
            Self::Intersection { schemas, .. } => schemas,
        }
    }

    pub fn validate(&self, value: &Value) -> Result<(), String> {
        for schema in self.schemas() {
            validate_value(schema, value)?;
        }

        Ok(())
    }

    pub fn artifact(&self) -> bool {
        self.schemas().iter().any(|s| s["format"] == "artifact")
    }

    pub(super) fn kind(&self) -> Option<&str> {
        if self.artifact() {
            return Some("artifact");
        }
        match self {
            Self::Single(schema) => schema["type"].as_str(),
            Self::Intersection { kind, .. } => Some(kind),
        }
    }

    pub(crate) fn accepts(&self, actual: &str) -> Result<(), String> {
        let Some(kind) = self.kind() else {
            return Ok(());
        };

        if kind == actual || (kind == "number" && actual == "integer") {
            Ok(())
        } else {
            Err(format!("constraint type: expected {kind}, got {actual}"))
        }
    }

    pub(super) fn require(&mut self, next: &Self) -> Result<(), String> {
        let Some(actual) = next.kind() else {
            return Ok(());
        };
        let Some(first) = self.kind() else {
            *self = next.clone();
            return Ok(());
        };

        let kind = if self.accepts(actual).is_ok() {
            actual
        } else {
            next.accepts(first)?;
            first
        };

        if self.artifact_list() != next.artifact_list() {
            return Err("artifact arrays require matching artifact items".into());
        }
        let mut schemas = self.schemas().to_vec();

        for schema in next.schemas() {
            if !schemas.contains(schema) {
                schemas.push(schema.clone());
            }
        }

        if schemas.len() > 1 {
            *self = Self::Intersection {
                kind: kind.into(),
                schemas,
            };
        }

        Ok(())
    }
}

// Keep pairs until the complete JSON has been decoded. An error raised
// inside an untagged alternative would lose the reason for a duplicate.
#[derive(Deserialize)]
#[serde(untagged)]
enum Field {
    Number(serde_json::Number),
    Object(#[serde(deserialize_with = "pairs")] Vec<(String, Field)>),
    Array(Vec<Field>),
    Text(String),
    Bool(bool),
    Null,
}

fn pairs<'de, D: Deserializer<'de>>(decoder: D) -> Result<Vec<(String, Field)>, D::Error> {
    struct Object;

    impl<'de> Visitor<'de> for Object {
        type Value = Vec<(String, Field)>;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("JSON object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut fields = Vec::new();
            while let Some(pair) = map.next_entry()? {
                fields.push(pair);
            }
            Ok(fields)
        }
    }

    decoder.deserialize_map(Object)
}

impl Field {
    fn checked(self, prefixed: bool) -> Result<Value, Vec<Value>> {
        let original = |mut s: String| {
            if prefixed {
                s.remove(0);
            }
            s
        };

        Ok(match self {
            Field::Number(n) => Value::Number(n),
            Field::Bool(b) => Value::Bool(b),
            Field::Text(s) => Value::String(original(s)),
            Field::Null => Value::Null,
            Field::Array(items) => Value::Array(
                items
                    .into_iter()
                    .enumerate()
                    .map(|(i, item)| {
                        item.checked(prefixed).map_err(|mut path| {
                            path.push(Value::from(i));
                            path
                        })
                    })
                    .collect::<Result<_, _>>()?,
            ),
            Field::Object(fields) => {
                let mut object = serde_json::Map::new();
                for (key, field) in fields {
                    let key = original(key);
                    let value = field.checked(prefixed).map_err(|mut path| {
                        path.push(Value::String(key.clone()));
                        path
                    })?;
                    if object.contains_key(&key) {
                        return Err(vec![Value::String(key)]);
                    }
                    object.insert(key, value);
                }
                Value::Object(object)
            }
        })
    }
}

pub(crate) fn json_value(text: &str) -> Result<Value, String> {
    json_with_envelope(text, 0)
}

pub(crate) fn json_with_envelope(text: &str, layers: usize) -> Result<Value, String> {
    json_located(text, layers, |_| "duplicate JSON field".into())
}

const JSON_DEPTH: usize = 127;

// Collection adds a container to values already checked at their original ports.
// Keep the aggregate readable as a standalone port value after journal replay.
pub(super) fn fits_collection(value: &Value) -> bool {
    fn fits(value: &Value, remaining: usize) -> bool {
        match value {
            Value::Array(a) => remaining > 0 && a.iter().all(|v| fits(v, remaining - 1)),
            Value::Object(o) => remaining > 0 && o.values().all(|v| fits(v, remaining - 1)),
            _ => true,
        }
    }
    fits(value, JSON_DEPTH - 1)
}

// serde_json accepts 127 nested containers. Count a protocol's fixed layers
// separately so a valid port can be passed through a request and returned.
// Only the caller knows which parts of a duplicate's path are safe to print.
pub(crate) fn json_located(
    text: &str,
    layers: usize,
    duplicate: impl FnOnce(&[Value]) -> String,
) -> Result<Value, String> {
    // With arbitrary precision serde_json passes a number to serde as a
    // single-entry map. Namespace real strings before deserialization so
    // user keys, including escaped ones, cannot impersonate that map.
    let prefixed = text.contains('$') || text.contains(r"\u");
    let mut protected = String::new();
    if prefixed || layers != 0 {
        let mut depth = 0usize;
        let mut quoted = false;
        let mut start = 0;
        let mut bytes = text.bytes().enumerate();
        while let Some((i, b)) = bytes.next() {
            match b {
                b'\\' if quoted => {
                    bytes.next();
                }
                b'"' => {
                    quoted = !quoted;
                    if quoted && prefixed {
                        protected.push_str(&text[start..=i]);
                        protected.push('_');
                        start = i + 1;
                    }
                }
                b'[' | b'{' if !quoted => {
                    depth += 1;
                    if depth > JSON_DEPTH + layers {
                        return Err("JSON nesting limit exceeded".into());
                    }
                }
                b']' | b'}' if !quoted => depth = depth.checked_sub(1).ok_or("malformed JSON")?,
                _ => {}
            }
        }
        if prefixed {
            protected.push_str(&text[start..]);
        }
    }
    let mut decoder = serde_json::Deserializer::from_str(if prefixed { &protected } else { text });
    if layers != 0 {
        // The complete document was bounded above, including escaped quotes.
        decoder.disable_recursion_limit();
    }
    let field = Field::deserialize(&mut decoder).map_err(|_| "malformed JSON")?;
    decoder.end().map_err(|_| "malformed JSON")?;
    field.checked(prefixed).map_err(|mut path| {
        path.reverse();
        duplicate(&path)
    })
}
