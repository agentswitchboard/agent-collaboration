//! The port to a workspace's Portal: one request, its progress, and how it ended.

use futures_util::future::BoxFuture;
use serde_json::{Map, Value};
use std::time::Duration;
use tokio::sync::mpsc;
use url::Url;

use crate::{ProgramRequest, TokenText};

/// Progress notifications as the Portal sent them, in order.
pub type ProgressSink = mpsc::Sender<Value>;

/// One request to the Portal.
pub struct PortalRequest<'a> {
    pub url: &'a Url,
    pub token: &'a TokenText,
    pub request: &'a ProgramRequest,
}

/// The JSON-RPC response the Portal gave, still under the relay's id.
#[derive(Clone, Debug, PartialEq)]
pub struct PortalAnswer(pub Map<String, Value>);

/// How one exchange ended. Only `Answered`, `CallerRefused` and `NotSent` say what happened to
/// a call; `AnswerLost` never does.
#[derive(Clone, Debug, PartialEq)]
pub enum PortalExchange {
    Answered(PortalAnswer),
    /// The Portal did not take the token, and nothing was started.
    CallerRefused,
    /// No connection carried the request.
    NotSent,
    /// The Portal turned the request away before looking at it, and named a time.
    Busy {
        retry_after: Option<Duration>,
    },
    /// The Portal or something before it refused the request's form. No tool was reached.
    RequestRefused {
        status: u16,
    },
    /// The request went out and no usable answer came back.
    AnswerLost,
}

/// Speaks MCP to the Portal. Dropping the future closes the request.
pub trait ConnectorPortal: Send + Sync {
    fn exchange<'a>(
        &'a self,
        request: PortalRequest<'a>,
        progress: ProgressSink,
    ) -> BoxFuture<'a, PortalExchange>;
}
