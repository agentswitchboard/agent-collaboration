pub use crate::process::Launch;
use crate::{
    process::{self, Outbound},
    protocol::{BridgeError, Method, Notification, Reply, Request, warn_bridge},
};
use router_clock::RuntimeClock;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use switchboard_harness_contracts::WriterState;
use tokio::sync::{mpsc, oneshot};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use uuid::Uuid;
#[derive(Clone)]
pub(crate) struct Writer {
    tx: mpsc::Sender<Outbound>,
    clock: Arc<dyn RuntimeClock>,
}
pub(crate) struct Permit<'a>(mpsc::Permit<'a, Outbound>);
impl Permit<'_> {
    pub fn send(self, method: Method, params: Value) -> oneshot::Receiver<Reply> {
        let (send, recv) = oneshot::channel();
        self.0.send(Outbound(
            Request {
                r#type: "request",
                id: Uuid::now_v7(),
                method,
                params,
            },
            send,
        ));
        recv
    }
}
impl Writer {
    #[cfg(test)]
    pub(crate) fn test_channel(clock: Arc<dyn RuntimeClock>) -> (Self, mpsc::Receiver<Outbound>) {
        let (tx, rx) = mpsc::channel(1);
        (Self { tx, clock }, rx)
    }
    pub fn reserve(&self) -> Result<Permit<'_>, WriterState> {
        self.tx
            .try_reserve()
            .map(Permit)
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => WriterState::Full,
                mpsc::error::TrySendError::Closed(_) => WriterState::Stopped,
            })
    }
    pub fn submit(
        &self,
        method: Method,
        params: Value,
    ) -> Result<oneshot::Receiver<Reply>, BridgeError> {
        Ok(self
            .reserve()
            .map_err(|reason| {
                warn_bridge("send_unavailable", &format!("{method:?}: {reason:?}"));
                BridgeError::Unavailable
            })?
            .send(method, params))
    }
    pub async fn call(&self, method: Method, params: Value) -> Reply {
        self.submit(method, params)?.await.map_err(|_| {
            warn_bridge("reply_lost", &format!("{method:?} closed before replying"));
            BridgeError::OutcomeUnknown("bridge closed before replying".into())
        })?
    }

    pub(crate) async fn call_with_timeout(
        &self,
        method: Method,
        params: Value,
        timeout: Duration,
    ) -> Reply {
        router_clock::timeout(self.clock.as_ref(), timeout, self.call(method, params))
            .await
            .map_err(|_| {
                warn_bridge(
                    "reply_timeout",
                    &format!("{method:?} response deadline expired"),
                );
                BridgeError::OutcomeUnknown("bridge response deadline expired".into())
            })?
    }
}
pub struct ClaudeSdkClient {
    pub(crate) writer: Writer,
    pub(crate) events: mpsc::Receiver<Notification>,
    stop: CancellationToken,
    tasks: TaskTracker,
}
impl ClaudeSdkClient {
    pub async fn connect(
        launch: &Launch,
        clock: Arc<dyn RuntimeClock>,
    ) -> Result<Self, BridgeError> {
        let stop = CancellationToken::new();
        let tasks = TaskTracker::new();
        // D204: Writer::reserve reports WriterState::Full before the ledger takes
        // the offer, so a full channel leaves the work in the caller's custody.
        let (tx, rx) = mpsc::channel(64);
        // D204: events.send(...).await backpressures the reader without discarding frames.
        let (send, events) = mpsc::channel(256);
        process::start(launch, clock.clone(), &tasks, stop.clone(), rx, send)
            .await
            .inspect_err(|error| {
                warn_bridge("launch_failed", &error.to_string());
            })?;
        tasks.close();
        let client = Self {
            writer: Writer { tx, clock },
            events,
            stop,
            tasks,
        };
        // D204: Bound a hung external Node/SDK startup probe before any live session work.
        client
            .writer
            .call_with_timeout(Method::Initialize, json!({}), Duration::from_secs(30))
            .await?;
        Ok(client)
    }
    /// Keep the event receiver available while custody callbacks observe a long-lived request.
    pub fn request(
        &self,
        method: Method,
        params: Value,
    ) -> impl std::future::Future<Output = Reply> + Send + use<> {
        let writer = self.writer.clone();
        async move { writer.call(method, params).await }
    }
    pub async fn call(&self, method: Method, params: Value) -> Reply {
        self.writer.call(method, params).await
    }
    pub async fn next_event(&mut self) -> Option<Notification> {
        self.events.recv().await
    }
    pub async fn shutdown(self) {
        self.stop.cancel();
        self.tasks.wait().await;
    }
}
impl Drop for ClaudeSdkClient {
    fn drop(&mut self) {
        self.stop.cancel()
    }
}

#[cfg(test)]
#[path = "client_test.rs"]
mod tests;
