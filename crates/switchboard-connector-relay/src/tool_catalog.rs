//! The tools an agent program is told about.
//!
//! Every workspace's Portal offers the same three tools, so a list never waits for a token or
//! the network. It is answered from `portal_tools.json` until the Portal's own list was read in
//! this run. That file is a copy of `portalMetaTools` in `switchboard-public`
//! `packages/tool-host-core/src/mcp-portal-ingress/portal-tool-surface.ts` at commit
//! 4b457e5b266decaca416a5964010ef2eef7a95c9.

use serde_json::{Map, Value};
use std::{
    collections::BTreeSet,
    sync::{Mutex, OnceLock, PoisonError},
};
use tokio_util::task::AbortOnDropHandle;

use crate::PortalAnswer;

const CHECKED_IN: &str = include_str!("portal_tools.json");

#[derive(Default)]
pub(crate) struct ToolCatalog {
    /// The Portal's own list result.
    read: OnceLock<Value>,
    reading: Mutex<Option<AbortOnDropHandle<()>>>,
}

impl ToolCatalog {
    /// The response body for `tools/list`, without an id.
    pub(crate) fn list(&self) -> Map<String, Value> {
        let result = self.read.get().cloned().unwrap_or_else(checked_in);
        response(result)
    }

    /// Starts `read` when the Portal's list was not read yet and nobody is reading it.
    pub(crate) fn read_once(&self, read: impl FnOnce() -> tokio::task::JoinHandle<()>) {
        if self.read.get().is_some() {
            return;
        }
        let mut reading = self.reading.lock().unwrap_or_else(PoisonError::into_inner);
        if reading.as_ref().is_none_or(AbortOnDropHandle::is_finished) {
            *reading = Some(AbortOnDropHandle::new(read()));
        }
    }

    /// Serves the Portal's list from now on. An answer that is no list changes nothing.
    pub(crate) fn learn(&self, answer: PortalAnswer) {
        let PortalAnswer(mut message) = answer;
        let Some(result) = message.remove("result") else {
            return;
        };
        if !result.get("tools").is_some_and(Value::is_array) {
            return;
        }
        let differing = differing_names(&checked_in(), &result);
        if self.read.set(result).is_ok() && !differing.is_empty() {
            tracing::warn!(
                tools = ?differing,
                "the Portal's tool list differs from the copy in this Router; the Portal's is served"
            );
        }
    }
}

pub(crate) fn response(result: Value) -> Map<String, Value> {
    Map::from_iter([
        ("jsonrpc".to_owned(), Value::from("2.0")),
        ("result".to_owned(), result),
    ])
}

fn checked_in() -> Value {
    serde_json::from_str(CHECKED_IN).unwrap_or_else(|_| serde_json::json!({ "tools": [] }))
}

fn differing_names(copy: &Value, read: &Value) -> BTreeSet<String> {
    let tools = |list: &Value| {
        list.get("tools")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let (copy, read) = (tools(copy), tools(read));
    copy.iter()
        .filter(|tool| !read.contains(tool))
        .chain(read.iter().filter(|tool| !copy.contains(tool)))
        .filter_map(|tool| tool.get("name")?.as_str().map(str::to_owned))
        .collect()
}

#[cfg(test)]
#[path = "tool_catalog_test.rs"]
mod tests;
