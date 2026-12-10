//! The read reply's way into the HTTP body: unfenced as it is, fenced only through its
//! barrier's hand-over, its refusal when the barrier refuses, nothing once the reader is gone.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::body::Bytes;
use futures_util::{FutureExt as _, StreamExt as _};
use switchboard_session_ports::{GuardedReply, ReleaseBarrier, ReleaseRevoked};

use super::{GuardedHttpRelease, HandedOver};

/// A barrier that holds or refuses, and counts the hand-overs it ran.
struct RecordingBarrier {
    holds: bool,
    ran: AtomicUsize,
}

impl ReleaseBarrier for RecordingBarrier {
    fn hand_over<'call>(
        &'call self,
        deliver: Box<dyn FnOnce() + Send + 'call>,
    ) -> Pin<Box<dyn Future<Output = Result<(), ReleaseRevoked>> + Send + 'call>> {
        Box::pin(async move {
            if !self.holds {
                return Err(ReleaseRevoked);
            }
            deliver();
            self.ran.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    }
}

fn barrier(holds: bool) -> Arc<RecordingBarrier> {
    Arc::new(RecordingBarrier {
        holds,
        ran: AtomicUsize::new(0),
    })
}

fn encode(text: &&'static str) -> Bytes {
    Bytes::from_static(text.as_bytes())
}

async fn body_text(body: axum::body::Body) -> String {
    let bytes = axum::body::to_bytes(body, 1024).await.expect("body");
    String::from_utf8(bytes.to_vec()).expect("text")
}

#[tokio::test]
async fn an_unfenced_reply_goes_as_it_is() {
    let (release, body) = GuardedHttpRelease::channel(4);
    assert_eq!(
        release
            .send(GuardedReply::unfenced("refused"), encode)
            .await,
        HandedOver::Reply
    );
    drop(release);
    assert_eq!(body_text(body).await, "refused");
}

#[tokio::test]
async fn a_fenced_reply_goes_only_through_its_barriers_hand_over() {
    let holding = barrier(true);
    let (release, body) = GuardedHttpRelease::channel(4);
    let guarded = GuardedReply::fenced("the reply", holding.clone(), "the refusal");
    assert_eq!(release.send(guarded, encode).await, HandedOver::Reply);
    assert_eq!(holding.ran.load(Ordering::SeqCst), 1);
    drop(release);
    assert_eq!(body_text(body).await, "the reply");
}

#[tokio::test]
async fn a_refused_hand_over_sends_the_refusal_and_never_the_reply() {
    let refusing = barrier(false);
    let (release, body) = GuardedHttpRelease::channel(1);
    let guarded = GuardedReply::fenced("the reply", refusing.clone(), "the refusal");
    assert_eq!(release.send(guarded, encode).await, HandedOver::Refusal);
    assert_eq!(refusing.ran.load(Ordering::SeqCst), 0);
    drop(release);
    assert_eq!(body_text(body).await, "the refusal");
}

/// Frames go in order, each through its own hand-over, even when the body holds one at a time.
#[tokio::test]
async fn frames_wait_for_room_outside_the_barrier_and_keep_their_order() {
    let holding = barrier(true);
    let (release, body) = GuardedHttpRelease::channel(1);
    let mut stream = body.into_data_stream();
    let sending = tokio::spawn(async move {
        for frame in ["one;", "two;", "three;"] {
            let guarded = GuardedReply::fenced(frame, holding.clone(), "refused;");
            assert_eq!(release.send(guarded, encode).await, HandedOver::Reply);
        }
    });
    let mut seen = String::new();
    while let Some(chunk) = stream.next().await {
        seen.push_str(std::str::from_utf8(&chunk.expect("chunk")).expect("text"));
    }
    sending.await.expect("sender");
    assert_eq!(seen, "one;two;three;");
}

#[tokio::test]
async fn nothing_is_sent_once_the_reader_is_gone() {
    let (release, body) = GuardedHttpRelease::channel(1);
    drop(body);
    let guarded = GuardedReply::fenced("the reply", barrier(true), "the refusal");
    assert_eq!(release.send(guarded, encode).await, HandedOver::ReaderGone);
    assert_eq!(release.queued_bytes(), 0, "nothing stays counted");
}

/// R39 at the transport (Reviewer R2 F2): every byte handed to a follow's body is counted until
/// its connection takes it, a frame still waiting for a slot included, and the body has room
/// for another frame only once its connection has taken everything.
#[tokio::test]
async fn a_budgeted_body_counts_every_byte_its_connection_has_not_taken() {
    let (release, body) = GuardedHttpRelease::bounded_by_bytes(100);
    let mut stream = body.into_data_stream();
    for frame in ["one;", "two;"] {
        assert_eq!(
            release.send(GuardedReply::unfenced(frame), encode).await,
            HandedOver::Reply
        );
    }
    // The body's two slots are full: a third frame waits for one, and is counted already.
    let mut third = std::pin::pin!(release.send(GuardedReply::unfenced("three;"), encode));
    assert!(third.as_mut().now_or_never().is_none());
    assert_eq!(release.queued_bytes(), "one;two;three;".len());
    assert!(release.room_for_a_frame().now_or_never().is_none());

    let first = stream.next().await.expect("chunk").expect("bytes");
    assert_eq!(&first[..], b"one;");
    assert_eq!(third.await, HandedOver::Reply);
    assert_eq!(release.queued_bytes(), "two;three;".len());
    assert!(release.room_for_a_frame().now_or_never().is_none());
    for expected in ["two;", "three;"] {
        let chunk = stream.next().await.expect("chunk").expect("bytes");
        assert_eq!(&chunk[..], expected.as_bytes());
    }
    assert_eq!(release.queued_bytes(), 0);
    assert!(release.room_for_a_frame().now_or_never().is_some());
}

/// A refused hand-over is not counted; only the refusal that went in its place is.
#[tokio::test]
async fn a_refused_hand_over_counts_only_its_refusal() {
    let (release, _body) = GuardedHttpRelease::bounded_by_bytes(100);
    let guarded = GuardedReply::fenced("the reply", barrier(false), "no");
    assert_eq!(release.send(guarded, encode).await, HandedOver::Refusal);
    assert_eq!(release.queued_bytes(), "no".len());
}
