//! A refusal the fixture Sign-in gives instead of its own answer.

use axum::{
    body::Body,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::json;

#[derive(Clone, Debug)]
pub struct ScriptedRefusal {
    pub status: StatusCode,
    body: String,
}

impl ScriptedRefusal {
    /// `{"error": code}` beside a field the client does not know, as Sign-in may add one.
    pub fn naming(status: StatusCode, code: &str) -> Self {
        let body = json!({"error": code, "error_description": "scripted refusal"});
        Self::with_body(status, body.to_string())
    }

    pub fn with_body(status: StatusCode, body: impl Into<String>) -> Self {
        Self {
            status,
            body: body.into(),
        }
    }
}

/// A status with no body.
impl From<StatusCode> for ScriptedRefusal {
    fn from(status: StatusCode) -> Self {
        Self::with_body(status, "")
    }
}

impl IntoResponse for ScriptedRefusal {
    fn into_response(self) -> Response {
        (self.status, Body::from(self.body)).into_response()
    }
}
