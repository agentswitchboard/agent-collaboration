//! Claude and Antigravity keep their rules alike: lists of text under `permissions`.

use serde_json::{Map, Value};

/// The settings have something else where the rules belong. They were left as they are.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("the permission rules in these settings have a form that the Router does not know")]
pub struct UnexpectedShape;

/// Adds each rule that is missing, behind the ones that are there. Nothing else is touched.
pub(crate) fn add_allow_rules(
    settings: &mut Map<String, Value>,
    rules: impl IntoIterator<Item = String>,
) -> Result<(), UnexpectedShape> {
    let is_known = settings.get("permissions").is_none_or(|permissions| {
        permissions
            .as_object()
            .is_some_and(|lists| lists.get("allow").is_none_or(Value::is_array))
    });
    if !is_known {
        return Err(UnexpectedShape);
    }
    let allowed = settings
        .entry("permissions")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or(UnexpectedShape)?
        .entry("allow")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .ok_or(UnexpectedShape)?;
    for rule in rules.into_iter().map(Value::String) {
        if !allowed.contains(&rule) {
            allowed.push(rule);
        }
    }
    Ok(())
}

/// The text rules of `list` (`allow`, `deny` or `ask`).
pub fn settings_rules<'a>(settings: &'a Value, list: &str) -> impl Iterator<Item = &'a str> {
    settings
        .get("permissions")
        .and_then(|permissions| permissions.get(list))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}
