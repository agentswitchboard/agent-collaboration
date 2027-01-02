//! A refusal the fixture Sign-in gives instead of its own answer.

use std::io;

use axum::{
    body::Body,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use futures_util::{StreamExt, stream};
use serde_json::json;

#[derive(Clone, Debug)]
pub struct ScriptedRefusal {
    /// Not sent when the connection closes instead of an answer.
    pub status: StatusCode,
    sent: Sent,
}

#[derive(Clone, Debug)]
enum Sent {
    Whole(String),
    /// The connection closes after this body, before the end of the answer.
    CutOffAfter(String),
    /// The connection closes before any byte of an answer.
    Nothing,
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
            sent: Sent::Whole(body.into()),
        }
    }

    /// Sends `body`, then closes the connection without ending the answer.
    pub fn cut_off_after(status: StatusCode, body: impl Into<String>) -> Self {
        Self {
            status,
            sent: Sent::CutOffAfter(body.into()),
        }
    }

    /// Reads the request and closes the connection without an answer.
    pub fn hang_up() -> Self {
        Self {
            status: StatusCode::BAD_GATEWAY,
            sent: Sent::Nothing,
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
        let closed = || Err(io::Error::from(io::ErrorKind::ConnectionReset));
        let body = match self.sent {
            Sent::Whole(body) => Body::from(body),
            Sent::CutOffAfter(body) => {
                // The server sends what it has when the body has to wait, then meets the error.
                let end = stream::once(async move {
                    tokio::task::yield_now().await;
                    closed()
                });
                Body::from_stream(stream::iter([Ok(body)]).chain(end))
            }
            // An error before the first byte also drops the status that was not sent yet.
            Sent::Nothing => Body::from_stream(stream::iter([closed()] as [io::Result<String>; 1])),
        };
        (self.status, body).into_response()
    }
}
