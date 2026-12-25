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

#[cfg(test)]
#[path = "workspace_link_reader_test.rs"]
mod tests;
