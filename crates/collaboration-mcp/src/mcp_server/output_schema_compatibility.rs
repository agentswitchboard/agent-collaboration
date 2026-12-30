use serde_json::Value;
use std::sync::Arc;

pub(super) fn open_tool_outputs(tools: &mut [rmcp::model::Tool]) {
    for tool in tools {
        if let Some(output) = &mut tool.output_schema {
            let mut schema = Value::Object(std::mem::take(Arc::make_mut(output)));
            open_output_schema_for_additive_fields(&mut schema);
            if let Value::Object(fields) = schema {
                *Arc::make_mut(output) = fields;
            }
        }
    }
}

fn open_output_schema_for_additive_fields(schema: &mut Value) {
    visit_schema(schema, true)
}

pub(super) fn normalize_boolean_json_schemas(schema: &mut Value) {
    visit_schema(schema, false)
}

fn visit_schema(schema: &mut serde_json::Value, open: bool) {
    match schema {
        serde_json::Value::Bool(true) if !open => {
            *schema = serde_json::Value::Object(serde_json::Map::new());
        }
        serde_json::Value::Bool(false) if !open => {
            *schema = serde_json::json!({"not": {}});
        }
        serde_json::Value::Object(fields) => {
            if open
                && fields.get("additionalProperties").is_some_and(|rule| {
                    rule == false
                        || rule.as_object().is_some_and(|obj| {
                            obj.len() == 1
                                && obj
                                    .get("not")
                                    .and_then(Value::as_object)
                                    .is_some_and(serde_json::Map::is_empty)
                        })
                })
            {
                fields.remove("additionalProperties");
            }
            for keyword in [
                "additionalItems",
                "additionalProperties",
                "contains",
                "contentSchema",
                "else",
                "if",
                "items",
                "not",
                "propertyNames",
                "then",
                "unevaluatedItems",
                "unevaluatedProperties",
            ] {
                if let Some(subschema) = fields.get_mut(keyword) {
                    normalize_schema_or_schema_array(subschema, open);
                }
            }
            for keyword in ["allOf", "anyOf", "oneOf", "prefixItems"] {
                if let Some(serde_json::Value::Array(subschemas)) = fields.get_mut(keyword) {
                    for subschema in subschemas {
                        visit_schema(subschema, open);
                    }
                }
            }
            for keyword in [
                "$defs",
                "definitions",
                "dependentSchemas",
                "patternProperties",
                "properties",
            ] {
                if let Some(serde_json::Value::Object(subschemas)) = fields.get_mut(keyword) {
                    for subschema in subschemas.values_mut() {
                        visit_schema(subschema, open);
                    }
                }
            }
        }
        _ => {}
    }
}

fn normalize_schema_or_schema_array(schema: &mut serde_json::Value, open: bool) {
    if let serde_json::Value::Array(subschemas) = schema {
        for subschema in subschemas {
            visit_schema(subschema, open);
        }
    } else {
        visit_schema(schema, open);
    }
}

#[cfg(test)]
#[path = "output_schema_compatibility_test.rs"]
mod tests;
