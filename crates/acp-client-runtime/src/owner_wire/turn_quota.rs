//! Provider-specific observations follow the primary RPC through concurrent steering.
use provider_session_machines::session_owner::ProviderWireFailure;
use std::{future::Future, pin::Pin, sync::Arc};
use tokio_util::task::TaskTracker;

pub type QuotaFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait TurnQuotaInspector: Send + Sync {
    fn capture<'a>(&'a self, session: &'a str) -> QuotaFuture<'a, Option<i64>>;
    fn inspect<'a>(
        &'a self,
        session: &'a str,
        cursor: Option<i64>,
        response: &'a str,
    ) -> QuotaFuture<'a, Option<ProviderWireFailure>>;
    fn coded_exhaustion(&self, session: &str) -> ProviderWireFailure;
}

pub(super) struct TurnQuota {
    pub(super) inspector: Arc<dyn TurnQuotaInspector>,
    pub(super) session: String,
    pub(super) cursor: Option<i64>,
    pub(super) replies: Option<TaskTracker>,
}

impl TurnQuota {
    pub(super) fn new(inspector: Arc<dyn TurnQuotaInspector>, session: String) -> Self {
        Self {
            inspector,
            session,
            cursor: None,
            replies: None,
        }
    }
    pub(super) async fn capture(&mut self, replies: &TaskTracker) {
        self.cursor = self.inspector.capture(&self.session).await;
        self.replies = Some(replies.clone());
    }
}

pub(super) fn coded_exhaustion(error: &agent_client_protocol::Error) -> bool {
    i32::from(error.code) == 429
        || error.message.contains("RESOURCE_EXHAUSTED")
        || error.data.as_ref().is_some_and(|data| {
            [data, data.get("error").unwrap_or(data)]
                .iter()
                .any(|item| {
                    item.get("code").and_then(serde_json::Value::as_i64) == Some(429)
                        || item.get("status").and_then(serde_json::Value::as_str)
                            == Some("RESOURCE_EXHAUSTED")
                })
        })
}
