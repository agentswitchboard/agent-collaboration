//! The session read tools' HTTP body (`mac-cutover/DEL-15`, Lead decision G3).
//!
//! Every read reply and follow frame reaches the HTTP body through one hand-over: the reply is
//! encoded to bytes first, a slot in the body's channel is reserved (the only wait, and it is
//! outside any lock), and then the reply's release barrier runs the hand-over, which puts the
//! bytes into the reserved slot while the revocation gate's lock is held. Sending into a
//! reserved slot cannot fail or wait, so the check and the hand-over are one operation and an
//! advance can never fall between them. When the barrier refuses, the reply's refusal goes
//! instead, through a slot of its own, and says nothing about the session.
//!
//! A follow's body is also held to the caller's byte budget (`session-stream/R39`; Reviewer R2
//! F2): every encoded byte handed to it is counted, a frame waiting for a slot included, until
//! the HTTP connection takes it from the body. The follow hands over one frame at a time, and
//! only a data frame within the budget; the release does not refuse the one end frame that
//! closes the stream, whose size the budget does not bound (Verifier F7).

use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::body::{Body, Bytes};
use switchboard_session_ports::{GuardedReply, ReleaseGuard};
use tokio::sync::{Notify, mpsc};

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

/// The encoded bytes handed to a body that its HTTP connection has not taken yet.
#[derive(Default)]
struct QueuedBytes {
    bytes: AtomicUsize,
    taken: Notify,
}

impl QueuedBytes {
    fn charge(&self, bytes: usize) {
        self.bytes.fetch_add(bytes, Ordering::SeqCst);
    }

    fn release(&self, bytes: usize) {
        self.bytes.fetch_sub(bytes, Ordering::SeqCst);
        self.taken.notify_waiters();
    }
}

/// The sending end of one read call's HTTP body.
pub(crate) struct GuardedHttpRelease {
    body: mpsc::Sender<Result<Bytes, Infallible>>,
    queued: Arc<QueuedBytes>,
    /// The caller's byte budget, for a follow; a unary reply's one frame has none.
    max_bytes: Option<usize>,
}

impl GuardedHttpRelease {
    /// A release and the body it feeds, holding at most `frames` prepared frames unsent.
    pub(crate) fn channel(frames: usize) -> (Self, Body) {
        Self::open(frames, None)
    }

    /// A follow's release, whose body holds at most `max_bytes` encoded bytes its connection
    /// has not taken: the frame in it, and a refusal in its place.
    pub(crate) fn bounded_by_bytes(max_bytes: usize) -> (Self, Body) {
        Self::open(2, Some(max_bytes))
    }

    fn open(frames: usize, max_bytes: Option<usize>) -> (Self, Body) {
        let (sender, receiver) = mpsc::channel::<Result<Bytes, Infallible>>(frames.max(1));
        let queued = Arc::new(QueuedBytes::default());
        let counted = Arc::clone(&queued);
        let stream = futures_util::stream::unfold(
            (receiver, counted),
            |(mut receiver, counted)| async move {
                let chunk = receiver.recv().await?;
                if let Ok(bytes) = &chunk {
                    counted.release(bytes.len());
                }
                Some((chunk, (receiver, counted)))
            },
        );
        let release = Self {
            body: sender,
            queued,
            max_bytes,
        };
        (release, Body::from_stream(stream))
    }

    /// Resolves once the reader is gone: the HTTP body was dropped, its connection closed.
    pub(crate) async fn reader_gone(&self) {
        self.body.closed().await;
    }

    /// The encoded bytes the body holds that its connection has not taken.
    pub(crate) fn queued_bytes(&self) -> usize {
        self.queued.bytes.load(Ordering::SeqCst)
    }

    /// Resolves once the body has room for a frame of the whole budget: its connection has
    /// taken everything handed to it. A release without a budget always has room.
    pub(crate) async fn room_for_a_frame(&self) {
        if self.max_bytes.is_none() {
            return;
        }
        loop {
            let taken = self.queued.taken.notified();
            tokio::pin!(taken);
            taken.as_mut().enable();
            if self.queued_bytes() == 0 {
                return;
            }
            taken.await;
        }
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
        self.hand_over(bytes, guard, encode).await
    }

    /// [`Self::send`] for a reply already encoded as `bytes`; `encode` is used only for the
    /// refusal. The bytes are counted from before the wait for a slot until the connection
    /// takes them.
    pub(crate) async fn hand_over<Reply>(
        &self,
        bytes: Bytes,
        guard: ReleaseGuard<Reply>,
        encode: impl Fn(&Reply) -> Bytes,
    ) -> HandedOver {
        let charged = bytes.len();
        self.queued.charge(charged);
        let Ok(slot) = self.body.reserve().await else {
            self.queued.release(charged);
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
        self.queued.release(charged);
        let refusal = encode(&refusal);
        let charged = refusal.len();
        self.queued.charge(charged);
        match self.body.reserve().await {
            Ok(slot) => {
                slot.send(Ok(refusal));
                HandedOver::Refusal
            }
            Err(_) => {
                self.queued.release(charged);
                HandedOver::ReaderGone
            }
        }
    }
}

#[cfg(test)]
#[path = "guarded_release_test.rs"]
mod tests;
