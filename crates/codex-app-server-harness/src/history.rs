//! Keep turn headers and ordered item rows separate. A page cursor is opaque.
use crate::connection::{Connection, Failure};
use serde_json::{Value, json};
use std::collections::HashSet;
use vendor_protocol::codex::{ThreadItemsListParams, ThreadTurnsListParams};
#[derive(Default)]
pub(crate) struct History {
    pub turns: Vec<Value>,
    pub items: Vec<Value>,
    pub skipped: usize,
}
impl Connection {
    pub async fn history(&mut self, thread: &str) -> Result<History, Failure> {
        let mut history = History::default();
        for turns in [true, false] {
            let mut cursor = Value::Null;
            let mut seen = HashSet::new();
            let mut identities = HashSet::new();
            loop {
                let mut params =
                    json!({"threadId":thread,"cursor":cursor,"sortDirection":"asc","limit":11});
                let page = if turns {
                    params
                        .as_object_mut()
                        .ok_or(Failure::Invalid)?
                        .insert("itemsView".into(), json!("notLoaded"));
                    self.request::<ThreadTurnsListParams>(params).await?
                } else {
                    self.request::<ThreadItemsListParams>(params).await?
                };
                let data = page
                    .get("data")
                    .unwrap_or(&Value::Null)
                    .as_array()
                    .ok_or(Failure::Invalid)?;
                if data.len() > 11 {
                    return Err(Failure::Invalid);
                }
                for row in data {
                    let id = if turns {
                        &row["id"]
                    } else {
                        row.pointer("/item/id").unwrap_or(&Value::Null)
                    };
                    let Some(key) = id.as_str().filter(|id| !id.is_empty()) else {
                        history.skipped += 1;
                        continue;
                    };
                    if !identities.insert(key.to_owned()) {
                        continue;
                    }
                    if turns {
                        history.turns.push(row.clone())
                    } else if row["outputDeferred"] == true || !row["turnId"].is_string() {
                        history.skipped += 1
                    } else {
                        history.items.push(row.clone())
                    }
                }
                cursor = page.get("nextCursor").unwrap_or(&Value::Null).clone();
                if cursor.is_null() {
                    break;
                }
                if !cursor.is_string() || !seen.insert(cursor.clone()) {
                    return Err(Failure::Invalid);
                }
            }
        }
        Ok(history)
    }
}
