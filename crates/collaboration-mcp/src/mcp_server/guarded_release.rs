//! The session read tools' HTTP body (`mac-cutover/DEL-15`, Lead decision G3).
//!
//! Every read reply and follow frame reaches the HTTP body through one hand-over: the reply is
//! encoded to bytes first, a slot in the body's channel is reserved (the only wait, and it is
//! outside any lock), and then the reply's release barrier runs the hand-over, which puts the
//! bytes into the reserved slot while the revocation gate's lock is held. Sending into a
//! reserved slot cannot fail or wait, so the check and the hand-over are one operation and an
//! advance can never fall between them. When the barrier refuses, the reply's refusal goes
//! instead, through a slot of its own, and says nothing about the session.

use std::convert::Infallible;

use axum::body::{Body, Bytes};
use switchboard_session_ports::{GuardedReply, ReleaseGuard};
use tokio::sync::mpsc;

/// What happened to one prepared reply.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HandedOver {
    /// The reply itself went into the body.
    Reply,
    /// Its authority was revoked; its refusal went instead.
    Refusal,
    /// The reader is gone (the HTTP body was dropped); nothing more can be sent.
    ReaderGone,
}

/// The sending end of one read call's HTTP body.
pub(crate) struct GuardedHttpRelease {
    body: mpsc::Sender<Result<Bytes, Infallible>>,
}

impl GuardedHttpRelease {
    /// A release and the body it feeds, holding at most `frames` prepared frames unsent.
    pub(crate) fn channel(frames: usize) -> (Self, Body) {
        let (sender, receiver) = mpsc::channel(frames.max(1));
        let stream = futures_util::stream::unfold(receiver, |mut receiver| async move {
            receiver.recv().await.map(|bytes| (bytes, receiver))
        });
        (Self { body: sender }, Body::from_stream(stream))
    }

    /// Resolves once the reader is gone: the HTTP body was dropped, its connection closed.
    pub(crate) async fn reader_gone(&self) {
        self.body.closed().await;
    }

    /// Hands `guarded` to the body: the reply when its authority still holds at the moment of
    /// hand-over, its refusal otherwise. `encode` turns a reply or a refusal into body bytes.
    pub(crate) async fn send<Reply>(
        &self,
        guarded: GuardedReply<Reply>,
        encode: impl Fn(&Reply) -> Bytes,
    ) -> HandedOver {
        let (reply, guard) = guarded.into_parts();
        let bytes = encode(&reply);
        let Ok(slot) = self.body.reserve().await else {
            return HandedOver::ReaderGone;
        };
        let (barrier, refusal) = match guard {
            ReleaseGuard::Unfenced => {
                slot.send(Ok(bytes));
                return HandedOver::Reply;
            }
            ReleaseGuard::Fenced { barrier, refusal } => (barrier, refusal),
        };
        if barrier
            .hand_over(Box::new(move || slot.send(Ok(bytes))))
            .await
            .is_ok()
        {
            return HandedOver::Reply;
        }
        // The refused hand-over dropped its slot unsent; the refusal takes a slot of its own.
        let refusal = encode(&refusal);
        match self.body.reserve().await {
            Ok(slot) => {
                slot.send(Ok(refusal));
                HandedOver::Refusal
            }
            Err(_) => HandedOver::ReaderGone,
        }
    }
}

#[cfg(test)]
#[path = "guarded_release_test.rs"]
mod tests;
