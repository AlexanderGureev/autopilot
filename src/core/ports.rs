use serde_json::Value;

use super::model::{InputSchema, Values};

pub(super) fn segment(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
}

pub(super) fn validate_schema(name: &str, schema: &Value) -> Result<(), String> {
    if !segment(name) || !schema["type"].is_string() {
        return Err(format!(
            "{name}: expected port with one JSON type, got {schema}"
        ));
    }

    if schema["format"] == "artifact" && schema["type"] != "string" {
        return Err(format!("{name}: artifact requires type string"));
    }

    jsonschema::validator_for(schema).map_err(|e| format!("{name}: invalid JSON Schema: {e}"))?;
    Ok(())
}

pub(super) fn validate_value(schema: &Value, value: &Value) -> Result<(), String> {
    let validator =
        jsonschema::validator_for(schema).map_err(|e| format!("invalid schema: {e}"))?;

    validator
        .validate(value)
        .map_err(|e| format!("expected {schema}, got {value}: {e}"))
}

pub(super) fn validate_outputs(schemas: &Values, values: &Values) -> Result<(), String> {
    if schemas.keys().ne(values.keys()) {
        return Err(format!(
            "expected outputs {:?}, got {:?}",
            schemas.keys(),
            values.keys()
        ));
    }

    for (port, schema) in schemas {
        validate_value(schema, &values[port]).map_err(|e| format!("outputs.{port}: {e}"))?;
    }

    Ok(())
}

impl InputSchema {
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

    fn kind(&self) -> Option<&str> {
        if self.artifact() {
            return Some("artifact");
        }
        match self {
            Self::Single(schema) => schema["type"].as_str(),
            Self::Intersection { kind, .. } => Some(kind),
        }
    }

    pub(super) fn accepts(&self, actual: &str) -> Result<(), String> {
        let Some(kind) = self.kind() else {
            return Ok(());
        };

        if kind == actual || (kind == "number" && actual == "integer") {
            Ok(())
        } else {
            Err(format!("expected {kind}, got {actual}"))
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
