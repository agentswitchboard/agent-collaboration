//! The two requests an agent program can make, taken from its own JSON-RPC message.

use serde_json::{Map, Value};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConnectorMethod {
    ListTools,
    CallTool { name: String },
}

impl ConnectorMethod {
    pub(crate) const fn wire(&self) -> &'static str {
        match self {
            Self::ListTools => "tools/list",
            Self::CallTool { .. } => "tools/call",
        }
    }
}

/// One request of the program, with everything it is answered under.
#[derive(Clone, Debug)]
pub struct ProgramRequest {
    pub(crate) id: Value,
    pub(crate) method: ConnectorMethod,
    /// The program's parameters without `_meta`, which belongs to one hop.
    pub(crate) params: Map<String, Value>,
    pub(crate) progress_token: Option<Value>,
}

impl ProgramRequest {
    /// The request in `message`, when it is one the Portal answers. A list or a call without
    /// a usable id or name is left to the MCP library's own refusal.
    #[must_use]
    pub fn read(message: &Value) -> Option<Self> {
        let id = message
            .get("id")
            .filter(|id| id.is_string() || id.is_number())?;
        let mut params = match message.get("params") {
            None => Map::new(),
            Some(Value::Object(params)) => params.clone(),
            Some(_) => return None,
        };
        let method = match message.get("method")?.as_str()? {
            "tools/list" => ConnectorMethod::ListTools,
            "tools/call" => ConnectorMethod::CallTool {
                name: params.get("name")?.as_str()?.to_owned(),
            },
            _ => return None,
        };
        let progress_token = params
            .remove("_meta")
            .and_then(|meta| meta.get("progressToken").cloned())
            .filter(|token| token.is_string() || token.is_number());
        Some(Self {
            id: id.clone(),
            method,
            params,
            progress_token,
        })
    }

    #[must_use]
    pub const fn method(&self) -> &ConnectorMethod {
        &self.method
    }

    #[must_use]
    pub const fn id(&self) -> &Value {
        &self.id
    }

    /// `message` as the program's own answer: its `result` or `error` unchanged, its id ours.
    pub(crate) fn answer(&self, mut message: Map<String, Value>) -> Value {
        message.insert("id".to_owned(), self.id.clone());
        Value::Object(message)
    }

    /// `notification` under the program's own token; none when it asked for no progress.
    pub(crate) fn progress(&self, mut notification: Value) -> Option<Value> {
        let token = self.progress_token.clone()?;
        notification
            .get_mut("params")?
            .as_object_mut()?
            .insert("progressToken".to_owned(), token);
        Some(notification)
    }
}

#[cfg(test)]
#[path = "program_request_test.rs"]
mod tests;
