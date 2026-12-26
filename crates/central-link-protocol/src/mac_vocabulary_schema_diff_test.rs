//! Schema diff and single-entry pruning helpers for Check C.2 (Finding 2):
//! extracts every `const` value, `enum` value, and `properties` key added in
//! schema `N` relative to schema `N-1`, and prunes each entry individually to
//! prove a C.2 sample exercises that exact schema addition.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

const ROOT_DEF: &str = "<root>";
const REMOVED_CONST_SENTINEL: &str = "__removed_by_mac_vocabulary_diff_check__";

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum EntryKind {
    Const(String),
    Enum(String),
    Property(String),
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct AddedEntry {
    pub def_name: String,
    pub kind: EntryKind,
}

impl AddedEntry {
    pub fn label(&self) -> String {
        match &self.kind {
            EntryKind::Const(value) => format!("{}:const:{value}", self.def_name),
            EntryKind::Enum(value) => format!("{}:enum:{value}", self.def_name),
            EntryKind::Property(name) => format!("{}:property:{name}", self.def_name),
        }
    }
}

fn collect_entries_by_def(schema: &Value) -> BTreeMap<String, BTreeSet<EntryKind>> {
    let mut by_def: BTreeMap<String, BTreeSet<EntryKind>> = BTreeMap::new();
    by_def.entry(ROOT_DEF.to_owned()).or_default();
    walk_node(schema, ROOT_DEF, true, &mut by_def);
    by_def
}

fn walk_node(
    node: &Value,
    def_name: &str,
    is_root: bool,
    by_def: &mut BTreeMap<String, BTreeSet<EntryKind>>,
) {
    match node {
        Value::Object(map) => {
            if let Some(Value::String(constant)) = map.get("const") {
                by_def
                    .entry(def_name.to_owned())
                    .or_default()
                    .insert(EntryKind::Const(constant.clone()));
            }
            if let Some(Value::Array(items)) = map.get("enum") {
                for item in items {
                    if let Value::String(variant) = item {
                        by_def
                            .entry(def_name.to_owned())
                            .or_default()
                            .insert(EntryKind::Enum(variant.clone()));
                    }
                }
            }
            if let Some(Value::Object(props)) = map.get("properties") {
                for (prop_name, prop_schema) in props {
                    by_def
                        .entry(def_name.to_owned())
                        .or_default()
                        .insert(EntryKind::Property(prop_name.clone()));
                    walk_node(prop_schema, def_name, false, by_def);
                }
            }
            for (key, value) in map {
                if is_root
                    && key == "$defs"
                    && let Value::Object(defs) = value
                {
                    for (name, def_schema) in defs {
                        by_def.entry(name.clone()).or_default();
                        walk_node(def_schema, name, false, by_def);
                    }
                } else if key != "properties" {
                    walk_node(value, def_name, false, by_def);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                walk_node(item, def_name, false, by_def);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

/// Returns every `const` value, `enum` value, and `properties` key present in
/// `curr` and absent from `prev` across `<root>` and every `$defs` type that
/// already existed in `prev`.
pub(super) fn diff_added_entries(prev: &Value, curr: &Value) -> Vec<AddedEntry> {
    let prev_by_def = collect_entries_by_def(prev);
    let curr_by_def = collect_entries_by_def(curr);
    let mut added = Vec::new();
    for (def_name, curr_entries) in &curr_by_def {
        let Some(prev_entries) = prev_by_def.get(def_name) else {
            continue;
        };
        for kind in curr_entries {
            if !prev_entries.contains(kind) {
                added.push(AddedEntry {
                    def_name: def_name.clone(),
                    kind: kind.clone(),
                });
            }
        }
    }
    added
}

/// Produces a copy of `schema` with `entry` removed from its owning definition
/// so that any sample exercising that exact `const`, `enum`, or `property` in
/// `entry.def_name` fails JSON Schema validation.
pub(super) fn prune_entry(schema: &Value, entry: &AddedEntry) -> Value {
    let mut cloned = schema.clone();
    if entry.def_name == ROOT_DEF {
        prune_in_node(&mut cloned, &entry.kind, true);
    } else if let Some(defs) = cloned.get_mut("$defs").and_then(Value::as_object_mut)
        && let Some(target_def) = defs.get_mut(&entry.def_name)
    {
        prune_in_node(target_def, &entry.kind, false);
    }
    cloned
}

fn prune_in_node(node: &mut Value, target: &EntryKind, skip_defs: bool) {
    match node {
        Value::Object(map) => {
            match target {
                EntryKind::Const(expected) => {
                    if let Some(Value::String(current)) = map.get_mut("const")
                        && current == expected
                    {
                        *current = REMOVED_CONST_SENTINEL.to_owned();
                    }
                }
                EntryKind::Enum(expected) => {
                    if let Some(Value::Array(items)) = map.get_mut("enum") {
                        items.retain(|item| item.as_str() != Some(expected.as_str()));
                    }
                }
                EntryKind::Property(prop_name) => {
                    if let Some(Value::Object(props)) = map.get_mut("properties") {
                        props.remove(prop_name);
                    }
                    if let Some(Value::Array(required)) = map.get_mut("required") {
                        required.retain(|item| item.as_str() != Some(prop_name.as_str()));
                    }
                }
            }
            for (key, value) in map {
                if skip_defs && key == "$defs" {
                    continue;
                }
                prune_in_node(value, target, false);
            }
        }
        Value::Array(items) => {
            for item in items {
                prune_in_node(item, target, false);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}
