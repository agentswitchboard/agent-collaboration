//! Keep turn headers and ordered item rows separate. A page cursor is opaque.
use crate::connection::{Connection, Failure};
use serde_json::{Value, json};
use std::collections::HashSet;
use vendor_protocol::codex::{ThreadItemsListParams, ThreadTurnsListParams};
const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_ROWS: usize = 4096;
const MAX_PAGES: usize = 384;

#[derive(Default)]
pub(crate) struct History {
    pub turns: Vec<Value>,
    pub items: Vec<Value>,
    pub skipped: usize,
    pub finished: HashSet<String>,
}
impl History {
    pub fn is_complete(&self, row: &Value) -> bool {
        row.pointer("/item/status").and_then(Value::as_str) != Some("inProgress")
            && (!row["completedAtMs"].is_null()
                || row.pointer("/item/type").and_then(Value::as_str) == Some("userMessage")
                || row["turnId"]
                    .as_str()
                    .is_some_and(|id| self.finished.contains(id)))
    }
}
impl Connection {
    pub async fn history(&mut self, thread: &str) -> Result<History, Failure> {
        let mut history = History::default();
        let mut bytes = 0usize;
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
                    let size = row.to_string().len();
                    if bytes.saturating_add(size) > MAX_BYTES
                        || history.turns.len() + history.items.len() >= MAX_ROWS
                    {
                        history.skipped += 1;
                        continue;
                    }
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
                    bytes += size;
                    if turns {
                        if row["status"] != "inProgress" {
                            history.finished.insert(key.into());
                        }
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
                if seen.len() + 1 >= MAX_PAGES {
                    // The cursor proves at least one more row. Do not guess the unseen count.
                    history.skipped += 1;
                    break;
                }
                if cursor.as_str().is_none_or(|v| v.len() > 4096) || !seen.insert(cursor.clone()) {
                    return Err(Failure::Invalid);
                }
            }
        }
        history.skipped += std::mem::take(&mut self.skipped_notifications);
        Ok(history)
    }
}
