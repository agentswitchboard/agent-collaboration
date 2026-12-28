//! Handoff at the Worker transport boundary.
use super::{CentralObject, OrgRuntime, worker_due_yield::yield_worker_due_batches};
use fleet_engine::AfterReply;
use std::sync::Arc;
use worker::{Response, ResponseBody, Result};

impl CentralObject {
    pub(super) fn after_write(&self, runtime: &Arc<OrgRuntime>, after: Option<AfterReply>) {
        let Some(after) = after else { return };
        #[cfg(feature = "test-support")]
        let activity = self.reply_due_activity.begin();
        let runtime = runtime.clone();
        let ready = self.ready_mail();
        self.state.wait_until(async move {
            #[cfg(feature = "test-support")]
            let _pending = activity;
            runtime.reply_accepted(after).await;
            ready.flush_ready_mail(&runtime).await;
        });
    }

    pub(super) fn write_http_reply(
        &self,
        response: Response,
        runtime: Arc<OrgRuntime>,
        after: Option<AfterReply>,
    ) -> Result<Response> {
        let Some(after) = after else {
            return Ok(response);
        };
        #[cfg(feature = "test-support")]
        let activity = self.reply_due_activity.clone();
        let (builder, body) = response.into_parts();
        let ready = self.ready_mail();
        if matches!(&body, ResponseBody::Empty)
            || matches!(&body,ResponseBody::Body(bytes) if bytes.is_empty())
        {
            // Workerd has no header write acknowledgement. One platform turn
            // allows the returned response to leave but is no proof of receipt.
            self.state.wait_until(async move {
                #[cfg(feature = "test-support")]
                runtime
                    .runtime()
                    .pause_points()
                    .reached_central(fleet_runtime::PausePoint::BeforeHeaderOnlyReplyTurn)
                    .await;
                if yield_worker_due_batches().await.is_ok() {
                    #[cfg(feature = "test-support")]
                    let _active = activity.begin();
                    runtime.reply_accepted(after).await;
                    ready.flush_ready_mail(&runtime).await;
                }
            });
            return Ok(builder.body(body));
        }
        // Workerd derives Content-Length from a fixed-length readable.
        // Keep the writable end so completion still depends on the real sink.
        let writer: web_sys::TransformStream = match &body {
            ResponseBody::Body(bytes) => {
                let length = u32::try_from(bytes.len()).map_err(|_| {
                    worker::Error::RustError("body exceeds wasm32 address space".into())
                })?;
                worker::worker_sys::FixedLengthStream::new(length)
                    .map_err(worker::Error::from)?
                    .into()
            }
            ResponseBody::Stream(_) | ResponseBody::Empty => {
                web_sys::TransformStream::new().map_err(worker::Error::from)?
            }
        };
        let readable = writer.readable();
        #[cfg(feature = "test-support")]
        let readable = hold_private_response_sink(readable, runtime.clone())?;
        let writable = writer.writable();
        // The writer can settle only as the response sink reads the pipe. Its
        // rejection or cancellation drops the unaccepted handoff.
        self.state.wait_until(async move {
            use js_sys::futures::JsFuture;
            let accepted = match body {
                ResponseBody::Stream(body) => JsFuture::from(body.pipe_to(&writable)).await.is_ok(),
                ResponseBody::Body(bytes) => match writable.get_writer() {
                    Ok(writer) => {
                        let bytes = js_sys::Uint8Array::from(bytes.as_slice());
                        JsFuture::from(writer.write_with_chunk(bytes.as_ref()))
                            .await
                            .is_ok()
                            && JsFuture::from(writer.close()).await.is_ok()
                    }
                    Err(_) => false,
                },
                ResponseBody::Empty => false,
            };
            if accepted {
                #[cfg(feature = "test-support")]
                let _active = activity.begin();
                runtime.reply_accepted(after).await;
                ready.flush_ready_mail(&runtime).await;
            }
        });
        Ok(builder.stream(readable))
    }
}
#[cfg(feature = "test-support")]
fn hold_private_response_sink(
    readable: web_sys::ReadableStream,
    runtime: Arc<OrgRuntime>,
) -> Result<web_sys::ReadableStream> {
    use fleet_runtime::PausePoint;

    let point = PausePoint::BeforePrivateReplySinkReads;
    if !runtime.runtime().pause_points().central_pause_armed(point) {
        return Ok(readable);
    }
    // Add a blocked downstream sink to the real reply stream. The normal
    // pipe remains backpressured while this sink is unavailable.
    let sink = web_sys::TransformStream::new().map_err(worker::Error::from)?;
    let writable = sink.writable();
    worker::wasm_bindgen_futures::spawn_local(async move {
        runtime
            .runtime()
            .pause_points()
            .reached_central(point)
            .await;
        let _ = js_sys::futures::JsFuture::from(readable.pipe_to(&writable)).await;
    });
    Ok(sink.readable())
}

#[cfg(feature = "test-support")]
#[derive(Default)]
pub(super) struct ReplyDueActivity {
    scheduled: std::sync::atomic::AtomicU64,
    pending: std::sync::atomic::AtomicU64,
}

#[cfg(feature = "test-support")]
impl ReplyDueActivity {
    fn begin(self: &Arc<Self>) -> PendingReplyDueWork {
        use std::sync::atomic::Ordering;
        self.scheduled.fetch_add(1, Ordering::Relaxed);
        self.pending.fetch_add(1, Ordering::Relaxed);
        PendingReplyDueWork(self.clone())
    }

    pub(super) fn counts(&self) -> (u64, u64) {
        use std::sync::atomic::Ordering;
        (
            self.scheduled.load(Ordering::Relaxed),
            self.pending.load(Ordering::Relaxed),
        )
    }
}

#[cfg(feature = "test-support")]
struct PendingReplyDueWork(Arc<ReplyDueActivity>);

#[cfg(feature = "test-support")]
impl Drop for PendingReplyDueWork {
    fn drop(&mut self) {
        self.0
            .pending
            .fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}
