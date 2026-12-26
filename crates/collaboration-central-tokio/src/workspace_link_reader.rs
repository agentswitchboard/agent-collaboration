//! Only replies and connection termination bypass the ordered machine request queue.
use crate::machine_call_queue::MacReplyInbox;
use axum::extract::ws::{Message, WebSocket};
use central_link_protocol::{DataFrame, FrameDirection, LinkFrame, decode_text};
use futures_util::stream::{SplitSink, Stream, StreamExt};
use router_clock::RuntimeClock;
use tokio::sync::mpsc;

pub(super) type MachineWriter = SplitSink<WebSocket, Message>;
pub(super) type Incoming = Result<Message, axum::Error>;
pub(super) const MAX_DEFERRED_FRAMES: usize = 16;

/// What the socket's reader hands to the ordered dispatch.
pub(super) struct MachineReads {
    pub incoming: mpsc::Receiver<Incoming>,
    pub closed: tokio_util::sync::CancellationToken,
}

pub(super) async fn read_machine_frames(
    mut socket: impl Stream<Item = Incoming> + Unpin,
    pending: mpsc::Sender<Incoming>,
    replies: MacReplyInbox,
    clock: &dyn RuntimeClock,
) {
    // Reserve before polling so the seventeenth ordinary frame stays in the socket.
    while let Ok(slot) = pending.reserve().await {
        match socket.next().await {
            None | Some(Ok(Message::Close(_))) => return,
            Some(Ok(Message::Text(text))) => {
                if let Ok(LinkFrame::Data(DataFrame::MacCallReply {
                    correlation_id,
                    result,
                })) = decode_text(&text, FrameDirection::ToCentral)
                {
                    replies.answer(&correlation_id, *result, clock);
                } else {
                    slot.send(Ok(Message::Text(text)));
                }
            }
            Some(Err(error)) => {
                slot.send(Err(error));
                // The writer sends the existing protocol close on an oversized frame.
                pending.closed().await;
                return;
            }
            Some(message) => slot.send(message),
        }
    }
}

/// A close interrupts an offer waiting for admission, never a request
/// that might already have committed effects to publish.
pub(super) async fn drain_on_close(
    read: impl Future<Output = ()>,
    dispatch: impl Future<Output = ()>,
    read_closed: tokio_util::sync::CancellationToken,
) {
    tokio::pin!(dispatch);
    tokio::select! {
        biased;
        () = &mut dispatch => {}
        () = read => {
            read_closed.cancel();
            dispatch.await;
        }
    }
}

#[cfg(test)]
#[path = "workspace_link_reader_test.rs"]
mod tests;
